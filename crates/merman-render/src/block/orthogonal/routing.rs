//! Solve Block requests by containment scope against a shared obstacle scene.

use super::obstacles::{BaseSpanObstacles, obstacle_of};
use super::{
    Clearance, EdgeClearance, EdgePlacement, Endpoint, Obstacle, ObstacleOwner,
    OperationLayoutWorkControl, Rect, Request, Result, RoutePoint, RouteStyle, SolvedRequest, Vec2,
    Wall, containment, knot_point, parallel_spacing, rect_bounds,
};
use kurbo::Line;
use merman_layout_shoal::geom::{Bounds, Bvh, BvhEntry};
use merman_layout_shoal::ortho::{SpanRouteMode, SpanRouteRequest, route_spans};
use merman_render_core::route_paint::RoutePaintWork;
use merman_render_structured::block::{
    SHOAL_MIN_NODE_CLEARANCE as MIN_NODE_CLEARANCE, SHOAL_ROUGH_SHAFT_OUTSET as ROUGH_SHAFT_OUTSET,
};
use std::ops::ControlFlow;

#[derive(Clone, Copy)]
pub(super) struct RouteClearance {
    pub(super) margin: f64,
    pub(super) node: f64,
    pub(super) rough: f64,
    stroked_search: bool,
}

impl RouteClearance {
    pub(super) fn new(margin: f64, rough_shaft: bool) -> Self {
        let rough = if rough_shaft { ROUGH_SHAFT_OUTSET } else { 0.0 };
        Self {
            margin,
            node: margin.max(MIN_NODE_CLEARANCE) + rough,
            rough,
            stroked_search: false,
        }
    }

    pub(super) fn with_stroked_search(mut self, enabled: bool) -> Self {
        self.stroked_search = enabled;
        self
    }

    pub(super) fn node_outset(self, half_stroke: f64) -> f64 {
        self.margin.max(MIN_NODE_CLEARANCE + half_stroke) + self.rough
    }

    pub(super) fn search_node_outset(self, half_stroke: f64) -> f64 {
        if self.stroked_search {
            self.node_outset(half_stroke)
        } else {
            self.node
        }
    }

    pub(super) fn for_stroke(self, width: f64) -> Self {
        Self {
            node: self.search_node_outset(width / 2.0),
            ..self
        }
    }

    pub(super) fn paint_guard(
        self,
        obstacles: &Clearance,
        placement: EdgePlacement,
    ) -> Result<EdgeClearance<'_>> {
        let [from, to] = placement.bodies.map(Endpoint::Node);
        let half_stroke = placement.stroke_width / 2.0;
        obstacles
            .for_edge(placement.occurrence, (from, to), Vec2::ZERO, half_stroke)
            .with_node_outset(self.node_outset(half_stroke))
            .map_err(|error| RoutePaintWork::unmetered().map_error(error, None))
    }

    pub(super) fn wall_pad(self, owner: ObstacleOwner, endpoints: [u32; 2]) -> f64 {
        if matches!(owner, ObstacleOwner::Node(node) if !endpoints.contains(&node)) {
            self.node
        } else {
            self.margin
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum NodeClearance {
    Hard,
    Padded,
    Soft,
}

impl NodeClearance {
    pub(super) fn bypass(native: bool) -> Self {
        if native { Self::Soft } else { Self::Padded }
    }
}

pub(super) fn order_elastic_requests(
    requests: &mut [Request],
    body_count: usize,
    work: &mut OperationLayoutWorkControl,
) -> Result<()> {
    work.charge_adapter(work.checked_add(body_count, work.checked_mul(requests.len(), 2)?)?)?;
    let mut degree = work.try_filled(body_count, [0u8; 2])?;
    for request in requests.iter() {
        for (slot, body) in request.placement.bodies.into_iter().enumerate() {
            let count = &mut degree[body as usize][slot];
            *count = count.saturating_add(1);
        }
    }
    // Short branches of a fan need their inner elbows before farther branches cross the
    // corridor. Independent requests reserve the longest grid runs first.
    let priority = |request: &Request| {
        let [from, to] = request.placement.bodies.map(|body| degree[body as usize]);
        let fan = from[0] > 1 || to[1] > 1;
        let score = request.score();
        (fan, if fan { score } else { -score })
    };
    requests.sort_unstable_by(|a, b| {
        let (a_fan, a_score) = priority(a);
        let (b_fan, b_score) = priority(b);
        b_fan
            .cmp(&a_fan)
            .then_with(|| a_score.total_cmp(&b_score))
            .then_with(|| a.placement.occurrence.cmp(&b.placement.occurrence))
    });
    Ok(())
}

pub(super) fn solve_requests(
    requests: Vec<Request>,
    walls: &[Wall],
    (clearance, route_style): (RouteClearance, RouteStyle),
    preference: NodeClearance,
    (frames, bounds): (&[Rect], &[Rect]),
    solved: &mut [Option<SolvedRequest>],
    work: &mut OperationLayoutWorkControl,
) -> Result<()> {
    if requests.is_empty() {
        return Ok(());
    }
    let marker_capacity = work.checked_mul(requests.len(), 2)?;
    work.charge_adapter(marker_capacity)?;
    let mut all_markers = work.try_vec_with_capacity(marker_capacity)?;
    all_markers.extend(requests.iter().flat_map(Request::marker_walls).flatten());
    let has_composites = requests.iter().any(|request| {
        request.placement.enclosure().is_some()
            || request.placement.shared_enclosure.is_some()
            || request.placement.exterior_composites != [None; 2]
    });
    let pitch = parallel_spacing(clearance.margin);
    let need_bvh = has_composites
        && !matches!(preference, NodeClearance::Hard)
        && pitch / 2.0 > clearance.node;
    let base = BaseSpanObstacles::new(walls, &all_markers, bounds.len(), need_bvh, work)?;
    if !has_composites {
        let _ = solve_batch(
            requests,
            &base,
            &[],
            (clearance, route_style),
            preference,
            None,
            false,
            solved,
            work,
        )?;
        return Ok(());
    }
    let levels = requests.len().checked_ilog2().map_or(0, |n| n as usize + 1);
    work.charge_adapter(work.checked_mul(requests.len(), levels)?)?;
    let mut ordered = work.try_vec_with_capacity(requests.len())?;
    ordered.extend(requests.into_iter().enumerate());
    let batch_key = |request: &Request| {
        (
            request.placement.enclosure(),
            request.placement.shared_enclosure,
            request.placement.exterior_composites,
        )
    };
    ordered.sort_unstable_by(|(ia, a), (ib, b)| {
        batch_key(a).cmp(&batch_key(b)).then_with(|| ia.cmp(ib))
    });
    let mut iter = ordered.into_iter().peekable();
    while let Some((_, first)) = iter.next() {
        let key = batch_key(&first);
        let mut ext_walls = [Wall {
            rect: Rect::ZERO,
            owner: ObstacleOwner::Node(0),
        }; 2];
        let mut ext_len = 0usize;
        for wall in first.placement.exterior_walls(bounds).into_iter().flatten() {
            ext_walls[ext_len] = wall;
            ext_len += 1;
        }
        // A composite is a wall for its external endpoints. Interior edges and edges
        // leaving descendants still use the existing scope and may cross its boundary.
        work.charge_adapter(ext_len)?;
        let mut batch = work.try_vec_with_capacity(1)?;
        batch.push(first);
        while let Some((_, next)) = iter.next_if(|(_, req)| batch_key(req) == key) {
            work.try_reserve_vec(&mut batch, 1)?;
            batch.push(next);
        }
        if let Some(body) = key.0 {
            let _ = solve_batch(
                batch,
                &base,
                &ext_walls[..ext_len],
                (clearance, route_style),
                preference,
                Some(obstacle_of(frames[body as usize])),
                false,
                solved,
                work,
            )?;
        } else if let Some(body) = key.1 {
            // Try routing descendant-to-descendant edges inside their shared composite
            // first so routes do not needlessly escape and re-enter the enclosing block;
            // any request without an interior path falls back to unbounded routing.
            let soft_rect = frames[body as usize];
            work.charge_adapter(batch.len())?;
            let mut interior = work.try_vec_with_capacity(batch.len())?;
            let mut unbounded = Vec::new();
            for request in batch {
                let inside = request
                    .ends
                    .iter()
                    .all(|end| soft_rect.contains(knot_point(end.anchor)))
                    && request
                        .label
                        .is_none_or(|pass| containment::encloses(soft_rect, pass.bridge()));
                if inside {
                    interior.push(request);
                } else {
                    work.try_reserve_vec(&mut unbounded, 1)?;
                    unbounded.push(request);
                }
            }
            if !interior.is_empty() {
                let unsolved = solve_batch(
                    interior,
                    &base,
                    &ext_walls[..ext_len],
                    (clearance, route_style),
                    preference,
                    Some(obstacle_of(soft_rect)),
                    true,
                    solved,
                    work,
                )?;
                if !unsolved.is_empty() {
                    work.try_reserve_vec(&mut unbounded, unsolved.len())?;
                    unbounded.extend(unsolved);
                }
            }
            if !unbounded.is_empty() {
                let _ = solve_batch(
                    unbounded,
                    &base,
                    &ext_walls[..ext_len],
                    (clearance, route_style),
                    preference,
                    None,
                    false,
                    solved,
                    work,
                )?;
            }
        } else {
            let _ = solve_batch(
                batch,
                &base,
                &ext_walls[..ext_len],
                (clearance, route_style),
                preference,
                None,
                false,
                solved,
                work,
            )?;
        }
    }
    Ok(())
}

#[expect(
    clippy::too_many_arguments,
    reason = "Batch routing shares precomputed base obstacles, frame bounds, and work budget."
)]
fn solve_batch(
    mut requests: Vec<Request>,
    base: &BaseSpanObstacles,
    exterior_walls: &[Wall],
    (clearance, route_style): (RouteClearance, RouteStyle),
    preference: NodeClearance,
    frame: Option<Obstacle>,
    return_unsolved: bool,
    solved: &mut [Option<SolvedRequest>],
    work: &mut OperationLayoutWorkControl,
) -> Result<Vec<Request>> {
    let edge_sep = 2.0 * clearance.margin;
    let pitch = parallel_spacing(clearance.margin);
    let node_outset = if clearance.stroked_search {
        work.charge_adapter(requests.len())?;
        let widest = requests
            .iter()
            .map(|request| request.placement.stroke_width)
            .fold(0.0, f64::max);
        clearance.node_outset(widest / 2.0)
    } else {
        clearance.node
    };
    let hard_outset = node_outset - clearance.margin;
    let preferred_outset = pitch / 2.0 - clearance.margin;
    let prefer_node_clearance = !matches!(preference, NodeClearance::Hard);
    // The span router adds the ordinary obstacle halo. Every pass also includes
    // the foreign-node floor, even when the preferred channel width is unavailable.
    let outsets = (prefer_node_clearance && preferred_outset > hard_outset)
        .then_some(preferred_outset)
        .into_iter()
        .chain([hard_outset]);
    for node_outset in outsets {
        if requests.is_empty() {
            break;
        }
        let [guides, blockers] = base.materialize(exterior_walls, node_outset, work)?;
        let span_capacity = requests.iter().try_fold(requests.len(), |count, request| {
            count.checked_add(usize::from(request.label.is_some()))
        });
        let span_capacity = span_capacity.ok_or_else(|| work.record_arithmetic_overflow())?;
        let mut spans = work.try_vec_with_capacity(span_capacity)?;
        spans.extend(requests.iter().flat_map(Request::spans));
        work.charge_adapter(solved.len())?;
        let mut tracks = work.try_vec_with_capacity(solved.len())?;
        tracks.extend(
            solved
                .iter()
                .flatten()
                // The bypass pass already has the fixed shafts as walls. Score the
                // free routes as tracks to preserve their spacing and crossing costs.
                .filter(|route| !prefer_node_clearance || !route.reserved_shaft)
                .map(|route| route.points.as_slice()),
        );
        let has_retry = node_outset > hard_outset;
        let hard = if has_retry && matches!(preference, NodeClearance::Soft) {
            Some(base.materialize(exterior_walls, hard_outset, work)?)
        } else {
            None
        };
        let mut request = SpanRouteRequest::new(&guides, &spans, edge_sep);
        request.blockers = &blockers;
        request.bounds = frame;
        request.routing = route_style.routing_style();
        request.parallel_spacing = pitch;
        request.trails = &tracks;
        request.mode = match &hard {
            Some([obstacles, blockers]) => SpanRouteMode::SoftClearance {
                obstacles,
                blockers,
            },
            None => SpanRouteMode::Grid,
        };
        let mut paths = route_spans(&request, work)
            .map_err(|error| work.map_shoal_error(error))?
            .into_iter();
        let keep_pending = has_retry || return_unsolved;
        let mut pending = if keep_pending {
            work.try_vec_with_capacity(requests.len())?
        } else {
            Vec::new()
        };
        for request in requests {
            let first = paths.next().flatten();
            let second = if request.label.is_some() {
                paths.next().flatten()
            } else {
                Some(Vec::new())
            };
            if let (Some(first), Some(second)) = (first, second) {
                work.charge_adapter(
                    work.checked_add(work.checked_add(first.len(), second.len())?, 2)?,
                )?;
                let occurrence = request.placement.occurrence;
                let route = request.solve([&first, &second], work)?;
                // Selection has already checked the terminal leads and any caption bridge.
                // The two routed spans use the same floor, so only their join needs checking.
                if simple_path(&route.points, work)? {
                    solved[occurrence] = Some(route);
                    continue;
                }
                if keep_pending {
                    pending.push(route.request);
                }
            } else if keep_pending {
                pending.push(request);
            }
        }
        requests = pending;
    }
    Ok(requests)
}

pub(super) fn simple_path(
    points: &[RoutePoint],
    work: &mut OperationLayoutWorkControl,
) -> Result<bool> {
    work.charge_adapter(points.len())?;
    if points.len() < 2
        || points.windows(3).any(|knots| {
            let u = knot_point(knots[1]) - knot_point(knots[0]);
            let v = knot_point(knots[2]) - knot_point(knots[1]);
            u.cross(v) == 0.0 && u.dot(v) < 0.0
        })
    {
        return Ok(false);
    }
    // Along a monotone axis, nonadjacent runs can only meet in a sequence of
    // legs perpendicular to that axis. The reversal check above proves those
    // consecutive collinear legs cannot double back over one another.
    work.charge_adapter(points.len())?;
    let end = points[points.len() - 1];
    let start = points[0];
    let monotone_x = |a: RoutePoint, b: RoutePoint| {
        if start.x <= end.x {
            a.x <= b.x
        } else {
            a.x >= b.x
        }
    };
    let monotone_y = |a: RoutePoint, b: RoutePoint| {
        if start.y <= end.y {
            a.y <= b.y
        } else {
            a.y >= b.y
        }
    };
    if points.windows(2).all(|p| monotone_x(p[0], p[1]))
        || points.windows(2).all(|p| monotone_y(p[0], p[1]))
    {
        return Ok(true);
    }
    // An approach and departure are solved separately around a caption. Check the
    // joined path, including its terminal leads, before publishing either span.
    let mut legs = work.try_vec_with_capacity(points.len() - 1)?;
    legs.extend(points.windows(2).enumerate().map(|(index, pair)| {
        let line = Line::new(knot_point(pair[0]), knot_point(pair[1]));
        (index, line, Rect::from_points(line.p0, line.p1))
    }));
    let legs = Bvh::build_controlled(legs, |&(_, _, bounds)| rect_bounds(bounds), work)
        .map_err(|error| work.map_shoal_error(error))?;
    let touches = |a: Rect, b: Rect| a.x0 <= b.x1 && b.x0 <= a.x1 && a.y0 <= b.y1 && b.y0 <= a.y1;
    for &(i, a, bounds) in &legs {
        let hit = legs.visit(|entry| -> Result<ControlFlow<(), bool>> {
            work.charge_adapter(1)?;
            match entry {
                BvhEntry::Node(Bounds {
                    x: [x0, x1],
                    y: [y0, y1],
                }) => Ok(ControlFlow::Continue(touches(
                    bounds,
                    Rect::new(x0, y0, x1, y1),
                ))),
                BvhEntry::Item(&(j, b, other)) => {
                    if j > i + 1 && touches(bounds, other) {
                        let u = a.p1 - a.p0;
                        let v = b.p1 - b.p0;
                        let delta = b.p0 - a.p0;
                        let determinant = u.cross(v);
                        let meets = if determinant == 0.0 {
                            delta.cross(u) == 0.0
                        } else {
                            let segment = 0.0..=1.0;
                            segment.contains(&(delta.cross(v) / determinant))
                                && segment.contains(&(delta.cross(u) / determinant))
                        };
                        if meets {
                            return Ok(ControlFlow::Break(()));
                        }
                    }
                    Ok(ControlFlow::Continue(true))
                }
            }
        })?;
        if hit.is_break() {
            return Ok(false);
        }
    }
    Ok(true)
}
