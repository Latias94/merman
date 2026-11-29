//! Class Dagre diagnostics with the render facade's text measurement policy.

use super::ClassDiagramModel;
use crate::Result;
use crate::graph_label::FAMILY_CREATE_TEXT_LAYOUT;
use crate::text::TextMeasurer;
use merman_model::presentation::PresentationConfig;
use merman_render_graph::class::debug_build_class_dagre_graph;
use merman_render_graph::dagre_debug::DagreDebugGraph;

#[cfg(test)]
mod tests;

/// Debug-only helper: builds the production Class Dagre graph and returns it before layout runs.
///
/// Shares measurement and the Dagre projection with production, including source order,
/// named multiedges, terminal-label metrics, and namespace parents.
pub fn debug_build_class_diagram_dagre_graph(
    model: &ClassDiagramModel,
    effective_config: &PresentationConfig,
    measurer: &dyn TextMeasurer,
) -> Result<DagreDebugGraph> {
    debug_build_class_dagre_graph(model, effective_config, measurer, FAMILY_CREATE_TEXT_LAYOUT)
}
