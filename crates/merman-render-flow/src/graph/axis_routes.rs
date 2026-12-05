//! Canonical route storage for Flowchart, Agentflow, and Swimlane.

use merman_render_core::graph_layout::{
    Axis, BorderStitch, Endpoint, KnotKind, Side, axis_clearance::AxisClearance,
    contour::ShapePortProfile,
};
#[cfg(feature = "layout-shoal-flat")]
use merman_render_core::{LayoutLabel, route_types::RoutePoint};
#[cfg(feature = "layout-shoal-flat")]
use std::ops::Range;

/// Render-only metadata for coordinates in occurrence order.
#[derive(Clone, Debug, PartialEq)]
pub struct RouteTopology {
    pub endpoints: (Endpoint, Endpoint),
    pub ports: (Side, Side),
    pub knots: Vec<(Axis, KnotKind)>,
    pub corridor_clearance: f64,
}

#[cfg(feature = "layout-shoal-flat")]
#[derive(Debug)]
pub struct FlowchartSvgEdgeGeometry {
    pub range: Range<usize>,
    pub label: Option<LayoutLabel>,
}

/// Immutable route backing storage supplied by the layout provider.
#[cfg(feature = "layout-shoal-flat")]
pub trait FlowchartRouteArena: std::fmt::Debug + Send + Sync {
    fn get(&self, range: Range<usize>) -> Option<&[RoutePoint]>;
}

#[cfg(feature = "layout-shoal-flat")]
impl FlowchartRouteArena for Vec<RoutePoint> {
    fn get(&self, range: Range<usize>) -> Option<&[RoutePoint]> {
        self.as_slice().get(range)
    }
}

/// Flowchart edges in layout-owner order, sharing the layout provider's knot buffer.
#[cfg(feature = "layout-shoal-flat")]
#[derive(Debug)]
pub struct FlowchartSvgEdges {
    pub arena: Box<dyn FlowchartRouteArena>,
    pub edges: Vec<FlowchartSvgEdgeGeometry>,
}

#[cfg(feature = "layout-shoal-flat")]
impl FlowchartSvgEdges {
    pub fn edge(&self, slot: usize) -> (&[RoutePoint], Option<&LayoutLabel>) {
        let edge = &self.edges[slot];
        let points = self
            .arena
            .get(edge.range.clone())
            .expect("validated Flowchart route range");
        (points, edge.label.as_ref())
    }
}

/// Routes indexed by semantic occurrence, with holes for hidden edges.
#[derive(Debug)]
pub struct AxisRoutes {
    pub nodes: Vec<ShapePortProfile>,
    pub group_parents: Vec<Option<u32>>,
    pub struck_group_titles: rustc_hash::FxHashSet<String>,
    pub border_stitches: Vec<BorderStitch>,
    pub clearance: AxisClearance,
    pub routes: Vec<Option<RouteTopology>>,
    /// Geometry in Flowchart edge-owner order when preparing SVG without owned layout edges.
    #[cfg(feature = "layout-shoal-flat")]
    pub svg_edges: Option<FlowchartSvgEdges>,
}
