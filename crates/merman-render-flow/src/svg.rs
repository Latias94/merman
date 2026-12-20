//! Complete SVG emission for admitted Flow-family layouts.

use std::sync::Arc;

#[cfg(any(feature = "canonical-edge-paint", feature = "rough-svg", test))]
use merman_model::families::flowchart::render_graph::RenderEdge as FlowEdge;
use merman_model::runtime::OperationContext;
#[cfg(any(feature = "canonical-edge-paint", feature = "rough-svg", test))]
use merman_render_core::svg_edge_parity::edge_path;
use merman_render_core::{
    Bounds, Error, LayoutCluster, LayoutNode, Result,
    icon_registry::IconRegistry,
    math::MathRenderer,
    resources::OperationWorkMeter,
    root_svg::{self, RootViewportContext},
    svg_css::SvgId,
    svg_edge_parity::trace::FlowchartEdgeTraceCollector,
    svg_output::{
        SvgOutput,
        timing::{self, RenderTiming},
    },
    text::{TextMeasurer, TextStyle, WrapMode},
    xml::escape_attr_display,
};
use merman_theme_contract::v2::{Canvas, Color, FamilyTheme};
use rustc_hash::{FxHashMap, FxHashSet};

#[cfg(any(feature = "canonical-edge-paint", feature = "rough-svg", test))]
use crate::markers::{flowchart_edge_marker_end_base, flowchart_edge_marker_start_base};
#[cfg(any(feature = "canonical-edge-paint", test))]
use crate::projection::FlowchartEdgeKey;
use crate::{
    document as document_ids, edge_svg::flowchart_neo_mask_uses_dash_pairs,
    layout_config as render_config, style::FlowchartEdgeStylePlan,
};

mod agentflow;
mod cluster_geometry;
#[cfg(all(
    feature = "native-compact",
    any(feature = "diagram-agentflow", feature = "diagram-flowchart"),
    any(
        feature = "layout-dagre",
        feature = "layout-elk",
        feature = "layout-shoal-flat"
    )
))]
mod compact;
mod defs;
pub(crate) mod edge_fill;
mod edge_geom;
pub(crate) mod edge_label_cutout;
mod hierarchy;
mod label;
mod layout;
mod navigation;
mod paint;
mod render;
mod render_input;
mod step;
mod svg_emit;
mod swimlane;
mod swimlane_layout;
mod types;
mod util;
mod viewbox;
mod viewbox_node_bounds;

#[cfg(feature = "test-support")]
#[doc(hidden)]
pub mod test_support {
    use super::render_input::FlowchartRenderEdge;
    use super::*;
    use crate::projection::FlowchartEdgeKey;
    use std::{
        cell::OnceCell,
        ops::{Deref, DerefMut, Index},
    };

    #[cfg(feature = "rough-svg")]
    pub use super::paint::prepare_query_rough_paths;
    pub use super::paint::{FlowchartEdgeLabels, with_flowchart_paint_context};
    #[cfg(feature = "rough-svg")]
    pub use super::render::cluster::advance_rough_geometry as advance_cluster_rough_geometry;
    pub use super::render::cluster::render_flowchart_cluster;
    #[cfg(feature = "rough-svg")]
    pub use super::render::node::advance_rough_geometry as advance_node_rough_geometry;
    pub use super::render::node::render_flowchart_node;
    pub use super::types::{
        FlowchartEdgeDataPointsScratch, FlowchartLayoutEdgeRef, FlowchartRenderCtx,
        FlowchartRenderDetails,
    };

    #[cfg(all(
        any(feature = "diagram-agentflow", feature = "diagram-flowchart"),
        feature = "layout-dagre"
    ))]
    pub use super::paint::prepare_dagre_linear_edge_route;

    pub struct TestEdgePathCache {
        routes: FlowchartEdgePathCache,
        keys: Vec<FlowchartEdgeKey>,
        snapshot: OnceCell<FxHashMap<FlowchartEdgeKey, TestEdgePathEntry>>,
    }

    pub struct TestEdgePathEntry {
        pub geom: FlowchartEdgePathGeom,
    }

    impl TestEdgePathCache {
        fn snapshot(&self) -> &FxHashMap<FlowchartEdgeKey, TestEdgePathEntry> {
            self.snapshot.get_or_init(|| {
                self.keys
                    .iter()
                    .filter_map(|key| {
                        let view = self.routes.get(key)?.geom;
                        Some((
                            *key,
                            TestEdgePathEntry {
                                geom: FlowchartEdgePathGeom {
                                    d: view.d.to_owned(),
                                    data_points: view.data_points.to_vec(),
                                    details: view.details.clone(),
                                },
                            },
                        ))
                    })
                    .collect()
            })
        }

        pub fn get(&self, key: &FlowchartEdgeKey) -> Option<&TestEdgePathEntry> {
            self.snapshot().get(key)
        }

        pub fn contains_key(&self, key: &FlowchartEdgeKey) -> bool {
            self.routes.get(key).is_some()
        }

        pub fn values(&self) -> impl Iterator<Item = &TestEdgePathEntry> {
            self.snapshot().values()
        }
    }

    impl Deref for TestEdgePathCache {
        type Target = FlowchartEdgePathCache;

        fn deref(&self) -> &Self::Target {
            &self.routes
        }
    }

    impl DerefMut for TestEdgePathCache {
        fn deref_mut(&mut self) -> &mut Self::Target {
            self.snapshot.take();
            &mut self.routes
        }
    }

    impl Index<&FlowchartEdgeKey> for TestEdgePathCache {
        type Output = TestEdgePathEntry;

        fn index(&self, key: &FlowchartEdgeKey) -> &Self::Output {
            &self.snapshot()[key]
        }
    }

    pub fn prepare_edge_routes(
        ctx: &FlowchartRenderCtx<'_>,
        edges: &[FlowchartRenderEdge<'_>],
        hierarchy: &FlowchartHierarchyPlan<'_>,
        measure_neo_length: bool,
    ) -> Result<TestEdgePathCache> {
        Ok(TestEdgePathCache {
            routes: super::paint::prepare_edge_routes(ctx, edges, hierarchy, measure_neo_length)?,
            keys: edges.iter().map(|edge| edge.key).collect(),
            snapshot: OnceCell::new(),
        })
    }
}

#[cfg(all(
    feature = "native-compact",
    any(feature = "diagram-agentflow", feature = "diagram-flowchart"),
    any(
        feature = "layout-dagre",
        feature = "layout-elk",
        feature = "layout-shoal-flat"
    )
))]
pub use compact::{render_native_compact, with_native_compact_scene};
#[cfg(feature = "layout-grid")]
pub use layout::{FlowchartGridPaint, GridLineHops};
pub use layout::{FlowchartLayoutDom, FlowchartSvgLayout, FlowchartSvgRoute, SwimlaneSvgLayout};
pub use paint::edge_geometry;
pub use svg_emit::{FlowchartSvgModelRequest, render_parity};
#[cfg(all(feature = "diagram-swimlane", feature = "native-compact"))]
pub use swimlane::with_swimlane_compact_scene;
pub use swimlane_layout::project_swimlane_layout;

use edge_geom::{FlowchartEdgePathGeomRequest, flowchart_compute_edge_path_geom};
use hierarchy::*;
use label::*;
use merman_render_core::number_format::canonical_number as fmt;
use merman_render_core::number_format::canonical_number as fmt_display;
use path_bounds::{svg_path_bounds_from_d, svg_path_length_from_d};
pub(crate) use render::FlowchartRootPaint;
use render::{render_flowchart_edge_label, render_flowchart_edge_path};
pub(crate) use types::FlowchartEdgeDataPointsScratch;
use types::*;

type SvgDiagramId<'a> = SvgId<'a>;

mod path_bounds {
    #[cfg(feature = "rough-svg")]
    pub(super) use merman_render_core::rough_svg::paths::svg_path_bounds_from_rough_ops;
    pub(super) use merman_render_core::svg_bounds::{SvgPathBounds, svg_path_bounds_from_d};
    pub(super) use merman_render_core::svg_edge_parity::svg_path_length_from_d;
}

#[inline]
fn escape_attr(text: &str) -> merman_render_core::xml::EscapeAttrDisplay<&str> {
    escape_attr_display(text)
}

/// The classic marker geometry, for callers that do not have a prepared edge style.
#[cfg(any(feature = "canonical-edge-paint", test))]
pub fn flowchart_marker_metrics(
    edge: &FlowEdge,
) -> (
    merman_render_core::route_types::Marker,
    merman_render_core::route_types::Marker,
) {
    flowchart_marker_variant_metrics(
        edge,
        false,
        Default::default(),
        merman_theme_contract::v2::MarkerStyle::Classic,
    )
}

#[cfg(any(feature = "canonical-edge-paint", feature = "rough-svg", test))]
fn flowchart_marker_variant_metrics(
    edge: &FlowEdge,
    margin: bool,
    point_width: crate::markers::FlowchartPointMarkerWidth,
    style: merman_theme_contract::v2::MarkerStyle,
) -> (
    merman_render_core::route_types::Marker,
    merman_render_core::route_types::Marker,
) {
    let (start, end) = edge_geom::arrow_types_for_edge(edge.edge_type.as_deref());
    (
        defs::measure_marker(
            flowchart_edge_marker_start_base(edge),
            edge_path::marker_offset_for(start),
            margin,
            point_width,
            style,
        ),
        defs::measure_marker(
            flowchart_edge_marker_end_base(edge),
            edge_path::marker_offset_for(end),
            margin,
            point_width,
            style,
        ),
    )
}

#[cfg(any(feature = "canonical-edge-paint", test))]
#[derive(Debug, Clone, Copy)]
pub(crate) struct PointMetrics {
    key: (
        bool,
        crate::markers::FlowchartPointMarkerWidth,
        merman_theme_contract::v2::MarkerStyle,
    ),
    metrics: (
        merman_render_core::route_types::Marker,
        merman_render_core::route_types::Marker,
    ),
}

#[cfg(any(feature = "canonical-edge-paint", test))]
impl FlowchartEdgeStylePlan {
    #[doc(hidden)]
    pub fn marker_metrics_for(
        &self,
        key: FlowchartEdgeKey,
        edge: &FlowEdge,
        neo: bool,
    ) -> Result<(
        merman_render_core::route_types::Marker,
        merman_render_core::route_types::Marker,
    )> {
        self.themed_marker_metrics_for(
            key,
            edge,
            neo,
            merman_theme_contract::v2::MarkerStyle::Classic,
        )
    }

    #[doc(hidden)]
    pub fn themed_marker_metrics_for(
        &self,
        key: FlowchartEdgeKey,
        edge: &FlowEdge,
        neo: bool,
        marker_style: merman_theme_contract::v2::MarkerStyle,
    ) -> Result<(
        merman_render_core::route_types::Marker,
        merman_render_core::route_types::Marker,
    )> {
        let margin = self.marker_uses_margin_for(key, neo)?;
        let width = self.point_marker_width_for(key, edge, marker_style)?;
        let point = edge.edge_type.as_deref() == Some("arrow_point");
        let key = (margin, width, marker_style);
        if point
            && let Some(cached) = self.recent_point_metrics.get()
            && cached.key == key
        {
            return Ok(cached.metrics);
        }
        let metrics = flowchart_marker_variant_metrics(edge, margin, width, marker_style);
        if point {
            self.recent_point_metrics
                .set(Some(PointMetrics { key, metrics }));
        }
        Ok(metrics)
    }

    #[cfg(feature = "layout-shoal-flat")]
    #[doc(hidden)]
    pub fn reserve_marker_stroke(
        &self,
        key: FlowchartEdgeKey,
        edge: &FlowEdge,
        neo: bool,
        markers: (
            merman_render_core::route_types::Marker,
            merman_render_core::route_types::Marker,
        ),
    ) -> Result<(
        merman_render_core::route_types::Marker,
        merman_render_core::route_types::Marker,
    )> {
        let stroke_width = 2.0 * self.stroke_outset_for(key)?.unwrap_or_default();
        let preferred = if neo {
            self.marker_metrics_for(key, edge, neo)?
        } else {
            Default::default()
        };
        let reserve = |mut marker: merman_render_core::route_types::Marker,
                       preferred: merman_render_core::route_types::Marker| {
            if marker.width > 0.0 {
                // Neo's margin marker reserves room to stagger neighboring terminals.
                // Keep that routing corridor when a themed glyph has less ink.
                marker.depth = marker.depth.max(preferred.depth);
                marker.width = marker.width.max(preferred.width).max(stroke_width);
            }
            marker
        };
        Ok((
            reserve(markers.0, preferred.0),
            reserve(markers.1, preferred.1),
        ))
    }
}

/// Services borrowed from the same admitted render operation as the layout and label sidecars.
pub struct FlowchartSvgServices<'a> {
    pub diagram_id: SvgId<'a>,
    pub root_viewport: RootViewportContext<'a>,
    pub operation: &'a OperationContext,
    pub work_meter: &'a Arc<OperationWorkMeter>,
    pub render_seed: u64,
    pub timing: RenderTiming,
    pub measurer: &'a dyn TextMeasurer,
    pub math_renderer: Option<&'a (dyn MathRenderer + Send + Sync)>,
    pub icon_registry: Option<&'a IconRegistry>,
    pub defer_palette_stylesheet: bool,
    pub native_canvas: Option<&'a Canvas>,
    pub canvas_background: Option<Color>,
    pub native_family_theme: Option<&'a FamilyTheme>,
    pub edge_trace: Option<(&'a str, &'a FlowchartEdgeTraceCollector)>,
}
