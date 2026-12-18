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

#[cfg(feature = "diagram-cynefin")]
#[doc(hidden)]
pub mod cynefin;
#[cfg(feature = "diagram-event-modeling")]
#[doc(hidden)]
pub mod event_modeling;
#[cfg(feature = "diagram-gantt")]
mod gantt;
#[cfg(feature = "diagram-git-graph")]
mod git_graph;
#[cfg(feature = "diagram-info")]
#[doc(hidden)]
pub mod info;
#[cfg(feature = "diagram-ishikawa")]
#[doc(hidden)]
pub mod ishikawa;
#[cfg(feature = "diagram-journey")]
#[doc(hidden)]
pub mod journey;
#[cfg(feature = "diagram-json")]
#[doc(hidden)]
pub mod json;
#[cfg(any(feature = "diagram-sankey", feature = "diagram-treemap"))]
mod json_util;
#[cfg(feature = "diagram-kanban")]
#[doc(hidden)]
pub mod kanban;
#[cfg(feature = "diagram-mindmap")]
#[doc(hidden)]
pub mod mindmap;
#[cfg(feature = "diagram-packet")]
mod packet;
#[cfg(feature = "diagram-pie")]
mod pie;
#[cfg(feature = "diagram-quadrant-chart")]
#[doc(hidden)]
pub mod quadrant_chart;
#[cfg(feature = "diagram-radar")]
#[doc(hidden)]
pub mod radar;
#[cfg(feature = "diagram-railroad")]
#[doc(hidden)]
pub mod railroad;
#[cfg(feature = "diagram-sankey")]
#[doc(hidden)]
pub mod sankey;
#[cfg(feature = "diagram-timeline")]
#[doc(hidden)]
pub mod timeline;
#[cfg(feature = "diagram-tree-view")]
#[doc(hidden)]
pub mod tree_view;
#[cfg(feature = "diagram-treemap")]
#[doc(hidden)]
pub mod treemap;
#[cfg(feature = "diagram-venn")]
#[doc(hidden)]
pub mod venn;
#[cfg(feature = "diagram-wardley")]
#[doc(hidden)]
pub mod wardley;
#[cfg(feature = "diagram-xychart")]
#[doc(hidden)]
pub mod xychart;

#[cfg(feature = "diagram-gantt")]
#[doc(hidden)]
pub use gantt::{
    ScheduleRow, format_date as format_gantt_date, render_gantt_overview, visit_schedule,
};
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

#[cfg(feature = "diagram-cynefin")]
use merman_model::families::cynefin::CynefinDiagramModel;
#[cfg(feature = "diagram-event-modeling")]
use merman_model::families::event_modeling::EventModelingDiagramModel;
#[cfg(feature = "diagram-info")]
use merman_model::families::info::InfoDiagramModel;
#[cfg(feature = "diagram-ishikawa")]
use merman_model::families::ishikawa::IshikawaDiagramModel;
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
#[cfg(feature = "diagram-quadrant-chart")]
use merman_model::families::quadrant_chart::QuadrantChartDiagramModel;
#[cfg(feature = "diagram-radar")]
use merman_model::families::radar::RadarDiagramModel;
#[cfg(feature = "diagram-railroad")]
use merman_model::families::railroad::RailroadDiagramModel;
#[cfg(feature = "diagram-sankey")]
use merman_model::families::sankey::SankeyDiagramModel;
#[cfg(feature = "diagram-timeline")]
use merman_model::families::timeline::TimelineDiagramModel;
#[cfg(feature = "diagram-tree-view")]
use merman_model::families::tree_view::TreeViewDiagramModel;
#[cfg(feature = "diagram-treemap")]
use merman_model::families::treemap::TreemapDiagramModel;
#[cfg(feature = "diagram-venn")]
use merman_model::families::venn::VennDiagramModel;
#[cfg(feature = "diagram-wardley")]
use merman_model::families::wardley::WardleyDiagramModel;
#[cfg(feature = "diagram-xychart")]
use merman_model::families::xy_chart::{XyChartDiagramModel, XyChartDisplayPolicy};
#[cfg(feature = "diagram-xychart")]
use options::XyChartLayoutPolicy;

#[cfg(feature = "diagram-cynefin")]
#[doc(hidden)]
pub fn render_cynefin_model(
    model: &CynefinDiagramModel,
    options: &AsciiRenderOptions,
    execution: &operation::AsciiExecution<'_>,
) -> Result<String> {
    execution.checkpoint(merman_model::OperationPhase::Layout)?;
    cynefin::render_cynefin_diagram(model, options, *execution)
}

#[cfg(feature = "diagram-event-modeling")]
#[doc(hidden)]
pub fn render_event_modeling_model(
    model: &EventModelingDiagramModel,
    options: &AsciiRenderOptions,
    execution: &operation::AsciiExecution<'_>,
) -> Result<String> {
    execution.checkpoint(merman_model::OperationPhase::Layout)?;
    event_modeling::render_event_modeling_diagram(model, options, *execution)
}

#[cfg(feature = "diagram-info")]
#[doc(hidden)]
pub fn render_info_model(
    model: &InfoDiagramModel,
    options: &AsciiRenderOptions,
    execution: &operation::AsciiExecution<'_>,
) -> Result<String> {
    execution.checkpoint(merman_model::OperationPhase::Layout)?;
    info::render_info_diagram(model, options, *execution)
}

#[cfg(feature = "diagram-ishikawa")]
#[doc(hidden)]
pub fn render_ishikawa_model(
    model: &IshikawaDiagramModel,
    options: &AsciiRenderOptions,
    execution: &operation::AsciiExecution<'_>,
) -> Result<String> {
    execution.checkpoint(merman_model::OperationPhase::Layout)?;
    ishikawa::render_ishikawa_diagram(model, options, *execution)
}

#[cfg(feature = "diagram-quadrant-chart")]
#[doc(hidden)]
pub fn render_quadrant_chart_model(
    model: &QuadrantChartDiagramModel,
    options: &AsciiRenderOptions,
    execution: &operation::AsciiExecution<'_>,
) -> Result<String> {
    execution.checkpoint(merman_model::OperationPhase::Layout)?;
    quadrant_chart::render_quadrant_chart_diagram(model, options, *execution)
}

#[cfg(feature = "diagram-radar")]
#[doc(hidden)]
pub fn render_radar_model(
    model: &RadarDiagramModel,
    options: &AsciiRenderOptions,
    execution: &operation::AsciiExecution<'_>,
) -> Result<String> {
    execution.checkpoint(merman_model::OperationPhase::Layout)?;
    radar::render_radar_diagram(model, options, *execution)
}

#[cfg(feature = "diagram-railroad")]
#[doc(hidden)]
pub fn render_railroad_model(
    model: &RailroadDiagramModel,
    options: &AsciiRenderOptions,
    execution: &operation::AsciiExecution<'_>,
) -> Result<String> {
    execution.checkpoint(merman_model::OperationPhase::Layout)?;
    railroad::render_railroad_diagram(model, options, *execution)
}

#[cfg(feature = "diagram-sankey")]
#[doc(hidden)]
pub fn render_sankey_model(
    model: &SankeyDiagramModel,
    options: &AsciiRenderOptions,
    execution: &operation::AsciiExecution<'_>,
) -> Result<String> {
    execution.checkpoint(merman_model::OperationPhase::Layout)?;
    sankey::render_sankey_diagram(model, options, *execution)
}

#[cfg(feature = "diagram-treemap")]
#[doc(hidden)]
pub fn render_treemap_model(
    model: &TreemapDiagramModel,
    options: &AsciiRenderOptions,
    execution: &operation::AsciiExecution<'_>,
) -> Result<String> {
    execution.checkpoint(merman_model::OperationPhase::Layout)?;
    treemap::render_treemap_diagram(model, options, *execution)
}

#[cfg(feature = "diagram-venn")]
#[doc(hidden)]
pub fn render_venn_model(
    model: &VennDiagramModel,
    options: &AsciiRenderOptions,
    execution: &operation::AsciiExecution<'_>,
) -> Result<String> {
    execution.checkpoint(merman_model::OperationPhase::Layout)?;
    venn::render_venn_diagram(model, options, *execution)
}

#[cfg(feature = "diagram-wardley")]
#[doc(hidden)]
pub fn render_wardley_model(
    model: &WardleyDiagramModel,
    options: &AsciiRenderOptions,
    execution: &operation::AsciiExecution<'_>,
) -> Result<String> {
    execution.checkpoint(merman_model::OperationPhase::Layout)?;
    wardley::render_wardley_diagram(model, options, *execution)
}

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
