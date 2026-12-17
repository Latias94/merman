use super::*;
use crate::state::transition_end_barb;
use base64::Engine as _;
#[cfg(any(feature = "layout-shoal", feature = "native-compact"))]
use merman_render_core::svg_bounds::svg_path_bounds_from_d;
#[cfg(test)]
use merman_render_core::svg_edge_parity::curve::curve_basis_path_d;
#[cfg(feature = "layout-shoal")]
use merman_render_core::{
    svg_edge_parity::edge_path::PaintedShaft,
    svg_output::cutout,
    theme_svg::contrast::{GRAPHIC_CONTRAST, InkResolver, SurfaceStack},
};
use merman_render_core::{
    svg_edge_parity::{
        curve::interpolated_path_d,
        edge_label_geometry::position_edge_label,
        edge_path::{maybe_fix_corners, render_path, write_metered_neo_edge_mask},
        line_hops::rewrite_style_after_line_hop,
        svg_path_length_from_d,
    },
    svg_output::{FALLBACK_BACKGROUND_FILL_DATA_ATTR, FALLBACK_OCCURRENCE_DATA_ATTR},
    text::{MERMAID_CREATE_TEXT_DEFAULT_WIDTH_PX, line_break::mermaid_html_breaks_to_newlines},
    theme_svg::{
        edge_label_background::{adaptive_text_ink, literal_fill, prepare_backplate},
        marker::CanonicalMarkerSpec,
    },
    xml::escape_attr_into,
};
use merman_theme_contract::v2::{Color, EdgeLabelBackground};

#[derive(Debug, Clone, Copy)]
struct StateEdgeBoundaryNode {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

fn state_edge_outside_node(node: &StateEdgeBoundaryNode, point: &LayoutPoint) -> bool {
    let dx = (point.x - node.x).abs();
    let dy = (point.y - node.y).abs();
    let w = node.width / 2.0;
    let h = node.height / 2.0;
    dx >= w || dy >= h
}

fn state_edge_rect_intersection(
    node: &StateEdgeBoundaryNode,
    inside_point: &LayoutPoint,
    outside_point: &LayoutPoint,
) -> LayoutPoint {
    let x = node.x;
    let y = node.y;
    let w = node.width / 2.0;
    let h = node.height / 2.0;

    let q_abs = (outside_point.y - inside_point.y).abs();
    let r_abs = (outside_point.x - inside_point.x).abs();

    if (y - outside_point.y).abs() * w > (x - outside_point.x).abs() * h {
        let q = if inside_point.y < outside_point.y {
            outside_point.y - h - y
        } else {
            y - h - outside_point.y
        };
        let r = if q_abs == 0.0 {
            0.0
        } else {
            (r_abs * q) / q_abs
        };
        let mut res = LayoutPoint {
            x: if inside_point.x < outside_point.x {
                inside_point.x + r
            } else {
                inside_point.x - r_abs + r
            },
            y: if inside_point.y < outside_point.y {
                inside_point.y + q_abs - q
            } else {
                inside_point.y - q_abs + q
            },
        };

        if r.abs() <= 1e-9 {
            res.x = outside_point.x;
            res.y = outside_point.y;
        }
        if r_abs == 0.0 {
            res.x = outside_point.x;
        }
        if q_abs == 0.0 {
            res.y = outside_point.y;
        }
        return res;
    }

    let r = if inside_point.x < outside_point.x {
        outside_point.x - w - x
    } else {
        x - w - outside_point.x
    };
    let q = if r_abs == 0.0 {
        0.0
    } else {
        (q_abs * r) / r_abs
    };
    let mut ix = if inside_point.x < outside_point.x {
        inside_point.x + r_abs - r
    } else {
        inside_point.x - r_abs + r
    };
    let mut iy = if inside_point.y < outside_point.y {
        inside_point.y + q
    } else {
        inside_point.y - q
    };

    if r.abs() <= 1e-9 {
        ix = outside_point.x;
        iy = outside_point.y;
    }
    if r_abs == 0.0 {
        ix = outside_point.x;
    }
    if q_abs == 0.0 {
        iy = outside_point.y;
    }

    LayoutPoint { x: ix, y: iy }
}

fn state_edge_cut_path_at_intersect(
    input: &[LayoutPoint],
    boundary: &StateEdgeBoundaryNode,
) -> Vec<LayoutPoint> {
    if input.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<LayoutPoint> = Vec::new();
    let mut last_point_outside = input[0].clone();
    let mut is_inside = false;
    const EPS: f64 = 1e-9;

    for point in input {
        if !state_edge_outside_node(boundary, point) && !is_inside {
            // Mermaid's dagre-wrapper cuts an edge as it *enters* a cluster boundary.
            // `state_edge_rect_intersection` expects the point *inside* the rectangle first.
            let inter = state_edge_rect_intersection(boundary, point, &last_point_outside);
            if !out
                .iter()
                .any(|p| (p.x - inter.x).abs() <= EPS && (p.y - inter.y).abs() <= EPS)
            {
                out.push(inter);
            }
            is_inside = true;
        } else {
            last_point_outside = point.clone();
            if !is_inside {
                out.push(point.clone());
            }
        }
    }
    out
}

fn state_edge_boundary_for_cluster(
    ctx: &StateRenderCtx<'_>,
    cluster_id: &str,
    ox: f64,
    oy: f64,
) -> Option<StateEdgeBoundaryNode> {
    let mut resolved = cluster_id;
    if !ctx.layout_clusters_by_id.contains_key(resolved) {
        // Mermaid's state diagram edges sometimes annotate cluster endpoints as `state-<id>-<n>`
        // while the cluster itself is keyed by `<id>`.
        if let Some(rest) = resolved.strip_prefix("state-")
            && let Some((base, suffix)) = rest.rsplit_once('-')
            && !base.is_empty()
            && !suffix.is_empty()
            && suffix.bytes().all(|b| b.is_ascii_digit())
        {
            resolved = base;
        }
    }

    let n = ctx.layout_clusters_by_id.get(resolved).copied()?;
    Some(StateEdgeBoundaryNode {
        x: n.x - ox,
        y: n.y - oy,
        width: n.width,
        height: n.height,
    })
}

fn state_edge_boundary_for_layout_node(
    ctx: &StateRenderCtx<'_>,
    node_id: &str,
    ox: f64,
    oy: f64,
) -> Option<StateEdgeBoundaryNode> {
    let n = ctx.layout_nodes_by_id.get(node_id).copied()?;
    Some(StateEdgeBoundaryNode {
        x: n.x - ox,
        y: n.y - oy,
        width: n.width,
        height: n.height,
    })
}

fn state_edge_clip_self_loop_points_to_node(
    ctx: &StateRenderCtx<'_>,
    le: &LayoutEdge,
    input: &[LayoutPoint],
    origin_x: f64,
    origin_y: f64,
) -> Option<Vec<LayoutPoint>> {
    if le.from != le.to || input.len() < 3 {
        return None;
    }

    // Mermaid clips only when insertEdge receives endpoint nodes with an intersect callback.
    // A direct self-loop on a composite without cluster endpoint metadata receives the cluster
    // itself, so its Dagre points must remain intact. Explicit cluster endpoints still carry the
    // helper nodes that own the intersection callbacks.
    if le.from_cluster.is_none()
        && le.to_cluster.is_none()
        && (ctx.layout_clusters_by_id.contains_key(le.from.as_str())
            || ctx
                .nodes_by_id
                .get(le.from.as_str())
                .copied()
                .is_some_and(|node| node.is_group && node.shape != "noteGroup"))
    {
        return None;
    }

    let boundary = state_edge_boundary_for_layout_node(ctx, le.from.as_str(), origin_x, origin_y)?;
    let center = LayoutPoint {
        x: boundary.x,
        y: boundary.y,
    };
    let inner = &input[1..input.len() - 1];
    if inner.is_empty() {
        return None;
    }

    let mut out = Vec::with_capacity(inner.len() + 2);
    out.push(state_edge_rect_intersection(&boundary, &center, &inner[0]));
    out.extend(inner.iter().cloned());
    out.push(state_edge_rect_intersection(
        &boundary,
        &center,
        &inner[inner.len() - 1],
    ));
    Some(out)
}

fn state_edge_find_adjacent_point(
    point_a: &LayoutPoint,
    point_b: &LayoutPoint,
    distance: f64,
) -> LayoutPoint {
    let x_diff = point_b.x - point_a.x;
    let y_diff = point_b.y - point_a.y;
    let length = (x_diff * x_diff + y_diff * y_diff).sqrt();
    let ratio = distance / length;
    LayoutPoint {
        x: point_b.x - ratio * x_diff,
        y: point_b.y - ratio * y_diff,
    }
}

fn state_edge_is_corner_point(prev: &LayoutPoint, curr: &LayoutPoint, next: &LayoutPoint) -> bool {
    (prev.x == curr.x
        && curr.y == next.y
        && (curr.x - next.x).abs() > 5.0
        && (curr.y - prev.y).abs() > 5.0)
        || (prev.y == curr.y
            && curr.x == next.x
            && (curr.x - prev.x).abs() > 5.0
            && (curr.y - next.y).abs() > 5.0)
}

fn state_edge_fix_corners(line_data: &[LayoutPoint]) -> Vec<LayoutPoint> {
    if line_data.len() < 3 {
        return line_data.to_vec();
    }

    let mut out = Vec::with_capacity(line_data.len());
    for (idx, point) in line_data.iter().enumerate() {
        let is_corner = idx > 0
            && idx + 1 < line_data.len()
            && state_edge_is_corner_point(&line_data[idx - 1], point, &line_data[idx + 1]);

        if !is_corner {
            out.push(point.clone());
            continue;
        }

        let prev_point = &line_data[idx - 1];
        let next_point = &line_data[idx + 1];
        let corner_point = point;
        let new_prev_point = state_edge_find_adjacent_point(prev_point, corner_point, 5.0);
        let new_next_point = state_edge_find_adjacent_point(next_point, corner_point, 5.0);
        let x_diff = new_next_point.x - new_prev_point.x;
        let y_diff = new_next_point.y - new_prev_point.y;
        out.push(new_prev_point.clone());

        let mut new_corner_point = corner_point.clone();
        if (next_point.x - prev_point.x).abs() > 10.0 && (next_point.y - prev_point.y).abs() >= 10.0
        {
            let a = std::f64::consts::SQRT_2 * 2.0;
            let r = 5.0;
            if corner_point.x == new_prev_point.x {
                new_corner_point = LayoutPoint {
                    x: if x_diff < 0.0 {
                        new_prev_point.x - r + a
                    } else {
                        new_prev_point.x + r - a
                    },
                    y: if y_diff < 0.0 {
                        new_prev_point.y - a
                    } else {
                        new_prev_point.y + a
                    },
                };
            } else {
                new_corner_point = LayoutPoint {
                    x: if x_diff < 0.0 {
                        new_prev_point.x - a
                    } else {
                        new_prev_point.x + a
                    },
                    y: if y_diff < 0.0 {
                        new_prev_point.y - r + a
                    } else {
                        new_prev_point.y + r - a
                    },
                };
            }
        }

        out.push(new_corner_point);
        out.push(new_next_point);
    }
    out
}

fn state_marker_offset_for(arrow_type_end: Option<&str>) -> Option<f64> {
    match arrow_type_end {
        Some("arrow_barb_neo") => Some(5.5),
        _ => None,
    }
}

pub(super) fn state_rounded_end_marker_offset_points(
    input: &[LayoutPoint],
    arrow_type_end: Option<&str>,
) -> Vec<LayoutPoint> {
    let Some(offset) = state_marker_offset_for(arrow_type_end) else {
        return input.to_vec();
    };
    if input.len() < 2 {
        return input.to_vec();
    }

    // Mermaid's rounded-edge branch applies markerOffsets to the terminal point
    // before generating the rounded path. It moves only that point; the linear
    // branch below additionally handles short terminal stubs.
    let mut out = input.to_vec();
    let end = &input[input.len() - 1];
    let previous = &input[input.len() - 2];
    let angle = (end.y - previous.y).atan2(end.x - previous.x);
    out[input.len() - 1] = LayoutPoint {
        x: end.x - offset * angle.cos(),
        y: end.y - offset * angle.sin(),
    };
    out
}

pub(super) fn state_line_with_end_marker_offset_points(
    input: &[LayoutPoint],
    arrow_type_end: Option<&str>,
) -> Vec<LayoutPoint> {
    fn calculate_delta_and_angle(a: &LayoutPoint, b: &LayoutPoint) -> (f64, f64, f64) {
        let delta_x = b.x - a.x;
        let delta_y = b.y - a.y;
        let angle = (delta_y / delta_x).atan();
        (angle, delta_x, delta_y)
    }

    let Some(end_marker_height) = state_marker_offset_for(arrow_type_end) else {
        return input.to_vec();
    };
    if input.len() < 2 {
        return input.to_vec();
    }

    let start = &input[0];
    let end = &input[input.len() - 1];
    let x_direction_is_left = start.x < end.x;
    let y_direction_is_down = start.y < end.y;
    let extra_room = 1.0;

    let mut out = Vec::with_capacity(input.len());
    for (idx, point) in input.iter().enumerate() {
        let mut offset_x = 0.0;
        let mut offset_y = 0.0;

        if idx == input.len() - 1 {
            let (angle, delta_x, delta_y) =
                calculate_delta_and_angle(&input[input.len() - 1], &input[input.len() - 2]);
            offset_x = end_marker_height * angle.cos() * if delta_x >= 0.0 { 1.0 } else { -1.0 };
            offset_y =
                end_marker_height * angle.sin().abs() * if delta_y >= 0.0 { 1.0 } else { -1.0 };
        }

        let diff_x = (point.x - end.x).abs();
        let diff_y = (point.y - end.y).abs();
        if diff_x < end_marker_height && diff_x > 0.0 && diff_y < end_marker_height {
            let mut adjustment = end_marker_height + extra_room - diff_x;
            adjustment *= if !x_direction_is_left { -1.0 } else { 1.0 };
            offset_x -= adjustment;
        }
        if diff_y < end_marker_height && diff_y > 0.0 && diff_x < end_marker_height {
            let mut adjustment = end_marker_height + extra_room - diff_y;
            adjustment *= if !y_direction_is_down { -1.0 } else { 1.0 };
            offset_y -= adjustment;
        }

        out.push(LayoutPoint {
            x: point.x + offset_x,
            y: point.y + offset_y,
        });
    }

    out
}

pub(super) struct StatePreparedEdgeGeometry {
    original_label_path_points: Vec<LayoutPoint>,
    pub(super) data_points: Vec<LayoutPoint>,
    label_path_points: Vec<LayoutPoint>,
    rendered_d: String,
    points_were_explicitly_updated: bool,
}

pub(super) fn state_trim_native_end(points: &mut Vec<LayoutPoint>, trim: f64, curve: &str) {
    if trim == 0.0 {
        return;
    }
    let Some(end) = points.last() else {
        return;
    };
    let Some(previous) = points
        .iter()
        .rposition(|point| point.x != end.x || point.y != end.y)
    else {
        return;
    };
    let dx = end.x - points[previous].x;
    let dy = end.y - points[previous].y;
    let direction = match curve {
        "step" | "stepBefore" if dx != 0.0 => kurbo::Vec2::new(dx, 0.0),
        "stepAfter" if dy != 0.0 => kurbo::Vec2::new(0.0, dy),
        _ => kurbo::Vec2::new(dx, dy),
    };
    let length = direction.hypot();
    if length.is_finite() && length > trim {
        let setback = direction * (trim / length);
        let reference = LayoutPoint {
            x: end.x - setback.x,
            y: end.y - setback.y,
        };
        points.truncate(previous + 1);
        points.push(reference);
    }
}

pub(super) fn state_transition_marker_trim(ctx: &StateRenderCtx<'_>, arrow: &str) -> Option<f64> {
    transition_end_barb(arrow)?;
    state_native_marker(ctx.style_plan.compatibility()).map(|marker| marker.routing().trim)
}

fn state_edge_finish_geometry(
    original_label_path_points: Vec<LayoutPoint>,
    data_points: Vec<LayoutPoint>,
    label_path_points: Vec<LayoutPoint>,
    arrow_type_end: Option<&str>,
    native_marker: Option<CanonicalMarkerSpec>,
    curve: &str,
    points_were_explicitly_updated: bool,
) -> StatePreparedEdgeGeometry {
    // Mermaid keeps `paths.updatedPath` before `fixCorners`, marker offsets, and curve encoding.
    // Only the rendered SVG path consumes these projected curve points.
    let mut points_for_curve = label_path_points
        .iter()
        .filter(|point| !point.y.is_nan())
        .cloned()
        .collect::<Vec<_>>();
    if curve == "basis" {
        points_for_curve = state_edge_fix_corners(&points_for_curve);
    }
    if let Some(marker) = native_marker {
        state_trim_native_end(&mut points_for_curve, marker.routing().trim, curve);
    } else {
        points_for_curve =
            state_line_with_end_marker_offset_points(&points_for_curve, arrow_type_end);
    }

    StatePreparedEdgeGeometry {
        original_label_path_points,
        data_points,
        label_path_points,
        rendered_d: interpolated_path_d(&points_for_curve, curve),
        points_were_explicitly_updated,
    }
}

pub(super) fn state_elk_edge_curve(ctx: &StateRenderCtx<'_>, edge: &LayoutEdge) -> &'static str {
    ctx.style_plan
        .compatibility()
        .native_edge_curve()
        .unwrap_or(if edge.points.is_empty() {
            "linear"
        } else {
            "rounded"
        })
}

pub(super) fn state_edge_prepare_geometry(
    ctx: &StateRenderCtx<'_>,
    le: &LayoutEdge,
    arrow_type_end: Option<&str>,
    origin_x: f64,
    origin_y: f64,
) -> StatePreparedEdgeGeometry {
    let compatibility = ctx.style_plan.compatibility();
    let native_marker = arrow_type_end
        .and_then(transition_end_barb)
        .and_then(|_| state_native_marker(compatibility));
    if ctx.uses_elk_adapter_dom {
        let points = ctx
            .elk_edge_paths
            .get(&le.id)
            .map(Vec::as_slice)
            .unwrap_or(&le.points);
        let data_points: Vec<_> = points
            .iter()
            .map(|point| LayoutPoint {
                x: point.x - origin_x,
                y: point.y - origin_y,
            })
            .collect();
        let curve = state_elk_edge_curve(ctx, le);
        let mut curve_points = data_points.clone();
        let rendered_d = if let Some(marker) = native_marker {
            maybe_fix_corners(&mut curve_points);
            state_trim_native_end(&mut curve_points, marker.routing().trim, curve);
            interpolated_path_d(&curve_points, curve)
        } else {
            let marker_end = if curve == "rounded" {
                curve_points =
                    state_rounded_end_marker_offset_points(&curve_points, arrow_type_end);
                None
            } else {
                arrow_type_end
            };
            render_path(&mut curve_points, curve, None, marker_end)
        };
        return StatePreparedEdgeGeometry {
            original_label_path_points: data_points.clone(),
            label_path_points: data_points.clone(),
            data_points,
            rendered_d,
            points_were_explicitly_updated: false,
        };
    }
    let mut raw_local_points: Vec<LayoutPoint> = Vec::new();
    for p in &le.points {
        raw_local_points.push(LayoutPoint {
            x: p.x - origin_x,
            y: p.y - origin_y,
        });
    }
    // `data-points` is captured immediately after endpoint clipping. A later cluster cut changes
    // the label path and rendered `d`, but deliberately does not rewrite this attribute.
    let data_points =
        state_edge_clip_self_loop_points_to_node(ctx, le, &raw_local_points, origin_x, origin_y)
            .unwrap_or_else(|| raw_local_points.clone());
    let mut label_path_points = data_points.clone();
    let mut points_were_explicitly_updated = false;

    // Match Mermaid `rendering-elements/edges.js insertEdge`: `toCluster` restarts from the
    // original edge points, while `fromCluster` continues from the current cut path.
    if let Some(tc) = le.to_cluster.as_deref()
        && let Some(boundary) = state_edge_boundary_for_cluster(ctx, tc, origin_x, origin_y)
    {
        label_path_points = state_edge_cut_path_at_intersect(&raw_local_points, &boundary);
        points_were_explicitly_updated = true;
    }
    if let Some(fc) = le.from_cluster.as_deref()
        && let Some(boundary) = state_edge_boundary_for_cluster(ctx, fc, origin_x, origin_y)
    {
        let mut rev = label_path_points;
        rev.reverse();
        rev = state_edge_cut_path_at_intersect(&rev, &boundary);
        rev.reverse();
        label_path_points = rev;
        points_were_explicitly_updated = true;
    }

    state_edge_finish_geometry(
        raw_local_points,
        data_points,
        label_path_points,
        arrow_type_end,
        native_marker,
        compatibility.native_edge_curve().unwrap_or("basis"),
        points_were_explicitly_updated,
    )
}

#[cfg(feature = "layout-shoal")]
fn state_edge_stroke_outset(ctx: &StateRenderCtx<'_>) -> f64 {
    ctx.style_plan
        .compatibility()
        .terminal_stroke_width_value(crate::state::StateTerminalSurface::Transition)
        / 2.0
}

#[cfg(feature = "layout-shoal")]
fn state_canonical_edge_bounds(
    geometry: &StateCanonicalEdge<'_>,
    stroke_outset: f64,
    native_marker: Option<CanonicalMarkerSpec>,
    work: &OperationWorkMeter,
) -> Result<(kurbo::Rect, Option<kurbo::Rect>)> {
    let bounds = &geometry.bounds;
    if let Some(d) = &geometry.rough_d {
        work.charge_emit_work(d.len().div_ceil(16))?;
    }
    let path_bounds = geometry
        .rough_d
        .as_deref()
        .and_then(svg_path_bounds_from_d)
        .map_or_else(
            || kurbo::Rect::new(bounds.min_x, bounds.min_y, bounds.max_x, bounds.max_y),
            |bounds| kurbo::Rect::new(bounds.min_x, bounds.min_y, bounds.max_x, bounds.max_y),
        );
    let mut bounds = path_bounds.inflate(stroke_outset, stroke_outset);
    if geometry.end_marker.depth <= 0.0 {
        return Ok((bounds, None));
    }

    let [_, _, shoulder, reference] = &geometry.marker_points;
    let reference = kurbo::Point::new(reference.x, reference.y);
    let direction = reference - kurbo::Point::new(shoulder.x, shoulder.y);
    if let Some(marker) = native_marker {
        let marker_bounds = marker
            .bounds([reference.x, reference.y], [direction.x, direction.y])
            .map(|b| kurbo::Rect::new(b.min_x, b.min_y, b.max_x, b.max_y));
        return Ok((
            marker_bounds.map_or(bounds, |marker| bounds.union(marker)),
            marker_bounds,
        ));
    }

    let forward = direction.normalize();
    let across = kurbo::Vec2::new(-forward.y, forward.x);
    let ref_x = f64::from(STATE_BARB_TIP_X) - geometry.end_marker.trim;
    let ref_y = f64::from(STATE_BARB_CENTER_Y);
    for dx in [-ref_x, f64::from(STATE_BARB_VIEWPORT_WIDTH) - ref_x] {
        for dy in [-ref_y, ref_y] {
            bounds = bounds.union_pt(reference + forward * dx + across * dy);
        }
    }
    Ok((bounds, None))
}

#[cfg(feature = "layout-shoal")]
const TRANSITION_CASING_OUTSET: f64 = 1.0;

#[cfg(feature = "layout-shoal")]
#[derive(Default)]
struct StateTransitionInk<'a> {
    shaft: Option<(&'a str, Option<Color>)>,
    end: Option<(&'a str, Option<Color>)>,
}

#[cfg(feature = "layout-shoal")]
impl<'a> StateTransitionInk<'a> {
    fn prepare(
        ctx: &StateRenderCtx<'a>,
        surfaces: &SurfaceStack<'_>,
        shaft: &PaintedShaft<'_>,
        marker: Option<kurbo::Rect>,
        origin: kurbo::Vec2,
        outset: f64,
        resolver: &mut InkResolver,
    ) -> Result<Self> {
        let default_ink = &ctx.style_plan.compatibility().transition_color;
        let Some(shaft_bounds) = shaft.bounds(ctx.work_meter)? else {
            return Ok(Self::default());
        };
        let shaft = resolver.paint(
            surfaces,
            shaft_bounds.inflate(outset, outset) + origin,
            default_ink,
            GRAPHIC_CONTRAST,
            &mut |rect| shaft.touches(rect - origin, outset, ctx.work_meter),
        )?;
        let end = marker
            .map(|rect| {
                resolver.paint(
                    surfaces,
                    rect + origin,
                    default_ink,
                    GRAPHIC_CONTRAST,
                    &mut |_| Ok(true),
                )
            })
            .transpose()?
            .flatten();
        Ok(Self { shaft, end })
    }

    fn casing_outset(&self) -> f64 {
        if self.shaft.and_then(|(_, outline)| outline).is_some()
            || self.end.and_then(|(_, outline)| outline).is_some()
        {
            TRANSITION_CASING_OUTSET
        } else {
            0.0
        }
    }
}

#[cfg(feature = "layout-shoal")]
#[derive(PartialEq, Eq)]
struct TransitionInkKey([u8; 4], Option<[u8; 4]>);

#[derive(Default)]
pub(super) struct StateEdgePathScratch {
    #[cfg(feature = "layout-shoal")]
    canonical: CanonicalPaintScratch,
    #[cfg(feature = "layout-shoal")]
    ink: InkResolver,
    #[cfg(feature = "layout-shoal")]
    ink_markers: merman_render_core::theme_svg::contrast::InkSlotTable<TransitionInkKey>,
    json: Vec<u8>,
    #[cfg(feature = "layout-layered")]
    layered_json: String,
    base64: String,
    style: String,
    classes: String,
    marker_written: bool,
    ryu: ryu_js::Buffer,
}

/// Formats `&[LayoutPoint]` into `out` byte-for-byte identically to `serde_json::to_writer`,
/// avoiding per-coordinate `serde` dispatch overhead on the common finite decimal range.
#[inline]
fn write_serde_f64_json(out: &mut Vec<u8>, value: f64, ryu: &mut ryu_js::Buffer) {
    if value == 0.0 {
        if value.is_sign_negative() {
            out.extend_from_slice(b"-0.0");
        } else {
            out.extend_from_slice(b"0.0");
        }
        return;
    }
    let abs = value.abs();
    if value.is_finite() && (1e-4..1e15).contains(&abs) {
        let formatted = ryu.format_finite(value);
        out.extend_from_slice(formatted.as_bytes());
        if !formatted.as_bytes().contains(&b'.') {
            out.extend_from_slice(b".0");
        }
    } else if serde_json::to_writer(&mut *out, &value).is_err() {
        out.extend_from_slice(b"null");
    }
}

fn write_serde_points_json(out: &mut Vec<u8>, points: &[LayoutPoint], ryu: &mut ryu_js::Buffer) {
    out.clear();
    out.reserve(points.len().saturating_mul(28).max(128));
    out.push(b'[');
    for (index, point) in points.iter().enumerate() {
        if index > 0 {
            out.push(b',');
        }
        out.extend_from_slice(br#"{"x":"#);
        write_serde_f64_json(out, point.x, ryu);
        out.extend_from_slice(br#","y":"#);
        write_serde_f64_json(out, point.y, ryu);
        out.push(b'}');
    }
    out.push(b']');
}

#[allow(clippy::too_many_arguments)]
fn write_state_edge_path(
    out: &mut impl SvgOutput,
    ctx: &StateRenderCtx<'_>,
    le: &LayoutEdge,
    edge_id: &str,
    classes: &str,
    arrow_type_end: Option<&str>,
    origin_x: f64,
    origin_y: f64,
    scratch: &mut StateEdgePathScratch,
    viewport: &mut StateViewport<'_>,
    #[cfg(feature = "layout-shoal")] ordinal: usize,
) -> Result<()> {
    if !ctx.uses_elk_adapter_dom && !ctx.uses_canonical_routes() && le.points.len() < 2 {
        return Ok(());
    }

    let work_meter = ctx.work_meter;
    let look = state_data_look(ctx);
    let compatibility = ctx.style_plan.compatibility();
    let marker_end = arrow_type_end.is_some();
    let neo_marker = if ctx.uses_canonical_routes() || ctx.uses_flat_routes() {
        compatibility.is_neo()
    } else {
        look == "neo"
    };
    let sketch =
        compatibility.native_edge_style == Some(merman_theme_contract::v2::EdgeStyle::Sketch);
    let native_marker = state_native_marker(compatibility);
    let mask_terminal = look == "neo" && !sketch && native_marker.is_none();
    #[cfg(feature = "layout-shoal")]
    let mut label_cutout = false;
    #[cfg(feature = "layout-shoal")]
    let mut separate_caption_marker = false;
    #[cfg(feature = "layout-shoal")]
    let mut ink = StateTransitionInk::default();
    #[cfg(all(feature = "layout-shoal", feature = "native-compact"))]
    let mut scene_window = None;
    #[cfg(all(feature = "layout-shoal", feature = "native-compact"))]
    let mut contrast_bounds = None;
    #[cfg(feature = "layout-shoal")]
    let canonical = match ctx.canonical_routes {
        Some(paint) => {
            if mask_terminal && viewport.emits_svg() {
                scratch.canonical.route.measure_length();
            }
            let origin = kurbo::Vec2::new(origin_x, origin_y);
            let outset = state_edge_stroke_outset(ctx);
            let randomness = (sketch || state_effective_look(ctx) == "handDrawn").then(|| {
                merman_render_core::rough_svg::element_randomness(
                    &ctx.hand_drawn_seed,
                    "state.edge",
                    (ordinal as u64).to_le_bytes(),
                )
            });
            let geometry = paint(
                le,
                -origin,
                outset,
                randomness.as_ref(),
                &mut scratch.canonical,
            )?;
            let (mut bounds, marker_bounds) = state_canonical_edge_bounds(
                &geometry,
                outset,
                native_marker.filter(|_| marker_end),
                work_meter,
            )?;
            let d = geometry.rough_d.as_deref().unwrap_or(&geometry.d);
            let marker_ink_bounds = marker_bounds.or_else(|| {
                if !marker_end || geometry.end_marker.depth <= 0.0 {
                    return None;
                }
                let reference = &geometry.marker_points[3];
                let reach = geometry
                    .end_marker
                    .depth
                    .max(geometry.end_marker.width * 0.5);
                Some(
                    kurbo::Rect::from_points(
                        (reference.x, reference.y),
                        (reference.x, reference.y),
                    )
                    .inflate(reach, reach),
                )
            });
            let mut shaft = None;
            if let Some(surfaces) = ctx
                .transition_surfaces
                .as_ref()
                .filter(|surfaces| surfaces.has_authored_surface(bounds + origin))
            {
                shaft = PaintedShaft::prepare(d, &[], work_meter)?;
                if let Some(shaft) = &shaft {
                    ink = StateTransitionInk::prepare(
                        ctx,
                        surfaces,
                        shaft,
                        marker_ink_bounds,
                        origin,
                        outset,
                        &mut scratch.ink,
                    )?;
                }
            }
            let casing_outset = ink.casing_outset();
            let marker_casing_outset = if ink.end.is_some_and(|(_, outline)| outline.is_some()) {
                // Account for both the lateral stroke radius and rear setback of filled/classic marker casings.
                let radius = state_edge_stroke_outset(ctx) + TRANSITION_CASING_OUTSET;
                2.0 * radius
            } else {
                0.0
            };
            bounds = bounds.inflate(casing_outset, casing_outset);
            if let Some(marker_rect) = marker_bounds.filter(|_| marker_casing_outset > 0.0) {
                bounds =
                    bounds.union(marker_rect.inflate(marker_casing_outset, marker_casing_outset));
            }
            #[cfg(feature = "native-compact")]
            if viewport.scene.is_some() && (ink.shaft.is_some() || ink.end.is_some()) {
                let clip = marker_ink_bounds.map_or(bounds, |marker_rect| {
                    bounds.union(marker_rect.inflate(marker_casing_outset, marker_casing_outset))
                });
                contrast_bounds = Some(clip.inflate(1.0, 1.0));
            }
            let mut holes = ctx
                .caption_cutouts
                .as_ref()
                .map(|captions| match &shaft {
                    Some(shaft) => captions.filter_shaft_holes(
                        bounds,
                        outset + casing_outset,
                        origin,
                        work_meter,
                        &mut |holes| {
                            shaft.retain_intersections(holes, outset + casing_outset, work_meter)
                        },
                    ),
                    None => {
                        captions.shaft_holes(d, bounds, outset + casing_outset, origin, work_meter)
                    }
                })
                .transpose()?
                .unwrap_or_default();
            if compatibility
                .native_edge_label_paint
                .is_none_or(|paint| paint.automatic_caption.is_none())
                && let Some(label) = le
                    .label
                    .as_ref()
                    .filter(|l| l.width > 0.0 && l.height > 0.0)
            {
                // Keep the host window for classic and explicit backings as well.
                let gap =
                    kurbo::Rect::from_center_size((label.x, label.y), (label.width, label.height))
                        - origin;
                if bounds.intersect(gap).area() > 0.0
                    && !holes.iter().any(|hole| hole.union(gap) == *hole)
                {
                    holes.push(gap);
                }
            }
            if !holes.is_empty() {
                label_cutout = true;
                separate_caption_marker = marker_end
                    && if let Some(marker_bounds) = marker_bounds {
                        let expand = casing_outset.max(marker_casing_outset);
                        let marker_bounds = marker_bounds.inflate(expand, expand);
                        holes
                            .iter()
                            .any(|hole| marker_bounds.intersect(*hole).area() > 0.0)
                    } else {
                        let reference = &geometry.marker_points[3];
                        let marker = geometry.end_marker;
                        cutout::marker_overlaps(
                            &holes,
                            (reference.x, reference.y).into(),
                            (marker.trim + marker.depth).max(marker.width / 2.0)
                                + casing_outset.max(marker_casing_outset),
                        )
                    };
                #[cfg(feature = "native-compact")]
                if viewport.scene.is_some() {
                    scene_window = Some((bounds.inflate(1.0, 1.0), holes, separate_caption_marker));
                } else {
                    cutout::write_defs(
                        out,
                        format_args!("{}_state-edge-label-{ordinal}", ctx.diagram_id),
                        bounds,
                        1.0,
                        &holes,
                        work_meter,
                    )?;
                }
                #[cfg(not(feature = "native-compact"))]
                cutout::write_defs(
                    out,
                    format_args!("{}_state-edge-label-{ordinal}", ctx.diagram_id),
                    bounds,
                    1.0,
                    &holes,
                    work_meter,
                )?;
            }
            viewport.include_world_rect(bounds + origin, 0.0)?;
            Some(geometry)
        }
        None => None,
    };

    #[cfg(feature = "layout-grid")]
    let grid = match &ctx.grid_edges {
        Some(edges) => match edges.get(edge_id) {
            Some(paint) => Some(paint),
            None => return Ok(()),
        },
        None => None,
    };
    #[cfg(feature = "layout-layered")]
    let layered = match &ctx.layered_edges {
        Some(edges) => match edges.get(edge_id) {
            Some(paint) => Some(paint),
            None => return Ok(()),
        },
        None => None,
    };
    let legacy;
    let (base_d, paint_d, points, _legacy_geometry) = 'geometry: {
        #[cfg(feature = "layout-layered")]
        if let Some(paint) = layered {
            break 'geometry (
                paint.path.as_str(),
                paint.path.as_str(),
                paint.points.as_slice(),
                None,
            );
        }
        #[cfg(feature = "layout-grid")]
        if let Some(paint) = grid {
            break 'geometry (
                paint.path.as_str(),
                paint.path.as_str(),
                paint.points.as_slice(),
                None,
            );
        }

        #[cfg(feature = "layout-shoal")]
        if let Some(geometry) = &canonical {
            let path_d = geometry.d.as_str();
            break 'geometry (
                path_d,
                geometry.rough_d.as_deref().unwrap_or(path_d),
                geometry.data_points,
                None,
            );
        }
        legacy = state_edge_prepare_geometry(ctx, le, arrow_type_end, origin_x, origin_y);
        let path_d = legacy.rendered_d.as_str();
        break 'geometry (path_d, path_d, legacy.data_points.as_slice(), Some(&legacy));
    };
    let hopped_d = ctx.elk_line_hop_paths.get(edge_id).map(String::as_str);
    #[cfg(feature = "layout-grid")]
    let hopped_d = hopped_d.or_else(|| grid.and_then(|paint| paint.hopped.as_deref()));
    #[cfg(feature = "layout-layered")]
    let hopped_d = hopped_d.or_else(|| layered.and_then(|paint| paint.hopped.as_deref()));
    let rendered_d = hopped_d.unwrap_or(paint_d);
    #[cfg(feature = "rough-svg")]
    let layered_hand_drawn =
        ctx.uses_layered() && state_effective_look(ctx) == "handDrawn" && hopped_d.is_none();
    #[cfg(feature = "rough-svg")]
    let rough_d =
        if (sketch || layered_hand_drawn) && !ctx.uses_canonical_routes() && !rendered_d.is_empty()
        {
            Some(merman_render_core::rough_svg::constrained_rough_edge_path(
                rendered_d,
                Default::default(),
                work_meter,
                &ctx.hand_drawn_seed,
            )?)
        } else {
            None
        };
    #[cfg(feature = "rough-svg")]
    let rendered_d = rough_d.as_deref().unwrap_or(rendered_d);
    #[cfg(feature = "native-compact")]
    if viewport.scene.is_some() {
        use super::compact;
        #[cfg(feature = "layout-shoal")]
        use merman_render_core::paint_scene::SceneLineJoin;
        use merman_render_core::paint_scene::{SceneRole, SceneStroke};

        let width = state_paint_stroke_width(compatibility.transition_width());
        if rendered_d.is_empty() || width <= 0.0 {
            return Ok(());
        }
        if !ctx.uses_canonical_routes() {
            viewport.include_prepared_edge(
                rendered_d,
                width,
                marker_end.then_some((native_marker, neo_marker)),
            )?;
        }
        let scene_window = if !ctx.uses_canonical_routes() {
            prepared_transition_window(
                ctx,
                le,
                rendered_d,
                _legacy_geometry,
                (origin_x, origin_y),
                width,
                marker_end,
            )?
        } else {
            #[cfg(feature = "layout-shoal")]
            {
                scene_window
            }
            #[cfg(not(feature = "layout-shoal"))]
            {
                None
            }
        };
        let Some((scene, origin)) = viewport.scene_origin() else {
            return Ok(());
        };
        #[cfg(feature = "layout-shoal")]
        let contrast_clip = contrast_bounds
            .map(|bounds| scene.transition_surface_clip(bounds, work_meter))
            .transpose()?;
        #[cfg(not(feature = "layout-shoal"))]
        let contrast_clip = None;
        let default_color = literal_fill(&compatibility.transition_color)
            .ok_or_else(|| compact::unsupported("state-transition-paint"))?;
        #[cfg(feature = "layout-shoal")]
        let (shaft_color, shaft_outline) =
            ink.shaft.map_or((default_color, None), |(color, outline)| {
                (literal_fill(color).unwrap_or(default_color), outline)
            });
        #[cfg(not(feature = "layout-shoal"))]
        let shaft_color = default_color;
        let default_marker_paint = || {
            let color = if !neo_marker && native_marker.is_none() {
                literal_fill(&compatibility.line_color).unwrap_or(default_color)
            } else {
                default_color
            };
            (color, None)
        };
        #[cfg(feature = "layout-shoal")]
        let (marker_color, marker_outline) = ink
            .end
            .map_or_else(default_marker_paint, |(color, outline)| {
                (literal_fill(color).unwrap_or(default_color), outline)
            });
        #[cfg(not(feature = "layout-shoal"))]
        let (marker_color, marker_outline) = default_marker_paint();
        let marker = marker_end.then(|| {
            scene.marker(
                neo_marker,
                native_marker,
                marker_color,
                marker_outline,
                width,
            )
        });
        let dash = classes
            .split_whitespace()
            .any(|class| class == "note-edge")
            .then_some([5.0, 5.0]);
        let commands = compact::path_commands(rendered_d, work_meter)?;
        let mut items = Vec::new();
        #[cfg(feature = "layout-shoal")]
        if let Some(outline) = shaft_outline {
            let window = scene_window
                .clone()
                .map(|(frame, cutouts, _)| (frame, cutouts, false));
            items.push(compact::contrast_path(
                contrast_clip,
                commands.clone(),
                SceneStroke {
                    dash,
                    line_join: SceneLineJoin::Round,
                    ..SceneStroke::new(compact::solid_color(outline), width + 2.0)
                },
                None,
                window,
            ));
        }
        items.push(compact::contrast_path(
            contrast_clip,
            commands,
            SceneStroke {
                dash,
                ..SceneStroke::new(compact::solid_color(shaft_color), width)
            },
            marker,
            scene_window,
        ));
        return scene.push(ctx, Some(edge_id), SceneRole::Edge, origin, items, None);
    }
    #[cfg(all(feature = "layout-shoal", feature = "rough-svg"))]
    let rough_centerline = (hopped_d.is_none()
        && canonical
            .as_ref()
            .is_some_and(|paint| paint.rough_d.is_some()))
    .then_some(base_d);
    #[cfg(feature = "layout-layered")]
    let axis_bytes = if let Some(paint) = layered {
        work_meter.charge_emit_work(points.len())?;
        scratch.layered_json.clear();
        merman_render_core::svg_edge_parity::path_numbers::json_stringify_axis_points_into(
            &mut scratch.layered_json,
            points,
            paint.axes,
            &mut scratch.ryu,
        );
        work_meter.charge_emit_work(scratch.layered_json.len())?;
        Some(scratch.layered_json.as_bytes())
    } else {
        None
    };
    #[cfg(not(feature = "layout-layered"))]
    let axis_bytes = None;
    let point_bytes = if let Some(bytes) = axis_bytes {
        bytes
    } else {
        write_serde_points_json(&mut scratch.json, points, &mut scratch.ryu);
        scratch.json.as_slice()
    };
    scratch.base64.clear();
    base64::engine::general_purpose::STANDARD.encode_string(point_bytes, &mut scratch.base64);
    let original_style = &mut scratch.style;
    original_style.clear();
    if mask_terminal {
        #[cfg(feature = "layout-shoal")]
        let length = if ctx.canonical_routes.is_some() {
            scratch
                .canonical
                .route
                .measured_length()
                .map(|length| f64::from(length as f32))
                .filter(|length| length.is_finite())
        } else {
            None
        };
        #[cfg(not(feature = "layout-shoal"))]
        let length: Option<f64> = None;
        if let Some(length) = length.or_else(|| svg_path_length_from_d(base_d)) {
            write_metered_neo_edge_mask(
                original_style,
                length,
                [None, arrow_type_end],
                classes
                    .split_whitespace()
                    .any(|class| class == "edge-pattern-dashed"),
                false,
                work_meter,
            )?;
        }
    }
    original_style.push_str(if ctx.uses_canonical_routes() {
        "fill:none"
    } else {
        "fill:none;;;fill:none"
    });
    #[cfg(feature = "layout-shoal")]
    if let Some((color, _)) = ink.shaft
        && color != compatibility.transition_color
    {
        let _ = write!(original_style, ";stroke:{color}");
    }
    let style = if let Some(path) = hopped_d {
        if ctx.uses_layered() {
            merman_render_core::svg_edge_parity::line_hops::rewrite_style_after_line_hop_with_phase(
                original_style,
                path,
                merman_model::OperationPhase::Emit,
                work_meter,
            )?
        } else {
            rewrite_style_after_line_hop(original_style, path, work_meter)?
        }
    } else {
        std::borrow::Cow::Borrowed(original_style.as_str())
    };
    #[cfg(feature = "layout-shoal")]
    let adapted_marker = if let Some((color, outline)) = ink.end
        && let Some(color_key) = literal_fill(color).map(Color::channels)
    {
        let key = TransitionInkKey(color_key, outline.map(Color::channels));
        let (slot, is_new) = scratch.ink_markers.intern(key, work_meter)?;
        if is_new {
            write_state_ink_marker(
                out,
                format_args!("{}_state-transition-ink-{slot}", ctx.diagram_id),
                neo_marker,
                native_marker,
                (color, outline),
                state_edge_stroke_outset(ctx) + TRANSITION_CASING_OUTSET,
            )?;
        }
        Some(slot)
    } else {
        None
    };
    #[cfg(not(feature = "layout-shoal"))]
    let adapted_marker: Option<usize> = None;
    if marker_end
        && adapted_marker.is_none()
        && !scratch.marker_written
        && state_uses_referenced_markers(ctx)
    {
        write_state_referenced_marker(out, ctx, neo_marker, native_marker)?;
        scratch.marker_written = true;
    }
    if viewport.is_painted() && !ctx.uses_canonical_routes() {
        let stroke_width = state_paint_stroke_width(compatibility.transition_width());
        viewport.include_prepared_edge(
            rendered_d,
            stroke_width,
            marker_end.then_some((native_marker, neo_marker)),
        )?;
    }
    #[cfg(feature = "layout-shoal")]
    if let Some((_, Some(outline))) = ink.shaft {
        work_meter.charge_emit_work(rendered_d.len().div_ceil(16))?;
        let width = 2.0 * (state_edge_stroke_outset(ctx) + TRANSITION_CASING_OUTSET);
        let _ = write!(
            out,
            r#"<path class="{}" aria-hidden="true" pointer-events="none" d="{}" style="{};stroke:{outline};stroke-width:{};stroke-linejoin:round""#,
            escape_attr_display(classes),
            escape_attr_display(rendered_d),
            escape_attr_display(&style),
            fmt(width),
        );
        if label_cutout {
            cutout::write_reference(
                out,
                format_args!("{}_state-edge-label-{ordinal}", ctx.diagram_id),
            );
        }
        out.push_str("/>");
        out.checkpoint()?;
    }
    out.push_str(r#"<path d=""#);
    out.push_str(rendered_d);
    out.push_str(r#"" id=""#);
    let _ = write!(out, "{}", state_scoped_dom_id(ctx, edge_id));
    out.push_str(r#"" class=""#);
    escape_attr_into(out, classes);
    out.push_str(r#"" style=""#);
    escape_attr_into(out, &style);
    out.push_str(r#"" data-edge="true" data-et="edge" data-id=""#);
    escape_attr_into(out, edge_id);
    out.push_str(r#"" data-points=""#);
    out.push_str(&scratch.base64);
    out.push_str(r#"" data-look=""#);
    escape_attr_into(out, look);
    out.push('"');
    #[cfg(all(feature = "layout-shoal", feature = "rough-svg"))]
    let _ = write!(
        out,
        "{}",
        merman_render_core::rough_svg::RoughCenterlineAttribute(rough_centerline)
    );
    #[cfg(feature = "layout-shoal")]
    if label_cutout {
        cutout::write_reference(
            out,
            format_args!("{}_state-edge-label-{ordinal}", ctx.diagram_id),
        );
    }
    #[cfg(feature = "layout-shoal")]
    if separate_caption_marker {
        out.push_str("/>");
        cutout::open_marker_carrier(out, rendered_d, work_meter)?;
    }
    if let Some(slot) = adapted_marker {
        let _ = write!(
            out,
            r#" marker-end="url(#{}_state-transition-ink-{slot})""#,
            escape_attr_display(ctx.diagram_id)
        );
    } else if marker_end {
        let suffix = state_transition_marker_suffix(neo_marker);
        let _ = write!(
            out,
            r#" marker-end="url(#{}{suffix})""#,
            escape_attr_display(ctx.diagram_id),
        );
    }
    out.push_str("/>");
    out.checkpoint()?;
    Ok(())
}

pub(super) fn render_state_edge_path(
    out: &mut impl SvgOutput,
    ctx: &StateRenderCtx<'_>,
    edge: &StateSvgEdge,
    (origin_x, origin_y): (f64, f64),
    scratch: &mut StateEdgePathScratch,
    viewport: &mut StateViewport<'_>,
    #[cfg(feature = "layout-shoal")] ordinal: usize,
) -> Result<()> {
    let Some(le) = ctx.layout_edges_by_id.get(edge.id.as_str()).copied() else {
        return Ok(());
    };
    let mut classes = std::mem::take(&mut scratch.classes);
    classes.clear();
    if (ctx.uses_elk_adapter_dom || ctx.uses_canonical_routes() || ctx.uses_flat_routes())
        && edge
            .classes
            .split_whitespace()
            .any(|class| class == "note-edge")
    {
        classes.push_str("edge-thickness-normal edge-pattern-dashed");
    } else {
        classes.push_str("edge-thickness-normal edge-pattern-solid");
    }
    for c in edge.classes.split_whitespace() {
        let trimmed = c.trim();
        if trimmed.is_empty() {
            continue;
        }
        classes.push(' ');
        classes.push_str(trimmed);
    }

    let result = write_state_edge_path(
        out,
        ctx,
        le,
        edge.id.as_str(),
        &classes,
        transition_end_barb(&edge.arrow_type_end),
        origin_x,
        origin_y,
        scratch,
        viewport,
        #[cfg(feature = "layout-shoal")]
        ordinal,
    );
    scratch.classes = classes;
    result
}

pub(super) fn state_edge_label_fill(
    ctx: &StateRenderCtx<'_>,
    paint: crate::state::compatibility::StateEdgeLabelPaint,
    center: kurbo::Point,
) -> Result<Color> {
    Ok(match paint.mode {
        EdgeLabelBackground::Auto => {
            ctx.work_meter
                .charge_emit_work(ctx.composite_paints.len())?;
            ctx.composite_paints
                .values()
                .fold(paint.canvas, |backdrop, composite| {
                    composite.composite_at(center, backdrop)
                })
        }
        EdgeLabelBackground::Canvas => paint.canvas,
        EdgeLabelBackground::Pill => paint.node,
        EdgeLabelBackground::Transparent => Color::TRANSPARENT,
    })
}

pub(super) struct StateTransitionCaption {
    pub(super) ink: Option<&'static str>,
    pub(super) plate:
        Option<merman_render_core::theme_svg::edge_label_background::EdgeLabelBackplate>,
}

fn state_transition_label_position(
    ctx: &StateRenderCtx<'_>,
    edge: &LayoutEdge,
    label: &merman_render_core::LayoutLabel,
    arrow_type_end: Option<&str>,
    (origin_x, origin_y): (f64, f64),
) -> LayoutPoint {
    let geometry = if ctx.uses_canonical_routes() || ctx.uses_layered() || ctx.uses_grid() {
        None
    } else {
        Some(state_edge_prepare_geometry(
            ctx,
            edge,
            arrow_type_end,
            origin_x,
            origin_y,
        ))
    };
    prepared_transition_label_position(label, geometry.as_ref(), (origin_x, origin_y))
}

fn prepared_transition_label_position(
    label: &merman_render_core::LayoutLabel,
    geometry: Option<&StatePreparedEdgeGeometry>,
    (origin_x, origin_y): (f64, f64),
) -> LayoutPoint {
    let anchor = LayoutPoint {
        x: label.x - origin_x,
        y: label.y - origin_y,
    };
    let Some(geometry) = geometry else {
        return anchor;
    };
    position_edge_label(
        anchor,
        Some(&geometry.original_label_path_points),
        &geometry.label_path_points,
        &geometry.rendered_d,
        geometry.points_were_explicitly_updated,
    )
}

#[cfg(feature = "native-compact")]
fn prepared_transition_window(
    ctx: &StateRenderCtx<'_>,
    edge: &LayoutEdge,
    d: &str,
    geometry: Option<&StatePreparedEdgeGeometry>,
    origin: (f64, f64),
    stroke_width: f64,
    marker_end: bool,
) -> Result<Option<super::compact::TransitionWindow>> {
    use merman_render_core::svg_output::cutout::CaptionCutouts;
    let Some(label) = edge
        .label
        .as_ref()
        .filter(|label| label.width > 0.0 && label.height > 0.0)
    else {
        return Ok(None);
    };
    ctx.work_meter.charge_emit_work(d.len().div_ceil(16))?;
    let Some(bounds) = svg_path_bounds_from_d(d) else {
        return Ok(None);
    };
    let anchor = prepared_transition_label_position(label, geometry, origin);
    let hole = kurbo::Rect::from_center_size((anchor.x, anchor.y), (label.width, label.height));
    let outset = stroke_width / 2.0;
    let bounds = kurbo::Rect::new(bounds.min_x, bounds.min_y, bounds.max_x, bounds.max_y)
        .inflate(outset, outset);
    if bounds.intersect(hole).area() <= 0.0 {
        return Ok(None);
    }
    let holes = CaptionCutouts::new([hole], ctx.work_meter)?.shaft_holes(
        d,
        bounds,
        outset,
        kurbo::Vec2::ZERO,
        ctx.work_meter,
    )?;
    Ok((!holes.is_empty()).then(|| (bounds.union(hole).inflate(1.0, 1.0), holes, marker_end)))
}

pub(super) fn state_transition_caption(
    ctx: &StateRenderCtx<'_>,
    bounds: kurbo::Rect,
    center: kurbo::Point,
) -> Result<StateTransitionCaption> {
    let compatibility = ctx.style_plan.compatibility();
    let Some(paint) = compatibility.native_edge_label_paint else {
        return Ok(StateTransitionCaption {
            ink: None,
            plate: None,
        });
    };
    let fill = state_edge_label_fill(ctx, paint, center)?;
    #[cfg(feature = "layout-shoal")]
    let automatic = paint
        .automatic_caption
        .filter(|_| ctx.uses_canonical_routes())
        .map(|plate| plate.with_surface(fill));
    let ink = literal_fill(&compatibility.transition_label_color).and_then(|default_ink| {
        #[cfg(feature = "layout-shoal")]
        let fill = automatic.map_or(fill, |plate| plate.text_backdrop(default_ink));
        adaptive_text_ink(fill, default_ink)
    });
    #[cfg(feature = "layout-shoal")]
    let automatic = automatic.and_then(|plate| plate.prepare(bounds));
    #[cfg(not(feature = "layout-shoal"))]
    let automatic = None;
    Ok(StateTransitionCaption {
        ink,
        plate: automatic.or_else(|| prepare_backplate(bounds, paint.mode, fill, paint.border)),
    })
}

pub(super) fn render_state_edge_label(
    out: &mut impl SvgOutput,
    ctx: &StateRenderCtx<'_>,
    edge: &StateSvgEdge,
    origin_x: f64,
    origin_y: f64,
    viewport: &mut StateViewport<'_>,
) -> Result<()> {
    fn fallback_background_metadata_attr(id: &str, fill: Option<&str>) -> String {
        let Some(fill) = fill else {
            return String::new();
        };
        format!(
            r#" {}="state-transition-label-background:{}" {}="{}""#,
            FALLBACK_OCCURRENCE_DATA_ATTR,
            escape_attr(id),
            FALLBACK_BACKGROUND_FILL_DATA_ATTR,
            escape_attr(fill),
        )
    }

    fn edge_label_div_style(
        label_w: f64,
        prefix: &str,
        inset_backdrop: Option<(f64, &str)>,
    ) -> String {
        // Mermaid uses `createText(..., { width: 200 })` for state edge labels and flips the XHTML
        // `<div>` container to wrapping mode when the label reaches the max width.
        let max_width = MERMAID_CREATE_TEXT_DEFAULT_WIDTH_PX;
        if let Some((inset, background)) = inset_backdrop {
            let insets = 2.0 * inset;
            let white_space = if label_w - insets >= max_width - 1e-3 {
                "break-spaces"
            } else {
                "nowrap"
            };
            format!(
                "{prefix}background-color: {background}; display: flex; justify-content: center; white-space: {white_space}; line-height: 1.5; max-width: {max_width}px; text-align: center; width: calc(100% - {insets}px); box-sizing: content-box; padding-inline: {inset}px;",
                max_width = fmt_display(max_width),
                insets = fmt_display(insets),
                inset = fmt_display(inset),
            )
        } else if label_w >= max_width - 1e-3 {
            format!(
                "{}display: table; white-space: break-spaces; line-height: 1.5; max-width: {}px; text-align: center; width: {}px;",
                prefix,
                fmt_display(max_width),
                fmt_display(max_width),
            )
        } else {
            format!(
                "{}display: table-cell; white-space: nowrap; line-height: 1.5; max-width: {}px; text-align: center;",
                prefix,
                fmt_display(max_width),
            )
        }
    }

    fn write_empty_edge_label(
        out: &mut impl SvgOutput,
        id: &str,
        html_labels: bool,
        html_style: &str,
        fallback_background_metadata_attr: &str,
    ) {
        if html_labels {
            let _ = write!(
                out,
                r#"<g class="edgeLabel"><g class="label" data-id="{}" transform="translate(0, 0)"><foreignObject{} width="0" height="0"><div xmlns="http://www.w3.org/1999/xhtml" class="labelBkg" style="{}"><span class="edgeLabel"></span></div></foreignObject></g></g>"#,
                escape_attr(id),
                fallback_background_metadata_attr,
                escape_attr(html_style)
            );
        } else {
            let _ = write!(
                out,
                r#"<g class="edgeLabel"><g class="label" data-id="{}" transform="translate(0, 0)"></g></g>"#,
                escape_attr(id)
            );
        }
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "The SVG writer takes geometry and resolved label styles separately."
    )]
    fn write_visible_edge_label(
        out: &mut impl SvgOutput,
        id: &str,
        label_text: &str,
        measured_geometry: Option<&crate::state::StateNativeLabelGeometry>,
        w: f64,
        h: f64,
        html_labels: bool,
        uses_native_background: bool,
        label_style: &str,
        label_div_prefix: &str,
        html_inset_backdrop: Option<(f64, &str)>,
        fallback_background_fill: Option<&str>,
        svg_background_style: &str,
    ) {
        let w = w.max(0.0);
        let h = h.max(0.0);
        let measured_geometry = (!html_labels).then_some(measured_geometry).flatten();
        let (w, h) = if let Some(geometry) = measured_geometry {
            debug_assert!((geometry.width_px() - w).abs() <= 1e-6);
            debug_assert!((geometry.height_px() - h).abs() <= 1e-6);
            (geometry.width_px(), geometry.height_px())
        } else {
            (w, h)
        };
        if html_labels {
            let fallback_background_metadata_attr =
                fallback_background_metadata_attr(id, fallback_background_fill);
            let span_style_attr = if label_style.trim().is_empty() {
                String::new()
            } else {
                format!(r#" style="{}""#, escape_attr(label_style))
            };
            let _ = write!(
                out,
                r#"<g class="label" data-id="{}" transform="translate({}, {})"><foreignObject{} width="{}" height="{}"{}><div xmlns="http://www.w3.org/1999/xhtml" class="labelBkg" style="{}"><span class="edgeLabel"{}>{}</span></div></foreignObject></g>"#,
                escape_attr(id),
                fmt_display(-w / 2.0),
                fmt_display(-h / 2.0),
                fallback_background_metadata_attr,
                fmt_display(w),
                fmt_display(h),
                html_label_overflow_attr(true, w, h),
                escape_attr(&edge_label_div_style(
                    w,
                    label_div_prefix,
                    html_inset_backdrop,
                )),
                span_style_attr,
                state_edge_label_html(label_text)
            );
        } else {
            let (label_dom, text_origin_y) = if let Some(geometry) = measured_geometry {
                (
                    state_measured_svg_text_label(
                        geometry,
                        true,
                        (!label_style.is_empty()).then_some(label_style),
                    ),
                    0.0,
                )
            } else {
                (
                    state_svg_text_label(
                        label_text,
                        true,
                        (!label_style.is_empty()).then_some(label_style),
                    ),
                    h / 2.0,
                )
            };
            let background_fill = if uses_native_background {
                r#" fill="none""#
            } else {
                ""
            };
            let _ = write!(
                out,
                r#"<g class="label" data-id="{}" transform="translate({}, {})"><g><rect class="background"{background_fill} style="stroke: none;{}" x="0" y="0" width="{}" height="{}"/><g transform="translate({}, {})">{}</g></g></g>"#,
                escape_attr(id),
                fmt_display(-w / 2.0),
                fmt_display(-h / 2.0),
                escape_attr(svg_background_style),
                fmt_display(w),
                fmt_display(h),
                fmt_display(w / 2.0),
                fmt_display(text_origin_y),
                label_dom
            );
        }
    }

    let label_text = if ctx.uses_elk_adapter_dom {
        mermaid_html_breaks_to_newlines(&edge.label)
    } else {
        std::borrow::Cow::Borrowed(edge.label.as_str())
    };
    let label_text = if ctx.uses_layered() {
        label_text.trim_matches(merman_model::text::is_ecmascript_whitespace)
    } else {
        label_text.trim()
    };
    if label_text.is_empty() {
        #[cfg(feature = "native-compact")]
        if viewport.scene.is_some() {
            return Ok(());
        }
        if ctx.uses_elk_adapter_dom || ctx.uses_layered() {
            return Ok(());
        }
        write_empty_edge_label(
            out,
            &edge.id,
            ctx.html_labels,
            &edge_label_div_style(0.0, "", None),
            "",
        );
        return Ok(());
    }
    let Some(le) = ctx.layout_edges_by_id.get(edge.id.as_str()).copied() else {
        return Ok(());
    };
    let Some(lbl) = le.label.as_ref() else {
        return Ok(());
    };

    let label_position = state_transition_label_position(
        ctx,
        le,
        lbl,
        transition_end_barb(&edge.arrow_type_end),
        (origin_x, origin_y),
    );
    let w = lbl.width.max(0.0);
    let h = lbl.height.max(0.0);
    let anchor = state_svg_offset(label_position.x, label_position.y);
    let measured_geometry = (!ctx.html_labels)
        .then(|| {
            ctx.label_sidecar
                .measured_native_geometry(crate::state::StateLabelOwner::Edge(&edge.id))
        })
        .flatten();
    let (paint_w, paint_h) = measured_geometry.map_or((w, h), |geometry| {
        (geometry.width_px(), geometry.height_px())
    });
    viewport.include_rect(
        state_svg_rect(-paint_w / 2.0, -paint_h / 2.0, paint_w, paint_h) + anchor,
        0.0,
    )?;
    let center = kurbo::Point::new(label_position.x + origin_x, label_position.y + origin_y);
    let bounds = kurbo::Rect::from_center_size((0.0, 0.0), (w, h));
    let caption = state_transition_caption(ctx, bounds, center)?;
    if let Some(plate) = caption.plate {
        viewport.include_rect(plate.paint_bounds() + anchor, 0.0)?;
    }
    #[cfg(feature = "native-compact")]
    if viewport.scene.is_some() {
        use super::compact;
        let Some((scene, origin)) = viewport.scene_origin() else {
            return Ok(());
        };
        let compatibility = ctx.style_plan.compatibility();
        let mut items = Vec::new();
        if let Some(plate) = caption.plate {
            items.push(compact::backplate(plate));
        } else if compatibility.native_edge_label_paint.is_none()
            && let Some(fill) = compact::color(if ctx.html_labels {
                &compatibility.edge_label_background
            } else {
                &compatibility.label_background
            })?
        {
            items.push(compact::rect(
                bounds,
                0.0,
                merman_render_core::paint_scene::ScenePaint {
                    fill: Some(fill),
                    stroke: None,
                },
            ));
        }
        compact::Label {
            text: label_text,
            measured: measured_geometry,
            position: [
                0.0,
                if measured_geometry.is_some() || ctx.html_labels {
                    -h / 2.0
                } else {
                    0.0
                },
            ],
            centered: true,
            style: ctx.style_plan.base_text_style(),
            ink: caption.ink.unwrap_or(&compatibility.transition_label_color),
        }
        .append(&mut items, ctx)?;
        return scene.push(
            ctx,
            Some(&edge.id),
            compact::SceneRole::EdgeLabel,
            origin + anchor,
            items,
            None,
        );
    }
    let html_inset_backdrop =
        if ctx.html_labels && ctx.uses_canonical_routes() && w > 0.0 && h > 0.0 {
            let inset = ctx.style_plan.shoal_html_edge_label_inset();
            (inset > 0.0).then_some((
                inset,
                ctx.style_plan
                    .compatibility()
                    .edge_label_background
                    .as_str(),
            ))
        } else {
            None
        };

    let _ = write!(
        out,
        r#"<g class="edgeLabel" transform="translate({}, {})">"#,
        fmt_display(label_position.x),
        fmt_display(label_position.y),
    );
    let native_background = ctx.style_plan.compatibility().native_edge_label_paint;
    let mut adaptive_label_style = String::new();
    if native_background.is_some() {
        if let Some(ink) = caption.ink {
            adaptive_label_style = if ctx.html_labels {
                format!("color:{ink} !important;")
            } else {
                format!("fill:{ink};")
            };
        }
        if let Some(backplate) = caption.plate {
            let _ = backplate.write(out);
        }
        out.checkpoint()?;
    }
    write_visible_edge_label(
        out,
        &edge.id,
        label_text,
        measured_geometry,
        w,
        h,
        ctx.html_labels,
        native_background.is_some(),
        &adaptive_label_style,
        "",
        html_inset_backdrop,
        None,
        "",
    );
    out.push_str("</g>");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_rounded_end_marker_offset_moves_only_the_terminal_point() {
        let input = vec![
            LayoutPoint { x: 0.0, y: 0.0 },
            LayoutPoint { x: 0.0, y: 20.0 },
            LayoutPoint { x: 20.0, y: 20.0 },
        ];

        let output = state_rounded_end_marker_offset_points(&input, Some("arrow_barb_neo"));

        assert_eq!(output.len(), input.len());
        assert_eq!((output[0].x, output[0].y), (0.0, 0.0));
        assert_eq!((output[1].x, output[1].y), (0.0, 20.0));
        assert!((output[2].x - 14.5).abs() <= 1e-9);
        assert!((output[2].y - 20.0).abs() <= 1e-9);
    }

    #[test]
    fn state_line_with_end_marker_offset_shortens_neo_barb_terminal_point() {
        let input = vec![
            LayoutPoint { x: 0.0, y: 0.0 },
            LayoutPoint { x: 10.0, y: 0.0 },
        ];

        let output = state_line_with_end_marker_offset_points(&input, Some("arrow_barb_neo"));

        assert_eq!(output.len(), 2);
        assert!((output[0].x - 0.0).abs() <= 1e-9);
        assert!((output[0].y - 0.0).abs() <= 1e-9);
        assert!((output[1].x - 4.5).abs() <= 1e-9);
        assert!((output[1].y - 0.0).abs() <= 1e-9);
    }

    #[test]
    fn state_updated_path_labels_use_points_before_curve_projection() {
        let label_path_points = vec![
            LayoutPoint { x: 0.0, y: 0.0 },
            LayoutPoint { x: 0.0, y: 20.0 },
            LayoutPoint { x: 20.0, y: 20.0 },
        ];
        let geometry = state_edge_finish_geometry(
            label_path_points.clone(),
            label_path_points.clone(),
            label_path_points.clone(),
            Some("arrow_barb_neo"),
            None,
            "basis",
            true,
        );

        assert_eq!(geometry.label_path_points.len(), label_path_points.len());
        for (actual, expected) in geometry.label_path_points.iter().zip(&label_path_points) {
            assert_eq!((actual.x, actual.y), (expected.x, expected.y));
        }
        assert_ne!(
            geometry.rendered_d,
            curve_basis_path_d(&geometry.label_path_points),
            "fixCorners and marker offsets should affect only the rendered curve"
        );
        let position = position_edge_label(
            LayoutPoint { x: 99.0, y: 99.0 },
            Some(&geometry.original_label_path_points),
            &geometry.label_path_points,
            &geometry.rendered_d,
            geometry.points_were_explicitly_updated,
        );
        assert_eq!((position.x, position.y), (99.0, 99.0));
    }

    #[test]
    fn state_updated_path_labels_preserve_offsets_from_the_unclipped_route() {
        let original = vec![
            LayoutPoint { x: -20.0, y: 0.0 },
            LayoutPoint { x: 0.0, y: 0.0 },
            LayoutPoint { x: 0.0, y: 20.0 },
            LayoutPoint { x: 20.0, y: 20.0 },
        ];
        let clipped = original[1..].to_vec();
        let geometry = state_edge_finish_geometry(
            original,
            clipped.clone(),
            clipped,
            Some("arrow_barb_neo"),
            None,
            "basis",
            true,
        );
        let position = position_edge_label(
            LayoutPoint { x: 99.0, y: 99.0 },
            Some(&geometry.original_label_path_points),
            &geometry.label_path_points,
            &geometry.rendered_d,
            geometry.points_were_explicitly_updated,
        );
        assert_eq!((position.x, position.y), (99.0, 109.0));
    }
}
