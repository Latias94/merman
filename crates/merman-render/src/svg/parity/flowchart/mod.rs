//! Connect admitted Flow-family artifacts to the family SVG renderer.

use super::*;
use crate::model::FlowchartLayout;
#[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
use crate::model::SwimlaneLayout;
#[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
use merman_render_flow::svg::SwimlaneSvgLayout;
use merman_render_flow::svg::{FlowchartSvgLayout, FlowchartSvgRoute, FlowchartSvgServices};

mod node_inventory;
mod svg_emit;
#[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
mod swimlane;

#[cfg(all(test, any(feature = "diagram-flowchart", feature = "diagram-swimlane")))]
use merman_render_flow::layout_config::FlowchartRenderConfig;
#[cfg(all(test, feature = "diagram-flowchart"))]
use merman_render_flow::layout_config::prepare_flowchart_render_config;
pub(crate) use merman_render_flow::node_inventory::FlowchartNodeLayoutView;
#[cfg(all(test, any(feature = "diagram-flowchart", feature = "diagram-swimlane")))]
use merman_render_flow::node_inventory::FlowchartPreparedNodes;
pub(crate) use merman_render_flow::style::FlowchartEdgeStylePlan;
#[cfg(all(test, feature = "diagram-flowchart", feature = "layout-shoal"))]
pub(crate) use merman_render_flow::svg::flowchart_marker_metrics;

#[cfg(all(
    feature = "native-compact",
    any(feature = "diagram-flowchart", feature = "diagram-agentflow"),
    any(
        feature = "layout-dagre",
        feature = "layout-elk",
        feature = "layout-shoal-flat"
    )
))]
pub(crate) use svg_emit::with_native_compact_flowchart_scene;
pub(super) use svg_emit::{flowchart_edge_geometry, render_flowchart_svg_artifact};
#[cfg(all(
    feature = "native-compact",
    feature = "diagram-swimlane",
    any(feature = "layout-grid", feature = "layout-layered")
))]
pub(crate) use swimlane::with_native_compact_swimlane_flowchart_scene;
#[cfg(all(feature = "native-compact", feature = "diagram-swimlane"))]
pub(crate) use swimlane::with_native_compact_swimlane_scene;
#[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
pub(super) use swimlane::{render_swimlane_svg_artifact, swimlane_edge_geometry};

#[cfg(all(test, feature = "diagram-flowchart", feature = "layout-elk"))]
mod browser_measurement_tests;
#[cfg(test)]
mod edge_label_tests;
#[cfg(test)]
mod label_tests;
#[cfg(all(test, feature = "diagram-flowchart", feature = "layout-dagre"))]
mod paint_tests;
#[cfg(all(test, feature = "diagram-flowchart"))]
#[cfg(feature = "rough-svg")]
mod rough_geometry_tests;
#[cfg(all(test, feature = "diagram-swimlane"))]
mod swimlane_points_tests;
#[cfg(all(test, feature = "diagram-flowchart"))]
mod viewbox_node_bounds_tests;
#[cfg(all(test, any(feature = "diagram-flowchart", feature = "diagram-swimlane")))]
use merman_render_flow::layout_config as render_config;

fn svg_layout(layout: &FlowchartLayout) -> FlowchartSvgLayout<'_> {
    use crate::graph_layout::RouteContract;

    let route_contract = match &layout.route_contract {
        RouteContract::DagreParity => FlowchartSvgRoute::DagreParity,
        #[cfg(all(feature = "layout-layered", feature = "layout-dagre"))]
        RouteContract::LayeredDagreFallback => FlowchartSvgRoute::LayeredDagreFallback,
        #[cfg(feature = "layout-layered")]
        RouteContract::Layered(routes) => FlowchartSvgRoute::Layered(routes),
        #[cfg(feature = "layout-elk")]
        RouteContract::ElkParity => FlowchartSvgRoute::ElkParity,
        #[cfg(feature = "layout-grid")]
        RouteContract::Grid(settings) => FlowchartSvgRoute::Grid(*settings),
        #[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
        RouteContract::Swimlane => FlowchartSvgRoute::Swimlane,
        #[cfg(any(
            feature = "layout-shoal-flat",
            all(test, feature = "diagram-flowchart", feature = "layout-dagre")
        ))]
        RouteContract::CanonicalAxis(routes) => FlowchartSvgRoute::CanonicalAxis(routes),
    };
    FlowchartSvgLayout {
        nodes: &layout.nodes,
        shape_geometries: &layout.shape_geometries,
        edges: &layout.edges,
        edge_owners: &layout.edge_owners,
        clusters: &layout.clusters,
        dom_node_order_by_root: &layout.dom_node_order_by_root,
        route_contract,
    }
}

#[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
fn swimlane_svg_layout(layout: &SwimlaneLayout) -> SwimlaneSvgLayout<'_> {
    SwimlaneSvgLayout {
        direction: layout.direction,
        nodes: &layout.nodes,
        lanes: &layout.lanes,
        edges: &layout.edges,
        edge_owners: &layout.edge_owners,
        has_canonical_routes: layout.has_canonical_routes(),
    }
}

fn svg_services<'a>(options: &'a SvgExecution<'_>) -> FlowchartSvgServices<'a> {
    let session = options.family.session();
    let diagram_id = options.diagram_id_or("merman");
    let icon_registry = options.icon_registry();
    FlowchartSvgServices {
        diagram_id,
        root_viewport: options.root_viewport(options.family_id(), diagram_id),
        operation: session.operation_context(),
        work_meter: session.work_meter(),
        render_seed: options.seed(),
        timing: options.timing(),
        measurer: options.text_measurer(),
        math_renderer: options.math_renderer(),
        icon_registry,
        defer_palette_stylesheet: options.generation == crate::svg::SvgGeneration::Static
            && icon_registry.is_none(),
        native_canvas: session
            .native_theme()
            .map(|theme| theme.resolved().canvas()),
        canvas_background: session.canvas_background(),
        native_family_theme: options.native_family_theme(),
        edge_trace: options.debug.flowchart_edge_trace(),
    }
}
