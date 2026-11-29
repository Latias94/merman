use std::sync::Arc;

use merman_render_core::{Bounds, LayoutCluster, LayoutEdge, LayoutNode};
use serde::{Deserialize, Serialize};

use super::{ErPreparedLabels, ErPreparedSvgLayout, ErSvgLayoutView, ErSwimlanePaintLayout};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ErDiagramLayout {
    pub nodes: Vec<LayoutNode>,
    pub edges: Vec<LayoutEdge>,
    /// SVG-facing edge projection.
    ///
    /// Dagre needs self-loop helper nodes and three internal edge segments to produce stable
    /// ranks. Mermaid's common painter merges those segments back into one visible edge. Keep
    /// that projection beside the canonical layout without serializing it into layout artifacts.
    #[serde(default, skip)]
    pub(super) render_edges: Vec<LayoutEdge>,
    /// Selected-provider lane geometry retained for SVG without rerunning layout. Ordinary
    /// Dagre/ELK layouts and compatibility JSON leave this renderer-owned projection absent.
    #[serde(skip)]
    pub(super) swimlane: Option<ErSwimlanePaintLayout>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clusters: Vec<LayoutCluster>,
    pub bounds: Option<Bounds>,
    /// Renderer-owned labels prepared by the layout pass and reused by theme evidence and SVG
    /// emission. This is intentionally excluded from compatibility layout JSON.
    #[serde(skip)]
    pub(super) prepared_labels: Arc<ErPreparedLabels>,
}

impl ErDiagramLayout {
    #[cfg(feature = "layout-shoal")]
    #[doc(hidden)]
    pub fn from_shoal_parts(
        nodes: Vec<LayoutNode>,
        edges: Vec<LayoutEdge>,
        clusters: Vec<LayoutCluster>,
        bounds: Option<Bounds>,
        prepared_labels: Arc<ErPreparedLabels>,
    ) -> Self {
        Self {
            nodes,
            edges,
            render_edges: Vec::new(),
            swimlane: None,
            clusters,
            bounds,
            prepared_labels,
        }
    }

    #[doc(hidden)]
    pub fn svg_layout(&self) -> ErPreparedSvgLayout<'_> {
        ErPreparedSvgLayout {
            geometry: ErSvgLayoutView {
                clusters: &self.clusters,
                nodes: &self.nodes,
                edges: &self.edges,
                render_edges: &self.render_edges,
            },
            swimlane: self.swimlane.as_ref(),
            prepared_labels: &self.prepared_labels,
        }
    }
}
