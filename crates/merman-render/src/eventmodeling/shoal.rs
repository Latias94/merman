#![forbid(unsafe_code)]

//! Optional orthogonal obstacle-avoiding relation routing for Event Modeling diagrams.

use std::collections::BTreeMap;
use std::sync::Arc;

use merman_layout_shoal::ortho::{OrthogonalSpan, SpanRouteMode, SpanRouteRequest, route_spans};
use merman_layout_shoal::{Rect, RoutePoint, RoutingStyle, Side};

use super::EventModelingPrepared;
use crate::Result;
use crate::layout_work::OperationLayoutWorkControl;
use crate::model::{EventModelingBoxLayout, EventModelingDiagramLayout};
use crate::resources::OperationWorkMeter;

const EDGE_SEPARATION: f64 = 10.0;
const OBSTACLE_HALO: f64 = EDGE_SEPARATION * 0.5;
const PARALLEL_SPACING: f64 = 8.0;
/// `em-arrowhead` is 10 px long (`markerWidth="10" refX="10"`); keep terminal
/// straight runs comfortably longer than the marker so the arrowhead tail never
/// pokes past a 90-degree bend.
const SOURCE_STUB: f64 = 18.0;
const TARGET_STUB: f64 = 20.0;
const SAME_SIDE_STUB: f64 = 22.0;
const MAX_FACING_MIDPOINT_STUB: f64 = 32.0;
const BOUNDS_PADDING: f64 = 40.0;
const VIEWBOX_MARGIN: f64 = 12.0;
const PORT_MARGIN_FRACTION: f64 = 0.2;
const PORT_SPAN_FRACTION: f64 = 0.6;
const DUPLICATE_EPS: f64 = 1e-9;

#[derive(Clone, Copy)]
struct PortAssignment {
    source_side: Side,
    target_side: Side,
    source_port: [f64; 2],
    target_port: [f64; 2],
}

#[derive(Clone, Copy)]
struct PortSlot {
    relation_idx: usize,
    is_target: bool,
    primary_peer: f64,
    secondary_peer: f64,
}

/// Routes `layout.relations` orthogonally around placed boxes and swimlane headings without
/// moving any box or swimlane. Unroutable relations and self-loops retain their straight-line
/// fallback with an empty `points` vector.
pub(crate) fn route_eventmodeling_relations(
    layout: &mut EventModelingDiagramLayout,
    prepared: &EventModelingPrepared,
    work_meter: &Arc<OperationWorkMeter>,
) -> Result<()> {
    if prepared.is_vertical_fit_width() {
        return Ok(());
    }
    let endpoints = prepared.relation_endpoints();
    if layout.relations.is_empty() || endpoints.len() != layout.relations.len() {
        return Ok(());
    }

    let box_rects: Vec<Option<Rect>> = layout
        .boxes
        .iter()
        .map(|box_layout| {
            finite_obstacle_rect(
                box_layout.x,
                box_layout.y,
                box_layout.width,
                box_layout.height,
            )
        })
        .collect();
    let measured_headings = prepared.heading_rects();
    let heading_rects: Vec<Rect> = if measured_headings.len() == layout.swimlanes.len() {
        measured_headings
            .iter()
            .filter_map(|rect| {
                let [x, y, w, h] = (*rect)?;
                finite_obstacle_rect(x, y, w, h)
            })
            .collect()
    } else {
        layout
            .swimlanes
            .iter()
            .filter(|lane| !lane.label.is_empty())
            .filter_map(|lane| {
                let width = (lane.label.chars().count() as f64 * 8.0).min(lane.width * 0.4);
                (width > 0.0)
                    .then(|| finite_obstacle_rect(lane.x + 24.0, lane.y + 8.0, width, 28.0))
                    .flatten()
            })
            .collect()
    };
    let routing_bounds = expanded_routing_bounds(layout);

    OperationLayoutWorkControl::scope(Arc::clone(work_meter), |work| {
        let assignments = compute_port_assignments(&layout.boxes, endpoints, work)?;
        let total_obstacles = box_rects.len().saturating_add(heading_rects.len());
        work.charge_adapter(total_obstacles)?;
        let mut shared_obstacles = work.try_vec_with_capacity(total_obstacles)?;
        for rect in box_rects.iter().flatten() {
            shared_obstacles.push(*rect);
        }
        shared_obstacles.extend_from_slice(&heading_rects);

        let mut other_boxes = work.try_vec_with_capacity(box_rects.len())?;
        let mut batch_indices: Vec<usize> = work.try_vec_with_capacity(layout.relations.len())?;
        let mut batch_spans: Vec<OrthogonalSpan> =
            work.try_vec_with_capacity(layout.relations.len())?;
        let mut tight_spans: Vec<(usize, OrthogonalSpan)> = Vec::new();
        let mut routed_trails: Vec<Vec<RoutePoint>> =
            work.try_vec_with_capacity(layout.relations.len())?;

        for (rel_idx, (&(source_idx, target_idx), assignment)) in
            endpoints.iter().zip(&assignments).enumerate()
        {
            work.charge_adapter(1)?;
            let Some(port) = *assignment else {
                continue;
            };
            if rel_idx >= layout.relations.len() {
                continue;
            }

            work.charge_adapter(box_rects.len())?;
            other_boxes.clear();
            for (box_idx, rect) in box_rects.iter().enumerate() {
                if box_idx == source_idx || box_idx == target_idx {
                    continue;
                }
                if let Some(rect) = *rect {
                    other_boxes.push(rect);
                }
            }

            let same_side = port.source_side == port.target_side;
            let source_pref = if same_side {
                SAME_SIDE_STUB
            } else {
                SOURCE_STUB
            };
            let target_pref = if same_side {
                SAME_SIDE_STUB
            } else {
                TARGET_STUB
            };
            let source_tip = compute_stub_tip(
                port.source_port,
                port.source_side,
                port.target_port,
                port.target_side,
                source_pref,
                &other_boxes,
            );
            let target_tip = compute_stub_tip(
                port.target_port,
                port.target_side,
                port.source_port,
                port.source_side,
                target_pref,
                &other_boxes,
            );

            // Trivial adjacent connection whose outward stubs meet directly needs no router pass.
            if points_close(source_tip, target_tip) {
                let direct = [RoutePoint::new(
                    source_tip[0],
                    source_tip[1],
                    port.source_side.axis(),
                )];
                if let Some(full_points) =
                    assemble_route_points(port.source_port, &direct, port.target_port)
                {
                    let relation = &mut layout.relations[rel_idx];
                    relation.x1 = port.source_port[0];
                    relation.y1 = port.source_port[1];
                    relation.x2 = port.target_port[0];
                    relation.y2 = port.target_port[1];
                    relation.points = full_points;
                }
                continue;
            }

            let span = OrthogonalSpan {
                start: (
                    RoutePoint::new(source_tip[0], source_tip[1], port.source_side.axis()),
                    port.source_side,
                ),
                end: (
                    RoutePoint::new(target_tip[0], target_tip[1], port.target_side.axis()),
                    port.target_side,
                ),
            };
            work.charge_adapter(shared_obstacles.len())?;
            let tips_clear_all = shared_obstacles.iter().all(|&rect| {
                !point_in_closed_halo(source_tip, rect, OBSTACLE_HALO)
                    && !point_in_closed_halo(target_tip, rect, OBSTACLE_HALO)
            });
            if tips_clear_all {
                batch_indices.push(rel_idx);
                batch_spans.push(span);
            } else {
                work.try_reserve_vec(&mut tight_spans, 1)?;
                tight_spans.push((rel_idx, span));
            }
        }

        // Batch all normal spans whose tips clear every obstacle halo into one `route_spans` call
        // so the router BVH is built once and trails are recorded incrementally (also keeping
        // source/target boxes as solid obstacles so routes never detour back through them).
        if !batch_spans.is_empty() {
            let mut request =
                SpanRouteRequest::new(&shared_obstacles, &batch_spans, EDGE_SEPARATION);
            request.bounds = routing_bounds;
            request.routing = RoutingStyle::Orthogonal;
            request.parallel_spacing = PARALLEL_SPACING;
            request.mode = SpanRouteMode::Grid;
            let solved =
                route_spans(&request, work).map_err(|error| work.map_shoal_error(error))?;
            for (rel_idx, routed) in batch_indices.into_iter().zip(solved) {
                let Some(span_points) = routed else {
                    continue;
                };
                let Some(port) = assignments[rel_idx] else {
                    continue;
                };
                if let Some(full_points) =
                    assemble_route_points(port.source_port, &span_points, port.target_port)
                {
                    let relation = &mut layout.relations[rel_idx];
                    relation.x1 = port.source_port[0];
                    relation.y1 = port.source_port[1];
                    relation.x2 = port.target_port[0];
                    relation.y2 = port.target_port[1];
                    relation.points = full_points;
                    if span_points.len() >= 2 {
                        routed_trails.push(span_points);
                    }
                }
            }
        }

        // Route any tight spans individually, excluding only obstacles whose closed halo contains
        // a terminal tip (preserving all other boxes, including cleared endpoint boxes).
        if !tight_spans.is_empty() {
            let mut obstacles = work.try_vec_with_capacity(shared_obstacles.len())?;
            for (rel_idx, span) in tight_spans {
                let Some(port) = assignments[rel_idx] else {
                    continue;
                };
                let source_tip = [span.start.0.x, span.start.0.y];
                let target_tip = [span.end.0.x, span.end.0.y];
                work.charge_adapter(shared_obstacles.len())?;
                obstacles.clear();
                for &rect in &shared_obstacles {
                    let touches = [source_tip, target_tip]
                        .into_iter()
                        .any(|pt| point_in_closed_halo(pt, rect, OBSTACLE_HALO));
                    if !touches {
                        obstacles.push(rect);
                    }
                }
                work.charge_adapter(routed_trails.len())?;
                let mut trail_slices = work.try_vec_with_capacity(routed_trails.len())?;
                trail_slices.extend(routed_trails.iter().map(Vec::as_slice));
                let mut request =
                    SpanRouteRequest::new(&obstacles, std::slice::from_ref(&span), EDGE_SEPARATION);
                request.bounds = routing_bounds;
                request.routing = RoutingStyle::Orthogonal;
                request.parallel_spacing = PARALLEL_SPACING;
                request.trails = &trail_slices;
                request.mode = SpanRouteMode::Grid;
                let routed = route_spans(&request, work)
                    .map_err(|error| work.map_shoal_error(error))?
                    .into_iter()
                    .next()
                    .flatten();
                let Some(span_points) = routed else {
                    continue;
                };
                if let Some(full_points) =
                    assemble_route_points(port.source_port, &span_points, port.target_port)
                {
                    let relation = &mut layout.relations[rel_idx];
                    relation.x1 = port.source_port[0];
                    relation.y1 = port.source_port[1];
                    relation.x2 = port.target_port[0];
                    relation.y2 = port.target_port[1];
                    relation.points = full_points;
                    if span_points.len() >= 2 {
                        routed_trails.push(span_points);
                    }
                }
            }
        }
        Ok(())
    })?;

    expand_viewbox_for_routes(layout);
    Ok(())
}

fn compute_port_assignments(
    boxes: &[EventModelingBoxLayout],
    endpoints: &[(usize, usize)],
    work: &mut OperationLayoutWorkControl,
) -> Result<Vec<Option<PortAssignment>>> {
    work.charge_adapter(endpoints.len())?;
    let mut sides: Vec<Option<(Side, Side)>> = work.try_filled(endpoints.len(), None)?;
    let mut groups: BTreeMap<(usize, u8), Vec<PortSlot>> = BTreeMap::new();

    for (rel_idx, &(source_idx, target_idx)) in endpoints.iter().enumerate() {
        work.charge_adapter(1)?;
        if source_idx == target_idx {
            continue;
        }
        let (Some(source), Some(target)) = (boxes.get(source_idx), boxes.get(target_idx)) else {
            continue;
        };
        if !box_is_finite(source) || !box_is_finite(target) {
            continue;
        }
        let (source_side, target_side) = if source.swimlane_index == target.swimlane_index {
            work.charge_adapter(boxes.len())?;
            if same_lane_corridor_blocked(source_idx, target_idx, source, target, boxes) {
                (Side::Top, Side::Top)
            } else if source.x < target.x {
                (Side::Right, Side::Left)
            } else {
                (Side::Left, Side::Right)
            }
        } else if source.y < target.y {
            (Side::Bottom, Side::Top)
        } else {
            (Side::Top, Side::Bottom)
        };
        sides[rel_idx] = Some((source_side, target_side));

        let source_center = box_center(source);
        let target_center = box_center(target);
        groups
            .entry((source_idx, side_key(source_side)))
            .or_default()
            .push(make_port_slot(rel_idx, false, source_side, target_center));
        groups
            .entry((target_idx, side_key(target_side)))
            .or_default()
            .push(make_port_slot(rel_idx, true, target_side, source_center));
    }

    let mut assignments: Vec<Option<PortAssignment>> = work.try_filled(endpoints.len(), None)?;
    for (rel_idx, pair) in sides.into_iter().enumerate() {
        if let Some((source_side, target_side)) = pair {
            assignments[rel_idx] = Some(PortAssignment {
                source_side,
                target_side,
                source_port: [0.0, 0.0],
                target_port: [0.0, 0.0],
            });
        }
    }

    for ((box_idx, _), mut slots) in groups {
        let count = slots.len();
        work.charge_adapter(count)?;
        slots.sort_unstable_by(|a, b| {
            a.primary_peer
                .total_cmp(&b.primary_peer)
                .then_with(|| a.secondary_peer.total_cmp(&b.secondary_peer))
                .then_with(|| a.relation_idx.cmp(&b.relation_idx))
                .then_with(|| a.is_target.cmp(&b.is_target))
        });
        let box_layout = &boxes[box_idx];
        for (rank, slot) in slots.into_iter().enumerate() {
            let fraction = if count <= 1 {
                0.5
            } else {
                PORT_MARGIN_FRACTION + PORT_SPAN_FRACTION * (rank as f64 / (count - 1) as f64)
            };
            if let Some(assignment) = assignments[slot.relation_idx].as_mut() {
                let side = if slot.is_target {
                    assignment.target_side
                } else {
                    assignment.source_side
                };
                let point = point_on_box_side(box_layout, side, fraction);
                if slot.is_target {
                    assignment.target_port = point;
                } else {
                    assignment.source_port = point;
                }
            }
        }
    }

    Ok(assignments)
}

fn make_port_slot(
    relation_idx: usize,
    is_target: bool,
    side: Side,
    peer_center: [f64; 2],
) -> PortSlot {
    let (primary_peer, secondary_peer) = match side {
        Side::Left | Side::Right => (peer_center[1], peer_center[0]),
        Side::Top | Side::Bottom => (peer_center[0], peer_center[1]),
    };
    PortSlot {
        relation_idx,
        is_target,
        primary_peer,
        secondary_peer,
    }
}

fn side_key(side: Side) -> u8 {
    match side {
        Side::Top => 0,
        Side::Right => 1,
        Side::Bottom => 2,
        Side::Left => 3,
    }
}

fn box_is_finite(box_layout: &EventModelingBoxLayout) -> bool {
    box_layout.x.is_finite()
        && box_layout.y.is_finite()
        && box_layout.width.is_finite()
        && box_layout.height.is_finite()
        && box_layout.width >= 0.0
        && box_layout.height >= 0.0
        && (box_layout.x + box_layout.width).is_finite()
        && (box_layout.y + box_layout.height).is_finite()
}

fn box_center(box_layout: &EventModelingBoxLayout) -> [f64; 2] {
    [
        box_layout.x + box_layout.width * 0.5,
        box_layout.y + box_layout.height * 0.5,
    ]
}

fn point_on_box_side(box_layout: &EventModelingBoxLayout, side: Side, fraction: f64) -> [f64; 2] {
    match side {
        Side::Top => [box_layout.x + box_layout.width * fraction, box_layout.y],
        Side::Bottom => [
            box_layout.x + box_layout.width * fraction,
            box_layout.y + box_layout.height,
        ],
        Side::Left => [box_layout.x, box_layout.y + box_layout.height * fraction],
        Side::Right => [
            box_layout.x + box_layout.width,
            box_layout.y + box_layout.height * fraction,
        ],
    }
}

fn finite_obstacle_rect(x: f64, y: f64, width: f64, height: f64) -> Option<Rect> {
    if !x.is_finite()
        || !y.is_finite()
        || !width.is_finite()
        || !height.is_finite()
        || width < 0.0
        || height < 0.0
    {
        return None;
    }
    let padded_ok = (x - OBSTACLE_HALO).is_finite()
        && (y - OBSTACLE_HALO).is_finite()
        && (x + width + OBSTACLE_HALO).is_finite()
        && (y + height + OBSTACLE_HALO).is_finite();
    padded_ok.then_some(Rect {
        x,
        y,
        width,
        height,
    })
}

fn expanded_routing_bounds(layout: &EventModelingDiagramLayout) -> Option<Rect> {
    let min_x = layout.viewbox_x - BOUNDS_PADDING;
    let min_y = layout.viewbox_y - BOUNDS_PADDING;
    let max_x = layout.viewbox_x + layout.total_width + BOUNDS_PADDING;
    let max_y = layout.viewbox_y + layout.total_height + BOUNDS_PADDING;
    let width = max_x - min_x;
    let height = max_y - min_y;
    (min_x.is_finite()
        && min_y.is_finite()
        && width.is_finite()
        && height.is_finite()
        && width >= 0.0
        && height >= 0.0)
        .then_some(Rect {
            x: min_x,
            y: min_y,
            width,
            height,
        })
}

fn same_lane_corridor_blocked(
    source_idx: usize,
    target_idx: usize,
    source: &EventModelingBoxLayout,
    target: &EventModelingBoxLayout,
    boxes: &[EventModelingBoxLayout],
) -> bool {
    let (left, right) = if source.x <= target.x {
        (source, target)
    } else {
        (target, source)
    };
    let span_x0 = left.x + left.width;
    let span_x1 = right.x;
    if span_x1 <= span_x0 {
        return true;
    }
    let band_y0 = source.y.min(target.y);
    let band_y1 = (source.y + source.height).max(target.y + target.height);
    boxes.iter().enumerate().any(|(idx, other)| {
        idx != source_idx
            && idx != target_idx
            && box_is_finite(other)
            && other.x + other.width > span_x0 - DUPLICATE_EPS
            && other.x < span_x1 + DUPLICATE_EPS
            && other.y + other.height > band_y0 - DUPLICATE_EPS
            && other.y < band_y1 + DUPLICATE_EPS
    })
}

fn compute_stub_tip(
    port: [f64; 2],
    side: Side,
    peer_port: [f64; 2],
    peer_side: Side,
    preferred: f64,
    obstacles: &[Rect],
) -> [f64; 2] {
    let mut dist = preferred.max(OBSTACLE_HALO);
    let facing_gap = match (side, peer_side) {
        (Side::Right, Side::Left) => Some(peer_port[0] - port[0]),
        (Side::Left, Side::Right) => Some(port[0] - peer_port[0]),
        (Side::Bottom, Side::Top) => Some(peer_port[1] - port[1]),
        (Side::Top, Side::Bottom) => Some(port[1] - peer_port[1]),
        _ => None,
    };
    if let Some(gap) = facing_gap {
        if gap <= 0.0 {
            return port;
        }
        // Center Z-bends neatly in the inter-lane gutter when space allows,
        // while never crossing past the midpoint.
        dist = dist.max((gap * 0.5).min(MAX_FACING_MIDPOINT_STUB));
        dist = dist.min(gap * 0.5);
    }

    let [px, py] = port;
    for &rect in obstacles {
        let x0 = rect.x - OBSTACLE_HALO;
        let x1 = rect.x + rect.width + OBSTACLE_HALO;
        let y0 = rect.y - OBSTACLE_HALO;
        let y1 = rect.y + rect.height + OBSTACLE_HALO;
        match side {
            Side::Right if y0 < py && py < y1 => {
                if x0 >= px {
                    dist = dist.min(x0 - px);
                } else if px < x1 {
                    return port;
                }
            }
            Side::Left if y0 < py && py < y1 => {
                if x1 <= px {
                    dist = dist.min(px - x1);
                } else if px > x0 {
                    return port;
                }
            }
            Side::Bottom if x0 < px && px < x1 => {
                if y0 >= py {
                    dist = dist.min(y0 - py);
                } else if py < y1 {
                    return port;
                }
            }
            Side::Top if x0 < px && px < x1 => {
                if y1 <= py {
                    dist = dist.min(py - y1);
                } else if py > y0 {
                    return port;
                }
            }
            _ => {}
        }
    }

    if dist <= 0.0 {
        return port;
    }
    let tip = match side {
        Side::Top => [px, py - dist],
        Side::Bottom => [px, py + dist],
        Side::Left => [px - dist, py],
        Side::Right => [px + dist, py],
    };
    if !tip[0].is_finite()
        || !tip[1].is_finite()
        || obstacles
            .iter()
            .any(|&rect| point_in_open_halo(tip, rect, OBSTACLE_HALO))
    {
        port
    } else {
        tip
    }
}

fn point_in_open_halo(point: [f64; 2], rect: Rect, halo: f64) -> bool {
    let x0 = rect.x - halo;
    let x1 = rect.x + rect.width + halo;
    let y0 = rect.y - halo;
    let y1 = rect.y + rect.height + halo;
    x0 < point[0] && point[0] < x1 && y0 < point[1] && point[1] < y1
}

fn point_in_closed_halo(point: [f64; 2], rect: Rect, halo: f64) -> bool {
    let x0 = rect.x - halo;
    let x1 = rect.x + rect.width + halo;
    let y0 = rect.y - halo;
    let y1 = rect.y + rect.height + halo;
    x0 <= point[0] && point[0] <= x1 && y0 <= point[1] && point[1] <= y1
}

fn assemble_route_points(
    source_port: [f64; 2],
    span_points: &[RoutePoint],
    target_port: [f64; 2],
) -> Option<Vec<[f64; 2]>> {
    if span_points.is_empty()
        || !source_port[0].is_finite()
        || !source_port[1].is_finite()
        || !target_port[0].is_finite()
        || !target_port[1].is_finite()
        || span_points
            .iter()
            .any(|pt| !pt.x.is_finite() || !pt.y.is_finite())
    {
        return None;
    }

    let mut points = Vec::with_capacity(span_points.len() + 2);
    push_orthogonal_point(&mut points, source_port);
    for pt in span_points {
        push_orthogonal_point(&mut points, [pt.x, pt.y]);
    }
    push_orthogonal_point(&mut points, target_port);

    if points.len() < 2 {
        return None;
    }
    points[0] = source_port;
    if let Some(last) = points.last_mut() {
        *last = target_port;
    }
    Some(points)
}

fn push_orthogonal_point(points: &mut Vec<[f64; 2]>, next: [f64; 2]) {
    if let Some(&last) = points.last()
        && points_close(last, next)
    {
        return;
    }
    if points.len() >= 2 {
        let prev = points[points.len() - 2];
        let mid = points[points.len() - 1];
        let same_x = (prev[0] - mid[0]).abs() <= DUPLICATE_EPS
            && (mid[0] - next[0]).abs() <= DUPLICATE_EPS
            && (mid[1] - prev[1]) * (next[1] - mid[1]) >= 0.0;
        let same_y = (prev[1] - mid[1]).abs() <= DUPLICATE_EPS
            && (mid[1] - next[1]).abs() <= DUPLICATE_EPS
            && (mid[0] - prev[0]) * (next[0] - mid[0]) >= 0.0;
        if same_x || same_y {
            if let Some(last) = points.last_mut() {
                *last = next;
            }
            return;
        }
    }
    points.push(next);
}

fn points_close(a: [f64; 2], b: [f64; 2]) -> bool {
    (a[0] - b[0]).abs() <= DUPLICATE_EPS && (a[1] - b[1]).abs() <= DUPLICATE_EPS
}

fn expand_viewbox_for_routes(layout: &mut EventModelingDiagramLayout) {
    let mut min_x = layout.viewbox_x;
    let mut min_y = layout.viewbox_y;
    let mut max_x = layout.viewbox_x + layout.total_width;
    let mut max_y = layout.viewbox_y + layout.total_height;
    let mut expanded = false;

    for relation in &layout.relations {
        for &[px, py] in &relation.points {
            if !px.is_finite() || !py.is_finite() {
                continue;
            }
            if px - VIEWBOX_MARGIN < min_x {
                min_x = px - VIEWBOX_MARGIN;
                expanded = true;
            }
            if py - VIEWBOX_MARGIN < min_y {
                min_y = py - VIEWBOX_MARGIN;
                expanded = true;
            }
            if px + VIEWBOX_MARGIN > max_x {
                max_x = px + VIEWBOX_MARGIN;
                expanded = true;
            }
            if py + VIEWBOX_MARGIN > max_y {
                max_y = py + VIEWBOX_MARGIN;
                expanded = true;
            }
        }
    }

    let span_w = max_x - min_x;
    let span_h = max_y - min_y;
    if expanded
        && min_x.is_finite()
        && min_y.is_finite()
        && max_x.is_finite()
        && max_y.is_finite()
        && span_w.is_finite()
        && span_h.is_finite()
    {
        layout.viewbox_x = min_x;
        layout.viewbox_y = min_y;
        layout.total_width = span_w.max(1.0);
        layout.total_height = span_h.max(1.0);
        if let Some(bounds) = &mut layout.bounds {
            bounds.min_x = min_x;
            bounds.min_y = min_y;
            bounds.max_x = min_x + layout.total_width;
            bounds.max_y = min_y + layout.total_height;
        }
    }
}
