//! Charts and structured diagram layouts for Merman's ASCII renderer.

#![forbid(unsafe_code)]

#[allow(
    unused_imports,
    reason = "Family features select different shared primitives"
)]
use merman_ascii_core::{
    AsciiCharset, AsciiColorMode, AsciiColorRole, AsciiError, AsciiProjection, AsciiRenderOptions,
    AsciiResourceLimitId, AsciiResourcePolicy, Result, TerminalWidthProfile, canvas, color, error,
    operation, options, output, resource, safe_text, sectioned_text, text, tree_outline,
};

#[cfg(feature = "diagram-gantt")]
mod gantt;
#[cfg(feature = "diagram-git-graph")]
mod git_graph;
#[cfg(feature = "diagram-journey")]
mod journey;
#[cfg(feature = "diagram-json")]
mod json;
#[cfg(feature = "diagram-kanban")]
mod kanban;
#[cfg(feature = "diagram-mindmap")]
mod mindmap;
#[cfg(feature = "diagram-packet")]
mod packet;
#[cfg(feature = "diagram-pie")]
mod pie;
#[cfg(feature = "diagram-timeline")]
mod timeline;
#[cfg(feature = "diagram-tree-view")]
mod tree_view;
#[cfg(feature = "diagram-xychart")]
mod xychart;

#[cfg(feature = "diagram-gantt")]
#[doc(hidden)]
pub use gantt::{format_date as format_gantt_date, render_gantt_overview};
#[cfg(feature = "diagram-git-graph")]
#[doc(hidden)]
pub use git_graph::{
    commit_kind as git_graph_commit_kind, complexity as git_graph_complexity,
    render_git_graph_overview, validate_commit_types as validate_git_graph_commit_types,
};
#[cfg(feature = "diagram-json")]
#[doc(hidden)]
pub use json::complexity as json_complexity;
#[cfg(feature = "diagram-pie")]
#[doc(hidden)]
pub use pie::{ExactValue as ExactPieValue, render_pie_overview};

#[cfg(feature = "diagram-journey")]
use merman_model::families::journey::JourneyDiagramModel;
#[cfg(feature = "diagram-json")]
use merman_model::families::json::JsonDiagramModel;
#[cfg(feature = "diagram-kanban")]
use merman_model::families::kanban::KanbanTerminalView;
#[cfg(feature = "diagram-mindmap")]
use merman_model::families::mindmap::MindmapTerminalView;
#[cfg(feature = "diagram-packet")]
use merman_model::families::packet::PacketDiagramModel;
#[cfg(feature = "diagram-timeline")]
use merman_model::families::timeline::TimelineDiagramModel;
#[cfg(feature = "diagram-tree-view")]
use merman_model::families::tree_view::TreeViewDiagramModel;
#[cfg(feature = "diagram-xychart")]
use merman_model::families::xy_chart::{XyChartDiagramModel, XyChartDisplayPolicy};
#[cfg(feature = "diagram-xychart")]
use options::XyChartLayoutPolicy;

#[cfg(feature = "diagram-journey")]
#[doc(hidden)]
pub fn render_journey_model(
    model: &JourneyDiagramModel,
    options: &AsciiRenderOptions,
    execution: &operation::AsciiExecution<'_>,
) -> Result<String> {
    execution.checkpoint(merman_model::OperationPhase::Layout)?;
    journey::render_journey_diagram(model, options, *execution)
}

#[cfg(feature = "diagram-json")]
#[doc(hidden)]
pub fn render_json_model(
    model: &JsonDiagramModel,
    collapse_depth: Option<usize>,
    options: &AsciiRenderOptions,
    execution: &operation::AsciiExecution<'_>,
) -> Result<String> {
    execution.checkpoint(merman_model::OperationPhase::Layout)?;
    json::render_json_diagram(model, collapse_depth, options, *execution)
}

#[cfg(feature = "diagram-kanban")]
#[doc(hidden)]
pub fn render_kanban_model(
    model: KanbanTerminalView<'_>,
    options: &AsciiRenderOptions,
    execution: &operation::AsciiExecution<'_>,
) -> Result<String> {
    execution.checkpoint(merman_model::OperationPhase::Layout)?;
    kanban::render_kanban_diagram(model, options, *execution)
}

#[cfg(feature = "diagram-mindmap")]
#[doc(hidden)]
pub fn render_mindmap_model(
    model: MindmapTerminalView<'_>,
    options: &AsciiRenderOptions,
    execution: &operation::AsciiExecution<'_>,
) -> Result<String> {
    execution.checkpoint(merman_model::OperationPhase::Layout)?;
    mindmap::render_mindmap_diagram(model, options, *execution)
}

#[cfg(feature = "diagram-packet")]
#[doc(hidden)]
pub fn render_packet_model(
    model: &PacketDiagramModel,
    options: &AsciiRenderOptions,
    config: Option<&merman_model::MermaidConfig>,
    execution: &operation::AsciiExecution<'_>,
) -> Result<output::RenderedPrimary> {
    execution.checkpoint(merman_model::OperationPhase::Layout)?;
    let resources = execution.new_resource_context(merman_model::OperationPhase::Layout);
    resources.transaction(|resources| {
        let result = resources.transaction_preserving_layout_work(|_| {
            packet::render_packet_diagram(model, options, config, *execution)
        });
        match result {
            Err(error @ AsciiError::PrimaryViewportOverflow { .. }) => Ok(Err(error)),
            Ok(rendered) => Ok(Ok(rendered)),
            Err(error) => Err(error),
        }
    })?
}

#[cfg(feature = "diagram-timeline")]
#[doc(hidden)]
pub fn render_timeline_model(
    model: &TimelineDiagramModel,
    options: &AsciiRenderOptions,
    execution: &operation::AsciiExecution<'_>,
) -> Result<String> {
    execution.checkpoint(merman_model::OperationPhase::Layout)?;
    timeline::render_timeline_diagram(model, options, *execution)
}

#[cfg(feature = "diagram-tree-view")]
#[doc(hidden)]
pub fn render_tree_view_model(
    model: &TreeViewDiagramModel,
    options: &AsciiRenderOptions,
    execution: &operation::AsciiExecution<'_>,
) -> Result<String> {
    execution.checkpoint(merman_model::OperationPhase::Layout)?;
    tree_view::render_tree_view_diagram(model, options, *execution)
}

#[cfg(feature = "diagram-xychart")]
#[doc(hidden)]
pub fn render_xychart_model(
    model: &XyChartDiagramModel,
    display: XyChartDisplayPolicy,
    options: &AsciiRenderOptions,
    layout: XyChartLayoutPolicy,
    execution: &operation::AsciiExecution<'_>,
) -> Result<String> {
    execution.checkpoint(merman_model::OperationPhase::Semantic)?;
    xychart::render_xychart_diagram_with_resolved_policy(
        &xychart::XyChartView::new(model, display),
        options,
        layout,
        *execution,
    )
}
