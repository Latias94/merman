//! Shared flowchart rendering types.
//!
//! This module keeps `flowchart.rs` slimmer by housing context structs and scratch buffers that
//! are used across flowchart SVG emission (rendering + viewBox computation).

use super::FlowchartEdgeStylePlan;
use super::render_input::FlowchartRenderEdgeRef;
use super::*;
pub(in crate::svg) use crate::graph::FlowchartRootOffsets;
use crate::projection::{FlowchartEdgeKey, FlowchartEdgeOwners};
use indexmap::IndexMap;
use rustc_hash::{FxHashMap, FxHashSet};

#[derive(Clone, Copy)]
pub enum FlowchartLayoutEdgeRef<'a> {
    Materialized(&'a merman_render_core::LayoutEdge),
    #[cfg(feature = "layout-layered")]
    Layered {
        edge: &'a merman_render_core::LayoutEdge,
        route: &'a merman_render_core::graph_layout::SolvedEdge,
    },
    #[cfg(feature = "layout-shoal-flat")]
    Projected {
        points: &'a [merman_render_core::route_types::RoutePoint],
        label: Option<&'a merman_render_core::LayoutLabel>,
    },
}

impl<'a> FlowchartLayoutEdgeRef<'a> {
    fn from_layout_slot(layout: FlowchartSvgLayout<'a>, index: usize) -> Self {
        #[cfg(feature = "layout-shoal-flat")]
        if let Some(edges) = layout.route_contract.flowchart_svg_edges() {
            let (points, label) = edges.edge(index);
            return Self::Projected { points, label };
        }
        #[cfg(feature = "layout-layered")]
        if let FlowchartSvgRoute::Layered(layered) = layout.route_contract {
            return Self::Layered {
                edge: &layout.edges[index],
                route: &layered.edges[index],
            };
        }
        Self::Materialized(&layout.edges[index])
    }

    pub(super) fn in_layout_order(
        layout: FlowchartSvgLayout<'a>,
    ) -> impl ExactSizeIterator<Item = (FlowchartEdgeKey, Self)> + 'a {
        // Paint preparation validates the row count before iterating the owners.
        layout
            .edge_owners
            .iter()
            .enumerate()
            .map(move |(index, key)| (key, Self::from_layout_slot(layout, index)))
    }

    pub fn points(
        self,
    ) -> impl ExactSizeIterator<Item = merman_render_core::LayoutPoint> + DoubleEndedIterator + 'a
    {
        let len = match self {
            Self::Materialized(edge) => edge.points.len(),
            #[cfg(feature = "layout-layered")]
            Self::Layered { edge, .. } => edge.points.len(),
            #[cfg(feature = "layout-shoal-flat")]
            Self::Projected { points, .. } => points.len(),
        };
        (0..len).map(move |index| match self {
            Self::Materialized(edge) => edge.points[index].clone(),
            #[cfg(feature = "layout-layered")]
            Self::Layered { edge, .. } => edge.points[index].clone(),
            #[cfg(feature = "layout-shoal-flat")]
            Self::Projected { points, .. } => {
                let point = points[index];
                merman_render_core::LayoutPoint {
                    x: point.x,
                    y: point.y,
                }
            }
        })
    }

    #[cfg(feature = "layout-shoal-flat")]
    pub(super) fn route_points(self) -> Option<&'a [merman_render_core::route_types::RoutePoint]> {
        match self {
            Self::Projected { points, .. } => Some(points),
            _ => None,
        }
    }

    pub(super) fn label(self) -> Option<&'a merman_render_core::LayoutLabel> {
        match self {
            Self::Materialized(edge) => edge.label.as_ref(),
            #[cfg(feature = "layout-layered")]
            Self::Layered { edge, .. } => edge.label.as_ref(),
            #[cfg(feature = "layout-shoal-flat")]
            Self::Projected { label, .. } => label,
        }
    }

    pub(super) fn materialized(self) -> Option<&'a merman_render_core::LayoutEdge> {
        match self {
            Self::Materialized(edge) => Some(edge),
            #[cfg(feature = "layout-layered")]
            Self::Layered { edge, .. } => Some(edge),
            #[cfg(feature = "layout-shoal-flat")]
            Self::Projected { .. } => None,
        }
    }
}

#[derive(Clone, Copy)]
struct FlowchartEdgeSlot {
    render: usize,
    layout: usize,
}

#[derive(Clone)]
pub(super) struct FlowchartEdgeSlots(
    Option<std::sync::Arc<FxHashMap<FlowchartEdgeKey, FlowchartEdgeSlot>>>,
);

impl FlowchartEdgeSlots {
    pub(super) fn bind(
        owners: &FlowchartEdgeOwners,
        owners_in_semantic_order: bool,
        render_keys: impl ExactSizeIterator<Item = FlowchartEdgeKey> + Clone,
    ) -> Result<Self> {
        // Layout validation proves the ordered case has exactly the regular keys 0..len.
        if owners_in_semantic_order
            && render_keys.len() == owners.len()
            && render_keys
                .clone()
                .enumerate()
                .all(|(index, key)| key == FlowchartEdgeKey::new(index))
        {
            return Ok(Self(None));
        }

        let mut slots = FxHashMap::with_capacity_and_hasher(render_keys.len(), Default::default());
        for (render, key) in render_keys.enumerate() {
            if slots
                .insert(key, FlowchartEdgeSlot { render, layout: 0 })
                .is_some()
            {
                return Err(Error::InvalidModel {
                    message: format!("duplicate Flowchart render edge occurrence {key:?}"),
                });
            }
        }
        let mismatch = || Error::InvalidModel {
            message: "Flowchart render occurrences do not match the prepared layout".to_owned(),
        };
        if slots.len() != owners.len() {
            return Err(mismatch());
        }
        // The validated layout keys are unique. With matching lengths every entry is bound
        // once, or the first missing owner yields the original mismatch error.
        for (layout, key) in owners.iter().enumerate() {
            slots.get_mut(&key).ok_or_else(mismatch)?.layout = layout;
        }
        Ok(Self(Some(std::sync::Arc::new(slots))))
    }

    fn get(&self, key: FlowchartEdgeKey) -> Option<FlowchartEdgeSlot> {
        match &self.0 {
            Some(slots) => slots.get(&key).copied(),
            None if key.self_loop_segment_order().is_none() => {
                let index = key.semantic_index();
                Some(FlowchartEdgeSlot {
                    render: index,
                    layout: index,
                })
            }
            None => None,
        }
    }

    pub(super) fn render_edge<'a>(
        &self,
        key: FlowchartEdgeKey,
        edges: &[FlowchartRenderEdgeRef<'a>],
    ) -> Option<FlowchartRenderEdgeRef<'a>> {
        edges.get(self.get(key)?.render).copied()
    }
}

#[cfg(test)]
mod edge_slot_tests {
    use super::*;

    #[test]
    fn binds_ordered_and_split_occurrences_in_both_orders() {
        let zero = FlowchartEdgeKey::new(0);
        let one = FlowchartEdgeKey::new(1);
        let first = FlowchartEdgeKey::self_loop_segment(2, 0);
        let middle = FlowchartEdgeKey::self_loop_segment(2, 1);
        let last = FlowchartEdgeKey::self_loop_segment(2, 2);
        let owners = FlowchartEdgeOwners::new(vec![zero, one]);
        let dense = FlowchartEdgeSlots::bind(&owners, true, [zero, one].into_iter()).unwrap();
        assert!(dense.0.is_none());
        let slot = dense.get(one).unwrap();
        assert_eq!((slot.render, slot.layout), (1, 1));
        assert!(dense.get(middle).is_none());

        let reordered = FlowchartEdgeSlots::bind(&owners, true, [one, zero].into_iter()).unwrap();
        let slot = reordered.get(zero).unwrap();
        assert_eq!((slot.render, slot.layout), (1, 0));

        let owners = FlowchartEdgeOwners::new(vec![one, first, middle, last]);
        let sparse =
            FlowchartEdgeSlots::bind(&owners, false, [first, last, middle, one].into_iter())
                .unwrap();
        for (key, render, layout) in [(one, 3, 0), (first, 0, 1), (middle, 2, 2), (last, 1, 3)] {
            let slot = sparse.get(key).unwrap();
            assert_eq!((slot.render, slot.layout), (render, layout));
        }
        assert!(sparse.get(zero).is_none());
    }

    #[test]
    fn duplicate_render_occurrence_precedes_missing_layout_binding() {
        let zero = FlowchartEdgeKey::new(0);
        let one = FlowchartEdgeKey::new(1);
        let other = FlowchartEdgeKey::new(2);
        let owners = FlowchartEdgeOwners::new(vec![zero, one]);
        assert!(matches!(
            FlowchartEdgeSlots::bind(&owners, true, [other, other, zero].into_iter()),
            Err(Error::InvalidModel { message })
                if message == format!("duplicate Flowchart render edge occurrence {other:?}")
        ));
        assert!(matches!(
            FlowchartEdgeSlots::bind(&owners, true, [zero, other].into_iter()),
            Err(Error::InvalidModel { message })
                if message == "Flowchart render occurrences do not match the prepared layout"
        ));
    }
}

#[derive(Clone, Copy)]
pub(in crate::svg) enum CurlyBracePaint {
    Mermaid,
    #[cfg(feature = "layout-shoal-flat")]
    ShoalHandDrawn,
}

pub struct FlowchartRenderCtx<'a> {
    pub(in crate::svg) prepared_nodes: &'a crate::node_inventory::FlowchartPreparedNodes,
    pub(in crate::svg) model: &'a crate::projection::FlowchartRenderModelRef<'a>,
    pub(in crate::svg) diagram_id: SvgDiagramId<'a>,
    pub(in crate::svg) diagram_type: &'a str,
    pub(in crate::svg) tx: f64,
    pub(in crate::svg) ty: f64,
    pub(in crate::svg) measurer: &'a dyn TextMeasurer,
    pub(in crate::svg) config: &'a merman_model::presentation::PresentationConfig,
    pub(in crate::svg) root: merman_render_core::config::ResolvedRootConfig,
    pub(in crate::svg) min_node_width: f64,
    pub(in crate::svg) collapsed_agentflow_stroke_explicit: bool,
    pub(in crate::svg) effective_look_is_neo: bool,
    pub(in crate::svg) theme_css: &'a str,
    pub(in crate::svg) compatibility: &'a crate::theme::FlowchartCompatibilityBinding,
    pub(in crate::svg) native: Option<&'a crate::theme::FlowchartNativeStyle>,
    /// A known canvas color, including transparent, or `None` for unsampled paint.
    pub(in crate::svg) canvas: Option<Color>,
    pub(in crate::svg) container_label_layers:
        std::cell::OnceCell<super::render::edge_label::ContainerLabelLayers>,
    #[cfg(feature = "canonical-edge-paint")]
    pub(in crate::svg) painted_obstacle_bounds:
        std::cell::OnceCell<super::edge_geom::PaintedObstacleBounds>,
    #[cfg(feature = "canonical-edge-paint")]
    pub(in crate::svg) side_reaches: std::cell::OnceCell<super::edge_geom::SideReaches>,
    pub(in crate::svg) palette: super::agentflow::ContainerPalette<'a>,
    pub(in crate::svg) emitted_palette_slots:
        std::cell::Cell<crate::stylesheet::EmittedPaletteSlots>,
    pub(in crate::svg) synthetic_lane_color_slot: Option<usize>,
    pub hand_drawn_seed: merman_render_core::rough_svg::RoughRandomness,
    pub work_meter: &'a merman_render_core::resources::OperationWorkMeter,
    pub(in crate::svg) work_phase: merman_model::OperationPhase,
    pub(in crate::svg) math_renderer:
        Option<&'a (dyn merman_render_core::math::MathRenderer + Send + Sync)>,
    pub(in crate::svg) svg_label_sidecar: Option<&'a crate::svg_label::FlowchartSvgLabelSidecar>,
    pub(in crate::svg) icon_registry: Option<&'a merman_render_core::icon_registry::IconRegistry>,
    pub(in crate::svg) security_level_loose: bool,
    pub(in crate::svg) node_html_labels: bool,
    pub(in crate::svg) edge_html_labels: bool,
    pub(in crate::svg) swimlane_title_html_labels: bool,
    pub(in crate::svg) uses_elk_adapter_dom: bool,
    pub(in crate::svg) class_defs: &'a IndexMap<String, Vec<String>>,
    pub edge_style_plan: &'a FlowchartEdgeStylePlan,
    pub(in crate::svg) steps: crate::edge_svg::FlowchartSteps,
    pub document_ids: std::cell::OnceCell<super::document_ids::FlowchartDocumentIds>,
    pub layout: FlowchartSvgLayout<'a>,
    pub(in crate::svg) swimlane_layout: Option<SwimlaneSvgLayout<'a>>,
    pub(in crate::svg) node_border_color: &'a String,
    pub(in crate::svg) node_stroke_width: f32,
    pub(in crate::svg) edge_corner_radius: f64,
    pub(in crate::svg) default_edge_interpolate: &'a String,
    pub(in crate::svg) default_edge_style: &'a Vec<String>,
    pub(in crate::svg) trace_edge_id: Option<&'a str>,
    pub(in crate::svg) trace_collector:
        Option<&'a merman_render_core::svg_edge_parity::trace::FlowchartEdgeTraceCollector>,
    pub(in crate::svg) edge_order: Vec<FlowchartRenderEdgeRef<'a>>,
    pub(in crate::svg) edge_slots: FlowchartEdgeSlots,
    pub(in crate::svg) nodes_by_id:
        FxHashMap<&'a str, &'a merman_model::families::flowchart::render_graph::RenderNode>,
    pub(in crate::svg) subgraphs_by_id:
        FxHashMap<&'a str, &'a merman_model::families::flowchart::FlowSubgraph>,
    pub(in crate::svg) subgraph_indices_by_id: FxHashMap<&'a str, usize>,
    pub(in crate::svg) subgraph_ids_with_children: FxHashSet<&'a str>,
    pub(in crate::svg) tooltips: &'a FxHashMap<String, String>,
    pub(in crate::svg) recursive_clusters: FxHashSet<&'a str>,
    pub(in crate::svg) parent: FxHashMap<&'a str, &'a str>,
    pub(in crate::svg) layout_nodes_by_id: FxHashMap<&'a str, &'a LayoutNode>,
    pub(in crate::svg) layout_clusters_by_id: FxHashMap<&'a str, &'a LayoutCluster>,
    pub(in crate::svg) elk_cluster_geometry:
        FxHashMap<&'a str, super::cluster_geometry::FlowchartElkClusterGeometry>,
    pub(in crate::svg) swimlane_direction: Option<merman_render_core::SwimlaneDirection>,
    pub(in crate::svg) swimlane_lanes_by_id:
        FxHashMap<&'a str, &'a merman_render_core::SwimlaneLaneLayout>,
    pub(in crate::svg) swimlane_edge_label_edges_by_node_id:
        FxHashMap<&'a str, FlowchartRenderEdgeRef<'a>>,
    pub(in crate::svg) node_dom_index: FxHashMap<&'a str, usize>,
    pub(in crate::svg) node_padding: f64,
    pub(in crate::svg) wrapping_width: f64,
    pub(in crate::svg) node_wrap_mode: WrapMode,
    pub(in crate::svg) edge_wrap_mode: WrapMode,
    pub(in crate::svg) text_style: &'a TextStyle,
    pub(in crate::svg) html_label_text_style: &'a TextStyle,
}

impl<'a> FlowchartRenderCtx<'a> {
    #[inline]
    pub(in crate::svg) fn record_emitted_palette_slot(&self, slot: usize) {
        let mut slots = self.emitted_palette_slots.get();
        slots.record(slot);
        self.emitted_palette_slots.set(slots);
    }

    #[inline]
    pub(in crate::svg) fn mark_palette_requires_scan(&self) {
        let mut slots = self.emitted_palette_slots.get();
        slots.mark_requires_scan();
        self.emitted_palette_slots.set(slots);
    }

    pub(super) fn marker_style(&self) -> merman_theme_contract::v2::MarkerStyle {
        self.native
            .map_or(merman_theme_contract::v2::MarkerStyle::Classic, |style| {
                style.form.marker_style
            })
    }

    #[cfg(any(
        feature = "canonical-edge-paint",
        feature = "layout-shoal-flat",
        feature = "rough-svg"
    ))]
    pub(super) fn marker_metrics(
        &self,
        key: crate::projection::FlowchartEdgeKey,
        edge: &merman_model::families::flowchart::render_graph::RenderEdge,
    ) -> merman_render_core::Result<(
        merman_render_core::route_types::Marker,
        merman_render_core::route_types::Marker,
    )> {
        let neo = self.compatibility.look.is_neo();
        #[cfg(feature = "canonical-edge-paint")]
        if self.layout.route_contract.is_canonical_axis() {
            return self.edge_style_plan.themed_marker_metrics_for(
                key,
                edge,
                neo,
                self.marker_style(),
            );
        }
        Ok(super::flowchart_marker_variant_metrics(
            edge,
            self.edge_style_plan.marker_uses_margin_for(key, neo)?,
            Default::default(),
            merman_theme_contract::v2::MarkerStyle::Classic,
        ))
    }

    pub(in crate::svg) fn rough_shape_randomness(
        &self,
        domain: &str,
        id: &str,
        phase: merman_model::OperationPhase,
    ) -> merman_render_core::Result<Option<merman_render_core::rough_svg::RoughRandomness>> {
        if self.layout.route_contract.is_canonical_axis() && self.compatibility.look.is_hand_drawn()
        {
            self.work_meter.charge_work(id.len(), phase)?;
            Ok(Some(merman_render_core::rough_svg::element_randomness(
                &self.hand_drawn_seed,
                domain,
                id,
            )))
        } else {
            Ok(None)
        }
    }

    pub fn layout_edge(&self, key: FlowchartEdgeKey) -> Option<FlowchartLayoutEdgeRef<'a>> {
        let slot = self.edge_slots.get(key)?.layout;
        (slot < self.layout.edge_owners.len())
            .then(|| FlowchartLayoutEdgeRef::from_layout_slot(self.layout, slot))
    }

    pub(in crate::svg) fn curly_brace_paint(&self) -> CurlyBracePaint {
        #[cfg(feature = "layout-shoal-flat")]
        if self.compatibility.look.is_hand_drawn() && self.layout.route_contract.is_canonical_axis()
        {
            return CurlyBracePaint::ShoalHandDrawn;
        }
        CurlyBracePaint::Mermaid
    }

    pub(in crate::svg) fn svg_label_font_fallback(&self) -> Option<&str> {
        (self.layout.route_contract.is_canonical_axis() && self.diagram_type != "agentflow")
            .then_some(
                self.text_style
                    .font_family
                    .as_deref()
                    .unwrap_or("sans-serif"),
            )
    }

    pub(in crate::svg) fn node_label_min_width(&self, id: &str, text: &str) -> f64 {
        use crate::node_geometry::LabelMinimum;

        self.node_by_id(id)
            .filter(|_| !self.subgraphs_by_id.contains_key(id))
            .map_or(0.0, |node| {
                crate::node_geometry::label_min_width_with_value(
                    text,
                    node.layout_shape.as_deref(),
                    self.min_node_width,
                    if !self.layout.route_contract.is_canonical_axis() {
                        LabelMinimum::Mermaid
                    } else if self.swimlane_direction.is_some() {
                        LabelMinimum::shoal_swimlane(self.config, false)
                    } else {
                        LabelMinimum::shoal_flowchart(
                            self.config,
                            self.native.is_some(),
                            self.diagram_type == "agentflow",
                        )
                    },
                )
            })
    }

    pub(in crate::svg) fn node_rectangle(
        &self,
        id: &str,
    ) -> Option<crate::node_geometry::FlowchartRectangleGeometry> {
        crate::node_geometry::FlowchartRectangleGeometry::from_sidecar(
            self.svg_label_sidecar?,
            id,
            self.swimlane_layout.is_some(),
        )
    }

    pub(in crate::svg) fn node_image(
        &self,
        id: &str,
    ) -> Option<crate::node_geometry::ImageSquareGeometry> {
        crate::node_geometry::flowchart_image_square_geometry(
            self.svg_label_sidecar?,
            id,
            self.swimlane_layout.is_some(),
        )
    }

    pub(in crate::svg) fn rectangle_geometry(
        &self,
        node: &LayoutNode,
    ) -> crate::node_geometry::FlowchartRectangleGeometry {
        self.node_rectangle(&node.id).unwrap_or_else(|| {
            crate::node_geometry::FlowchartRectangleGeometry::from_layout_node(node)
        })
    }

    #[inline]
    pub(in crate::svg) fn node_by_id(
        &self,
        id: &str,
    ) -> Option<&'a merman_model::families::flowchart::render_graph::RenderNode> {
        self.model
            .indexed_node(id)
            .or_else(|| self.nodes_by_id.get(id).copied())
    }

    #[inline]
    pub(in crate::svg) fn dom_ordinal(&self, id: &str) -> Option<usize> {
        match crate::hierarchy::frozen_dom_index(self.model.semantic, self.model.render_context) {
            Some(index) => index.dom_ordinal(id).copied(),
            None => self.node_dom_index.get(id).copied(),
        }
    }

    pub fn document_ids(&self) -> super::document_ids::FlowchartDocumentIdView<'_> {
        use super::document_ids::{FlowchartDocumentIdRequest, FlowchartDocumentIds};

        let request = FlowchartDocumentIdRequest {
            diagram_id: self.diagram_id,
            edge_order: &self.edge_order,
            node_dom_index: &self.node_dom_index,
            subgraph_index_by_id: &self.subgraph_indices_by_id,
            layout_nodes: self.layout.nodes,
            swimlane_nodes: self.swimlane_layout.map(|layout| layout.nodes),
            swimlane_lanes: self.swimlane_layout.map(|layout| layout.lanes),
        };
        let frozen =
            crate::hierarchy::frozen_dom_index(self.model.semantic, self.model.render_context);
        let ids = self
            .document_ids
            .get_or_init(|| FlowchartDocumentIds::prepare_with_index(request, frozen));
        request.view_with_index(ids, frozen)
    }

    pub(in crate::svg) fn subgraph_has_children(&self, id: &str) -> bool {
        self.subgraph_ids_with_children.contains(id)
    }

    pub(in crate::svg) fn is_subgraph_collapsed(&self, id: &str) -> bool {
        self.model.is_subgraph_collapsed(id)
    }

    pub(in crate::svg) fn checkpoint_emit(&self) -> merman_render_core::Result<()> {
        self.work_meter
            .checkpoint(merman_model::OperationPhase::Emit)
            .map_err(Into::into)
    }
}

#[derive(Debug, Default, Clone)]
pub struct FlowchartRenderDetails {
    pub(in crate::svg) node_style_compile: std::time::Duration,
    pub(in crate::svg) node_roughjs: std::time::Duration,
    pub(in crate::svg) node_roughjs_calls: u32,
    pub(in crate::svg) node_label_html: std::time::Duration,
    pub(in crate::svg) node_label_html_calls: u32,
    pub(in crate::svg) viewbox_edge_root_lookup: std::time::Duration,
    pub(in crate::svg) viewbox_edge_curve_offsets: std::time::Duration,
    pub(in crate::svg) viewbox_edge_curve_geom: std::time::Duration,
    pub(in crate::svg) viewbox_edge_curve_bbox_union: std::time::Duration,
    pub(in crate::svg) viewbox_edge_curve_geom_calls: u32,
    pub(in crate::svg) viewbox_edge_curve_geom_skipped_bounds: u32,
}

#[derive(Default)]
pub struct FlowchartEdgeDataPointsScratch {
    pub(in crate::svg) terminal: crate::edge_svg::FlowchartEdgeSvgScratch,
    pub(in crate::svg) tmp_points_a: Vec<merman_render_core::LayoutPoint>,
    pub(in crate::svg) tmp_points_b: Vec<merman_render_core::LayoutPoint>,
    pub(in crate::svg) tmp_points_c: Vec<merman_render_core::LayoutPoint>,
    #[cfg(feature = "layout-grid")]
    pub(in crate::svg) grid_points: Vec<kurbo::Point>,
    #[cfg(feature = "layout-layered")]
    pub(in crate::svg) layered_points: Vec<merman_render_core::route_types::RoutePoint>,
    pub(in crate::svg) tmp_points_rev: Vec<merman_render_core::LayoutPoint>,
    #[cfg(feature = "canonical-edge-paint")]
    pub(in crate::svg) canonical_points: Vec<merman_render_core::route_types::RoutePoint>,
    #[cfg(feature = "canonical-edge-paint")]
    pub(in crate::svg) canonical_paint: merman_render_core::route_paint::RoutePaintScratch,
    #[cfg(feature = "canonical-edge-paint")]
    pub(in crate::svg) canonical_commands: Vec<merman_render_core::route_paint::RouteCommand>,
}

#[derive(Debug, Clone)]
pub struct FlowchartEdgePathGeom {
    pub d: String,
    pub data_points: Vec<merman_render_core::LayoutPoint>,
    pub(in crate::svg) details: EdgePathDetails,
}

#[derive(Debug, Clone, Default)]
pub struct EdgePathDetails {
    pub pb: Option<path_bounds::SvgPathBounds>,
    /// Centerline length rounded to the SVG DOM's float before any path rewrite.
    pub neo_length: Option<f64>,
    #[cfg(feature = "layout-layered")]
    pub(in crate::svg) axes: Option<Vec<merman_render_core::route_types::Axis>>,
    /// Length of the displaced curve for an unanimated Neo dotted or dashed mask.
    pub(in crate::svg) pre_hop_dash_mask_length: Option<f64>,
    /// A crossing triggered after-paint path rewriting, even if its visible jump was suppressed.
    pub(in crate::svg) line_hop_applied: bool,
    /// The after-paint shaft, independent of the original path used by labels and Step marks.
    #[cfg(any(feature = "layout-grid", feature = "layout-layered"))]
    pub(in crate::svg) after_paint_d: Option<String>,
    /// Input to insertEdge after layout postprocessing, before paint-time clipping.
    pub(in crate::svg) original_label_path_points: Vec<merman_render_core::LayoutPoint>,
    /// Label polyline after endpoint/cluster clipping and before curve preprocessing.
    pub(in crate::svg) label_path_points: Vec<merman_render_core::LayoutPoint>,
    /// ELK main label after terminal-run projection and paired-label separation, in local coordinates.
    pub(in crate::svg) label_anchor: Option<merman_render_core::LayoutPoint>,
    pub(in crate::svg) label_path_was_explicitly_updated: bool,
    /// Actual path emitted by `insertEdge`; hand-drawn edges differ from the logical curve `d`.
    pub emitted_d_for_label: Option<String>,
    pub(in crate::svg) bounds_skipped_for_viewbox: bool,
}

impl FlowchartEdgePathGeom {
    pub(in crate::svg) fn as_ref(&self) -> EdgePathView<'_> {
        EdgePathView {
            d: &self.d,
            data_points: &self.data_points,
            details: &self.details,
            #[cfg(feature = "layout-shoal-flat")]
            commands: &[],
        }
    }
}

impl std::ops::Deref for FlowchartEdgePathGeom {
    type Target = EdgePathDetails;

    fn deref(&self) -> &Self::Target {
        &self.details
    }
}

impl std::ops::DerefMut for FlowchartEdgePathGeom {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.details
    }
}

#[derive(Clone, Copy)]
pub(in crate::svg) struct EdgePathView<'a> {
    pub d: &'a str,
    pub data_points: &'a [merman_render_core::LayoutPoint],
    pub details: &'a EdgePathDetails,
    #[cfg(feature = "layout-shoal-flat")]
    pub commands: &'a [ShaftCommand],
}

impl std::ops::Deref for EdgePathView<'_> {
    type Target = EdgePathDetails;

    fn deref(&self) -> &Self::Target {
        self.details
    }
}

impl EdgePathView<'_> {
    pub(in crate::svg) fn centerline_length(&self) -> Option<f64> {
        self.neo_length.or_else(|| svg_path_length_from_d(self.d))
    }
}

pub(in crate::svg) struct FlowchartEdgePathCacheEntry<'a> {
    pub(in crate::svg) origin_x: f64,
    pub(in crate::svg) origin_y: f64,
    pub(in crate::svg) abs_top_transform: f64,
    pub geom: EdgePathView<'a>,
}

use std::ops::Range;

#[derive(Default)]
pub(in crate::svg) struct EdgePathArena {
    pub d: String,
    pub points: Vec<merman_render_core::LayoutPoint>,
    #[cfg(feature = "layout-shoal-flat")]
    pub commands: Vec<ShaftCommand>,
}

#[cfg(feature = "layout-shoal-flat")]
#[derive(Clone, Copy)]
pub(in crate::svg) struct ShaftCommand {
    pub offset: usize,
    pub end: kurbo::Point,
    pub line: bool,
}

pub(in crate::svg) struct ArenaEdgePath {
    pub d: Range<usize>,
    pub points: Range<usize>,
    pub details: EdgePathDetails,
    #[cfg(feature = "layout-shoal-flat")]
    pub commands: Range<usize>,
}

pub(in crate::svg) fn route_cache_allocation_error(_: std::collections::TryReserveError) -> Error {
    Error::LayoutAllocationFailed {
        backend: "flowchart SVG",
    }
}

impl EdgePathArena {
    pub fn append_str(&mut self, d: &str) -> Result<Range<usize>> {
        let start = self.d.len();
        self.d
            .try_reserve(d.len())
            .map_err(route_cache_allocation_error)?;
        self.d.push_str(d);
        Ok(start..self.d.len())
    }

    pub fn append_points(
        &mut self,
        points: &[merman_render_core::LayoutPoint],
    ) -> Result<Range<usize>> {
        let start = self.points.len();
        self.points
            .try_reserve(points.len())
            .map_err(route_cache_allocation_error)?;
        self.points.extend_from_slice(points);
        Ok(start..self.points.len())
    }

    pub fn append(&mut self, geometry: FlowchartEdgePathGeom) -> Result<ArenaEdgePath> {
        let start = self.d.len();
        let d = self.append_str(&geometry.d)?;
        let points = self
            .append_points(&geometry.data_points)
            .inspect_err(|_| self.d.truncate(start))?;
        Ok(ArenaEdgePath {
            d,
            points,
            details: geometry.details,
            #[cfg(feature = "layout-shoal-flat")]
            commands: 0..0,
        })
    }
}

struct EdgePathRow {
    offsets: FlowchartRootOffsets,
    geometry: ArenaEdgePath,
}

pub struct FlowchartEdgePathCache {
    slots: FlowchartEdgeSlots,
    rows: Vec<Option<EdgePathRow>>,
    len: usize,
    pub(in crate::svg) arena: EdgePathArena,
}

impl FlowchartEdgePathCache {
    pub(in crate::svg) fn new(slots: &FlowchartEdgeSlots, count: usize) -> Result<Self> {
        let mut rows = Vec::new();
        rows.try_reserve_exact(count)
            .map_err(route_cache_allocation_error)?;
        rows.resize_with(count, || None);
        Ok(Self {
            slots: slots.clone(),
            rows,
            len: 0,
            arena: EdgePathArena::default(),
        })
    }

    pub(in crate::svg) fn insert(
        &mut self,
        key: FlowchartEdgeKey,
        offsets: FlowchartRootOffsets,
        geometry: ArenaEdgePath,
    ) {
        let slot = self
            .slots
            .get(key)
            .expect("validated render occurrence")
            .render;
        self.len += usize::from(
            self.rows[slot]
                .replace(EdgePathRow { offsets, geometry })
                .is_none(),
        );
    }

    fn row(&self, key: FlowchartEdgeKey) -> Option<&EdgePathRow> {
        self.rows.get(self.slots.get(key)?.render)?.as_ref()
    }

    fn row_mut(&mut self, key: FlowchartEdgeKey) -> Option<&mut EdgePathRow> {
        self.rows.get_mut(self.slots.get(key)?.render)?.as_mut()
    }

    pub(in crate::svg) fn get(
        &self,
        key: &FlowchartEdgeKey,
    ) -> Option<FlowchartEdgePathCacheEntry<'_>> {
        Some(Self::view(&self.arena, self.row(*key)?))
    }

    pub fn details_mut(&mut self, key: FlowchartEdgeKey) -> Option<&mut EdgePathDetails> {
        Some(&mut self.row_mut(key)?.geometry.details)
    }

    pub fn replace_path(&mut self, key: FlowchartEdgeKey, d: &str) -> Result<()> {
        if self.row(key).is_some() {
            let d = self.arena.append_str(d)?;
            self.row_mut(key).expect("present occurrence").geometry.d = d;
        }
        Ok(())
    }

    pub(in crate::svg) fn values(&self) -> impl Iterator<Item = FlowchartEdgePathCacheEntry<'_>> {
        self.rows
            .iter()
            .flatten()
            .map(|row| Self::view(&self.arena, row))
    }

    pub fn len(&self) -> usize {
        self.len
    }

    fn view<'a>(arena: &'a EdgePathArena, row: &'a EdgePathRow) -> FlowchartEdgePathCacheEntry<'a> {
        let EdgePathRow { offsets, geometry } = row;
        FlowchartEdgePathCacheEntry {
            origin_x: offsets.origin_x,
            origin_y: offsets.origin_y,
            abs_top_transform: offsets.abs_top_transform,
            geom: EdgePathView {
                d: &arena.d[geometry.d.clone()],
                data_points: &arena.points[geometry.points.clone()],
                details: &geometry.details,
                #[cfg(feature = "layout-shoal-flat")]
                commands: &arena.commands[geometry.commands.clone()],
            },
        }
    }
}
