//! Shared boundary between measured diagram families, graph solvers, and path painting.

#[cfg(any(
    all(test, feature = "diagram-flowchart", feature = "layout-dagre"),
    all(
        feature = "layout-shoal-flat",
        any(
            feature = "diagram-flowchart",
            feature = "diagram-swimlane",
            feature = "diagram-agentflow"
        )
    ),
))]
pub(crate) use merman_render_core::graph_layout::axis_clearance;
#[cfg(all(
    feature = "layout-shoal-flat",
    any(
        feature = "diagram-architecture",
        feature = "diagram-c4",
        feature = "diagram-class",
        feature = "diagram-er",
        feature = "diagram-requirement",
        feature = "diagram-state",
        feature = "diagram-usecase"
    )
))]
pub(crate) mod canonical;
#[cfg(any(
    feature = "layout-shoal-flat",
    all(test, feature = "diagram-flowchart", feature = "layout-dagre")
))]
pub(crate) mod contour;
#[cfg(any(
    feature = "layout-shoal-flat",
    all(test, feature = "diagram-flowchart", feature = "layout-dagre")
))]
pub(crate) use merman_render_core::graph_layout as ir;
#[cfg(feature = "layout-shoal-flat")]
pub(crate) mod placement;
#[cfg(feature = "layout-shoal-flat")]
pub(crate) mod shoal_bridge;
#[cfg(test)]
pub(crate) mod validate;

#[cfg(all(
    feature = "layout-shoal-flat",
    any(
        feature = "diagram-architecture",
        feature = "diagram-block",
        feature = "diagram-c4",
        feature = "diagram-class",
        feature = "diagram-er",
        feature = "diagram-requirement",
        feature = "diagram-state",
        feature = "diagram-usecase"
    )
))]
pub(crate) use ir::Marker;
#[cfg(any(
    feature = "layout-shoal-flat",
    all(test, feature = "diagram-flowchart", feature = "layout-dagre")
))]
pub(crate) use merman_render_core::route_paint;
#[cfg(any(
    all(test, feature = "diagram-flowchart", feature = "layout-dagre"),
    all(
        feature = "layout-shoal-flat",
        any(
            feature = "diagram-flowchart",
            feature = "diagram-swimlane",
            feature = "diagram-agentflow"
        )
    ),
))]
pub(crate) use merman_render_flow::graph::{AxisRoutes, RouteTopology};
#[cfg(all(
    feature = "layout-shoal-flat",
    any(
        feature = "diagram-flowchart",
        feature = "diagram-swimlane",
        feature = "diagram-agentflow"
    )
))]
pub(crate) use merman_render_flow::graph::{FlowchartSvgEdgeGeometry, FlowchartSvgEdges};

#[derive(Clone, Debug, Default)]
#[cfg(any(
    feature = "diagram-agentflow",
    feature = "diagram-flowchart",
    feature = "diagram-swimlane"
))]
pub(crate) enum RouteContract {
    #[default]
    DagreParity,
    #[cfg(all(
        feature = "layout-layered",
        feature = "layout-dagre",
        any(
            feature = "diagram-flowchart",
            feature = "diagram-agentflow",
            feature = "diagram-swimlane"
        )
    ))]
    LayeredDagreFallback,
    #[cfg(all(
        feature = "layout-layered",
        any(
            feature = "diagram-flowchart",
            feature = "diagram-agentflow",
            feature = "diagram-swimlane"
        )
    ))]
    Layered(std::sync::Arc<merman_render_flow::layered::FlowLayeredRoutes>),
    #[cfg(all(
        feature = "layout-elk",
        any(
            feature = "diagram-agentflow",
            feature = "diagram-flowchart",
            feature = "diagram-swimlane"
        )
    ))]
    ElkParity,
    #[cfg(all(
        feature = "layout-grid",
        any(
            feature = "diagram-flowchart",
            feature = "diagram-swimlane",
            feature = "diagram-agentflow"
        )
    ))]
    Grid(merman_render_core::graph_layout::mermaid_grid::GridPaint),
    #[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
    Swimlane,
    /// Axes indexed by semantic occurrence, including holes for hidden edges.
    #[cfg(any(
        feature = "layout-shoal-flat",
        all(test, feature = "diagram-flowchart", feature = "layout-dagre")
    ))]
    CanonicalAxis(std::sync::Arc<AxisRoutes>),
}

#[cfg(any(
    feature = "diagram-agentflow",
    feature = "diagram-flowchart",
    feature = "diagram-swimlane"
))]
impl RouteContract {
    #[cfg(any(
        feature = "diagram-agentflow",
        feature = "diagram-flowchart",
        feature = "diagram-swimlane"
    ))]
    pub(crate) fn is_elk_parity(&self) -> bool {
        #[cfg(feature = "layout-elk")]
        return matches!(self, Self::ElkParity);
        #[cfg(not(feature = "layout-elk"))]
        false
    }

    #[cfg(all(
        feature = "layout-shoal-flat",
        any(
            feature = "diagram-flowchart",
            feature = "diagram-swimlane",
            feature = "diagram-agentflow"
        )
    ))]
    pub(crate) fn flowchart_svg_edges(&self) -> Option<&FlowchartSvgEdges> {
        match self {
            Self::CanonicalAxis(axis) => axis.svg_edges.as_ref(),
            _ => None,
        }
    }

    #[cfg(any(
        feature = "diagram-flowchart",
        feature = "diagram-swimlane",
        feature = "diagram-agentflow"
    ))]
    pub(crate) fn group_parents(&self) -> Option<&[Option<u32>]> {
        #[cfg(any(
            feature = "layout-shoal-flat",
            all(test, feature = "diagram-flowchart", feature = "layout-dagre")
        ))]
        if let Self::CanonicalAxis(routes) = self {
            return Some(&routes.group_parents);
        }
        None
    }

    #[cfg(any(
        feature = "diagram-flowchart",
        feature = "diagram-swimlane",
        feature = "diagram-agentflow"
    ))]
    pub(crate) fn uses_projected_edges(&self) -> bool {
        if self.is_elk_parity() {
            return true;
        }
        match self {
            #[cfg(feature = "layout-grid")]
            Self::Grid(_) => true,
            #[cfg(feature = "layout-layered")]
            Self::Layered(_) => true,
            #[cfg(any(
                feature = "layout-shoal-flat",
                all(test, feature = "diagram-flowchart", feature = "layout-dagre")
            ))]
            Self::CanonicalAxis(_) => true,
            _ => false,
        }
    }
}
