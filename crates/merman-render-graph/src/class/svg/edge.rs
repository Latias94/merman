#[cfg(feature = "layout-shoal")]
use super::ClassCanonicalRoutes;
use super::ClassSvgRelation;
use super::bounds::{
    include_class_marker_paint_bounds, include_path_bounds_with_outset, include_rect, include_xywh,
};
use super::context::{ClassEmitCheckpoint, ClassRenderDetails};
use super::defs::CLASS_RELATION_CASING_OUTSET;
#[cfg(feature = "rough-svg")]
use super::defs::class_native_canonical_marker;
use super::defs::{class_marker_name, class_marker_paint_spec, mark_class_marker};
use super::label::{
    ClassHtmlLabelSpec, class_html_div_style, class_math_html_label, render_class_html_label,
    write_class_svg_edge_text,
};
use super::namespace::class_dom_id_allocation_error;
use super::relation_ink::{ClassEdgeInk, ClassRelationInk};
#[cfg(feature = "rough-svg")]
use super::rough::class_rough_hand_drawn_stroke_path_for_svg_path;
use base64::Engine as _;
use merman_render_core::entities::decode_entities_minimal_cow;
use merman_render_core::html::{html_label_has_positive_area, html_label_overflow_attr};
#[cfg(feature = "layout-shoal")]
use merman_render_core::route_paint::{CanonicalPaintScratch, RouteStyle};
#[cfg(feature = "layout-shoal")]
use merman_render_core::svg_bounds::SvgPathBounds;
use merman_render_core::svg_bounds::svg_path_bounds_from_d;
use merman_render_core::svg_css::SvgId as SvgDiagramId;
use merman_render_core::svg_edge_parity::edge_label_geometry::position_edge_label;
use merman_render_core::svg_output::{cutout, timing::RenderTiming};
use merman_render_core::text::{MERMAID_CREATE_TEXT_DEFAULT_WIDTH_PX, TextMeasurer, TextStyle};
#[cfg(feature = "layout-shoal")]
use merman_render_core::theme_svg::edge_label_background::{
    TransparentCanvasCaption, backplate_footprint,
};
use merman_render_core::{Bounds, LayoutEdge, LayoutLabel, LayoutPoint};
use merman_theme_contract::v2::{Color, EdgeLabelBackground};
use std::fmt::Write as _;

use super::{SvgOutput, escape_attr_display, escape_xml_into, fmt};
use merman_render_core::svg_edge_parity::path_numbers::json_stringify_points_into;
use rustc_hash::FxHashMap;

const CLASS_HAND_DRAWN_EDGE_STROKE: &str = "#000";
const CLASS_HAND_DRAWN_EDGE_STROKE_WIDTH: f64 = 1.0;

pub(super) struct ClassEdgeGroupsRenderContext<'a> {
    pub edges: &'a [LayoutEdge],
    pub clusters: &'a [merman_render_core::LayoutCluster],
    pub native_style: Option<&'a crate::class::ClassNativeStyle>,
    pub missing_section_points: &'a FxHashMap<&'a str, Vec<LayoutPoint>>,
    pub work_meter: &'a merman_render_core::resources::OperationWorkMeter,
    pub line_hop_paths: &'a std::collections::HashMap<&'a str, String>,
    pub relations_by_id: &'a FxHashMap<&'a str, ClassSvgRelation<'a>>,
    pub relation_index_by_id: &'a FxHashMap<&'a str, usize>,
    pub prepared_labels: &'a crate::class::ClassPreparedLabels,
    #[cfg(feature = "layout-grid")]
    pub grid: Option<merman_render_core::graph_layout::mermaid_grid::GridPaint>,
    #[cfg(feature = "layout-layered")]
    pub layered: Option<super::layered::ClassLayeredSvg<'a>>,
    #[cfg(feature = "layout-shoal")]
    pub canonical_routes: Option<&'a ClassCanonicalRoutes<'a>>,
    #[cfg(feature = "layout-shoal")]
    pub title_cutouts: &'a [kurbo::Rect],
    pub used_markers: Option<&'a std::cell::Cell<u32>>,
    pub diagram_marker_class: &'a str,
    pub diagram_id: SvgDiagramId<'a>,
    pub content_tx: f64,
    pub content_ty: f64,
    pub bounds_dx: f64,
    pub bounds_dy: f64,
    pub edge_use_html_labels: bool,
    pub text_measurer: &'a dyn TextMeasurer,
    pub terminal_text_style: &'a TextStyle,
    pub mermaid_config: Option<&'a merman_model::presentation::PresentationConfig>,
    pub math_renderer: Option<&'a (dyn merman_render_core::math::MathRenderer + Send + Sync)>,
    pub look: &'a str,
    #[cfg(feature = "rough-svg")]
    pub hand_drawn_seed: merman_render_core::rough_svg::RoughRandomness,
    pub timing: RenderTiming,
    pub uses_elk_adapter_dom: bool,
    pub edge_paths_class: &'static str,
    pub relation_theme: &'a crate::class::ClassRelationThemePlan,
    pub emit: ClassEmitCheckpoint<'a>,
}

impl ClassEdgeGroupsRenderContext<'_> {
    fn uses_canonical_routes(&self) -> bool {
        #[cfg(feature = "layout-shoal")]
        {
            self.canonical_routes.is_some()
        }
        #[cfg(not(feature = "layout-shoal"))]
        {
            false
        }
    }

    fn uses_grid(&self) -> bool {
        #[cfg(feature = "layout-grid")]
        return self.grid.is_some();
        #[cfg(not(feature = "layout-grid"))]
        false
    }

    fn uses_flat_edge_labels(&self) -> bool {
        self.uses_elk_adapter_dom || self.uses_grid() || self.uses_layered()
    }

    fn uses_layered(&self) -> bool {
        #[cfg(feature = "layout-layered")]
        return self.layered.is_some();
        #[cfg(not(feature = "layout-layered"))]
        false
    }

    fn translated_label_center(&self, label: &LayoutLabel) -> LayoutPoint {
        let y = label.y + self.content_ty;
        #[cfg(feature = "layout-layered")]
        let y = self.layered.map_or(y, |layered| y + layered.label_y_offset);
        LayoutPoint {
            x: label.x + self.content_tx,
            y,
        }
    }

    fn auto_namespace_fill(&self) -> Option<Color> {
        self.native_style
            .filter(|native| native.edge_label_bg == EdgeLabelBackground::Auto)
            .map(|native| native.container)
    }

    pub(super) fn edge_label_fill(&self, (center_x, center_y): (f64, f64)) -> Option<Color> {
        let default = self.relation_theme.native_edge_label_fill;
        let x = center_x - self.content_tx;
        let y = center_y - self.content_ty;
        self.auto_namespace_fill()
            .filter(|_| {
                self.clusters.iter().any(|cluster| {
                    let hw = cluster.width / 2.0;
                    let hh = cluster.height / 2.0;
                    x >= cluster.x - hw
                        && x <= cluster.x + hw
                        && y >= cluster.y - hh
                        && y <= cluster.y + hh
                })
            })
            .or(default)
    }

    #[cfg(feature = "layout-shoal")]
    fn automatic_caption(&self, surface: Color) -> Option<TransparentCanvasCaption> {
        self.relation_theme
            .automatic_caption
            .filter(|_| self.uses_canonical_routes())
            .map(|plate| plate.with_surface(surface))
    }
}

fn relation_has_caption(relation: &ClassSvgRelation<'_>) -> bool {
    !decode_entities_minimal_cow(&relation.source.title)
        .trim()
        .is_empty()
}

pub(super) use crate::class::class_arrow_type_for_relation_end;

/// Render order and label centers computed while painting the paths.
pub(super) struct ClassEdgePathEmission<'edges> {
    ordered_edges: Vec<&'edges LayoutEdge>,
    label_centers: FxHashMap<&'edges str, LayoutPoint>,
    #[cfg(feature = "layout-grid")]
    pub(super) grid_occupied_ids: super::grid::GridOccupiedIds<'edges>,
}

pub(super) fn render_class_edge_paths<'edges, O: SvgOutput>(
    out: &mut O,
    content_bounds: &mut Option<Bounds>,
    detail: &mut ClassRenderDetails,
    ctx: &ClassEdgeGroupsRenderContext<'edges>,
    mut relation_ink: Option<&mut ClassRelationInk<'_>>,
) -> merman_render_core::Result<ClassEdgePathEmission<'edges>> {
    let mut edge_points_json_buf = String::new();
    let mut edge_points_json_ryu = ryu_js::Buffer::new();
    let mut edge_points_b64_buf = String::new();
    let mut edge_raw_points: Vec<LayoutPoint> = Vec::new();
    let mut edge_marker_points: Vec<LayoutPoint> = Vec::new();
    let mut edge_curve_points: Vec<LayoutPoint> = Vec::new();
    #[cfg(feature = "layout-layered")]
    let mut layered_points = Vec::new();
    let mut edge_class_buf = String::with_capacity(64);
    let mut edge_dom_id_buf = String::new();
    #[cfg(feature = "layout-grid")]
    let mut grid_occupied_ids = super::grid::GridOccupiedIds::default();
    let mut edge_style_buf = String::new();
    #[cfg(feature = "layout-shoal")]
    let mut paint_scratch = CanonicalPaintScratch::default();
    let uses_canonical_routes = ctx.uses_canonical_routes();
    let sketch = ctx.relation_theme.sketch_edges;
    let default_label_fill = ctx.relation_theme.native_edge_label_fill;
    let is_transparent = |fill: Color| fill.channels()[3] == 0;
    let use_label_box_cutout = default_label_fill.is_some_and(is_transparent)
        || ctx.auto_namespace_fill().is_some_and(is_transparent);
    #[cfg(feature = "layout-shoal")]
    let caption_cutouts = if uses_canonical_routes {
        let plate = ctx.automatic_caption(Color::TRANSPARENT);
        let label_rect = |label: &LayoutLabel| {
            let center = ctx.translated_label_center(label);
            kurbo::Rect::from_center_size((center.x, center.y), (label.width, label.height))
        };
        ctx.work_meter
            .charge_emit_work(ctx.edges.len().saturating_mul(5))?;
        let title_shift = kurbo::Vec2::new(ctx.content_tx, ctx.content_ty);
        let titles = ctx.title_cutouts.iter().map(|&bounds| bounds + title_shift);
        let labels = ctx.edges.iter().flat_map(|edge| {
            let mut gaps = [None; 5];
            if let Some(relation) = ctx.relations_by_id.get(edge.id.as_str()) {
                if let Some(label) = edge.label.as_ref()
                    && relation_has_caption(relation)
                {
                    let bounds = label_rect(label);
                    let center = bounds.center();
                    gaps[0] = if let Some(plate) = plate {
                        Some(plate.footprint(bounds))
                    } else {
                        ctx.edge_label_fill((center.x, center.y))
                            .is_some_and(is_transparent)
                            .then_some(bounds)
                    };
                }
                for (slots, text, labels) in [
                    (
                        1..3,
                        relation.relation_title_1.as_deref(),
                        [&edge.start_label_left, &edge.start_label_right],
                    ),
                    (
                        3..5,
                        relation.relation_title_2.as_deref(),
                        [&edge.end_label_left, &edge.end_label_right],
                    ),
                ] {
                    let text = text.unwrap_or_default();
                    let visible = if ctx.edge_use_html_labels {
                        !text.trim().is_empty()
                    } else {
                        !decode_entities_minimal_cow(text).trim().is_empty()
                    };
                    if visible {
                        for (slot, label) in slots.zip(labels) {
                            gaps[slot] = label.as_ref().and_then(|label| {
                                (label.width > 0.0 && label.height > 0.0).then(|| {
                                    backplate_footprint(
                                        label_rect(label),
                                        EdgeLabelBackground::Auto,
                                    )
                                })
                            });
                        }
                    }
                }
            }
            gaps.into_iter().flatten()
        });
        Some(cutout::CaptionCutouts::new(
            titles.chain(labels),
            ctx.work_meter,
        )?)
    } else {
        None
    };
    #[cfg(feature = "layout-shoal")]
    let use_label_box_cutout = use_label_box_cutout && caption_cutouts.is_none();

    let edge_paths_start = ctx.timing.start();
    let ordered_edges = if ctx.uses_grid() || ctx.uses_layered() {
        if ctx.uses_layered() {
            ctx.work_meter.charge_emit_work(ctx.edges.len())?;
        }
        ctx.edges.iter().collect()
    } else {
        class_edge_render_order(ctx.edges, ctx.relation_index_by_id)
    };
    let mut edge_label_centers =
        FxHashMap::with_capacity_and_hasher(ordered_edges.len(), Default::default());
    if ctx.emit.writes_svg() {
        let _ = write!(out, r#"<g class="{}">"#, ctx.edge_paths_class);
    }
    out.checkpoint()?;
    #[cfg(feature = "layout-layered")]
    let mut layered_axes = ctx.layered.map(|layered| layered.axes.iter());
    let edges = ordered_edges.iter().copied();
    #[cfg(feature = "layout-shoal")]
    let edges = edges.enumerate();
    for e in edges {
        #[cfg(feature = "layout-shoal")]
        let (edge_index, e) = e;
        ctx.emit.checkpoint()?;
        #[cfg(feature = "layout-layered")]
        let axis_tags = layered_axes.as_mut().and_then(Iterator::next);
        let missing_section = ctx.missing_section_points.get(e.id.as_str());
        let source_points = missing_section.map(Vec::as_slice).unwrap_or(&e.points);
        if source_points.is_empty() || (missing_section.is_none() && source_points.len() < 2) {
            continue;
        }

        if ctx.emit.writes_svg() {
            class_edge_dom_id_into(&mut edge_dom_id_buf, e, ctx.relation_index_by_id)?;
        }

        if !uses_canonical_routes {
            edge_raw_points.clear();
            if ctx.uses_layered() {
                ctx.work_meter.charge_emit_work(source_points.len())?;
                edge_raw_points
                    .try_reserve(source_points.len())
                    .map_err(|_| merman_render_core::Error::LayoutAllocationFailed {
                        backend: "layered",
                    })?;
            }
            edge_raw_points.reserve(source_points.len());
            for p in source_points {
                edge_raw_points.push(LayoutPoint {
                    x: p.x + ctx.content_tx,
                    y: p.y + ctx.content_ty,
                });
            }
        }

        let curve_start = ctx.timing.start();
        let is_note_edge = e.id.starts_with("edgeNote");
        let use_neo_mask = ctx.look == "neo" && !sketch && !(uses_canonical_routes && is_note_edge);
        let relation = if is_note_edge {
            None
        } else {
            ctx.relations_by_id.get(e.id.as_str()).copied()
        };
        let width_binding = ctx.relation_theme.relation_width();
        let relation_stroke_width = if uses_canonical_routes {
            Some(width_binding.canonical_width())
        } else {
            relation.and(width_binding.paint_width())
        };
        let stroke_outset = relation_stroke_width.map_or(0.0, |width| f64::from(width) / 2.0);
        let mut shaft_markers = [
            relation.and_then(|relation| class_marker_name(relation.relation.type1, true)),
            relation.and_then(|relation| class_marker_name(relation.relation.type2, false)),
        ]
        .map(|marker| marker.map(ClassMarkerReference::Shared));
        let marker_paint = |ty, start| {
            let spec = class_marker_paint_spec(ty, start, ctx.look == "neo")?;
            Some(if uses_canonical_routes && ctx.native_style.is_some() {
                spec.with_native_footprint()
            } else {
                spec
            })
        };
        let start_marker_paint = relation.and_then(|rel| marker_paint(rel.relation.type1, true));
        let end_marker_paint = relation.and_then(|rel| marker_paint(rel.relation.type2, false));
        #[cfg(feature = "layout-shoal")]
        let canonical = ctx
            .canonical_routes
            .map(|routes| {
                if use_neo_mask {
                    paint_scratch.route.measure_length();
                }
                if relation_ink.is_some()
                    && relation.is_some()
                    && !sketch
                    && ctx.look != "handDrawn"
                {
                    paint_scratch.route.record_segments();
                }
                (routes.paint)(
                    e,
                    kurbo::Vec2::new(ctx.content_tx, ctx.content_ty),
                    stroke_outset,
                    RouteStyle::from_interpolate(
                        ctx.relation_theme.native_edge_curve().unwrap_or("basis"),
                        0.0,
                    ),
                    &mut paint_scratch,
                )
            })
            .transpose()?;

        let parity_d;
        let (d, d_pb, marker_points, data_points) = 'geometry: {
            #[cfg(feature = "layout-shoal")]
            if let Some(geometry) = &canonical {
                let bounds = &geometry.path.bounds;
                break 'geometry (
                    geometry.path.d.as_str(),
                    Some(SvgPathBounds {
                        min_x: bounds.min_x,
                        min_y: bounds.min_y,
                        max_x: bounds.max_x,
                        max_y: bounds.max_y,
                    }),
                    geometry.marker_points.as_slice(),
                    geometry.data_points.as_slice(),
                );
            }
            #[cfg(feature = "layout-layered")]
            if let Some(layered) = ctx.layered {
                let axes = axis_tags.ok_or_else(|| {
                    merman_render_core::Error::invalid_projection(
                        "Class Layered",
                        "missing Class relation axis tags",
                    )
                })?;
                parity_d = super::layered::shaft(
                    &edge_raw_points,
                    axes,
                    layered.curve,
                    super::layered::arrows(relation),
                    &mut layered_points,
                    &mut edge_marker_points,
                    ctx.work_meter,
                )?;
                break 'geometry (
                    parity_d.as_str(),
                    None,
                    edge_marker_points.as_slice(),
                    edge_raw_points.as_slice(),
                );
            }
            #[cfg(feature = "layout-grid")]
            if let Some(settings) = ctx.grid {
                let geom = super::grid::shaft(
                    &edge_raw_points,
                    (
                        relation
                            .and_then(|rel| class_arrow_type_for_relation_end(rel.relation.type1)),
                        relation
                            .and_then(|rel| class_arrow_type_for_relation_end(rel.relation.type2)),
                    ),
                    settings,
                    &mut edge_curve_points,
                    &mut edge_marker_points,
                    ctx.work_meter,
                )?;
                parity_d = geom.d;
                break 'geometry (
                    parity_d.as_str(),
                    geom.bounds,
                    edge_marker_points.as_slice(),
                    edge_raw_points.as_slice(),
                );
            }
            if ctx.uses_elk_adapter_dom && missing_section.is_none() {
                // ELK selects rounded routing after clipping and offsets only the endpoints.
                edge_marker_points =
                    merman_render_core::svg_edge_parity::edge_path::rounded_line_with_marker_offsets_points(
                        &edge_raw_points,
                        relation
                            .and_then(|rel| class_arrow_type_for_relation_end(rel.relation.type1)),
                        relation
                            .and_then(|rel| class_arrow_type_for_relation_end(rel.relation.type2)),
                    );
            } else {
                merman_render_core::svg_edge_parity::edge_path::line_with_offset_points_into(
                    &edge_raw_points,
                    relation.and_then(|rel| class_arrow_type_for_relation_end(rel.relation.type1)),
                    relation.and_then(|rel| class_arrow_type_for_relation_end(rel.relation.type2)),
                    &mut edge_marker_points,
                );
            }
            let edge_curve_source = edge_marker_points.as_slice();
            let native_curve = ctx.relation_theme.native_edge_curve();
            let (path_d, bounds) = if missing_section.is_some() || native_curve == Some("linear") {
                merman_render_core::svg_edge_parity::curve::curve_linear_path_d_and_bounds(
                    edge_curve_source,
                )
            } else if native_curve == Some("step") {
                merman_render_core::svg_edge_parity::curve::curve_step_path_d_and_bounds(
                    edge_curve_source,
                )
            } else if ctx.uses_elk_adapter_dom && native_curve.is_none() {
                (
                    merman_render_core::svg_edge_parity::curve::curve_rounded_path_d(
                        edge_curve_source,
                        5.0,
                    ),
                    None,
                )
            } else if edge_curve_source.len() == 2 {
                edge_curve_points.clear();
                let a = &edge_curve_source[0];
                let b = &edge_curve_source[1];
                edge_curve_points.push(a.clone());
                edge_curve_points.push(LayoutPoint {
                    x: (a.x + b.x) / 2.0,
                    y: (a.y + b.y) / 2.0,
                });
                edge_curve_points.push(b.clone());
                merman_render_core::svg_edge_parity::curve::curve_basis_path_d_and_bounds(
                    &edge_curve_points,
                )
            } else {
                merman_render_core::svg_edge_parity::curve::curve_basis_path_d_and_bounds(
                    edge_curve_source,
                )
            };
            parity_d = path_d;
            break 'geometry (
                parity_d.as_str(),
                bounds,
                edge_curve_source,
                edge_raw_points.as_slice(),
            );
        };
        if let Some(s) = curve_start {
            detail.edge_curve += s.elapsed();
        }
        #[cfg(not(feature = "rough-svg"))]
        let rough_d: Option<String> = None;
        #[cfg(feature = "rough-svg")]
        let rough_d = 'rough: {
            if ctx.look != "handDrawn" && !sketch {
                break 'rough None;
            }
            #[cfg(feature = "layout-shoal")]
            if let (Some(routes), Some(geometry)) = (ctx.canonical_routes, &canonical) {
                ctx.work_meter.charge(d.len().max(1))?;
                let randomness = merman_render_core::rough_svg::element_randomness(
                    &ctx.hand_drawn_seed,
                    "class.edge",
                    (edge_index as u64).to_le_bytes(),
                );
                break 'rough Some((routes.rough_stroke)(
                    d,
                    geometry.markers,
                    ctx.work_meter,
                    &randomness,
                )?);
            }
            if sketch {
                let markers = relation.map_or_else(Default::default, |relation| {
                    let neo = ctx.look == "neo";
                    (
                        class_native_canonical_marker(relation.relation.type1, true, neo),
                        class_native_canonical_marker(relation.relation.type2, false, neo),
                    )
                });
                break 'rough Some(merman_render_core::rough_svg::constrained_rough_edge_path(
                    d,
                    markers,
                    ctx.work_meter,
                    &ctx.hand_drawn_seed,
                )?);
            }
            class_rough_hand_drawn_stroke_path_for_svg_path(
                d,
                0.3,
                ctx.work_meter,
                &ctx.hand_drawn_seed,
            )
        };
        let paint_d = rough_d.as_deref().unwrap_or(d);
        let hopped_d = ctx.line_hop_paths.get(e.id.as_str());
        let render_d = hopped_d.map(String::as_str).unwrap_or(paint_d);
        let label_center = e.label.as_ref().map(|lbl| {
            if uses_canonical_routes || ctx.uses_grid() || ctx.uses_layered() {
                ctx.translated_label_center(lbl)
            } else {
                let center = if missing_section.is_some() {
                    let first = &edge_raw_points[0];
                    let last = &edge_raw_points[edge_raw_points.len() - 1];
                    LayoutPoint {
                        x: (first.x + last.x) / 2.0,
                        y: (first.y + last.y) / 2.0,
                    }
                } else {
                    class_edge_label_center(
                        Some(&edge_raw_points),
                        &edge_raw_points,
                        paint_d,
                        e.from_cluster.is_some() || e.to_cluster.is_some(),
                        lbl,
                        ctx.content_tx,
                        ctx.content_ty,
                    )
                };
                edge_label_centers.insert(e.id.as_str(), center.clone());
                center
            }
        });
        let path_bounds_start = ctx.timing.start();
        // RoughJS replaces the stable curve endpoints with jittered path data. Use the rendered
        // path bbox plus a rotation-independent marker radius to cover its actual first/final
        // marker anchors without maintaining a second SVG path interpreter. Classic and ELK paths
        // retain one stable endpoint pair and can use the tighter rotated marker boxes below.
        let stable_marker_points = rough_d.is_none() || uses_canonical_routes || sketch;
        let rough_marker_outset = if stable_marker_points {
            0.0
        } else {
            relation_stroke_width.map_or(0.0, |_| {
                [start_marker_paint, end_marker_paint]
                    .into_iter()
                    .flatten()
                    .map(|marker| marker.conservative_radius())
                    .fold(0.0, f64::max)
            })
        };
        let path_paint_outset = stroke_outset.max(rough_marker_outset);
        if ctx.uses_layered() {
            ctx.work_meter.charge_emit_work(render_d.len())?;
        }
        let path_bounds = if rough_d.is_none() && hopped_d.is_none() {
            d_pb
        } else {
            None
        }
        .or_else(|| svg_path_bounds_from_d(render_d));
        let ink_stroke_outset = if ctx.look == "handDrawn" && stroke_outset > 0.0 {
            let hand_drawn_width = ctx
                .native_style
                .map_or(CLASS_HAND_DRAWN_EDGE_STROKE_WIDTH, |native| {
                    native.connector_width
                });
            stroke_outset.max(hand_drawn_width / 2.0)
        } else {
            stroke_outset
        };
        let edge_ink = if let (Some(ink), Some(bounds), Some(_)) =
            (relation_ink.as_deref_mut(), &path_bounds, relation)
        {
            #[cfg(feature = "layout-shoal")]
            let segments = if canonical.is_some() && rough_d.is_none() && hopped_d.is_none() {
                paint_scratch.route.segments()
            } else {
                &[]
            };
            #[cfg(not(feature = "layout-shoal"))]
            let segments = &[];
            ink.paint(
                (render_d, segments),
                kurbo::Rect::new(bounds.min_x, bounds.min_y, bounds.max_x, bounds.max_y),
                kurbo::Vec2::new(ctx.bounds_dx, ctx.bounds_dy),
                ink_stroke_outset,
                [start_marker_paint, end_marker_paint],
            )?
        } else {
            ClassEdgeInk::default()
        };
        let casing = edge_ink.shaft.and_then(|(_, outline)| outline);
        let path_paint_outset = if casing.is_some() {
            path_paint_outset.max(ink_stroke_outset + CLASS_RELATION_CASING_OUTSET)
        } else {
            path_paint_outset
        };
        if let Some(pb) = &path_bounds {
            include_path_bounds_with_outset(
                content_bounds,
                pb,
                ctx.bounds_dx,
                ctx.bounds_dy,
                path_paint_outset,
            );
        }
        if stable_marker_points && relation_stroke_width.is_some() {
            if let Some(marker) = start_marker_paint {
                include_class_marker_paint_bounds(
                    content_bounds,
                    marker_points,
                    true,
                    marker,
                    ctx.bounds_dx,
                    ctx.bounds_dy,
                );
            }
            if let Some(marker) = end_marker_paint {
                include_class_marker_paint_bounds(
                    content_bounds,
                    marker_points,
                    false,
                    marker,
                    ctx.bounds_dx,
                    ctx.bounds_dy,
                );
            }
        }
        if let Some(s) = path_bounds_start {
            detail.path_bounds += s.elapsed();
            detail.path_bounds_calls += 1;
        }

        #[cfg(feature = "layout-shoal")]
        let mut marker_casing = [0.0; 2];
        if let Some(ink) = relation_ink.as_deref_mut() {
            for (index, (paint, spec)) in edge_ink
                .markers
                .into_iter()
                .zip([start_marker_paint, end_marker_paint])
                .enumerate()
            {
                if let (Some((paint, bounds)), Some(spec)) = (paint, spec) {
                    if ctx.emit.writes_svg() {
                        let slot =
                            ink.marker(out, ctx.diagram_id, ctx.diagram_marker_class, spec, paint)?;
                        shaft_markers[index] = Some(ClassMarkerReference::Adapted(slot));
                    }
                    if paint.1.is_some() {
                        let outset = CLASS_RELATION_CASING_OUTSET;
                        #[cfg(feature = "layout-shoal")]
                        {
                            marker_casing[index] = outset;
                        }
                        let bounds = bounds.inflate(outset, outset);
                        include_rect(content_bounds, bounds.x0, bounds.y0, bounds.x1, bounds.y1);
                    }
                }
            }
        }

        if ctx.emit.writes_svg() {
            let json_start = ctx.timing.start();
            edge_points_json_buf.clear();
            let axis_json = {
                #[cfg(feature = "layout-layered")]
                if let Some(axes) = axis_tags {
                    ctx.work_meter.charge_emit_work(data_points.len())?;
                    merman_render_core::svg_edge_parity::path_numbers::json_stringify_axis_points_into(
                    &mut edge_points_json_buf,
                    data_points,
                    axes,
                    &mut edge_points_json_ryu,
                );
                    ctx.work_meter
                        .charge_emit_work(edge_points_json_buf.len())?;
                    true
                } else {
                    false
                }
                #[cfg(not(feature = "layout-layered"))]
                false
            };
            if !axis_json {
                json_stringify_points_into(
                    &mut edge_points_json_buf,
                    data_points,
                    &mut edge_points_json_ryu,
                );
            }
            if let Some(s) = json_start {
                detail.edge_points_json += s.elapsed();
            }

            let b64_start = ctx.timing.start();
            edge_points_b64_buf.clear();
            base64::engine::general_purpose::STANDARD
                .encode_string(edge_points_json_buf.as_bytes(), &mut edge_points_b64_buf);
            if let Some(s) = b64_start {
                detail.edge_points_b64 += s.elapsed();
            }
        }

        edge_class_buf.clear();
        edge_class_buf.push_str("edge-thickness-normal ");
        let edge_pattern = if is_note_edge {
            class_note_edge_pattern()
        } else if let Some(rel) = relation {
            class_edge_pattern(rel.relation.line_type)
        } else {
            "edge-pattern-solid"
        };
        edge_class_buf.push_str(edge_pattern);
        if ctx.look == "handDrawn" {
            edge_class_buf.push_str(" transition");
        }
        edge_class_buf.push_str(" relation");

        #[cfg(feature = "layout-shoal")]
        let mut separate_markers = [None; 2];
        #[cfg(feature = "native-compact")]
        let mut scene_window = None;
        let cutout_key = ctx
            .relation_index_by_id
            .get(e.id.as_str())
            .map(|&ordinal| ("_class-edge-label-", ordinal));
        #[cfg(feature = "layout-shoal")]
        let cutout_key = cutout_key.or_else(|| {
            caption_cutouts
                .as_ref()
                .map(|_| ("_class-note-edge-label-", edge_index))
        });
        let label_cutout = if let (Some(bounds), Some((suffix, ordinal))) =
            (&path_bounds, cutout_key)
        {
            let host_gap = if use_label_box_cutout
                && let (Some(center), Some(label)) = (&label_center, &e.label)
                && label.width > 0.0
                && label.height > 0.0
                && relation.as_ref().is_some_and(relation_has_caption)
                && ctx
                    .edge_label_fill((center.x, center.y))
                    .is_some_and(is_transparent)
            {
                Some(kurbo::Rect::from_center_size(
                    (center.x, center.y),
                    (label.width, label.height),
                ))
            } else {
                None
            };
            let shaft = kurbo::Rect::new(bounds.min_x, bounds.min_y, bounds.max_x, bounds.max_y);
            #[cfg(feature = "layout-shoal")]
            let stroke_outset =
                ink_stroke_outset + casing.map_or(0.0, |_| CLASS_RELATION_CASING_OUTSET);
            let holes = host_gap.as_slice();
            #[cfg(feature = "layout-shoal")]
            let combined_holes;
            #[cfg(feature = "layout-shoal")]
            let holes = if let Some(captions) = &caption_cutouts {
                combined_holes = captions.shaft_holes(
                    render_d,
                    shaft,
                    stroke_outset,
                    kurbo::Vec2::ZERO,
                    ctx.work_meter,
                )?;
                combined_holes.as_slice()
            } else {
                holes
            };
            if !holes.is_empty() {
                let width = relation_stroke_width.map_or(1.0, f64::from);
                let radii = [start_marker_paint, end_marker_paint]
                    .map(|marker| marker.map_or(0.0, |marker| marker.conservative_radius()));
                #[cfg(feature = "layout-shoal")]
                let radii = std::array::from_fn(|index| radii[index] + marker_casing[index]);
                let outset = radii.into_iter().fold(width, f64::max);
                #[cfg(feature = "layout-shoal")]
                if uses_canonical_routes {
                    if casing.is_some() || marker_casing.into_iter().any(|outset| outset > 0.0) {
                        ctx.work_meter
                            .charge_emit_work(holes.len().saturating_mul(2))?;
                    }
                    separate_markers = separate_class_edge_markers(
                        holes,
                        marker_points,
                        radii,
                        &mut shaft_markers,
                    );
                }
                let paint = shaft.inflate(outset, outset);
                if ctx.emit.writes_svg() {
                    let id = ctx.diagram_id;
                    cutout::write_defs(
                        out,
                        format_args!("{id}{suffix}{ordinal}"),
                        paint,
                        1.0,
                        holes,
                        ctx.work_meter,
                    )?;
                }
                #[cfg(feature = "native-compact")]
                if !ctx.emit.writes_svg() {
                    let offset = kurbo::Vec2::new(ctx.bounds_dx, ctx.bounds_dy);
                    let frame = holes
                        .iter()
                        .copied()
                        .fold(paint, |frame, hole| frame.union(hole));
                    #[cfg(feature = "layout-shoal")]
                    let separate = separate_markers.iter().any(Option::is_some);
                    #[cfg(not(feature = "layout-shoal"))]
                    let separate = false;
                    scene_window = Some((
                        frame.inflate(1.0, 1.0) + offset,
                        holes.iter().map(|&hole| hole + offset).collect(),
                        separate,
                    ));
                }
                Some((suffix, ordinal))
            } else {
                None
            }
        } else {
            None
        };
        #[cfg(feature = "native-compact")]
        if let Some(mut scene) = ctx.emit.scene() {
            use super::compact::{OwnedPath, color, commands, solid};
            use merman_render_core::paint_scene::{
                SceneLineJoin, ScenePaint, SceneRole, SceneStroke,
            };
            let offset = kurbo::Vec2::new(ctx.bounds_dx, ctx.bounds_dy);
            let commands = commands(render_d, offset, ctx.work_meter)?;
            if commands.len() < 2 {
                continue;
            }
            let default_paint = ctx.relation_theme.relation_css_default();
            let mut markers = [None; 2];
            let main_background = scene.main_background.clone();
            for (index, spec) in [start_marker_paint, end_marker_paint]
                .into_iter()
                .enumerate()
            {
                if let Some(spec) = spec {
                    let adapted = edge_ink.markers[index].map(|(paint, _)| paint);
                    let paint = adapted.unwrap_or((default_paint, None));
                    let key = (spec.key(), paint.0.to_owned(), paint.1.map(Color::channels));
                    markers[index] = Some(scene.marker(key, || {
                        spec.compact(paint, &main_background, adapted.is_some(), ctx.work_meter)
                    })?);
                }
            }
            let dash = match edge_pattern {
                "edge-pattern-dashed" => Some([3.0; 2]),
                "edge-pattern-dotted" => Some([2.0; 2]),
                _ => None,
            };
            scene.begin(SceneRole::Edge, Some(&e.id));
            if let Some(outline) = casing {
                scene.path(OwnedPath {
                    commands: commands.clone(),
                    paint: ScenePaint {
                        fill: None,
                        stroke: Some(SceneStroke {
                            dash,
                            line_join: SceneLineJoin::Round,
                            ..SceneStroke::new(
                                solid(outline),
                                2.0 * (ink_stroke_outset + CLASS_RELATION_CASING_OUTSET),
                            )
                        }),
                    },
                    markers: [None; 2],
                    window: scene_window.clone(),
                });
            }
            let width = relation_stroke_width.map_or_else(
                || super::compact::width(width_binding.css()),
                |width| Ok(f64::from(width)),
            )?;
            let ink = color(edge_ink.shaft.map_or(default_paint, |(paint, _)| paint))?;
            scene.path(OwnedPath {
                commands,
                paint: ScenePaint {
                    fill: None,
                    stroke: Some(SceneStroke {
                        dash,
                        ..SceneStroke::new(ink, width)
                    }),
                },
                markers,
                window: scene_window,
            });
            continue;
        }

        edge_style_buf.clear();
        if use_neo_mask {
            #[cfg(feature = "layout-shoal")]
            let length = canonical.as_ref().and_then(|_| {
                paint_scratch
                    .route
                    .measured_length()
                    .map(|length| f64::from(length as f32))
                    .filter(|length| length.is_finite())
            });
            #[cfg(not(feature = "layout-shoal"))]
            let length: Option<f64> = None;
            if let Some(length) = length
                .or_else(|| merman_render_core::svg_edge_parity::svg_path_length_from_d(paint_d))
            {
                merman_render_core::svg_edge_parity::edge_path::write_metered_neo_edge_mask(
                    &mut edge_style_buf,
                    length,
                    [
                        relation
                            .and_then(|rel| class_arrow_type_for_relation_end(rel.relation.type1)),
                        relation
                            .and_then(|rel| class_arrow_type_for_relation_end(rel.relation.type2)),
                    ],
                    edge_class_buf
                        .split_whitespace()
                        .any(|class| class == "edge-pattern-dashed"),
                    false,
                    ctx.work_meter,
                )?;
            }
        }
        if uses_canonical_routes {
            if is_note_edge {
                if !edge_style_buf.is_empty() && !edge_style_buf.ends_with(';') {
                    edge_style_buf.push(';');
                }
                edge_style_buf.push_str("fill: none");
            }
        } else {
            edge_style_buf.push_str(class_edge_path_style(
                e.id.as_str(),
                ctx.look == "handDrawn",
            ));
        }
        if let Some((ink, _)) = edge_ink.shaft
            && ink != ctx.relation_theme.relation_css_default()
        {
            if !edge_style_buf.is_empty() && !edge_style_buf.ends_with(';') {
                edge_style_buf.push(';');
            }
            let _ = write!(edge_style_buf, "stroke:{ink}");
        }
        let path_style = if let Some(hopped_d) = hopped_d {
            merman_render_core::svg_edge_parity::line_hops::rewrite_style_after_line_hop(
                &edge_style_buf,
                hopped_d,
                ctx.work_meter,
            )?
        } else {
            std::borrow::Cow::Borrowed(edge_style_buf.as_str())
        };
        if let Some(outline) = casing {
            ctx.work_meter
                .charge_emit_work(render_d.len().div_ceil(16))?;
            let width = 2.0 * (ink_stroke_outset + CLASS_RELATION_CASING_OUTSET);
            let _ = write!(
                out,
                r#"<path class="{edge_pattern}" aria-hidden="true" pointer-events="none" d="{}" style="{};fill:none;stroke:{outline};stroke-width:{};stroke-linejoin:round""#,
                escape_attr_display(render_d),
                escape_attr_display(&path_style),
                fmt(width),
            );
            if let Some((suffix, ordinal)) = label_cutout {
                let id = ctx.diagram_id;
                cutout::write_reference(out, format_args!("{id}{suffix}{ordinal}"));
            }
            out.push_str("/>");
            out.checkpoint()?;
        }
        let _ = write!(out, r#"<path d="{}""#, escape_attr_display(render_d));
        #[cfg(feature = "rough-svg")]
        if uses_canonical_routes && rough_d.is_some() && hopped_d.is_none() {
            let _ = write!(
                out,
                "{}",
                merman_render_core::rough_svg::RoughCenterlineAttribute(Some(d))
            );
        }
        if let Some((suffix, ordinal)) = label_cutout {
            let id = ctx.diagram_id;
            cutout::write_reference(out, format_args!("{id}{suffix}{ordinal}"));
        }
        if ctx.look == "handDrawn" {
            let (stroke, stroke_width) = if let Some(native) = ctx.native_style {
                (
                    ctx.relation_theme.relation_css_default(),
                    native.connector_width,
                )
            } else {
                (
                    CLASS_HAND_DRAWN_EDGE_STROKE,
                    CLASS_HAND_DRAWN_EDGE_STROKE_WIDTH,
                )
            };
            let _ = write!(
                out,
                r#" stroke="{}" stroke-width="{}" fill="none""#,
                escape_attr_display(stroke),
                fmt(stroke_width),
            );
        }
        out.push_str(r#" id=""#);
        let _ = write!(out, "{}", ctx.diagram_id);
        ctx.emit.checkpoint()?;
        let _ = write!(
            out,
            r#"-{}" class="{}" data-edge="true" data-et="edge" data-id="{}" data-points="{}""#,
            escape_attr_display(&edge_dom_id_buf),
            escape_attr_display(&edge_class_buf),
            escape_attr_display(&edge_dom_id_buf),
            edge_points_b64_buf,
        );
        let _ = write!(out, r#" data-look="{}""#, escape_attr_display(ctx.look));
        write_class_marker_references(out, ctx, shaft_markers)?;
        if !uses_canonical_routes || !path_style.is_empty() {
            let _ = write!(out, r#" style="{}""#, escape_attr_display(&path_style));
        }
        out.push_str("/>");
        #[cfg(feature = "layout-shoal")]
        if separate_markers.iter().any(Option::is_some) {
            cutout::open_marker_carrier(out, render_d, ctx.work_meter)?;
            write_class_marker_references(out, ctx, separate_markers)?;
            out.push_str("/>");
        }
        out.checkpoint()?;
        #[cfg(feature = "layout-grid")]
        if ctx.grid.is_some() {
            super::grid::register_path_id(
                &mut grid_occupied_ids,
                ctx.diagram_id,
                &edge_dom_id_buf,
                ctx.work_meter,
            )?;
        }
    }
    if ctx.emit.writes_svg() {
        out.push_str("</g>");
    }
    out.checkpoint()?;
    if let Some(s) = edge_paths_start {
        detail.edge_paths += s.elapsed();
    }

    Ok(ClassEdgePathEmission {
        ordered_edges,
        label_centers: edge_label_centers,
        #[cfg(feature = "layout-grid")]
        grid_occupied_ids,
    })
}

#[cfg(feature = "layout-shoal")]
fn separate_class_edge_markers(
    holes: &[kurbo::Rect],
    points: &[LayoutPoint],
    radii: [f64; 2],
    shaft_markers: &mut [Option<ClassMarkerReference>; 2],
) -> [Option<ClassMarkerReference>; 2] {
    // SVG applies the shaft clip to its markers too. Keep intersecting markers on
    // a separate carrier with the same path geometry and marker orientations.
    std::array::from_fn(|end| {
        let point = [points.first(), points.last()][end]?;
        if cutout::marker_overlaps(holes, (point.x, point.y).into(), radii[end]) {
            shaft_markers[end].take()
        } else {
            None
        }
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ClassMarkerReference {
    Shared(&'static str),
    Adapted(usize),
}

fn write_class_marker_references(
    out: &mut impl SvgOutput,
    ctx: &ClassEdgeGroupsRenderContext<'_>,
    markers: [Option<ClassMarkerReference>; 2],
) -> merman_render_core::Result<()> {
    for (attribute, marker) in ["marker-start", "marker-end"].into_iter().zip(markers) {
        let name = match marker {
            None => continue,
            Some(ClassMarkerReference::Shared(name)) => name,
            Some(ClassMarkerReference::Adapted(slot)) => {
                let _ = write!(
                    out,
                    r#" {attribute}="url(#{}_class-marker-ink-{slot})""#,
                    ctx.diagram_id
                );
                continue;
            }
        };
        let margin = ctx.look == "neo";
        if let Some(used) = ctx.used_markers {
            mark_class_marker(used, name, margin);
        }
        let _ = write!(out, r#" {attribute}="url(#{}"#, ctx.diagram_id);
        ctx.emit.checkpoint()?;
        let _ = write!(
            out,
            r#"_{}-{}{})""#,
            escape_attr_display(ctx.diagram_marker_class),
            name,
            if margin { "-margin" } else { "" },
        );
    }
    Ok(())
}

pub(super) fn render_class_edge_labels<O: SvgOutput>(
    out: &mut O,
    content_bounds: &mut Option<Bounds>,
    detail: &mut ClassRenderDetails,
    ctx: &ClassEdgeGroupsRenderContext<'_>,
    path_emission: &ClassEdgePathEmission<'_>,
) -> merman_render_core::Result<()> {
    let mut edge_dom_id_buf = String::new();
    let edge_labels_start = ctx.timing.start();
    let ordered_edges = &path_emission.ordered_edges;
    if ctx.emit.writes_svg() {
        out.push_str(r#"<g class="edgeLabels">"#);
    }
    out.checkpoint()?;
    // Mermaid's serialized SVG keeps all `edgeLabel` groups before `edgeTerminals`.
    // ELK awaits each edge label and its terminals; Dagre inserts center labels concurrently.
    for e in ordered_edges.iter().copied() {
        ctx.emit.checkpoint()?;
        if ctx.emit.writes_svg() {
            class_edge_dom_id_into(&mut edge_dom_id_buf, e, ctx.relation_index_by_id)?;
        }
        let relation = ctx.relations_by_id.get(e.id.as_str()).copied();
        let label_text = if ctx.uses_grid() {
            // Grid moved the center text to the nodes layer. Terminals retain the empty wrapper.
            ""
        } else {
            relation
                .map(|relation| relation.source.title.as_str())
                .unwrap_or("")
        };

        // The common registered-layout renderer only inserts labels for edges with
        // center or terminal text. Dagre still inserts an empty center wrapper.
        let has_terminal_label = relation.is_some_and(|rel| {
            [&rel.relation_title_1, &rel.relation_title_2]
                .into_iter()
                .flatten()
                .any(|text| !text.is_empty() && text != "none")
        });
        if ctx.uses_flat_edge_labels() && label_text.is_empty() && !has_terminal_label {
            continue;
        }

        let label_center = e.label.as_ref().map(|lbl| {
            path_emission
                .label_centers
                .get(e.id.as_str())
                .cloned()
                .unwrap_or_else(|| ctx.translated_label_center(lbl))
        });
        if !label_text.trim().is_empty()
            && let (Some(lbl), Some(center)) = (e.label.as_ref(), label_center.as_ref())
        {
            include_xywh(
                content_bounds,
                center.x - lbl.width / 2.0 + ctx.bounds_dx,
                center.y - lbl.height / 2.0 + ctx.bounds_dy,
                lbl.width.max(0.0),
                lbl.height.max(0.0),
            );
        }
        render_class_edge_label_group(
            out,
            edge_dom_id_buf.as_str(),
            label_text,
            e.label.as_ref(),
            (
                ctx.prepared_labels.edges_by_id.get(e.id.as_str()),
                ctx.prepared_labels.edge_math.get(e.id.as_str()),
            ),
            label_center
                .as_ref()
                .map_or((0.0, 0.0), |center| (center.x, center.y)),
            ctx,
        )?;
        out.checkpoint()?;
        if ctx.uses_flat_edge_labels() {
            render_class_edge_terminals(out, e, true, content_bounds, ctx)?;
            render_class_edge_terminals(out, e, false, content_bounds, ctx)?;
        }
    }
    if !ctx.uses_flat_edge_labels() {
        for e in ordered_edges.iter().copied() {
            ctx.emit.checkpoint()?;
            render_class_edge_terminals(out, e, true, content_bounds, ctx)?;
        }
        // Dagre starts all insertEdgeLabel futures together. End-only labels precede
        // labels whose start terminal adds another await before their end terminal.
        let mut ordered_end_edges = ordered_edges
            .iter()
            .copied()
            .enumerate()
            .collect::<Vec<_>>();
        ordered_end_edges.sort_by_key(|(idx, edge)| {
            (
                edge.start_label_left.is_some() || edge.start_label_right.is_some(),
                *idx,
            )
        });
        for (_, e) in ordered_end_edges {
            ctx.emit.checkpoint()?;
            render_class_edge_terminals(out, e, false, content_bounds, ctx)?;
        }
    }
    if ctx.emit.writes_svg() {
        out.push_str("</g>");
    }
    out.checkpoint()?;
    if let Some(s) = edge_labels_start {
        detail.edge_labels += s.elapsed();
    }
    Ok(())
}

pub(super) fn class_edge_label_center(
    original_path_points: Option<&[LayoutPoint]>,
    label_path_points: &[LayoutPoint],
    rendered_d: &str,
    points_were_explicitly_updated: bool,
    label: &LayoutLabel,
    content_tx: f64,
    content_ty: f64,
) -> LayoutPoint {
    position_edge_label(
        LayoutPoint {
            x: label.x + content_tx,
            y: label.y + content_ty,
        },
        original_path_points,
        label_path_points,
        rendered_d,
        points_were_explicitly_updated,
    )
}

fn render_class_edge_label_group<O: SvgOutput>(
    out: &mut O,
    dom_id: &str,
    label_text: &str,
    label: Option<&LayoutLabel>,
    (prepared_svg_label, math): (
        Option<&crate::class::ClassPreparedSvgEdgeLabel>,
        Option<&crate::class::ClassPreparedMath>,
    ),
    (center_x, center_y): (f64, f64),
    ctx: &ClassEdgeGroupsRenderContext<'_>,
) -> merman_render_core::Result<()> {
    let normalized = if ctx.uses_elk_adapter_dom {
        merman_render_core::text::line_break::mermaid_html_breaks_to_newlines(label_text)
    } else {
        std::borrow::Cow::Borrowed(label_text)
    };
    let decoded = decode_entities_minimal_cow(&normalized);
    let trimmed = decoded.trim();
    let use_html_labels =
        ctx.edge_use_html_labels || merman_render_core::math::contains_delimited_math(trimmed);
    let background_fill = ctx.edge_label_fill((center_x, center_y));
    #[cfg(feature = "layout-shoal")]
    let plate = background_fill.and_then(|fill| ctx.automatic_caption(fill));
    #[cfg(feature = "native-compact")]
    if let Some(mut scene) = ctx.emit.scene() {
        use super::compact::{plain, solid, unsupported};
        use merman_render_core::paint_scene::{ScenePaint, SceneRole, SceneTextAnchor::Middle};
        if trimmed.is_empty() {
            return Ok(());
        }
        if math.is_some() {
            return Err(unsupported("class-math-label"));
        }
        plain(&normalized)?;
        let center = kurbo::Point::new(center_x + ctx.bounds_dx, center_y + ctx.bounds_dy);
        let caption =
            label.map(|label| kurbo::Rect::from_center_size(center, (label.width, label.height)));
        let style = scene.text_style.clone();
        let ink = scene.class_text;
        scene.begin(SceneRole::EdgeLabel, None);
        if let Some(bounds) = caption {
            let fill = background_fill.map(solid).or(scene.edge_background);
            #[cfg(feature = "layout-shoal")]
            if let Some(plate) = plate {
                if let Some(plate) = plate.prepare(bounds) {
                    scene.backplate(plate);
                }
            } else if let Some(fill) = fill.filter(|fill| fill.alpha > 0.0) {
                scene.rect(
                    bounds,
                    0.0,
                    ScenePaint {
                        fill: Some(fill),
                        stroke: None,
                    },
                );
            }
            #[cfg(not(feature = "layout-shoal"))]
            if let Some(fill) = fill.filter(|fill| fill.alpha > 0.0) {
                scene.rect(
                    bounds,
                    0.0,
                    ScenePaint {
                        fill: Some(fill),
                        stroke: None,
                    },
                );
            }
        }
        if let Some(prepared) = prepared_svg_label {
            let bounds = &prepared.text_bounds;
            let origin = if label.is_some() {
                center
                    - kurbo::Vec2::new(
                        (bounds.min_x + bounds.max_x) / 2.0,
                        (bounds.min_y + bounds.max_y) / 2.0,
                    )
            } else {
                center
            };
            scene.markdown(
                prepared.label.lines(),
                origin,
                Middle,
                &style,
                ink,
                ctx.text_measurer,
            )?;
        } else if let Some(bounds) = caption {
            scene.html_text(&normalized, bounds, Middle, &style, ink)?;
        } else {
            scene.text(trimmed, [center.x, center.y], Middle, &style, ink)?;
        }
        return Ok(());
    }
    #[cfg(feature = "layout-shoal")]
    let background_fill = background_fill.map(|fill| plate.map_or(fill, |_| Color::TRANSPARENT));
    let open_caption = |out: &mut O, width, height| {
        let _ = write!(
            out,
            r#"<g class="edgeLabel" transform="translate({}, {})">"#,
            fmt(center_x),
            fmt(center_y)
        );
        #[cfg(feature = "layout-shoal")]
        if let Some(plate) = plate {
            let _ = plate.write(
                out,
                kurbo::Rect::from_center_size((0.0, 0.0), (width, height)),
            );
        }
        #[cfg(not(feature = "layout-shoal"))]
        let _ = (width, height);
    };
    if use_html_labels {
        let empty_div_style =
            class_html_div_style(0.0, MERMAID_CREATE_TEXT_DEFAULT_WIDTH_PX as i64);
        if trimmed.is_empty() {
            let _ = write!(
                out,
                r#"<g class="edgeLabel"><g class="label" data-id="{}" transform="translate(0, 0)"><foreignObject width="0" height="0"><div xmlns="http://www.w3.org/1999/xhtml" class="labelBkg" style="{}"><span class="edgeLabel"></span></div></foreignObject></g></g>"#,
                escape_attr_display(dom_id),
                escape_attr_display(empty_div_style.as_str())
            );
        } else if let Some(lbl) = label {
            let width = lbl.width.max(0.0);
            let height = lbl.height.max(0.0);
            let mut div_style =
                class_html_div_style(width, MERMAID_CREATE_TEXT_DEFAULT_WIDTH_PX as i64);
            let background_style =
                background_fill.map(|fill| format!("background-color:{fill} !important;"));
            if let Some(style) = &background_style {
                div_style.push_str(style);
            }
            open_caption(out, width, height);
            let _ = write!(
                out,
                r#"<g class="label" data-id="{}" transform="translate({}, {})"><foreignObject width="{}" height="{}"{}><div xmlns="http://www.w3.org/1999/xhtml" class="labelBkg" style="{}">"#,
                escape_attr_display(dom_id),
                fmt(-lbl.width / 2.0),
                fmt(-lbl.height / 2.0),
                fmt(width),
                fmt(height),
                html_label_overflow_attr(true, width, height),
                escape_attr_display(div_style.as_str()),
            );
            render_class_html_label(
                out,
                &ClassHtmlLabelSpec {
                    span_class: "edgeLabel",
                    text: trimmed,
                    include_p: true,
                    extra_span_class: None,
                    span_style: background_style.as_deref(),
                    prepared_xhtml: math.map(|formula| formula.label.browser_xhtml()),
                    mermaid_config: ctx.mermaid_config,
                    math_renderer: ctx.math_renderer,
                },
            );
            out.push_str("</div></foreignObject></g></g>");
        } else {
            let _ = write!(
                out,
                r#"<g class="edgeLabel"><g class="label" data-id="{}" transform="translate(0, 0)"><foreignObject width="0" height="0"><div xmlns="http://www.w3.org/1999/xhtml" class="labelBkg" style="{}"><span class="edgeLabel"></span></div></foreignObject></g></g>"#,
                escape_attr_display(dom_id),
                escape_attr_display(empty_div_style.as_str())
            );
        }
        return Ok(());
    }

    let prepared_svg_label = if trimmed.is_empty() {
        None
    } else {
        Some(
            prepared_svg_label.ok_or_else(|| merman_render_core::Error::InvalidModel {
                message: format!("missing prepared Class SVG relationship label for `{dom_id}`"),
            })?,
        )
    };

    if trimmed.is_empty() {
        const EMPTY_BACKGROUND: &str = r#"<g><rect class="background" style="stroke: none"/></g>"#;
        if !ctx.uses_grid() {
            out.push_str(EMPTY_BACKGROUND);
        }
        let _ = write!(
            out,
            r#"<g class="edgeLabel"><g class="label" data-id="{}" transform="translate(0, 0)">"#,
            escape_attr_display(dom_id)
        );
        write_class_svg_edge_text(out, "", false);
        out.push_str("</g></g>");
        if ctx.uses_grid() {
            out.push_str(EMPTY_BACKGROUND);
        }
    } else if let Some(lbl) = label {
        let prepared = prepared_svg_label.expect("nonempty prepared Class edge label");
        let bounds = &prepared.text_bounds;
        let padding = crate::class::CLASS_SVG_EDGE_LABEL_PADDING_PX;
        let background_style = background_fill
            .map(|fill| format!("fill:{fill} !important;"))
            .unwrap_or_default();
        open_caption(out, lbl.width, lbl.height);
        let _ = write!(
            out,
            r#"<g class="label" data-id="{}" transform="translate({}, {})"><g><rect class="background" style="{}" x="{}" y="{}" width="{}" height="{}"/>"#,
            escape_attr_display(dom_id),
            fmt(-(bounds.min_x + bounds.max_x) / 2.0),
            fmt(-(bounds.min_y + bounds.max_y) / 2.0),
            escape_attr_display(&background_style),
            fmt(bounds.min_x - padding),
            fmt(bounds.min_y - padding),
            fmt(lbl.width.max(0.0)),
            fmt(lbl.height.max(0.0)),
        );
        let prepared = &prepared.label;
        out.push_str(r#"<text y="-10.1" text-anchor="middle">"#);
        super::node::write_class_svg_label_rows(out, prepared.lines(), false, false, true);
        out.push_str("</text>");
        out.push_str("</g></g></g>");
    } else {
        out.push_str(r#"<g><rect class="background" style="stroke: none"/></g>"#);
        let _ = write!(
            out,
            r#"<g class="edgeLabel"><g class="label" data-id="{}" transform="translate(0, 0)">"#,
            escape_attr_display(dom_id)
        );
        out.push_str(r#"<text y="-10.1" text-anchor="middle">"#);
        super::node::write_class_svg_label_rows(
            out,
            prepared_svg_label
                .expect("nonempty prepared Class edge label")
                .label
                .lines(),
            false,
            false,
            true,
        );
        out.push_str("</text>");
        out.push_str("</g></g>");
    }
    Ok(())
}

fn render_class_edge_terminals(
    out: &mut impl SvgOutput,
    edge: &LayoutEdge,
    is_start: bool,
    content_bounds: &mut Option<Bounds>,
    ctx: &ClassEdgeGroupsRenderContext<'_>,
) -> merman_render_core::Result<()> {
    let Some(relation) = ctx.relations_by_id.get(edge.id.as_str()).copied() else {
        return Ok(());
    };
    let (text, labels) = if is_start {
        (
            relation.relation_title_1.as_deref().unwrap_or_default(),
            [&edge.start_label_left, &edge.start_label_right],
        )
    } else {
        (
            relation.relation_title_2.as_deref().unwrap_or_default(),
            [&edge.end_label_left, &edge.end_label_right],
        )
    };
    let math = ctx
        .prepared_labels
        .terminal_math
        .get(&edge.id)
        .and_then(|labels| labels[usize::from(!is_start)].as_ref())
        .map(|math| math.label.browser_xhtml());
    let text = if ctx.edge_use_html_labels {
        std::borrow::Cow::Borrowed(text)
    } else {
        decode_entities_minimal_cow(text)
    };
    let text = text.trim();
    for label in labels {
        if let Some(label) = label
            .as_ref()
            .filter(|label| !text.is_empty() && label.width > 0.0 && label.height > 0.0)
        {
            // Mermaid's setTerminalWidth applies the CSS floor to every HTML terminal.
            let legacy_width = ctx.edge_use_html_labels
                && !ctx.uses_canonical_routes()
                && (math.is_none() || ctx.native_style.is_none());
            let visible_width = if legacy_width {
                label.width.max(text.encode_utf16().count() as f64 * 9.0)
            } else {
                label.width
            };
            let bounds = kurbo::Rect::from_origin_size(
                (
                    label.x - label.width / 2.0 + ctx.content_tx + ctx.bounds_dx,
                    label.y - label.height / 2.0 + ctx.content_ty + ctx.bounds_dy,
                ),
                (visible_width, label.height),
            );
            #[cfg(feature = "layout-shoal")]
            let plate = ctx.automatic_caption(Color::TRANSPARENT).map(|plate| {
                let center = (label.x + ctx.content_tx, label.y + ctx.content_ty);
                plate.with_surface(ctx.edge_label_fill(center).unwrap_or(Color::TRANSPARENT))
            });
            #[cfg(feature = "layout-shoal")]
            let bounds = plate.map_or(bounds, |plate| plate.footprint(bounds));
            include_rect(content_bounds, bounds.x0, bounds.y0, bounds.x1, bounds.y1);
            #[cfg(feature = "native-compact")]
            if let Some(mut scene) = ctx.emit.scene() {
                use super::compact::{plain, unsupported};
                use merman_render_core::paint_scene::{SceneRole, SceneTextAnchor::Middle};
                if math.is_some() {
                    return Err(unsupported("class-math-label"));
                }
                let plain = plain(text)?;
                let center = kurbo::Point::new(
                    label.x + ctx.content_tx + ctx.bounds_dx,
                    label.y + ctx.content_ty + ctx.bounds_dy,
                );
                scene.begin(SceneRole::EdgeLabel, None);
                let label_bounds =
                    kurbo::Rect::from_center_size(center, (label.width, label.height));
                #[cfg(feature = "layout-shoal")]
                if let Some(plate) = plate.and_then(|plate| plate.prepare(label_bounds)) {
                    scene.backplate(plate);
                }
                let ink = scene.class_text;
                if ctx.edge_use_html_labels {
                    scene.html_text(text, label_bounds, Middle, ctx.terminal_text_style, ink)?;
                } else {
                    let y = terminal_svg_origin_y(text, label, ctx);
                    scene.svg_words(
                        &super::label::class_svg_plain_node_lines(&plain),
                        center + kurbo::Vec2::new(0.0, y),
                        Middle,
                        ctx.terminal_text_style,
                        ink,
                    )?;
                }
                continue;
            }
            render_class_edge_terminal_group(
                out,
                label,
                text,
                math,
                visible_width,
                ctx,
                #[cfg(feature = "layout-shoal")]
                plate,
            );
            out.checkpoint()?;
        }
    }
    Ok(())
}

fn render_class_edge_terminal_group<O: SvgOutput>(
    out: &mut O,
    label: &LayoutLabel,
    text: &str,
    math: Option<&str>,
    style_width: f64,
    ctx: &ClassEdgeGroupsRenderContext<'_>,
    #[cfg(feature = "layout-shoal")] plate: Option<TransparentCanvasCaption>,
) {
    let x = label.x + ctx.content_tx;
    let y = label.y + ctx.content_ty;
    let _ = write!(
        out,
        r#"<g class="edgeTerminals" transform="translate({}, {})">"#,
        fmt(x),
        fmt(y),
    );
    #[cfg(feature = "layout-shoal")]
    if let Some(plate) = plate {
        let _ = plate.write(
            out,
            kurbo::Rect::from_center_size((0.0, 0.0), (label.width, label.height)),
        );
    }
    if ctx.edge_use_html_labels || math.is_some() {
        let overflow = if html_label_has_positive_area(label.width, label.height) {
            " overflow: visible;"
        } else {
            ""
        };
        let _ = write!(
            out,
            r#"<g class="inner" transform="translate({}, {})"><foreignObject width="{}" height="{}" style="width: {}px; height: {}px;{overflow}"><div xmlns="http://www.w3.org/1999/xhtml" style="display: table-cell; white-space: nowrap; line-height: 1.5;">"#,
            fmt(-label.width / 2.0),
            fmt(-label.height / 2.0),
            fmt(label.width),
            fmt(label.height),
            fmt(style_width),
            fmt(label.height)
        );
        out.push_str(r#"<span class="edgeLabel">"#);
        if let Some(math) = math {
            out.push_str(math);
        } else {
            render_class_terminal_label(out, text, ctx.mermaid_config, ctx.math_renderer);
        }
        out.push_str("</span></div></foreignObject></g></g>");
    } else {
        let _ = write!(
            out,
            r#"<g class="inner" transform="translate(0, {})"><g><rect class="background" style="stroke: none"/>"#,
            fmt(terminal_svg_origin_y(text, label, ctx))
        );
        write_class_svg_edge_text(out, text, false);
        out.push_str("</g></g></g>");
    }
}

fn terminal_svg_origin_y(
    text: &str,
    label: &LayoutLabel,
    ctx: &ClassEdgeGroupsRenderContext<'_>,
) -> f64 {
    let bbox_y = ctx
        .text_measurer
        .measure_svg_create_text_bbox_y_offset_px(text, ctx.terminal_text_style);
    -(bbox_y + label.height / 2.0)
}

fn render_class_terminal_label(
    out: &mut impl SvgOutput,
    text: &str,
    mermaid_config: Option<&merman_model::presentation::PresentationConfig>,
    math_renderer: Option<&(dyn merman_render_core::math::MathRenderer + Send + Sync)>,
) {
    let decoded = decode_entities_minimal_cow(text);
    if let Some(math_html) = class_math_html_label(&decoded, mermaid_config, math_renderer) {
        out.push_str(&math_html);
    } else if let Some(config) = mermaid_config {
        let xhtml = crate::class::class_plain_html_fragment(text, config);
        out.push_str(&xhtml);
    } else {
        out.push_str("<p>");
        escape_xml_into(out, text);
        out.push_str("</p>");
    }
}

pub(super) fn class_edge_dom_id_into(
    out: &mut String,
    edge: &LayoutEdge,
    relation_index_by_id: &FxHashMap<&str, usize>,
) -> merman_render_core::Result<()> {
    const ORDINAL_BYTES: usize = usize::MAX.ilog10() as usize + 1;

    out.clear();
    if edge.id.starts_with("edgeNote") {
        if let Some(note_idx) = edge
            .from
            .strip_prefix("note")
            .and_then(|rest| rest.parse::<usize>().ok())
        {
            out.try_reserve("edgeNote".len() + ORDINAL_BYTES)
                .map_err(class_dom_id_allocation_error)?;
            let _ = write!(out, "edgeNote{note_idx}");
        } else {
            out.try_reserve(edge.id.len())
                .map_err(class_dom_id_allocation_error)?;
            out.push_str(edge.id.as_str());
        }
        return Ok(());
    }
    // Mermaid uses `getEdgeId` with prefix `id`.
    let idx = relation_index_by_id
        .get(edge.id.as_str())
        .copied()
        .unwrap_or(1);
    let bytes = edge
        .from
        .len()
        .checked_add(edge.to.len())
        .and_then(|len| len.checked_add("id___".len() + ORDINAL_BYTES))
        .ok_or_else(|| merman_render_core::Error::InvalidModel {
            message: "Class SVG edge ID length overflow".to_owned(),
        })?;
    out.try_reserve(bytes)
        .map_err(class_dom_id_allocation_error)?;
    crate::class::write_class_relation_dom_id(out, &edge.from, &edge.to, idx);
    Ok(())
}

pub(super) fn class_edge_pattern(line_type: i32) -> &'static str {
    // Mermaid class diagram `lineType` uses "dottedLine" for `..` which maps to the dashed pattern.
    if line_type == 1 {
        "edge-pattern-dashed"
    } else {
        "edge-pattern-solid"
    }
}

pub(super) fn class_note_edge_pattern() -> &'static str {
    "edge-pattern-dotted"
}

pub(super) fn class_edge_path_style(edge_id: &str, hand_drawn: bool) -> &'static str {
    if hand_drawn && edge_id.starts_with("edgeNote") {
        ";fill: none"
    } else if hand_drawn {
        ";"
    } else if edge_id.starts_with("edgeNote") {
        "fill: none;;;fill: none"
    } else {
        ";;;"
    }
}

pub(super) fn class_edge_render_order<'a>(
    edges: &'a [LayoutEdge],
    relation_index_by_id: &FxHashMap<&str, usize>,
) -> Vec<&'a LayoutEdge> {
    let mut ordered = edges.iter().collect::<Vec<_>>();
    ordered.sort_by(|a, b| {
        let a_key = if a.id.starts_with("edgeNote") {
            (
                0_u8,
                a.id.trim_start_matches("edgeNote")
                    .parse::<usize>()
                    .unwrap_or(usize::MAX),
                a.id.as_str(),
            )
        } else {
            (
                1_u8,
                relation_index_by_id
                    .get(a.id.as_str())
                    .copied()
                    .unwrap_or(usize::MAX),
                a.id.as_str(),
            )
        };
        let b_key = if b.id.starts_with("edgeNote") {
            (
                0_u8,
                b.id.trim_start_matches("edgeNote")
                    .parse::<usize>()
                    .unwrap_or(usize::MAX),
                b.id.as_str(),
            )
        } else {
            (
                1_u8,
                relation_index_by_id
                    .get(b.id.as_str())
                    .copied()
                    .unwrap_or(usize::MAX),
                b.id.as_str(),
            )
        };
        a_key.cmp(&b_key)
    });
    ordered
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn class_terminal_gap_covers_ink_only_when_the_painted_shaft_hits_it() {
        let in_corner = kurbo::Rect::new(7.0, 9.0, 23.0, 14.0);
        let on_shaft = kurbo::Rect::new(7.0, -1.0, 23.0, 4.0);
        let work = merman_render_core::resources::OperationWorkMeter::new(
            merman_render_core::resources::RenderResourcePolicy::constrained(),
        );
        let captions = cutout::CaptionCutouts::new(
            [in_corner, on_shaft].map(|label| label.inflate(4.0, 2.0)),
            &work,
        )
        .unwrap();
        assert_eq!(
            captions
                .shaft_holes(
                    "M0 0H30V30",
                    kurbo::Rect::new(0.0, 0.0, 30.0, 30.0),
                    1.0,
                    kurbo::Vec2::ZERO,
                    &work,
                )
                .unwrap(),
            [kurbo::Rect::new(3.0, -3.0, 27.0, 6.0)]
        );
    }

    #[cfg(feature = "layout-shoal")]
    #[test]
    fn class_terminal_gap_padding_keeps_the_marker_on_an_unclipped_carrier() {
        let label = kurbo::Rect::new(18.0, -5.0, 25.0, 5.0);
        let gap = label.inflate(4.0, 2.0);
        let points = [
            LayoutPoint { x: 0.0, y: 0.0 },
            LayoutPoint { x: 50.0, y: 0.0 },
        ];
        let start = Some(ClassMarkerReference::Adapted(0));
        let end = Some(ClassMarkerReference::Shared("dependencyEnd"));
        let mut shaft_markers = [start, end];
        let carriers =
            separate_class_edge_markers(&[gap], &points, [17.0, 8.0], &mut shaft_markers);
        assert_eq!(carriers, [start, None]);
        assert_eq!(shaft_markers, [None, end]);
    }

    fn label_at(x: f64, y: f64) -> LayoutLabel {
        LayoutLabel {
            x,
            y,
            width: 20.0,
            height: 16.0,
        }
    }

    #[test]
    fn class_edge_order_preserves_notes_source_indices_and_stable_ties() {
        let edges = [
            ("edge10", "source-second"),
            ("edgeNote10", "note-ten"),
            ("edgeNote2", "note-two-first"),
            ("fallback-z", "fallback-last"),
            ("edge2", "source-first"),
            ("fallback-a", "fallback-first"),
            ("edgeNote2", "note-two-second"),
            ("edge9", "source-second-tie"),
            ("edgeNoteInvalid", "note-invalid"),
            ("edgeNote02", "note-two-id-tie"),
        ]
        .map(|(id, from)| LayoutEdge {
            id: id.to_owned(),
            from: from.to_owned(),
            to: String::new(),
            from_cluster: None,
            to_cluster: None,
            points: Vec::new(),
            label: None,
            start_label_left: None,
            start_label_right: None,
            end_label_left: None,
            end_label_right: None,
            start_marker: None,
            end_marker: None,
            stroke_dasharray: None,
        });
        let relation_indices = FxHashMap::from_iter([("edge2", 0), ("edge10", 1), ("edge9", 1)]);

        let ordered = class_edge_render_order(&edges, &relation_indices);
        assert_eq!(
            ordered
                .iter()
                .map(|edge| edge.from.as_str())
                .collect::<Vec<_>>(),
            [
                "note-two-id-tie",
                "note-two-first",
                "note-two-second",
                "note-ten",
                "note-invalid",
                "source-first",
                "source-second",
                "source-second-tie",
                "fallback-first",
                "fallback-last",
            ]
        );
    }

    #[test]
    fn class_edge_label_uses_pre_curve_points_when_cluster_clipping_updates_the_path() {
        let label_path_points = [
            LayoutPoint { x: 0.0, y: 0.0 },
            LayoutPoint { x: 30.0, y: 0.0 },
            LayoutPoint { x: 100.0, y: 0.0 },
        ];

        let original_path_points = [
            LayoutPoint { x: -20.0, y: 0.0 },
            LayoutPoint { x: 100.0, y: 0.0 },
        ];
        // Preserve the provider's offset from the original midpoint when clipping moves it.
        let center = class_edge_label_center(
            Some(&original_path_points),
            &label_path_points,
            "M17.25,0L30,0L100,0",
            true,
            &label_at(12.0, 8.0),
            0.0,
            0.0,
        );

        assert_eq!((center.x, center.y), (22.0, 8.0));
    }

    #[test]
    fn class_edge_label_checks_the_actual_rendered_path_before_repositioning() {
        let label_path_points = [
            LayoutPoint { x: 0.0, y: 0.0 },
            LayoutPoint { x: 10.0, y: 0.0 },
            LayoutPoint { x: 20.0, y: 0.0 },
        ];
        let label = label_at(4.0, 5.0);

        let unchanged = class_edge_label_center(
            Some(&label_path_points),
            &label_path_points,
            "M0,0L10,0L20,0",
            false,
            &label,
            100.0,
            200.0,
        );
        assert_eq!((unchanged.x, unchanged.y), (104.0, 205.0));

        let rough_path = class_edge_label_center(
            Some(&label_path_points),
            &label_path_points,
            "M1.25,2.5C3.5,4.5,5.5,6.5,7.5,8.5",
            false,
            &label,
            100.0,
            200.0,
        );
        assert_eq!((rough_path.x, rough_path.y), (104.0, 205.0));
    }
}
