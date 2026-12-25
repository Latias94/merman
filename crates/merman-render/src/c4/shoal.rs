mod labels;

use std::{borrow::Cow, collections::hash_map::Entry};

use super::{
    C4_ROUNDED_RADIUS, C4ClusterThemePlan, C4ConfigView, C4Measurement, C4TypographyThemePlan,
    measure_c4_relation, measure_c4_shape, prepare_c4_boundary_layout, title_ink,
};
use crate::graph_layout::Marker;
use crate::graph_layout::canonical::{
    CanonicalPaintScratch, CanonicalPaintedEdge, CanonicalRoutes, CaptionClearance,
};
use crate::graph_layout::contour::{ShapePortProfile, c4_shape, c4_shape_for_ports, shoal_contour};
use crate::graph_layout::ir::{
    Direction, Endpoint, MeasuredEdge, MeasuredGraph, MeasuredGroup, MeasuredNode, Rect, Side,
    Size, TitlePosition,
};
use crate::graph_layout::placement;
use crate::graph_layout::route_paint::RouteStyle;
use crate::layout_frame::GraphPlacement;
use crate::layout_work::OperationLayoutWorkControl;
use crate::model::{Bounds, C4DiagramLayout, C4RelLayout};
use crate::{Error, LayoutAdaptation, LayoutAdaptationObservation, LayoutExecution, Result};
#[cfg(any(test, feature = "rough-svg"))]
use kurbo::Shape;
use kurbo::{Insets, Vec2};
use merman_layout_shoal::card_grid::{CardGridCandidate, CardGridGeometryProfile, CardGridLayout};
use merman_layout_shoal::{FitWidthOptions, LayoutError, WidthPolicy, card_grid};
use merman_model::families::c4::{C4DiagramModel, C4LayoutConfig, C4RowPreferences};
use merman_render_core::graph_layout::shoal::{
    Constraints, Placement, project_input, project_output,
};
use merman_render_core::rough_svg::operation_randomness;
#[cfg(feature = "rough-svg")]
use merman_render_core::rough_svg::{constrained_rough_edge_in_corridor, element_randomness};
use merman_render_core::theme_svg::marker::{CanonicalMarkerSpec, MarkerCasing};
use merman_render_graph::c4::{
    C4PaintedShaft, C4RoutedBoundaryTitle, C4RoutedGeometry, C4RoutedRelation, C4ShoalSvgRoutes,
    CLASSIC_SHAFT_OUTLINE_WIDTH,
};
use merman_theme_contract::v2::{Color, EdgeStyle};
use rustc_hash::FxHashMap;
use serde_json::Value;

// The shared markers extend one unit past their reference. The themed marker keeps that
// setback after adding a rounded stroke. Its half stroke also increases the reserved width.
const MARKER: Marker = Marker {
    trim: 1.0,
    depth: 10.0,
    width: 11.0,
};

#[derive(Debug)]
pub(crate) struct C4ShoalGeometry {
    placement: GraphPlacement,
    routed: C4RoutedGeometry,
    shafts: Vec<C4PaintedShaft>,
    rough_centerlines: Vec<Option<String>>,
    viewport_padding: Option<[f64; 2]>,
    canvas_background: Option<Color>,
}

struct CardPortSnapshot {
    index: usize,
    node: MeasuredNode,
    profile: ShapePortProfile,
    paint: Size,
    label_y: f64,
    type_y: f64,
    description_y: Option<f64>,
    dx: f64,
}

struct PaintedRelation {
    shaft: CanonicalPaintedEdge,
    rough_centerline: Option<String>,
    label: Option<labels::PlacedRelationLabel>,
    seated: bool,
}

impl C4ShoalGeometry {
    pub(crate) const fn placement(&self) -> &GraphPlacement {
        &self.placement
    }

    pub(crate) const fn routed(&self) -> C4ShoalSvgRoutes<'_> {
        C4ShoalSvgRoutes::new(&self.routed, self.shafts.as_slice())
            .with_viewport_padding(self.viewport_padding)
            .with_canvas_background(self.canvas_background)
    }

    pub(crate) fn rough_centerlines(&self) -> &[Option<String>] {
        &self.rough_centerlines
    }
}

fn invalid(message: impl Into<String>) -> Error {
    Error::InvalidModel {
        message: message.into(),
    }
}

fn index(value: usize, work: &OperationLayoutWorkControl) -> Result<u32> {
    u32::try_from(value).map_err(|_| work.record_arithmetic_overflow().into())
}

fn include_ink(bounds: &mut Bounds, ink: &Bounds, stroke_outset: f64) {
    bounds.min_x = bounds.min_x.min(ink.min_x - stroke_outset);
    bounds.min_y = bounds.min_y.min(ink.min_y - stroke_outset);
    bounds.max_x = bounds.max_x.max(ink.max_x + stroke_outset);
    bounds.max_y = bounds.max_y.max(ink.max_y + stroke_outset);
}

fn rect_ink(rect: Rect) -> Bounds {
    Bounds {
        min_x: rect.x,
        min_y: rect.y,
        max_x: rect.x + rect.width,
        max_y: rect.y + rect.height,
    }
}

fn frame_walls(rect: Rect, outset: f64) -> [kurbo::Rect; 4] {
    let Bounds {
        min_x,
        min_y,
        max_x,
        max_y,
    } = rect_ink(rect);
    [
        kurbo::Rect::new(min_x, min_y, max_x, min_y),
        kurbo::Rect::new(min_x, max_y, max_x, max_y),
        kurbo::Rect::new(min_x, min_y, min_x, max_y),
        kurbo::Rect::new(max_x, min_y, max_x, max_y),
    ]
    .map(|wall| wall.inflate(outset, outset))
}

fn marker_ink(
    edge: &CanonicalPaintedEdge,
    glyph: Option<CanonicalMarkerSpec>,
    casing: Option<MarkerCasing>,
) -> [Option<Bounds>; 2] {
    let ends = &edge.marker_points;
    if let Some(glyph) = glyph {
        return [
            (&ends[0], &ends[1], edge.markers.0),
            (&ends[3], &ends[2], edge.markers.1),
        ]
        .map(|(reference, lead, marker)| {
            if marker.width <= 0.0 {
                return None;
            }
            let anchor = [reference.x, reference.y];
            let direction = [reference.x - lead.x, reference.y - lead.y];
            match casing {
                Some(casing) => casing.bounds(anchor, direction),
                None => glyph.bounds(anchor, direction),
            }
        });
    }
    [
        (edge.data_points.first(), &ends[1], edge.markers.0),
        (edge.data_points.last(), &ends[2], edge.markers.1),
    ]
    .map(|(tip, lead, marker)| {
        if let Some(tip) = tip
            && marker.width > 0.0
        {
            let toward = Vec2::new(lead.x - tip.x, lead.y - tip.y);
            let length = toward.hypot();
            let normal = if length > 0.0 {
                toward / length
            } else {
                Vec2::ZERO
            };
            let wing = Vec2::new(-normal.y, normal.x) * (marker.width / 2.0);
            let tail = normal * (marker.trim + marker.depth);
            let min_x = tip.x + tail.x.min(0.0) - wing.x.abs();
            let max_x = tip.x + tail.x.max(0.0) + wing.x.abs();
            let min_y = tip.y + tail.y.min(0.0) - wing.y.abs();
            let max_y = tip.y + tail.y.max(0.0) + wing.y.abs();
            Some(Bounds {
                min_x,
                min_y,
                max_x,
                max_y,
            })
        } else {
            None
        }
    })
}

pub(crate) fn layout_c4_shoal(
    model: &C4DiagramModel,
    authored_rows: Option<C4RowPreferences>,
    effective_config: &Value,
    typography: &C4TypographyThemePlan,
    cluster_theme: &C4ClusterThemePlan,
    execution: &LayoutExecution<'_>,
) -> Result<(C4DiagramLayout, C4ShoalGeometry)> {
    OperationLayoutWorkControl::scope(execution.work_meter(), |work| {
        layout_c4_shoal_with_work(
            model,
            authored_rows,
            effective_config,
            typography,
            cluster_theme,
            execution,
            work,
        )
    })
}

fn layout_c4_shoal_with_work(
    model: &C4DiagramModel,
    authored_rows: Option<C4RowPreferences>,
    effective_config: &Value,
    typography: &C4TypographyThemePlan,
    cluster_theme: &C4ClusterThemePlan,
    execution: &LayoutExecution<'_>,
    work: &mut OperationLayoutWorkControl,
) -> Result<(C4DiagramLayout, C4ShoalGeometry)> {
    let shape_count = model.shapes.len();
    let boundary_count = model.boundaries.len();
    let relation_count = model.rels.len();
    work.charge_adapter(work.checked_add(
        work.checked_add(shape_count, boundary_count)?,
        relation_count,
    )?)?;

    let native = typography.native_style();
    let conf = C4ConfigView::new(effective_config).routed_layout_settings(
        native.map(|style| style.density),
        execution.presentation_config,
    );
    let measurer = execution.text_measurer();
    let mut node_indices: FxHashMap<_, _> = work.try_hash_map(shape_count)?;
    let mut node_keys = work.try_vec_with_capacity(shape_count)?;
    for (ordinal, shape) in model.shapes.iter().enumerate() {
        work.charge_adapter(shape.alias.len())?;
        let alias = shape.alias.as_str();
        let key = match node_indices.entry(alias) {
            Entry::Vacant(entry) => {
                entry.insert(index(ordinal, work)?);
                Cow::Borrowed(alias)
            }
            Entry::Occupied(_) => Cow::Owned(format!("\0{ordinal}")),
        };
        node_keys.push(key);
    }
    let tree = cluster_theme.tree();
    let root = tree.root();
    let root_alias = model.boundaries[root].alias.as_str();
    // Normally the synthetic boundary is the unboxed root. A relation can name its border,
    // in which case the group supplies that contact without emitting a visible frame.
    let route_to_root = !node_indices.contains_key(root_alias)
        && model
            .rels
            .iter()
            .any(|relation| relation.from_alias == root_alias || relation.to_alias == root_alias);
    let mut group_ids = work.try_vec_with_capacity(boundary_count)?;
    let mut group_records = work.try_vec_with_capacity(boundary_count)?;
    let mut group_indices = work.try_vec_with_capacity(boundary_count)?;
    let mut groups_by_alias: FxHashMap<_, _> = work.try_hash_map(boundary_count)?;
    for (ordinal, boundary) in model.boundaries.iter().enumerate() {
        work.charge_adapter(boundary.alias.len())?;
        let alias = boundary.alias.as_str();
        if ordinal == root && !route_to_root {
            group_indices.push(None);
            continue;
        }
        let group = index(group_ids.len(), work)?;
        let key = match groups_by_alias.entry(alias) {
            Entry::Vacant(entry) => {
                entry.insert(group);
                Cow::Borrowed(alias)
            }
            Entry::Occupied(_) => Cow::Owned(format!("\0{ordinal}")),
        };
        group_ids.push(key);
        group_records.push(ordinal);
        group_indices.push(Some(group));
    }
    let endpoint = |alias: &str, terminal: &str| {
        node_indices
            .get(alias)
            .copied()
            .map(Endpoint::Node)
            .or_else(|| groups_by_alias.get(alias).copied().map(Endpoint::Group))
            .ok_or_else(|| {
                invalid(format!(
                    "c4: relationship references missing {terminal} element {alias}"
                ))
            })
    };

    let (padding, spacing) = if native.is_some() {
        (conf.c4_shape_padding, conf.c4_shape_margin)
    } else {
        (
            conf.c4_shape_padding.max(C4_ROUNDED_RADIUS),
            conf.c4_shape_margin.max(2.0 * C4_ROUNDED_RADIUS),
        )
    };
    let node_radius = native.map_or(C4_ROUNDED_RADIUS, |theme| theme.radius);
    let marker_glyph = native.and_then(|theme| theme.relation_marker());
    let authored_background = cluster_theme.has_authored_background();
    let canvas_background =
        cluster_theme.resolve_canvas_background(execution.family.session().canvas_background());
    let can_emit_casing =
        authored_background || canvas_background.is_some_and(|color| color.channels()[3] == 0);
    let marker_casing = native.zip(marker_glyph).and_then(|(theme, glyph)| {
        can_emit_casing
            .then(|| glyph.casing(theme.routed_shaft_outline_width()))
            .flatten()
    });
    let mut marker = marker_casing.map_or_else(
        || marker_glyph.map_or(MARKER, CanonicalMarkerSpec::routing),
        MarkerCasing::routing,
    );
    // Keep the corridor pitch for points whose ink narrows under a native theme.
    marker.depth = marker.depth.max(MARKER.trim + MARKER.depth - marker.trim);
    marker.width = marker.width.max(MARKER.width);
    let stroke_outset = native.map_or_else(
        || {
            if authored_background {
                CLASSIC_SHAFT_OUTLINE_WIDTH / 2.0
            } else {
                0.5
            }
        },
        |theme| theme.routed_shaft_outline_width() / 2.0,
    );
    let route_style = native.map_or(RouteStyle::Step, |theme| {
        RouteStyle::from_theme(theme.edge_style)
    });
    let sketch = (native.is_some_and(|theme| theme.edge_style == EdgeStyle::Sketch)
        || conf.look.is_hand_drawn())
    .then(|| {
        operation_randomness(
            execution.family.session().operation_context(),
            merman_render_core::config::HandDrawnSeedConfig::from_value(
                effective_config.get("handDrawnSeed"),
            )
            .resolve_or_zero(merman_render_core::config::HandDrawnSeedPolicy::JsonNumber),
            "render.c4.shafts",
        )
    });
    let profile = match (native.is_some(), sketch.is_some()) {
        (false, _) => CardGridGeometryProfile::Classic,
        (true, false) => CardGridGeometryProfile::Native,
        (true, true) => CardGridGeometryProfile::NativeHandDrawn,
    };
    let sketch_clearance =
        f64::from(sketch.is_some()) * CardGridGeometryProfile::NativeHandDrawn.sketch_clearance();
    let mut graph = MeasuredGraph {
        direction: Direction::Down,
        routing: route_style.routing_style(),
        node_spacing: spacing,
        rank_spacing: spacing,
        component_spacing: spacing,
        inherit_crossed_group_direction: false,
        nodes: work.try_vec_with_capacity(shape_count)?,
        groups: work.try_vec_with_capacity(group_ids.len())?,
        edges: work.try_vec_with_capacity(relation_count)?,
    };
    let mut shapes = work.try_vec_with_capacity(shape_count)?;
    let mut profiles = work.try_vec_with_capacity(shape_count)?;
    let mut shape_offsets = work.try_vec_with_capacity(shape_count)?;
    for (ordinal, shape) in model.shapes.iter().enumerate() {
        let text_bytes = work.checked_add(
            shape.label.as_str().len(),
            shape.descr.as_ref().map_or(0, |text| text.as_str().len()),
        )?;
        let text_bytes = work.checked_add(
            text_bytes,
            shape.techn.as_ref().map_or(0, |text| text.as_str().len()),
        )?;
        work.charge_adapter(text_bytes)?;
        let layout = work.with_direct_meter(|meter| {
            let measure = C4Measurement {
                typography,
                conf: &conf,
                measurer,
                work: meter,
            };
            Ok(measure_c4_shape(shape, &measure))
        })?;
        let (profile, size, dx) = c4_shape(
            super::c4_node_shape(shape),
            conf.look,
            Size {
                width: layout.width,
                height: layout.height,
            },
            node_radius,
        );
        graph.nodes.push(MeasuredNode {
            size,
            contour: shoal_contour(&profile, size),
            seq: index(ordinal, work)?,
            parent: group_indices[tree.shape_parent(ordinal)],
            port_span: Some(profile.port_span(Side::Top)),
            perpendicular_port_span: Some(profile.port_span(Side::Left)),
            anchor_y: profile.anchor_y(),
        });
        shapes.push(layout);
        profiles.push(profile);
        shape_offsets.push(dx);
    }

    let title_width = execution
        .screen_available_width
        .unwrap_or(execution.container_width);
    let mut boundaries = work.try_vec_with_capacity(boundary_count)?;
    let mut title_centers = work.try_vec_with_capacity(boundary_count)?;
    for (ordinal, boundary) in model.boundaries.iter().enumerate() {
        let (layout, title) = work.with_direct_meter(|meter| {
            let measure = C4Measurement {
                typography,
                conf: &conf,
                measurer,
                work: meter,
            };
            let (mut layout, _) = prepare_c4_boundary_layout(boundary, title_width, &measure)?;
            let title = if ordinal == root {
                None
            } else {
                title_ink(&mut layout, &measure)?
            };
            Ok((layout, title))
        })?;
        if group_indices[ordinal].is_some() {
            let height = title.map_or(0.0, |ink| ink.height());
            graph.groups.push(MeasuredGroup {
                seq: index(ordinal, work)?,
                parent: tree
                    .parent(ordinal)
                    .and_then(|parent| group_indices[parent]),
                direction: None,
                padding: if profile == CardGridGeometryProfile::Classic {
                    Insets::new(padding, padding + height, padding, padding)
                } else {
                    Insets::uniform(padding)
                },
                min_size: Size {
                    width: 2.0 * padding,
                    height: 2.0 * padding,
                },
                title: title.map(|ink| Size {
                    width: ink.width(),
                    height,
                }),
                title_position: TitlePosition::TopAuto,
            });
        }
        title_centers.push(title.map(|ink| ink.center().y));
        boundaries.push(layout);
    }
    let mut relations: Vec<C4RelLayout> = work.try_vec_with_capacity(relation_count)?;
    let mut labels = work.try_vec_with_capacity(relation_count)?;
    let mut ids = work.try_vec_with_capacity(relation_count)?;
    let fit_width = execution.adaptation == LayoutAdaptation::FitWidth;
    let canvas_padding = execution.canvas_padding();
    let fit_ink_width =
        fit_width.then(|| conf.ink_width_for_viewport(execution.container_width, canvas_padding));
    let paint_style = match route_style {
        // Bound the bend within the card grid's right-angle channels.
        RouteStyle::Curved => RouteStyle::Rounded(card_grid::CURVED_CORNER_RADIUS),
        style => style,
    };
    let measure_ink_later = merman_render_core::text::measurement::measurement_reuse_key(
        measurer,
        crate::environment::TextMeasurementOperation::MermaidCalculateTextDimensions,
    )
    .is_some();
    // Unwrapped captions share the built-in SVG measurement route. Dynamic ordinals
    // and authored offsets make a caption specific to its relationship.
    let reuse_captions = measure_ink_later && model.c4_type != "C4Dynamic";
    let mut measured_captions: FxHashMap<_, usize> =
        work.try_hash_map(if reuse_captions { relation_count } else { 0 })?;
    let classic_label_outset = stroke_outset
        + match paint_style {
            RouteStyle::Rounded(radius) => radius,
            _ => 0.0,
        }
        + sketch_clearance;
    for (ordinal, rel) in model.rels.iter().enumerate() {
        let previous =
            if reuse_captions && !rel.wrap && rel.offset_x.is_none() && rel.offset_y.is_none() {
                let message = rel.label.as_str();
                let technology = rel.techn.as_ref().map(|text| text.as_str());
                let description = rel.descr.as_ref().map(|text| text.as_str());
                let suffix_bytes = work.checked_add(
                    technology.map_or(0, str::len),
                    description.map_or(0, str::len),
                )?;
                work.charge_adapter(work.checked_add(message.len(), suffix_bytes)?)?;
                measured_captions.insert((message, technology, description), ordinal)
            } else {
                None
            };
        let (layout, label) = if let Some(previous) = previous {
            let mut layout = relations[previous].clone();
            layout.from.clone_from(&rel.from_alias);
            layout.to.clone_from(&rel.to_alias);
            layout.rel_type.clone_from(&rel.rel_type);
            (layout, labels[previous])
        } else {
            work.with_direct_meter(|meter| {
                let measure = C4Measurement {
                    typography,
                    conf: &conf,
                    measurer,
                    work: meter,
                };
                let mut layout =
                    measure_c4_relation(rel, ordinal, &model.c4_type, &measure, measure_ink_later)?;
                let label = labels::RelationLabel::prepare(&mut layout, &measure)?;
                Ok((layout, label))
            })?
        };
        let label_size = label.as_ref().map(|label| {
            let mut size = label.size();
            if profile == CardGridGeometryProfile::Classic {
                size.width += 2.0 * classic_label_outset;
                size.height += 2.0 * classic_label_outset;
            }
            size
        });
        let source = endpoint(&rel.from_alias, "from")?;
        let target = endpoint(&rel.to_alias, "to")?;
        let (start, end) = super::c4_relation_markers(&rel.rel_type);
        graph.edges.push(MeasuredEdge {
            source,
            target,
            min_rank_span: 1,
            weight: 1.0,
            label: label_size,
            start_label: None,
            end_label: None,
            start_marker: if start { marker } else { Marker::default() },
            end_marker: if end { marker } else { Marker::default() },
        });
        relations.push(layout);
        labels.push(label);
        ids.push(format!("c4-rel-{ordinal}"));
    }
    let node_ids = || node_keys.iter().map(Cow::as_ref);
    let hints = placement::previous_order_hints(
        &graph,
        node_ids(),
        group_ids.iter().map(Cow::as_ref),
        execution,
        work,
    )?;
    let card_outset = execution
        .family
        .native_theme()
        .map_or(1.0, |theme| theme.form.stroke_width / 2.0);
    let (edge_shaft_widths, node_outsets) = if fit_width {
        work.charge_adapter(work.checked_add(relation_count, shape_count)?)?;
        let mut shafts = work.try_vec_with_capacity(relation_count)?;
        let mut nodes = work.try_vec_with_capacity(shape_count)?;
        // Native hand-drawn profiles already include their sketch displacement.
        let extra = sketch_clearance - profile.sketch_clearance();
        shafts.resize(relation_count, 2.0 * (stroke_outset + extra));
        nodes.resize(shape_count, [card_outset; 2]);
        (shafts, nodes)
    } else {
        (Vec::new(), Vec::new())
    };
    let input = Placement {
        width: if let Some(max_width) = fit_ink_width {
            WidthPolicy::FitWidth(FitWidthOptions::new(max_width))
        } else {
            WidthPolicy::Natural
        },
        capture_ranks: execution.capture_shoal_frame,
        hints: &hints,
        constraints: Constraints {
            edge_shaft_widths: &edge_shaft_widths,
            fit_width_node_outsets: &node_outsets,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut options = input.options_for(&graph);
    if profile != CardGridGeometryProfile::Classic {
        // Both neighboring shafts can move toward the same gap.
        let painted_gap = (2.0 * stroke_outset + 3.0).max(6.0);
        let track_spacing = 8.0 + profile.sketch_clearance().ceil();
        let track_spacing = track_spacing.max(painted_gap + 2.0 * profile.sketch_clearance());
        options.spacing.edge = track_spacing;
        options.spacing.min_port_pitch = track_spacing;
    }
    let title_clearance = stroke_outset + sketch_clearance;
    let node_clearance = if native.is_some() {
        title_clearance.max(profile.node_clearance(options.spacing.edge))
    } else {
        title_clearance
    };
    let mut measured = project_input(&graph, &input, work)?;
    let row_limit = |value: f64| {
        if value.is_finite() {
            std::num::NonZeroU32::new(value as u32)
        } else {
            None
        }
    };
    let mut rows = if let Some(authored) = authored_rows {
        let card_columns = authored.cards.and_then(row_limit);
        let boundary_columns = authored.boundaries.and_then(row_limit);
        card_grid::CardGridOptions::with_column_limits(
            card_columns.or_else(|| row_limit(C4LayoutConfig::DEFAULT_CARD_COLUMNS)),
            boundary_columns.or_else(|| row_limit(C4LayoutConfig::DEFAULT_BOUNDARY_COLUMNS)),
        )
        .prefer_columns(card_columns.is_some(), boundary_columns.is_some())
        .compact_mixed_scopes(authored.cards.is_none() && authored.boundaries.is_none())
    } else {
        card_grid::CardGridOptions::with_column_limits(
            row_limit(model.layout.c4_shape_in_row),
            row_limit(model.layout.c4_boundary_in_row),
        )
        .prefer_columns(true, true)
    }
    .with_geometry_profile(profile)
    .with_port_span_checks(true);
    let mut fallback: Option<CardGridCandidate> = None;
    let mut rollback = Vec::new();
    let mut grid = card_grid::CardGridSession::new(&mut measured, &options);
    let narrowed = loop {
        let attempt = crate::layout_work::measure_layout_solve!(grid.layout(rows, work));
        let spans = match attempt {
            Ok(CardGridLayout::Placed(candidate)) => {
                break fallback
                    .as_ref()
                    .is_none_or(|wider| candidate.painted_width < wider.painted_width)
                    .then_some(candidate.geometry);
            }
            Ok(CardGridLayout::NeedsPortSpan {
                spans,
                retry,
                wider,
            }) => {
                rows = retry;
                if let Some(wider) = wider
                    && fallback
                        .as_ref()
                        .is_none_or(|old| wider.painted_width < old.painted_width)
                {
                    work.charge_adapter(rollback.len())?;
                    fallback = Some(wider);
                    rollback.clear();
                }
                spans
            }
            Err(LayoutError::Unroutable(_)) if fallback.is_some() => break None,
            Err(error) => return Err(work.map_shoal_error(error)),
        };
        work.charge_adapter(spans.len())?;
        if fallback.is_some() {
            work.try_reserve_vec(&mut rollback, spans.len())?;
        }
        for (id, mut spans) in spans {
            work.charge_adapter(0)?;
            let item = id.0 as usize;
            let shape = &mut shapes[item];
            let profile = &mut profiles[item];
            let old_spans = [profile.port_span(Side::Top), profile.port_span(Side::Left)];
            spans.width = spans.width.max(old_spans[0]);
            spans.height = spans.height.max(old_spans[1]);
            let old_paint = Size {
                width: shape.width,
                height: shape.height,
            };
            let (paint, resized, size, dx) = c4_shape_for_ports(
                super::c4_node_shape(&model.shapes[item]),
                conf.look,
                old_paint,
                node_radius,
                spans,
            );
            let new_spans = [resized.port_span(Side::Top), resized.port_span(Side::Left)];
            if ![paint.width, paint.height, size.width, size.height]
                .into_iter()
                .all(f64::is_finite)
                || new_spans == old_spans
            {
                return Err(work.record_arithmetic_overflow().into());
            }
            let offset = profile
                .anchor_y()
                .zip(resized.anchor_y())
                .map_or((paint.height - shape.height) / 2.0, |(old, new)| new - old);
            let node = &mut graph.nodes[item];
            let resized_node = MeasuredNode {
                size,
                contour: shoal_contour(&resized, size),
                port_span: Some(new_spans[0]),
                perpendicular_port_span: Some(new_spans[1]),
                anchor_y: resized.anchor_y(),
                seq: node.seq,
                parent: node.parent,
            };
            let mut geometry = merman_layout_shoal::NodeSpec::new(size, node.seq);
            geometry.contour = resized_node.contour;
            geometry.port_span = resized_node.port_span;
            geometry.perpendicular_port_span = resized_node.perpendicular_port_span;
            geometry.anchor_y = resized_node.anchor_y;
            grid.resize_node(id, geometry, work)
                .map_err(|error| work.map_shoal_error(error))?;
            if fallback.is_some() {
                rollback.push(CardPortSnapshot {
                    index: item,
                    node: std::mem::replace(node, resized_node),
                    profile: std::mem::replace(profile, resized),
                    paint: old_paint,
                    label_y: shape.label.y,
                    type_y: shape.type_block.y,
                    description_y: shape.descr.as_ref().map(|description| description.y),
                    dx: shape_offsets[item],
                });
            } else {
                *node = resized_node;
                *profile = resized;
            }
            shape.label.y += offset;
            shape.type_block.y += offset;
            if let Some(description) = &mut shape.descr {
                description.y += offset;
            }
            (shape.width, shape.height) = (paint.width, paint.height);
            shape_offsets[item] = dx;
        }
    };
    let geometry = if let Some(narrowed) = narrowed {
        narrowed
    } else {
        work.charge_adapter(rollback.len())?;
        for previous in rollback.into_iter().rev() {
            let item = previous.index;
            let shape = &mut shapes[item];
            shape.width = previous.paint.width;
            shape.height = previous.paint.height;
            shape.label.y = previous.label_y;
            shape.type_block.y = previous.type_y;
            if let Some((description, y)) = shape.descr.as_mut().zip(previous.description_y) {
                description.y = y;
            }
            graph.nodes[item] = previous.node;
            profiles[item] = previous.profile;
            shape_offsets[item] = previous.dx;
        }
        fallback.expect("a wider layout was retained").geometry
    };
    // Captions without a grid seat remain in `labels` for the painted-shaft search.
    work.charge_adapter(graph.edges.len())?;
    for ((edge, original), route) in graph
        .edges
        .iter_mut()
        .zip(&measured.edges)
        .zip(&geometry.edges)
    {
        edge.label = route.label_center.and(original.label);
    }
    let mut solved = project_output(&graph, geometry, work)?;
    let routes = CanonicalRoutes::from_solved(
        &graph,
        &solved,
        &profiles,
        |id| {
            cluster_theme
                .boundary_tokens(group_records[id as usize])
                .and_then(|(_, _, radius)| radius.parse().ok())
                .unwrap_or(0.0)
        },
        ids.iter().map(String::as_str),
        CaptionClearance::Cutout,
        work,
    )?;

    let mut bounds = Bounds {
        min_x: 0.0,
        min_y: 0.0,
        max_x: solved.bounds.width,
        max_y: solved.bounds.height,
    };
    work.charge_adapter(work.checked_add(solved.nodes.len(), solved.groups.len())?)?;
    let mut rectangles = solved
        .nodes
        .iter()
        .copied()
        .chain(solved.groups.iter().map(|group| group.rect))
        .peekable();
    if fit_width && let Some(&first) = rectangles.peek() {
        bounds = rect_ink(first);
    }
    for rect in rectangles {
        include_ink(&mut bounds, &rect_ink(rect), card_outset);
    }
    let mut painted_routes = work.try_vec_with_capacity(relation_count)?;
    let check_labels = labels.iter().any(Option::is_some);
    let check_titles = solved.groups.iter().any(|group| group.title.is_some());
    let check_placement = check_labels || check_titles;
    // The SVG surface stack can sample even an unlabeled shaft.
    let record_shafts = check_placement || authored_background;
    let mut shafts = if record_shafts {
        work.charge_adapter(relation_count)?;
        work.try_vec_with_capacity(relation_count)?
    } else {
        Vec::new()
    };
    let mut paint_scratch = CanonicalPaintScratch::default();
    for ((id, edge), label) in ids.iter().zip(&solved.edges).zip(&labels) {
        work.charge_adapter(edge.points.len())?;
        if record_shafts && sketch.is_none() {
            paint_scratch.route.record_segments();
        }
        let (painted, rough_centerline, rough) = work.with_direct_meter(|meter| {
            let painted = routes.paint_points_with_clearance(
                id,
                edge.points.iter().map(|p| (p.x, p.y)),
                Vec2::ZERO,
                (title_clearance, node_clearance),
                paint_style,
                meter,
                &mut paint_scratch,
            )?;
            #[cfg(feature = "rough-svg")]
            let mut painted = painted;
            #[cfg(feature = "rough-svg")]
            let mut rough_centerline = None;
            #[cfg(not(feature = "rough-svg"))]
            let rough_centerline = None;
            let rough = if let Some(randomness) = &sketch {
                #[cfg(not(feature = "rough-svg"))]
                {
                    let _ = randomness;
                    return Err(crate::family::missing_rough_svg("c4"));
                }
                #[cfg(feature = "rough-svg")]
                {
                    let randomness = element_randomness(randomness, "c4.relation", id);
                    let (d, geometry) = constrained_rough_edge_in_corridor(
                        &painted.path.d,
                        painted.markers,
                        meter,
                        &randomness,
                        sketch_clearance,
                    )?;
                    let ink = geometry.bounding_box();
                    rough_centerline = Some(std::mem::replace(&mut painted.path.d, d));
                    painted.path.bounds = Bounds {
                        min_x: ink.x0,
                        min_y: ink.y0,
                        max_x: ink.x1,
                        max_y: ink.y1,
                    };
                    Some(geometry)
                }
            } else {
                None
            };
            Ok((painted, rough_centerline, rough))
        })?;
        let markers = marker_ink(&painted, marker_glyph, marker_casing);
        if record_shafts {
            shafts.push(labels::prepare_shaft(
                &painted,
                paint_scratch.route.segments(),
                rough.as_ref(),
                &markers,
                work,
            )?);
        }
        let [start, .., end] = painted.data_points.as_slice() else {
            return Err(invalid("c4: missing canonical relation contacts"));
        };
        include_ink(&mut bounds, &painted.path.bounds, stroke_outset);
        for marker in markers.into_iter().flatten() {
            include_ink(&mut bounds, &marker, 0.0);
        }
        let seated = label.is_none() || edge.label.is_some();
        let placed_label = label.as_ref().map(|prep| {
            let center = edge.label.as_ref().map_or_else(
                || kurbo::Point::new(start.x.midpoint(end.x), start.y.midpoint(end.y)),
                |label| kurbo::Point::new(label.x, label.y),
            );
            prep.place(center)
        });
        painted_routes.push(PaintedRelation {
            shaft: painted,
            rough_centerline,
            label: placed_label,
            seated,
        });
    }
    if check_placement {
        let shaft_index = labels::ShaftIndex::new(&shafts, stroke_outset, work)?;
        work.charge_adapter(solved.groups.len())?;
        for group in &mut solved.groups {
            let Some(title) = &mut group.title else {
                continue;
            };
            let center = group.rect.center().x;
            let inset = (title.y - title.height / 2.0 - group.rect.y).max(0.0);
            let left = (group.rect.x + inset + title.width / 2.0).min(center);
            let right = center + (center - left);
            // Preserve a clear center or the side preferred by the port planner in a tie.
            let sides = if title.x > center {
                [right, left]
            } else {
                [left, right]
            };
            let candidates = [center, sides[0], sides[1]]
                .map(|x| kurbo::Rect::from_center_size((x, title.y), (title.width, title.height)));
            (title.x, group.title_struck) = shaft_index.title_position(candidates, work)?;
        }
        if check_labels {
            let wall_count = work.checked_mul(solved.groups.len(), 5)?;
            let obstacle_count = work.checked_add(solved.nodes.len(), wall_count)?;
            work.charge_adapter(obstacle_count)?;
            let mut obstacles = work.try_vec_with_capacity(obstacle_count)?;
            obstacles.extend(solved.nodes.iter().map(|node| {
                let ink =
                    kurbo::Rect::new(node.x, node.y, node.x + node.width, node.y + node.height)
                        .inflate(card_outset, card_outset);
                bounds.max_y = bounds.max_y.max(ink.y1);
                ink
            }));
            obstacles.extend(
                solved
                    .groups
                    .iter()
                    .filter_map(|group| group.title.as_ref())
                    .map(|title| {
                        kurbo::Rect::from_center_size(
                            (title.x, title.y),
                            (title.width, title.height),
                        )
                    }),
            );
            let frame_outset = card_outset + conf.look.hand_drawn_outset();
            obstacles.extend(
                solved
                    .groups
                    .iter()
                    .zip(&group_records)
                    .filter(|&(_, &record)| record != root)
                    .flat_map(|(group, _)| frame_walls(group.rect, frame_outset)),
            );
            let horizontal = fit_ink_width.map(|width| {
                let center = bounds.min_x.midpoint(bounds.max_x);
                let half = width.max(bounds.max_x - bounds.min_x) / 2.0;
                [center - half, center + half]
            });
            let scene_height = if native.is_some() {
                // Solved bounds can already include a speculative caption position.
                // Only visible cards, frames, and shafts define the available seat height.
                work.charge_adapter(work.checked_add(obstacles.len(), shafts.len())?)?;
                let [top, bottom] = obstacles
                    .iter()
                    .copied()
                    .chain(shafts.iter().map(|shaft| shaft.bounds))
                    .fold([f64::INFINITY, f64::NEG_INFINITY], |[top, bottom], r| {
                        [top.min(r.y0), bottom.max(r.y1)]
                    });
                (bottom - top).max(0.0)
            } else {
                f64::INFINITY
            };
            if labels::reseat(
                &mut painted_routes,
                &shaft_index,
                obstacles,
                (horizontal, scene_height),
                profile,
                work,
            )? {
                labels::place_exterior(
                    &mut painted_routes,
                    &relations,
                    &bounds,
                    horizontal,
                    (typography, &conf, measurer),
                    work,
                )?;
            }
        }
    }
    let mut placement = placement::placement_for_solved(
        &graph,
        &solved,
        node_ids(),
        group_ids.iter().map(Cow::as_ref),
        execution,
        work,
    )?;

    for ((shape, rect), dx) in shapes.iter_mut().zip(&solved.nodes).zip(shape_offsets) {
        let center = rect.center();
        shape.x = center.x - shape.width / 2.0 - dx;
        shape.y = center.y - shape.height / 2.0;
    }
    let mut boundary_titles = work.try_vec_with_capacity(boundary_count)?;
    for ((boundary, title_y), group) in boundaries.iter_mut().zip(title_centers).zip(group_indices)
    {
        let group = group.map(|id| &solved.groups[id as usize]);
        let rect = group.map_or(
            Rect {
                width: solved.bounds.width,
                height: solved.bounds.height,
                ..Default::default()
            },
            |group| group.rect,
        );
        boundary.x = rect.x;
        boundary.y = rect.y;
        boundary.width = rect.width;
        boundary.height = rect.height;
        let title = group.and_then(|group| {
            group
                .title
                .as_ref()
                .map(|title| (title, group.title_struck))
        });
        boundary_titles.push(title.map(|(title, struck)| C4RoutedBoundaryTitle {
            bounds: kurbo::Rect::from_center_size((title.x, title.y), (title.width, title.height)),
            struck,
        }));
        if let Some(((title, _), original)) = title.zip(title_y) {
            let dy = title.y - rect.y - original;
            boundary.label.y += dy;
            for section in [&mut boundary.ty, &mut boundary.descr]
                .into_iter()
                .flatten()
            {
                section.y += dy;
            }
        }
    }

    let mut geometry = work.try_vec_with_capacity(relation_count)?;
    let mut rough_centerlines = sketch
        .as_ref()
        .map(|_| work.try_vec_with_capacity(relation_count))
        .transpose()?;
    work.charge_adapter(relation_count)?;
    for ((rel, id), route) in relations.iter_mut().zip(ids).zip(painted_routes) {
        let [start, .., end] = route.shaft.data_points.as_slice() else {
            return Err(invalid("c4: missing canonical relation contacts"));
        };
        rel.start_point = start.clone();
        rel.end_point = end.clone();
        if let Some(label) = &route.label {
            let ink = label.ink;
            bounds.min_x = bounds.min_x.min(ink.x0);
            bounds.min_y = bounds.min_y.min(ink.y0);
            bounds.max_x = bounds.max_x.max(ink.x1);
            bounds.max_y = bounds.max_y.max(ink.y1);
        }
        // SVG selects the shafts that cross each final caption rectangle.
        let (label_origin, label_reference, shaft_cutout) =
            route.label.map_or((None, None, None), |label| {
                (Some(label.origin), label.reference, Some(label.cutout))
            });
        geometry.push(C4RoutedRelation {
            id,
            path: route.shaft.path.d,
            points: route.shaft.data_points,
            label_origin,
            label_reference,
            shaft_cutout,
        });
        if let Some(centerlines) = &mut rough_centerlines {
            centerlines.push(route.rough_centerline);
        }
    }
    let ink_width = bounds.max_x - bounds.min_x;
    let ink_height = bounds.max_y - bounds.min_y;
    if placement.adaptation.is_some() {
        placement.adaptation = Some(LayoutAdaptationObservation::fit_width(
            execution.container_width,
            ink_width.max(1.0) + 2.0 * conf.viewport_x_outset(canvas_padding),
        ));
    }
    let layout = C4DiagramLayout::from_routed(
        model,
        &conf,
        bounds,
        crate::geom::Size::new(ink_width, ink_height),
        crate::geom::Size::new(execution.container_width, execution.container_height),
        execution.screen_available_width,
        boundaries,
        shapes,
        relations,
    );
    Ok((
        layout,
        C4ShoalGeometry {
            placement,
            shafts,
            rough_centerlines: rough_centerlines.unwrap_or_default(),
            viewport_padding: native.map(|_| conf.viewport_padding()),
            canvas_background,
            routed: C4RoutedGeometry {
                boundary_titles,
                relations: geometry,
            },
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DiagramFamilyId;
    use crate::environment::RenderEnvironment;
    use crate::family::FamilyExecutionView;
    use crate::layout_backend::GraphLayoutBackend;
    use crate::model::LayoutPoint;
    use kurbo::{BezPath, ParamCurve, ParamCurveNearest};
    use merman_core::{MermaidEngine, ParseOptions};
    use merman_model::presentation::RenderSemanticModel;
    use merman_render_graph::c4::measure_c4_relation_label;

    #[test]
    #[cfg(feature = "parity-svg")]
    fn classic_c4_single_card_boundary_retains_its_viewport() {
        let source = "---\nconfig:\n  layout: shoal\n  theme: default\n---\nC4Context\n\
                      System_Boundary(b, \"Boundary\") {\nSystem(a, \"Card\")\n}\n";
        let parsed = MermaidEngine::new()
            .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
            .unwrap()
            .unwrap();
        let session = RenderEnvironment::deterministic().begin_session().unwrap();
        let options = crate::LayoutOptions::headless_svg_defaults();
        let artifact = crate::family::prepare(parsed.presentation(), &options, session).unwrap();
        let layout: C4DiagramLayout =
            serde_json::from_value(artifact.layout_json().unwrap()["layout"]["C4Diagram"].clone())
                .unwrap();
        assert_eq!(layout.shapes[0].width, 216.0);
        assert_eq!(
            layout
                .boundaries
                .iter()
                .find(|b| b.alias == "b")
                .unwrap()
                .width,
            272.0
        );
        let svg = artifact
            .render_svg(&Default::default(), &Default::default())
            .unwrap();
        let doc = roxmltree::Document::parse(svg.svg()).unwrap();
        let viewport = doc.root_element().attribute("viewBox").unwrap();
        // Natural bounds include the 1px card/boundary stroke outset outside the layout box.
        let expected = [-51.0, -11.0, 374.0, 228.5611111104];
        assert_eq!(viewport.split_whitespace().count(), expected.len());
        for (value, expected) in viewport.split_whitespace().zip(expected) {
            assert!(
                (value.parse::<f64>().unwrap() - expected).abs() < 1e-8,
                "{viewport}"
            );
        }
    }

    #[test]
    #[cfg(feature = "parity-svg")]
    fn classic_c4_64_cards_stay_within_the_layout_work_ceiling() {
        let source =
            include_str!("../../../../fixtures/_verification/shoal-stress/mmd/c4_8b_64c.mmd");
        let parsed = MermaidEngine::new()
            .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
            .unwrap()
            .unwrap();
        let session = RenderEnvironment::deterministic()
            .with_resource_policy(crate::RenderResourcePolicy::constrained())
            .begin_session()
            .unwrap();
        let options = crate::LayoutOptions::headless_svg_defaults();
        let artifact = crate::family::prepare(parsed.presentation(), &options, session).unwrap();
        let svg = artifact
            .render_svg(&Default::default(), &Default::default())
            .unwrap();
        let (_, report) = svg.into_completion().into_output_and_report();
        let units = report.session_report().layout_work_units();
        // Matches the constrained layout ceiling including metered Clearance BVH paint queries.
        assert!(
            units <= 125_000,
            "64-card C4 used {units} layout work units"
        );
    }

    #[test]
    #[cfg(feature = "parity-svg")]
    fn c4_stress_routes_keep_parallel_tracks_and_unrelated_nodes_clear() {
        // These pairs exercise an internal border bypass, a sketched border bypass,
        // and two densely spaced sketched routes around an unequal boundary.
        let cases: &[(&str, &str, [usize; 2])] = &[
            (
                "S42",
                include_str!(concat!(
                    "../../../../fixtures/_verification/shoal-stress/mmd/",
                    "S42_fitwidth_480_c4_mesh.mmd"
                )),
                [4, 8],
            ),
            #[cfg(feature = "rough-svg")]
            (
                "S57",
                include_str!(concat!(
                    "../../../../fixtures/_verification/shoal-stress/mmd/",
                    "S57_c4_mixed_top_and_bounds_row4_handdrawn.mmd"
                )),
                [4, 8],
            ),
            #[cfg(feature = "rough-svg")]
            (
                "S74",
                include_str!(concat!(
                    "../../../../fixtures/_verification/shoal-stress/mmd/",
                    "S74_c4_unequal_boundary_skip_8unlabeled_handdrawn.mmd"
                )),
                [5, 6],
            ),
        ];
        let theme = crate::theme::ThemeCompiler::new()
            .compile_preset(crate::theme::BuiltinPreset::Studio, None)
            .unwrap();
        for &(case, source, [first, second]) in cases {
            let parsed = MermaidEngine::new()
                .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
                .unwrap()
                .unwrap()
                .into_presentation();
            let RenderSemanticModel::C4(model) = parsed.model() else {
                panic!("expected C4 presentation");
            };
            let config = &parsed.metadata().effective_config;
            let session = RenderEnvironment::deterministic()
                .begin_session_with_native_theme(crate::theme::NativeTheme::new(theme.clone()))
                .unwrap();
            let mut options = crate::LayoutOptions::headless_svg_defaults();
            if case == "S42" {
                options = options
                    .with_adaptation(LayoutAdaptation::FitWidth)
                    .with_container_size(480.0, 600.0);
            }
            let family = FamilyExecutionView::for_test(
                &session,
                DiagramFamilyId::C4,
                GraphLayoutBackend::Shoal,
            );
            let execution = LayoutExecution::new(&options, family, Some(config));
            let typography = C4TypographyThemePlan::resolve(family.native_theme(), config, model);
            let cluster_theme = C4ClusterThemePlan::resolve(
                family.native_theme(),
                model,
                config,
                true,
                execution.work_meter_ref(),
            )
            .unwrap();
            let (layout, geometry) = layout_c4_shoal(
                model,
                parsed.render_context().c4_row_preferences(),
                config.as_value(),
                &typography,
                &cluster_theme,
                &execution,
            )
            .unwrap_or_else(|error| panic!("{case}: {error}"));
            let routes = &geometry.routed.relations;
            let runs = |route: &C4RoutedRelation| {
                let mut runs: Vec<(usize, f64, f64, f64)> = Vec::new();
                for pair in route.points.windows(2) {
                    let (a, b) = (&pair[0], &pair[1]);
                    let (axis, fixed, start, end) = if a.y == b.y && a.x != b.x {
                        (0, a.y, a.x, b.x)
                    } else if a.x == b.x && a.y != b.y {
                        (1, a.x, a.y, b.y)
                    } else {
                        continue;
                    };
                    if let Some((dir, at, lo, hi)) = runs.last_mut()
                        && (*dir, *at) == (axis, fixed)
                        && (*hi == start || *lo == start)
                    {
                        (*lo, *hi) = (lo.min(end), hi.max(end));
                    } else {
                        runs.push((axis, fixed, start.min(end), start.max(end)));
                    }
                }
                runs
            };
            let other = runs(&routes[second]);
            for (axis, across, start, end) in runs(&routes[first]) {
                for &(direction, fixed, lo, hi) in &other {
                    if axis == direction && end.min(hi) - start.max(lo) >= 12.0 {
                        assert!(
                            (across - fixed).abs() >= 6.0,
                            "{case}: {first} and {second}"
                        );
                    }
                }
            }
            if case == "S74" {
                let node = layout
                    .shapes
                    .iter()
                    .find(|node| node.alias == "c2")
                    .unwrap();
                let path = BezPath::from_svg(&routes[second].path).unwrap();
                for segment in path.segments() {
                    for step in 0..=64 {
                        let point = segment.eval(f64::from(step) / 64.0);
                        let dx = (node.x - point.x)
                            .max(point.x - node.x - node.width)
                            .max(0.0);
                        let dy = (node.y - point.y)
                            .max(point.y - node.y - node.height)
                            .max(0.0);
                        assert!(dx.hypot(dy) >= 4.0, "{case}: {second} at {point:?} near c2");
                    }
                }
            }
        }
    }

    #[test]
    #[cfg(all(feature = "parity-svg", feature = "rough-svg"))]
    fn c4_classic_hand_drawn_and_native_sketch_keep_shafts_in_their_corridors() {
        let source = r#"---
config:
  layout: shoal
  look: LOOK
  handDrawnSeed: 7
  c4:
    c4ShapeMargin: 5000
---
C4Context
UpdateLayoutConfig($c4ShapeInRow="2")
System(a, "A")
System(b, "B")
Rel(a, b, "")
"#;
        let theme = crate::theme::ThemeCompiler::new()
            .compile_json(
                br#"{"schema_version":2,"extends":"studio","form":{"edge_style":"sketch"}}"#,
                None,
            )
            .unwrap();
        for (look, native) in [("handDrawn", false), ("classic", true)] {
            let source = source.replace("LOOK", look);
            let parsed = MermaidEngine::new()
                .parse_diagram_for_render_model_sync(&source, ParseOptions::strict())
                .unwrap()
                .unwrap();
            let environment = RenderEnvironment::deterministic();
            let session = if native {
                environment
                    .begin_session_with_native_theme(crate::theme::NativeTheme::new(theme.clone()))
            } else {
                environment.begin_session()
            }
            .unwrap();
            let options = crate::LayoutOptions::headless_svg_defaults();
            let rendered = crate::family::prepare(parsed.presentation(), &options, session)
                .unwrap()
                .render_svg(&Default::default(), &Default::default())
                .unwrap();
            let doc = roxmltree::Document::parse(rendered.svg()).unwrap();
            let shaft = doc
                .descendants()
                .find(|node| node.attribute("data-et") == Some("edge"))
                .unwrap();
            let center = BezPath::from_svg(shaft.attribute("data-merman-centerline").unwrap())
                .unwrap()
                .bounding_box();
            assert!(
                center.width() > 4000.0 && center.height() < 1e-7,
                "{look}: {center:?}"
            );
            let sketch = BezPath::from_svg(shaft.attribute("d").unwrap()).unwrap();
            assert!(
                sketch
                    .segments()
                    .any(|seg| matches!(seg, kurbo::PathSeg::Cubic(_)))
            );
            let ink = sketch.bounding_box();
            assert!(
                ink.y0 >= center.y0 - 1.5 && ink.y1 <= center.y1 + 1.5,
                "{look}: {center:?} versus {ink:?}"
            );
        }
    }

    #[test]
    #[cfg(feature = "parity-svg")]
    fn c4_shoal_fit_width_uses_the_emitted_canvas_padding_and_preserves_authored_margins() {
        let theme = crate::theme::ThemeCompiler::new()
            .compile_preset(crate::theme::BuiltinPreset::Studio, None)
            .unwrap();
        let width = 560.0;
        let options = crate::LayoutOptions::headless_svg_defaults()
            .with_adaptation(LayoutAdaptation::FitWidth)
            .with_container_size(width, 600.0);
        for (native, margins, [pad_x, pad_y], fits_two_columns) in [
            (true, "", [16.0, 16.0], true),
            (true, ", diagramMarginX: 40", [40.0, 16.0], false),
            (true, ", diagramMarginY: 6", [16.0, 6.0], true),
            (false, "", [50.0, 10.0], false),
        ] {
            let source = format!(
                "---\nconfig:\n  layout: shoal\n  c4: {{width: 216, c4ShapeMargin: 62{margins}}}\n---\n\
                 C4Context\nSystem(a, \"First\")\nSystem(b, \"Second\")\n\
                 UpdateLayoutConfig($c4ShapeInRow=\"2\")\n"
            );
            let parsed = MermaidEngine::new()
                .parse_diagram_for_render_model_sync(&source, ParseOptions::strict())
                .unwrap()
                .unwrap();
            let environment = RenderEnvironment::deterministic();
            let session = if native {
                environment
                    .begin_session_with_native_theme(crate::theme::NativeTheme::new(theme.clone()))
            } else {
                environment.begin_session()
            }
            .unwrap();
            let artifact =
                crate::family::prepare(parsed.presentation(), &options, session).unwrap();
            let json = artifact.layout_json().unwrap();
            let layout: C4DiagramLayout =
                serde_json::from_value(json["layout"]["C4Diagram"].clone()).unwrap();
            let svg = artifact
                .render_svg(&Default::default(), &Default::default())
                .unwrap();
            let doc = roxmltree::Document::parse(svg.svg()).unwrap();
            let viewport = doc.root_element().attribute("viewBox").unwrap();
            let [x, y, w, h]: [f64; 4] = viewport
                .split_whitespace()
                .map(|v| v.parse().unwrap())
                .collect::<Vec<_>>()
                .try_into()
                .unwrap();
            let bounds = layout.bounds.unwrap();
            assert!(w <= width);
            for (actual, expected) in [
                (x, bounds.min_x - pad_x),
                (y, bounds.min_y - pad_y),
                (w, layout.width),
                (h, layout.height),
            ] {
                assert!(
                    (actual - expected).abs() < 1e-7,
                    "{native} {margins}: {actual} vs {expected}"
                );
            }
            let [first, second] = layout.shapes.as_slice() else {
                panic!("expected two C4 cards");
            };
            assert_eq!(first.y == second.y, fits_two_columns, "{native} {margins}");
            if fits_two_columns {
                assert!((second.x - first.x - first.width - 62.0).abs() < 1e-7);
            }
        }
    }

    #[test]
    fn exterior_c4_marker_wings_expand_the_layout_beyond_the_shaft() {
        let xy = |x, y| LayoutPoint { x, y };
        let mut bounds = Bounds::from_points([(10.0, 0.0), (90.0, 0.0)]).unwrap();
        let edge = CanonicalPaintedEdge {
            path: crate::graph_layout::route_paint::PaintedRoute {
                d: "M11 0 L89 0".into(),
                bounds: bounds.clone(),
            },
            marker_points: [xy(11.0, 0.0), xy(21.0, 0.0), xy(79.0, 0.0), xy(89.0, 0.0)],
            data_points: vec![xy(10.0, 0.0), xy(90.0, 0.0)],
            markers: (MARKER, MARKER),
        };
        for marker in marker_ink(&edge, None, None).into_iter().flatten() {
            include_ink(&mut bounds, &marker, 0.0);
        }
        assert_eq!(bounds.min_y, -MARKER.width / 2.0);
        assert_eq!(bounds.max_y, MARKER.width / 2.0);
    }

    #[test]
    fn c4_shoal_crossing_caption_avoids_foreign_shafts_and_keeps_its_owner() {
        let source = r#"---
config:
  layout: shoal
  htmlLabels: false
---
C4Context
  title Overlapping Multi-Cutout Shaft Stress
  UpdateLayoutConfig($c4ShapeInRow="3")
  System(a, "Left Top", "Source")
  System(b, "Mid Top", "Relay")
  System(c, "Right Top", "Target")
  System(d, "Left Bot", "Peer 1")
  System(e, "Mid Bot", "Peer 2")
  System(f, "Right Bot", "Peer 3")
  Rel(a, c, "Long top span edge across center", "HTTPS")
  Rel(a, f, "Long cross diagonal alpha alpha alpha", "gRPC")
  Rel(c, d, "Long cross diagonal beta beta beta", "gRPC")
  Rel(b, e, "Center vertical edge with wide caption text", "SQL")
  Rel(a, e, "Offset crossover one with wide caption", "REST")
  Rel(c, e, "Offset crossover two with wide caption", "REST")
  Rel(d, f, "Bottom span edge across center", "Kafka")
  UpdateRelStyle(a, f, $offsetX="-10", $offsetY="-5")
  UpdateRelStyle(c, d, $offsetX="10", $offsetY="5")
"#;
        let parsed = MermaidEngine::new()
            .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
            .unwrap()
            .unwrap()
            .into_presentation();
        let RenderSemanticModel::C4(model) = parsed.model() else {
            panic!("expected C4 presentation");
        };
        let config = &parsed.metadata().effective_config;
        let theme = crate::theme::ThemeCompiler::new()
            .compile_preset(
                crate::theme::BuiltinPreset::Studio,
                Some(crate::theme::Appearance::Dark),
            )
            .unwrap();
        let session = RenderEnvironment::deterministic()
            .with_resource_policy(crate::resources::RenderResourcePolicy::constrained())
            .begin_session_with_native_theme(crate::theme::NativeTheme::new(theme))
            .unwrap();
        let options = crate::LayoutOptions::headless_svg_defaults();
        let family =
            FamilyExecutionView::for_test(&session, DiagramFamilyId::C4, GraphLayoutBackend::Shoal);
        let execution = LayoutExecution::new(&options, family, Some(config));
        let typography = C4TypographyThemePlan::resolve(family.native_theme(), config, model);
        let cluster_theme = C4ClusterThemePlan::resolve(
            family.native_theme(),
            model,
            config,
            true,
            execution.work_meter_ref(),
        )
        .unwrap();
        let (mut layout, geometry) = layout_c4_shoal(
            model,
            parsed.render_context().c4_row_preferences(),
            config.as_value(),
            &typography,
            &cluster_theme,
            &execution,
        )
        .unwrap();
        let routes = &geometry.routed.relations;
        let settings = C4ConfigView::new(config.as_value()).layout_settings();
        let measure = C4Measurement {
            typography: &typography,
            conf: &settings,
            measurer: execution.text_measurer(),
            work: execution.work_meter_ref(),
        };
        let stroke_outset = typography
            .native_style()
            .unwrap()
            .routed_shaft_outline_width()
            / 2.0;
        assert_eq!(geometry.shafts.len(), routes.len());
        let paths: Vec<_> = routes
            .iter()
            .zip(&geometry.shafts)
            .map(|(route, shaft)| {
                let path = BezPath::from_svg(&route.path).unwrap();
                assert_eq!(
                    path.segments().count(),
                    shaft.segments.len(),
                    "{}",
                    route.id
                );
                for (svg, recorded) in path.segments().zip(&shaft.segments) {
                    for t in [0.0, 0.25, 0.5, 0.75, 1.0] {
                        assert!(
                            (svg.eval(t) - recorded.path.eval(t)).hypot() < 1e-9,
                            "{}",
                            route.id
                        );
                    }
                }
                path
            })
            .collect();
        for (owner, (route, relation)) in routes.iter().zip(&mut layout.rels).enumerate() {
            let origin = route.label_origin.as_ref().unwrap();
            let (ink, _) = measure_c4_relation_label(relation, &measure, false)
                .unwrap()
                .unwrap();
            let ink = typography.routed_caption_footprint(ink) + Vec2::new(origin.x, origin.y);
            let guard = ink.inflate(stroke_outset, stroke_outset);
            for card in &layout.shapes {
                let card_ink =
                    kurbo::Rect::from_origin_size((card.x, card.y), (card.width, card.height));
                assert_eq!(
                    ink.intersect(card_ink).area(),
                    0.0,
                    "{} overlaps {}",
                    route.id,
                    card.alias
                );
            }
            let center = ink.center();
            let distance = |path: &BezPath| {
                path.segments()
                    .map(|segment| segment.nearest(center, 1e-3).distance_sq)
                    .fold(f64::INFINITY, f64::min)
            };
            for (other, shaft) in paths
                .iter()
                .enumerate()
                .filter(|(other, _)| *other != owner)
            {
                assert!(
                    !shaft.segments().any(|segment| {
                        guard.contains(segment.start())
                            || guard.contains(segment.end())
                            || guard.path_segments(0.0).any(|side| {
                                let kurbo::PathSeg::Line(side) = side else {
                                    unreachable!()
                                };
                                !segment.intersect_line(side).is_empty()
                            })
                    }),
                    "caption {} is crossed by {}",
                    route.id,
                    routes[other].id,
                );
                assert!(
                    distance(&paths[owner]) < distance(shaft),
                    "caption {} is nearer foreign shaft {}",
                    route.id,
                    routes[other].id
                );
            }
        }
    }

    fn assert_simple_orthogonal_shaft(id: &str, path: &BezPath) {
        let legs: Vec<_> = path
            .segments()
            .filter_map(|segment| {
                let kurbo::PathSeg::Line(line) = segment else {
                    panic!("{id} has a non-linear shaft");
                };
                assert!(line.p0.x == line.p1.x || line.p0.y == line.p1.y, "{id}");
                (line.p0 != line.p1).then(|| line.bounding_box())
            })
            .collect();
        for (i, leg) in legs.iter().enumerate() {
            for (j, previous) in legs[..i].iter().enumerate() {
                let dx = leg.x1.min(previous.x1) - leg.x0.max(previous.x0);
                let dy = leg.y1.min(previous.y1) - leg.y0.max(previous.y0);
                let overlaps = dx >= 0.0 && dy >= 0.0 && (dx > 0.0 || dy > 0.0);
                let touches = dx >= 0.0 && dy >= 0.0;
                assert!(
                    !overlaps && (i == j + 1 || !touches),
                    "{id} intersects itself at shaft legs {j} and {i}"
                );
            }
        }
    }

    #[test]
    fn c4_shoal_reserves_caption_corridors_in_dense_boundaries() {
        use std::fmt::Write;

        for (boundaries, cards) in [(5, 6), (8, 8)] {
            let mut source = String::from(
                "---\nconfig:\n  layout: shoal\n---\nC4Container\n\
                 Person(user1, \"Customer\", \"Web user\")\n\
                 Person(admin1, \"Operator\", \"Ops admin\")\n",
            );
            for b in 0..boundaries {
                writeln!(source, "Boundary(b{b}, \"Domain {b}\") {{").unwrap();
                for k in 0..cards {
                    writeln!(source, "  Container(c_{b}_{k}, \"Service {b}.{k}\", \"Rust\", \"Handles flow {b}.{k}\")").unwrap();
                }
                source.push_str("}\n");
            }
            source.push_str(
                "Rel(user1, c_0_0, \"Uses\", \"HTTPS\")\n\
                 Rel(admin1, c_0_1, \"Monitors\", \"gRPC\")\n",
            );
            for b in 0..boundaries {
                for k in 0..cards {
                    if k + 1 < cards {
                        writeln!(
                            source,
                            "Rel(c_{b}_{k}, c_{b}_{}, \"Calls\", \"gRPC\")",
                            k + 1
                        )
                        .unwrap();
                    }
                    if b + 1 < boundaries && k % 2 == 0 {
                        writeln!(
                            source,
                            "Rel(c_{b}_{k}, c_{}_{k}, \"Publishes\", \"Kafka\")",
                            b + 1
                        )
                        .unwrap();
                    }
                }
            }
            let parsed = MermaidEngine::new()
                .parse_diagram_for_render_model_sync(&source, ParseOptions::strict())
                .unwrap()
                .unwrap()
                .into_presentation();
            let RenderSemanticModel::C4(model) = parsed.model() else {
                panic!("expected C4 presentation");
            };
            let config = &parsed.metadata().effective_config;
            let session = RenderEnvironment::deterministic()
                .with_resource_policy(crate::resources::RenderResourcePolicy::constrained())
                .begin_session()
                .unwrap();
            let options = crate::LayoutOptions::headless_svg_defaults();
            let family = FamilyExecutionView::for_test(
                &session,
                DiagramFamilyId::C4,
                GraphLayoutBackend::Shoal,
            );
            let execution = LayoutExecution::new(&options, family, Some(config));
            let typography = C4TypographyThemePlan::resolve(None, config, model);
            let cluster_theme =
                C4ClusterThemePlan::resolve(None, model, config, true, execution.work_meter_ref())
                    .unwrap();
            let (mut layout, geometry) = layout_c4_shoal(
                model,
                parsed.render_context().c4_row_preferences(),
                config.as_value(),
                &typography,
                &cluster_theme,
                &execution,
            )
            .unwrap();
            if (boundaries, cards) == (8, 8) {
                let units = execution.work_meter_ref().used();
                assert!(
                    units <= 122_000,
                    "64-card C4 used {units} layout work units"
                );
            }
            let routes = &geometry.routed.relations;
            assert_eq!(
                routes.len(),
                2 + boundaries * (cards - 1) + (boundaries - 1) * (cards / 2)
            );
            let paths: Vec<_> = routes
                .iter()
                .map(|route| {
                    let path = BezPath::from_svg(&route.path).unwrap();
                    assert_simple_orthogonal_shaft(&route.id, &path);
                    path
                })
                .collect();
            let settings = C4ConfigView::new(config.as_value()).layout_settings();
            // Verify caption ink with a fresh meter after the constrained layout has completed.
            let verification_work = crate::resources::OperationWorkMeter::new(
                crate::resources::RenderResourcePolicy::constrained(),
            );
            let measure = C4Measurement {
                typography: &typography,
                conf: &settings,
                measurer: execution.text_measurer(),
                work: &verification_work,
            };
            for (idx, (route, relation)) in routes.iter().zip(&mut layout.rels).enumerate() {
                assert!(route.label_reference.is_none(), "{} is exterior", route.id);
                let origin = route.label_origin.as_ref().unwrap();
                let (ink, _) = measure_c4_relation_label(relation, &measure, false)
                    .unwrap()
                    .unwrap();
                let center = ink.center() + Vec2::new(origin.x, origin.y);
                let clearance = merman_render_graph::c4::SHAFT_CLEARANCE;
                for displaced in [
                    center,
                    center + (0.0, clearance),
                    center - (0.0, clearance),
                    center + (clearance, 0.0),
                    center - (clearance, 0.0),
                ] {
                    let distance = |path: &BezPath| {
                        path.segments()
                            .map(|segment| segment.nearest(displaced, 1e-3).distance_sq)
                            .fold(f64::INFINITY, f64::min)
                    };
                    let own = distance(&paths[idx]);
                    assert!(own.is_finite());
                    for (other, shaft) in
                        paths.iter().enumerate().filter(|(other, _)| *other != idx)
                    {
                        let foreign = distance(shaft);
                        assert!(
                            own < foreign,
                            "{boundaries}×{cards} caption {} at {displaced:?} is {:.2}px from its shaft and {:.2}px from shaft {other}",
                            route.id,
                            own.sqrt(),
                            foreign.sqrt(),
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn native_c4_boundary_title_uses_stroke_clearance_rather_than_node_clearance() {
        let source = r#"C4Container
title Payment Platform
Person(user, "Customer", "Uses mobile app")
System_Boundary(api_b, "API Tier") {
    Container(web, "Web App", "React", "UI")
    Container(gw, "Gateway", "Go", "Edge")
}
System_Boundary(data_b, "Data Tier") {
    ContainerDb(pg, "Primary DB", "Postgres", "Ledger")
    ContainerDb(cache, "Cache", "Redis", "Hot reads")
    ContainerQueue(bus, "Event Bus", "Kafka", "Async events")
}
Rel(user, web, "Visits", "HTTPS")
Rel(user, gw, "Calls", "HTTPS")
Rel(web, gw, "Proxies", "JSON")
Rel(gw, pg, "Writes", "SQL")
Rel(gw, cache, "Reads", "RESP")
Rel(gw, bus, "Publishes", "Protobuf")
Rel(bus, pg, "Materializes", "SQL")
"#;
        let parsed = MermaidEngine::new()
            .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
            .unwrap()
            .unwrap()
            .into_presentation();
        let RenderSemanticModel::C4(model) = parsed.model() else {
            panic!("expected C4 presentation");
        };
        let config = &parsed.metadata().effective_config;
        let theme = crate::theme::ThemeCompiler::new()
            .compile_preset(
                crate::theme::BuiltinPreset::Studio,
                Some(crate::theme::Appearance::Light),
            )
            .unwrap();
        let session = RenderEnvironment::deterministic()
            .with_resource_policy(crate::resources::RenderResourcePolicy::constrained())
            .begin_session_with_native_theme(crate::theme::NativeTheme::new(theme))
            .unwrap();
        let options = crate::LayoutOptions::headless_svg_defaults();
        let family =
            FamilyExecutionView::for_test(&session, DiagramFamilyId::C4, GraphLayoutBackend::Shoal);
        let execution = LayoutExecution::new(&options, family, Some(config));
        let typography = C4TypographyThemePlan::resolve(family.native_theme(), config, model);
        let cluster_theme = C4ClusterThemePlan::resolve(
            family.native_theme(),
            model,
            config,
            true,
            execution.work_meter_ref(),
        )
        .unwrap();
        let (_layout, geometry) = layout_c4_shoal(
            model,
            parsed.render_context().c4_row_preferences(),
            config.as_value(),
            &typography,
            &cluster_theme,
            &execution,
        )
        .unwrap();
        let routes = &geometry.routed.relations;
        assert_eq!(routes.len(), 7);
        for route in routes {
            let path = BezPath::from_svg(&route.path).unwrap();
            let segments: Vec<_> = path.segments().collect();
            for pair in segments.windows(2) {
                if let [kurbo::PathSeg::Line(a), kurbo::PathSeg::Line(b)] = pair {
                    let da = a.p1 - a.p0;
                    let db = b.p1 - b.p0;
                    let cross = da.cross(db).abs();
                    assert!(
                        cross <= 1e-3 * da.hypot() * db.hypot(),
                        "unexpected sharp bend in C4 native relation `{}`: {}",
                        route.id,
                        route.path
                    );
                }
            }
        }
    }
}
