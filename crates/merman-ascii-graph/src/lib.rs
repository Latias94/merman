//! Graph layouts and family adapters for Merman's ASCII renderer.

#![forbid(unsafe_code)]

#[allow(
    unused_imports,
    reason = "Family features select different test helpers"
)]
#[cfg(test)]
use merman_ascii_core::{AsciiResourceLimitCause, AsciiResourceLimitPhase, OverflowPolicy};

#[allow(
    unused_imports,
    reason = "Family features select different shared primitives"
)]
use merman_ascii_core::{
    AsciiCharset, AsciiColorMode, AsciiDirection, AsciiError, AsciiGraphPresentation,
    AsciiGraphRoutingSpace, AsciiLayoutProfile, AsciiRenderOptions, AsciiResourceLimitId,
    AsciiResourcePolicy, AsciiRgb, AsciiViewportPolicy, Result, TerminalWidthProfile, canvas,
    color, error, operation, options, resource, safe_text, style_color, terminal, text,
};

#[cfg(feature = "diagram-agentflow")]
mod agentflow;
#[cfg(feature = "diagram-architecture")]
mod architecture;
#[cfg(feature = "diagram-block")]
mod block;
#[cfg(feature = "diagram-c4")]
mod c4;
#[cfg(feature = "diagram-class")]
mod class;
#[cfg(feature = "diagram-er")]
mod er;
#[cfg(any(
    feature = "diagram-flowchart",
    feature = "diagram-swimlane",
    feature = "diagram-state",
    feature = "diagram-usecase",
    feature = "diagram-agentflow",
    feature = "diagram-requirement",
    feature = "diagram-class",
    feature = "diagram-er",
    feature = "diagram-block",
    feature = "diagram-architecture",
    feature = "diagram-c4"
))]
#[cfg_attr(
    not(any(
        feature = "diagram-flowchart",
        feature = "diagram-swimlane",
        feature = "diagram-state",
        feature = "diagram-usecase",
        feature = "diagram-agentflow",
        feature = "diagram-requirement",
        feature = "diagram-class",
        feature = "diagram-er"
    )),
    allow(
        dead_code,
        reason = "Architecture, Block and C4 own their geometry; ranked layout remains shared by other graph families"
    )
)]
mod graph;
#[cfg(feature = "diagram-requirement")]
mod requirement;
#[cfg(feature = "diagram-state")]
mod state;
#[cfg(feature = "diagram-usecase")]
mod usecase;

#[cfg(feature = "diagram-agentflow")]
#[doc(hidden)]
pub use agentflow::{AgentflowOverview, render_agentflow_overview};
#[cfg(feature = "diagram-architecture")]
#[doc(hidden)]
pub use architecture::render_architecture_overview;
#[cfg(feature = "diagram-block")]
#[doc(hidden)]
pub use block::render_block_diagram_with_execution;
#[cfg(feature = "diagram-c4")]
#[doc(hidden)]
pub use c4::{render_c4_overview, view_name as c4_view_name};
#[cfg(feature = "diagram-class")]
#[doc(hidden)]
pub use class::render_class_diagram_with_execution;
#[cfg(feature = "diagram-er")]
#[doc(hidden)]
pub use er::render_er_diagram_with_execution;
#[cfg(feature = "diagram-requirement")]
#[doc(hidden)]
pub use requirement::{Identities as RequirementIdentities, render_requirement_overview};
#[cfg(feature = "diagram-usecase")]
#[doc(hidden)]
pub use usecase::{render_usecase_diagram_with_execution, visit_json_rows};

#[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
use merman_model::families::flowchart::FlowchartModel;
#[cfg(feature = "diagram-state")]
use merman_model::families::state::StateTerminalView;
#[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
use options::FlowchartLayoutPolicy;
#[cfg(feature = "diagram-state")]
use options::GraphLayoutPolicy;

#[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
#[doc(hidden)]
pub fn render_flowchart_model(
    model: &FlowchartModel,
    options: &AsciiRenderOptions,
    layout: FlowchartLayoutPolicy,
    execution: &operation::AsciiExecution<'_>,
) -> Result<String> {
    execution.checkpoint(merman_model::OperationPhase::Semantic)?;
    let transaction = execution.new_resource_context(merman_model::OperationPhase::Semantic);
    transaction.transaction(|_| {
        let result = transaction.transaction_preserving_layout_work(|_| {
            render_flowchart_model_inner(model, options, layout, *execution)
        });
        match result {
            // The family boundary must retain the work already preserved by the graph boundary.
            Err(error)
                if execution.preserves_graph_work_on_error(&error, options.graph_presentation) =>
            {
                Ok(Err(error))
            }
            Ok(rendered) => Ok(Ok(rendered)),
            Err(error) => Err(error),
        }
    })?
}

#[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
fn render_flowchart_model_inner(
    model: &FlowchartModel,
    options: &AsciiRenderOptions,
    layout: FlowchartLayoutPolicy,
    execution: operation::AsciiExecution<'_>,
) -> Result<String> {
    let mut semantic_resources =
        execution.new_resource_context(merman_model::OperationPhase::Semantic);
    let graph = graph::from_flowchart_model_with_execution(
        model,
        layout,
        &mut semantic_resources,
        execution,
    )?;
    execution.checkpoint(merman_model::OperationPhase::Layout)?;
    let mut layout_resources =
        execution.resource_context(&semantic_resources, merman_model::OperationPhase::Layout);
    graph::render_graph_with_resolved_policy_and_execution(
        &graph,
        options,
        layout.graph_policy(),
        &mut layout_resources,
        execution,
    )
}

#[cfg(feature = "diagram-state")]
#[doc(hidden)]
pub fn render_state_model(
    model: StateTerminalView<'_>,
    options: &AsciiRenderOptions,
    layout: GraphLayoutPolicy,
    execution: &operation::AsciiExecution<'_>,
) -> Result<String> {
    execution.checkpoint(merman_model::OperationPhase::Semantic)?;
    let transaction = execution.new_resource_context(merman_model::OperationPhase::Semantic);
    transaction.transaction(|_| {
        let result = transaction.transaction_preserving_layout_work(|_| {
            render_state_model_inner(model, options, layout, *execution)
        });
        match result {
            // State shares the graph renderer and its cumulative recovery ledger.
            Err(error)
                if execution.preserves_graph_work_on_error(&error, options.graph_presentation) =>
            {
                Ok(Err(error))
            }
            Ok(rendered) => Ok(Ok(rendered)),
            Err(error) => Err(error),
        }
    })?
}

#[cfg(feature = "diagram-state")]
fn render_state_model_inner(
    model: StateTerminalView<'_>,
    options: &AsciiRenderOptions,
    layout: GraphLayoutPolicy,
    execution: operation::AsciiExecution<'_>,
) -> Result<String> {
    let mut semantic_resources =
        execution.new_resource_context(merman_model::OperationPhase::Semantic);
    let graph = state::from_state_view_with_context_and_execution(
        model,
        options.terminal_width_profile,
        &mut semantic_resources,
        execution,
    )?;
    execution.checkpoint(merman_model::OperationPhase::Layout)?;
    let mut layout_resources =
        execution.resource_context(&semantic_resources, merman_model::OperationPhase::Layout);
    graph::render_graph_with_resolved_policy_and_execution(
        &graph,
        options,
        layout,
        &mut layout_resources,
        execution,
    )
}
