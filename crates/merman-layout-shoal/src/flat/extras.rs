//! Specialized flat routes, loops, corridors, boundary routes, and labels in canonical Down coordinates.

#[cfg(test)]
mod tests;

use super::ports::{marker_pair_clearance, measured_face_span};
use super::route_scene::{
    along_side, blocks_ortho, checked_centered, checked_rect, edge_nodes, point, simplify_knots,
};
use super::{Component, Drawing, Expanded, canonical_size, to_canonical_port};
use crate::geom::Bounds;
use crate::ortho::{DEFAULT_MAX_ORTHO_GRID_NODES, OrthoRequest, OrthoRouter};
use crate::work::{LayoutResult, Work, filled, push, reserved};
use crate::{
    Axis, Direction, EdgeGeometry, EdgeSpec, Graph, LayoutError, MarkerMetrics, NodeSpec, Options,
    Point, PortSideHint, Rect, RoutePoint, Side, Size, Spacing, WorkError,
};

pub(crate) const NO_CORRIDOR: LayoutError =
    LayoutError::InvalidInput("no open orthogonal corridor between ports");

const PRECISION: LayoutError =
    LayoutError::InvalidInput("extra route exceeds coordinate precision");

fn finite(v: f64) -> LayoutResult<f64> {
    if v.is_finite() {
        Ok(v)
    } else {
        Err(WorkError::ArithmeticOverflow.into())
    }
}

fn rect_bounds(rect: Rect) -> LayoutResult<Bounds> {
    checked_rect(rect, PRECISION)
}

fn centered_bounds(p: Point, size: Size) -> LayoutResult<Bounds> {
    checked_centered(p, size, PRECISION)
}

fn intersects_label(wall: Bounds, label: Bounds) -> bool {
    label.has_area() && wall.overlaps_strictly(label)
}

fn advance(p: Point, side: Side, d: f64) -> LayoutResult<Point> {
    let q = match side {
        Side::Left => Point {
            x: finite(p.x - d)?,
            ..p
        },
        Side::Right => Point {
            x: finite(p.x + d)?,
            ..p
        },
        Side::Top => Point {
            y: finite(p.y - d)?,
            ..p
        },
        Side::Bottom => Point {
            y: finite(p.y + d)?,
            ..p
        },
    };
    if d != 0.0 && p == q {
        return Err(PRECISION);
    }
    Ok(q)
}

fn route_point(p: Point, axis: Axis) -> RoutePoint {
    RoutePoint::new(p.x, p.y, axis)
}

fn projection(p: Point, side: Side) -> f64 {
    along_side(Bounds::between(p, p), side).1
}

fn on_normal_line(p: Point, side: Side, line: f64) -> Point {
    match side {
        Side::Right => Point { x: line, ..p },
        Side::Left => Point { x: -line, ..p },
        Side::Bottom => Point { y: line, ..p },
        Side::Top => Point { y: -line, ..p },
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Owner {
    Node,
    Middle(u32),
    Marker(u32, Side),
    LaneMarker(u32, Side),
    Stroke(u32),
    End,
}

struct Obstacles {
    boxes: Vec<(Owner, Bounds)>,
    strokes: Vec<(u32, Bounds)>,
}

impl Obstacles {
    fn new() -> Self {
        Self {
            boxes: Vec::new(),
            strokes: Vec::new(),
        }
    }

    fn add(&mut self, owner: Owner, bounds: Bounds, work: &mut Work<'_>) -> LayoutResult<()> {
        work.charge(1)?;
        push(&mut self.boxes, (owner, bounds))
    }

    fn iter(&self) -> impl Iterator<Item = (Owner, Bounds)> + '_ {
        self.boxes
            .iter()
            .copied()
            .chain(self.strokes.iter().map(|&(id, b)| (Owner::Stroke(id), b)))
    }

    fn exterior(
        &self,
        mid: Point,
        size: Size,
        gap: f64,
        work: &mut Work<'_>,
    ) -> LayoutResult<Point> {
        let (mut left, mut right) = (mid.x, mid.x);
        for (_, r) in self.iter() {
            work.visit(1)?;
            left = left.min(r.x[0]);
            right = right.max(r.x[1]);
        }
        let room = finite(size.width / 2.0 + gap)?;
        let x = if mid.x - left <= right - mid.x {
            finite((left - room).next_down())?
        } else {
            finite((right + room).next_up())?
        };
        Ok(Point { x, ..mid })
    }

    fn for_route(
        &self,
        edge: u32,
        ports: [Port; 2],
        work: &mut Work<'_>,
    ) -> LayoutResult<RouteWalls> {
        work.charge(self.boxes.len())?;
        let mut rects = reserved(self.boxes.len())?;
        for &(owner, b) in &self.boxes {
            work.visit(1)?;
            let skip = match owner {
                Owner::Middle(id) => id == edge,
                Owner::Marker(id, side) | Owner::LaneMarker(id, side) => {
                    id == edge
                        || ports.iter().any(|p| {
                            if p.side != side {
                                return false;
                            }
                            let [lo, hi] = if p.side.axis() == Axis::Horizontal {
                                b.y
                            } else {
                                b.x
                            };
                            let cross = if p.side.axis() == Axis::Horizontal {
                                p.at.y
                            } else {
                                p.at.x
                            };
                            cross >= lo
                                && cross <= hi
                                && projection(p.at, p.side) == along_side(b, p.side).0
                        })
                }
                _ => false,
            };
            if !skip {
                rects.push(b);
            }
        }
        Ok(RouteWalls(rects))
    }

    fn clear_lane_marker(
        &self,
        edge: u32,
        side: Side,
        ink: Bounds,
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        for &(owner, wall) in &self.boxes {
            work.visit(1)?;
            let same_face = matches!(owner, Owner::LaneMarker(id, face)
                if id == edge || (face == side && along_side(wall, side).0 == along_side(ink, side).0));
            if !same_face && intersects_label(wall, ink) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn add_stroke(
        &mut self,
        id: u32,
        edge: &EdgeGeometry,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        let count = edge.points.len().saturating_sub(1);
        work.charge(count)?;
        self.strokes
            .try_reserve(count)
            .map_err(|_| LayoutError::AllocationLimit)?;
        for pair in edge.points.windows(2) {
            work.visit(1)?;
            self.strokes
                .push((id, Bounds::between(point(pair[0]), point(pair[1]))));
        }
        Ok(())
    }

    fn fits(&self, b: Bounds, own_stroke: Option<u32>, work: &mut Work<'_>) -> LayoutResult<bool> {
        for (owner, wall) in self.iter() {
            work.visit(1)?;
            if !matches!(owner, Owner::Stroke(id) if Some(id) == own_stroke)
                && intersects_label(wall, b)
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Slide a measured box along a ray by projecting intersecting walls onto forbidden intervals.
    fn slide(
        &self,
        origin: Point,
        size: Size,
        side: Side,
        max_slide: Option<f64>,
        blocks: impl Fn(Owner) -> bool,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<(Point, f64)>> {
        let initial = centered_bounds(origin, size)?;
        let start = projection(origin, side);
        let half = match side.axis() {
            Axis::Vertical => size.height / 2.0,
            Axis::Horizontal => size.width / 2.0,
        };
        let limit = max_slide.map(|max| finite(start + max)).transpose()?;
        let total = self
            .boxes
            .len()
            .checked_add(self.strokes.len())
            .ok_or(WorkError::ArithmeticOverflow)?;
        work.charge(total)?;
        let mut intervals = reserved(if limit.is_some() { 0 } else { total })?;
        for (owner, b) in self.iter() {
            work.visit(1)?;
            if !blocks(owner) || half <= 0.0 {
                continue;
            }
            let across = match side.axis() {
                Axis::Vertical => initial.x[0] < b.x[1] && b.x[0] < initial.x[1],
                Axis::Horizontal => initial.y[0] < b.y[1] && b.y[0] < initial.y[1],
            };
            if across {
                let (lo, hi) = along_side(b, side);
                let hi = finite(hi + half)?;
                if hi <= start {
                    continue;
                }
                let lo = finite(lo - half)?;
                if limit.is_none_or(|lim| lo < lim) {
                    push(&mut intervals, (lo, hi))?;
                }
            }
        }
        work.charge_sort(intervals.len())?;
        intervals.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        let mut at = start;
        for (lo, hi) in intervals {
            work.visit(1)?;
            if at <= lo {
                break;
            }
            if at < hi {
                if limit.is_some_and(|lim| hi > lim) {
                    return Ok(None);
                }
                at = finite(hi.next_up().min(limit.unwrap_or(f64::INFINITY)))?;
            }
        }
        let center = on_normal_line(origin, side, at);
        if limit == Some(at) && at != start {
            let label = centered_bounds(center, size)?;
            for (owner, wall) in self.iter() {
                work.visit(1)?;
                if blocks(owner) && intersects_label(wall, label) {
                    return Ok(None);
                }
            }
        }
        Ok(Some((center, finite(at - start)?)))
    }
}

struct RouteWalls(Vec<Bounds>);

impl RouteWalls {
    fn clear_leg(&self, a: Point, b: Point, work: &mut Work<'_>) -> LayoutResult<bool> {
        if a.x != b.x && a.y != b.y {
            return Ok(false);
        }
        for &wall in &self.0 {
            work.visit(1)?;
            if blocks_ortho(wall, a, b) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn clear_path(&self, points: &[Point], work: &mut Work<'_>) -> LayoutResult<bool> {
        for p in points.windows(2) {
            if !self.clear_leg(p[0], p[1], work)? {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

pub(crate) fn route_corridor(
    start: Point,
    end: Point,
    via: &[Point],
    obstacles: &[Rect],
    gap: f64,
    work: &mut Work<'_>,
) -> LayoutResult<Vec<Point>> {
    work.charge(obstacles.len())?;
    let mut bounds = reserved(obstacles.len())?;
    for &rect in obstacles {
        work.visit(1)?;
        bounds.push(rect_bounds(rect)?);
    }
    corridor_path(
        start,
        end,
        via,
        &RouteWalls(bounds),
        gap,
        DEFAULT_MAX_ORTHO_GRID_NODES,
        work,
    )
}

fn corridor_path(
    start: Point,
    end: Point,
    via: &[Point],
    walls: &RouteWalls,
    gap: f64,
    max_ortho_grid_nodes: usize,
    work: &mut Work<'_>,
) -> LayoutResult<Vec<Point>> {
    let mut path = Vec::new();
    let mut build = |walls: &RouteWalls, work: &mut Work<'_>| -> LayoutResult<()> {
        path.clear();
        let mut previous = start;
        for &next in via.iter().chain(std::iter::once(&end)) {
            corridor_connect(
                &mut path,
                previous,
                next,
                walls,
                gap,
                max_ortho_grid_nodes,
                work,
            )?;
            previous = next;
        }
        Ok(())
    };
    if gap > 0.0 {
        work.charge(walls.0.len())?;
        let mut halos = reserved(walls.0.len())?;
        for &r in &walls.0 {
            let mut margin = gap;
            for &p in [start, end].iter().chain(via) {
                work.visit(1)?;
                margin = margin.min(
                    (r.x[0] - p.x)
                        .max(p.x - r.x[1])
                        .max(r.y[0] - p.y)
                        .max(p.y - r.y[1])
                        .max(0.0),
                );
            }
            halos.push(Bounds {
                x: [finite(r.x[0] - margin)?, finite(r.x[1] + margin)?],
                y: [finite(r.y[0] - margin)?, finite(r.y[1] + margin)?],
            });
        }
        match build(&RouteWalls(halos), work) {
            Ok(()) => return Ok(path),
            Err(NO_CORRIDOR) => {}
            Err(err) => return Err(err),
        }
    }
    build(walls, work)?;
    Ok(path)
}

fn emit(out: &mut Vec<Point>, points: &[Point]) -> LayoutResult<()> {
    for &p in points {
        if out.last() != Some(&p) {
            push(out, p)?;
        }
    }
    Ok(())
}

fn corridor_connect(
    out: &mut Vec<Point>,
    a: Point,
    b: Point,
    walls: &RouteWalls,
    gap: f64,
    max_ortho_grid_nodes: usize,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    if a == b {
        return emit(out, &[a]);
    }
    for turn in [Point { x: a.x, y: b.y }, Point { x: b.x, y: a.y }] {
        let path = [a, turn, b];
        if walls.clear_path(&path, work)? {
            return emit(out, &path);
        }
    }
    let mut outer = Bounds::between(a, b);
    for &r in &walls.0 {
        work.visit(1)?;
        outer = outer.union(r);
    }
    let mut best = None;
    for (p, q) in [
        (
            Point {
                x: finite(outer.x[0] - gap)?,
                ..a
            },
            Point {
                x: finite(outer.x[0] - gap)?,
                ..b
            },
        ),
        (
            Point {
                x: finite(outer.x[1] + gap)?,
                ..a
            },
            Point {
                x: finite(outer.x[1] + gap)?,
                ..b
            },
        ),
        (
            Point {
                y: finite(outer.y[0] - gap)?,
                ..a
            },
            Point {
                y: finite(outer.y[0] - gap)?,
                ..b
            },
        ),
        (
            Point {
                y: finite(outer.y[1] + gap)?,
                ..a
            },
            Point {
                y: finite(outer.y[1] + gap)?,
                ..b
            },
        ),
    ] {
        let candidate = [a, p, q, b];
        let cost = finite(
            candidate
                .windows(2)
                .map(|s| (s[0].x - s[1].x).abs() + (s[0].y - s[1].y).abs())
                .sum(),
        )?;
        if best.as_ref().is_none_or(|(old, _)| cost < *old) && walls.clear_path(&candidate, work)? {
            best = Some((cost, candidate));
        }
    }
    if let Some((_, path)) = best {
        return emit(out, &path);
    }
    if let Some(local) = local_ortho(a, b, walls, gap, max_ortho_grid_nodes, work)? {
        return emit(out, &local);
    }
    if let Some(routed) = route_ortho(a, b, &walls.0, None, max_ortho_grid_nodes, work)? {
        return emit(out, &routed);
    }
    let fallback = perimeter_fallback(a, b, outer, walls, gap, work)?.ok_or(NO_CORRIDOR)?;
    emit(out, &fallback)
}

#[derive(Clone, Copy)]
struct PerimeterEscape {
    side: Side,
    bend: Option<Point>,
    rail: Point,
}

fn find_clear_coordinate(
    coord: f64,
    lo: f64,
    hi: f64,
    intervals: &mut [(f64, f64)],
    work: &mut Work<'_>,
) -> LayoutResult<Option<f64>> {
    if lo > hi {
        return Ok(None);
    }
    work.charge_sort(intervals.len())?;
    intervals.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)));
    let mut covered_end = lo;
    let mut best: Option<(f64, f64)> = None;
    let mut consider = |g_lo: f64, g_hi: f64| {
        if g_lo <= g_hi {
            // Prefer an interior midpoint away from obstacle faces when the gap has positive
            // width, or the closest clear point to `coord` inside the open sub-interval.
            let candidate = if g_hi > g_lo {
                coord.clamp(g_lo, g_hi)
            } else {
                g_lo
            };
            let dist = (candidate - coord).abs();
            if best.is_none_or(|(old_dist, _)| dist < old_dist) {
                best = Some((dist, candidate));
            }
        }
    };
    for &(start, end) in intervals.iter() {
        work.visit(1)?;
        if end <= covered_end {
            continue;
        }
        if start >= covered_end {
            consider(covered_end, start.min(hi));
        }
        covered_end = covered_end.max(end);
        if covered_end > hi {
            break;
        }
    }
    if covered_end <= hi {
        consider(covered_end, hi);
    }
    Ok(best.map(|(_, value)| value))
}

fn perimeter_escapes(
    p: Point,
    rails: [f64; 4], // [top, right, bottom, left] matching Side as usize
    walls: &RouteWalls,
    work: &mut Work<'_>,
) -> LayoutResult<[Option<PerimeterEscape>; 4]> {
    let [top, right, bottom, left] = rails;
    let mut stop_left = f64::NEG_INFINITY;
    let mut stop_right = f64::INFINITY;
    let mut stop_top = f64::NEG_INFINITY;
    let mut stop_bottom = f64::INFINITY;
    let rail_pts = [
        Point { x: p.x, y: top },
        Point { x: right, y: p.y },
        Point { x: p.x, y: bottom },
        Point { x: left, y: p.y },
    ];
    for &w in &walls.0 {
        work.visit(1)?;
        if blocks_ortho(w, p, rail_pts[Side::Left as usize]) {
            stop_left = stop_left.max(w.x[1].min(p.x));
        }
        if blocks_ortho(w, p, rail_pts[Side::Right as usize]) {
            stop_right = stop_right.min(w.x[0].max(p.x));
        }
        if blocks_ortho(w, p, rail_pts[Side::Top as usize]) {
            stop_top = stop_top.max(w.y[1].min(p.y));
        }
        if blocks_ortho(w, p, rail_pts[Side::Bottom as usize]) {
            stop_bottom = stop_bottom.min(w.y[0].max(p.y));
        }
    }
    let mut out = [None; 4];
    if stop_top == f64::NEG_INFINITY {
        out[Side::Top as usize] = Some(PerimeterEscape {
            side: Side::Top,
            bend: None,
            rail: rail_pts[Side::Top as usize],
        });
    }
    if stop_right == f64::INFINITY {
        out[Side::Right as usize] = Some(PerimeterEscape {
            side: Side::Right,
            bend: None,
            rail: rail_pts[Side::Right as usize],
        });
    }
    if stop_bottom == f64::INFINITY {
        out[Side::Bottom as usize] = Some(PerimeterEscape {
            side: Side::Bottom,
            bend: None,
            rail: rail_pts[Side::Bottom as usize],
        });
    }
    if stop_left == f64::NEG_INFINITY {
        out[Side::Left as usize] = Some(PerimeterEscape {
            side: Side::Left,
            bend: None,
            rail: rail_pts[Side::Left as usize],
        });
    }
    if out.iter().any(Option::is_some) {
        return Ok(out);
    }
    // All four direct rays hit an obstacle (e.g. a dense staggered flat layout whose
    // OrthoRouter exceeded `max_ortho_grid_nodes`). Search for a 1-bend escape along the
    // open vertical/horizontal span around `p` into a clear cross-corridor to the perimeter.
    let y_lo = stop_top.max(top);
    let y_hi = stop_bottom.min(bottom);
    let x_lo = stop_left.max(left);
    let x_hi = stop_right.min(right);
    let mut intervals = Vec::<(f64, f64)>::new();
    for (side, target_x) in [(Side::Left, left), (Side::Right, right)] {
        if y_lo > y_hi {
            continue;
        }
        intervals.clear();
        let (rx0, rx1) = (p.x.min(target_x), p.x.max(target_x));
        for &w in &walls.0 {
            work.visit(1)?;
            if rx0 < w.x[1] && w.x[0] < rx1 && w.y[0] < y_hi && y_lo < w.y[1] {
                push(&mut intervals, (w.y[0], w.y[1]))?;
            }
        }
        if let Some(y) = find_clear_coordinate(p.y, y_lo, y_hi, &mut intervals, work)? {
            let bend = Point { x: p.x, y };
            let rail = Point { x: target_x, y };
            if walls.clear_path(&[p, bend, rail], work)? {
                out[side as usize] = Some(PerimeterEscape {
                    side,
                    bend: (bend != p).then_some(bend),
                    rail,
                });
            }
        }
    }
    for (side, target_y) in [(Side::Top, top), (Side::Bottom, bottom)] {
        if x_lo > x_hi {
            continue;
        }
        intervals.clear();
        let (ry0, ry1) = (p.y.min(target_y), p.y.max(target_y));
        for &w in &walls.0 {
            work.visit(1)?;
            if ry0 < w.y[1] && w.y[0] < ry1 && w.x[0] < x_hi && x_lo < w.x[1] {
                push(&mut intervals, (w.x[0], w.x[1]))?;
            }
        }
        if let Some(x) = find_clear_coordinate(p.x, x_lo, x_hi, &mut intervals, work)? {
            let bend = Point { x, y: p.y };
            let rail = Point { x, y: target_y };
            if walls.clear_path(&[p, bend, rail], work)? {
                out[side as usize] = Some(PerimeterEscape {
                    side,
                    bend: (bend != p).then_some(bend),
                    rail,
                });
            }
        }
    }
    Ok(out)
}

fn perimeter_fallback(
    a: Point,
    b: Point,
    outer: Bounds,
    walls: &RouteWalls,
    gap: f64,
    work: &mut Work<'_>,
) -> LayoutResult<Option<Vec<Point>>> {
    let left = finite(if gap > 0.0 {
        outer.x[0] - gap
    } else {
        outer.x[0].next_down()
    })?;
    let right = finite(if gap > 0.0 {
        outer.x[1] + gap
    } else {
        outer.x[1].next_up()
    })?;
    let top = finite(if gap > 0.0 {
        outer.y[0] - gap
    } else {
        outer.y[0].next_down()
    })?;
    let bottom = finite(if gap > 0.0 {
        outer.y[1] + gap
    } else {
        outer.y[1].next_up()
    })?;
    let rails = [top, right, bottom, left];
    let escapes_a = perimeter_escapes(a, rails, walls, work)?;
    if !escapes_a.iter().any(Option::is_some) {
        return Ok(None);
    }
    let escapes_b = perimeter_escapes(b, rails, walls, work)?;
    if !escapes_b.iter().any(Option::is_some) {
        return Ok(None);
    }
    let corner = |s1: Side, s2: Side| -> Point {
        let x = if s1 == Side::Left || s2 == Side::Left {
            left
        } else {
            right
        };
        let y = if s1 == Side::Top || s2 == Side::Top {
            top
        } else {
            bottom
        };
        Point { x, y }
    };
    let mut best: Option<(f64, Vec<Point>)> = None;
    let mut candidate = Vec::<Point>::with_capacity(8);
    let mut consider = |ea: PerimeterEscape,
                        eb: PerimeterEscape,
                        mids: &[Point],
                        work: &mut Work<'_>|
     -> LayoutResult<()> {
        candidate.clear();
        emit(&mut candidate, &[a])?;
        if let Some(bend) = ea.bend {
            emit(&mut candidate, &[bend])?;
        }
        emit(&mut candidate, &[ea.rail])?;
        emit(&mut candidate, mids)?;
        emit(&mut candidate, &[eb.rail])?;
        if let Some(bend) = eb.bend {
            emit(&mut candidate, &[bend])?;
        }
        emit(&mut candidate, &[b])?;
        let cost = finite(
            candidate
                .windows(2)
                .map(|s| (s[0].x - s[1].x).abs() + (s[0].y - s[1].y).abs())
                .sum(),
        )?;
        if best.as_ref().is_none_or(|(old, _)| cost < *old) && walls.clear_path(&candidate, work)? {
            best = Some((cost, candidate.clone()));
        }
        Ok(())
    };
    for ea in escapes_a.into_iter().flatten() {
        for eb in escapes_b.into_iter().flatten() {
            if ea.side == eb.side {
                consider(ea, eb, &[], work)?;
            } else if ea.side.axis() != eb.side.axis() {
                consider(ea, eb, &[corner(ea.side, eb.side)], work)?;
            } else if ea.side.axis() == Axis::Vertical {
                for rail_side in [Side::Left, Side::Right] {
                    consider(
                        ea,
                        eb,
                        &[corner(ea.side, rail_side), corner(eb.side, rail_side)],
                        work,
                    )?;
                }
            } else {
                for rail_side in [Side::Top, Side::Bottom] {
                    consider(
                        ea,
                        eb,
                        &[corner(ea.side, rail_side), corner(eb.side, rail_side)],
                        work,
                    )?;
                }
            }
        }
    }
    Ok(best.map(|(_, path)| path))
}

fn bounds_to_rect(b: Bounds) -> LayoutResult<Option<Rect>> {
    if !b.has_area() {
        return Ok(None);
    }
    let mut width = finite(b.x[1] - b.x[0])?;
    let mut height = finite(b.y[1] - b.y[0])?;
    while b.x[0] + width < b.x[1] {
        width = finite(width.next_up())?;
    }
    while b.y[0] + height < b.y[1] {
        height = finite(height.next_up())?;
    }
    Ok((width > 0.0 && height > 0.0).then_some(Rect {
        x: b.x[0],
        y: b.y[0],
        width,
        height,
    }))
}

fn norm_bits(v: f64) -> u64 {
    if v == 0.0 {
        0.0_f64.to_bits()
    } else {
        v.to_bits()
    }
}

fn route_ortho(
    a: Point,
    b: Point,
    walls: &[Bounds],
    frame: Option<Rect>,
    max_ortho_grid_nodes: usize,
    work: &mut Work<'_>,
) -> LayoutResult<Option<Vec<Point>>> {
    work.charge(walls.len())?;
    let mut rects = reserved(walls.len())?;
    for &wall in walls {
        work.visit(1)?;
        if let Some(rect) = bounds_to_rect(wall)? {
            rects.push(rect);
        }
    }
    let key = |r: &Rect| {
        (
            norm_bits(r.x),
            norm_bits(r.y),
            norm_bits(r.width),
            norm_bits(r.height),
        )
    };
    work.charge_sort(rects.len())?;
    rects.sort_unstable_by_key(key);
    rects.dedup_by(|x, y| key(x) == key(y));
    let mut router = OrthoRouter::new(&rects, 0.0, max_ortho_grid_nodes, work)?;
    let Some(knots) = router.route(
        OrthoRequest {
            start: route_point(a, Axis::Vertical),
            end: route_point(b, Axis::Vertical),
            start_side: None,
            end_side: None,
            bounds: frame,
        },
        work,
    )?
    else {
        return Ok(None);
    };
    work.charge(knots.len())?;
    let mut out = reserved(knots.len())?;
    out.extend(knots.into_iter().map(point));
    Ok(Some(out))
}

fn local_ortho(
    a: Point,
    b: Point,
    walls: &RouteWalls,
    gap: f64,
    max_ortho_grid_nodes: usize,
    work: &mut Work<'_>,
) -> LayoutResult<Option<Vec<Point>>> {
    if gap <= 0.0 {
        return Ok(None);
    }
    let extent = Bounds::between(a, b);
    let window = Bounds {
        x: [extent.x[0] - gap, extent.x[1] + gap],
        y: [extent.y[0] - gap, extent.y[1] + gap],
    };
    let Some(frame) = window
        .finite()
        .then(|| bounds_to_rect(window))
        .transpose()?
        .flatten()
    else {
        return Ok(None);
    };
    let mut local = Vec::new();
    for &wall in &walls.0 {
        work.visit(1)?;
        if wall.overlaps(window) {
            if local.len() == walls.0.len() / 2 {
                return Ok(None);
            }
            push(&mut local, wall)?;
        }
    }
    let Some(candidate) = route_ortho(a, b, &local, Some(frame), max_ortho_grid_nodes, work)?
    else {
        return Ok(None);
    };
    let margin = [
        extent.x[0] - window.x[0],
        window.x[1] - extent.x[1],
        extent.y[0] - window.y[0],
        window.y[1] - extent.y[1],
    ]
    .into_iter()
    .map(f64::next_down)
    .fold(gap, f64::min);
    let direct = ((extent.x[1] - extent.x[0]).next_down()
        + (extent.y[1] - extent.y[0]).next_down())
    .next_down();
    let exit_length = (direct + 2.0 * margin).next_down();
    let mut length = 0.0;
    for [from, to] in candidate.array_windows() {
        work.visit(1)?;
        let leg = (to.x - from.x).abs().max((to.y - from.y).abs());
        length = (length + leg.next_up()).next_up();
    }
    Ok((length < exit_length).then_some(candidate))
}

#[derive(Clone, Copy, PartialEq)]
struct Port {
    at: Point,
    side: Side,
}

impl Port {
    fn marker(self, m: MarkerMetrics) -> LayoutResult<Bounds> {
        let b = Bounds::marker(self.at, self.side, m);
        if !b.finite() {
            return Err(WorkError::ArithmeticOverflow.into());
        }
        let collapsed = match self.side.axis() {
            Axis::Horizontal => {
                (m.length > 0.0 && b.x[0] >= b.x[1]) || (m.width > 0.0 && b.y[0] >= b.y[1])
            }
            Axis::Vertical => {
                (m.length > 0.0 && b.y[0] >= b.y[1]) || (m.width > 0.0 && b.x[0] >= b.x[1])
            }
        };
        if collapsed {
            return Err(PRECISION);
        }
        Ok(b)
    }

    fn stub(
        self,
        marker: MarkerMetrics,
        gap: f64,
        walls: &RouteWalls,
        work: &mut Work<'_>,
    ) -> LayoutResult<Point> {
        let desired = finite(marker.length + gap)?;
        let mut tip = advance(self.at, self.side, desired)?;
        for &b in &walls.0 {
            work.visit(1)?;
            if blocks_ortho(b, self.at, tip) {
                match self.side {
                    Side::Right => tip.x = b.x[0].max(self.at.x),
                    Side::Left => tip.x = b.x[1].min(self.at.x),
                    Side::Bottom => tip.y = b.y[0].max(self.at.y),
                    Side::Top => tip.y = b.y[1].min(self.at.y),
                }
            }
        }
        let room = (tip.x - self.at.x).abs() + (tip.y - self.at.y).abs();
        let tol = f64::EPSILON * (1.0 + self.at.x.abs() + self.at.y.abs()) * 4.0;
        if (room < marker.length && marker.length - room > tol) || (desired > 0.0 && room == 0.0) {
            return Err(LayoutError::InvalidInput(
                "requested port has no room for its marker shaft",
            ));
        }
        Ok(tip)
    }
}

fn old_ports(edge: &EdgeGeometry) -> LayoutResult<[Port; 2]> {
    let first = edge
        .points
        .first()
        .ok_or(LayoutError::InvalidInput("missing source contact"))?;
    let last = edge
        .points
        .last()
        .ok_or(LayoutError::InvalidInput("missing target contact"))?;
    Ok([
        Port {
            at: point(*first),
            side: edge.ports.0,
        },
        Port {
            at: point(*last),
            side: edge.ports.1,
        },
    ])
}

fn face_anchor_offset(node: &NodeSpec, side: Side, dir: Direction) -> Option<f64> {
    let offset = node.anchor_y? - node.size.height / 2.0;
    [Side::Left, Side::Right].into_iter().find_map(|s| {
        match to_canonical_port(dir, PortSideHint::FixedOffset { side: s, offset }) {
            PortSideHint::FixedOffset { side: face, offset } if face == side => Some(offset),
            _ => None,
        }
    })
}

fn resolve(
    old: Port,
    hint: PortSideHint,
    node: &NodeSpec,
    rect: Rect,
    dir: Direction,
) -> LayoutResult<Port> {
    let (side, mut offset) = match to_canonical_port(dir, hint) {
        PortSideHint::Auto => (old.side, None),
        PortSideHint::Side(s) => (s, None),
        PortSideHint::FixedOffset { side, offset } => (side, Some(offset)),
    };
    if offset.is_none() {
        offset = face_anchor_offset(node, side, dir);
    }
    if side == old.side && offset.is_none() {
        return Ok(old);
    }
    on_face(rect, side, offset.unwrap_or_default())
}

fn on_face(rect: Rect, side: Side, off: f64) -> LayoutResult<Port> {
    let c = rect.center();
    let at = match side {
        Side::Left => Point {
            x: rect.x,
            y: finite(c.y + off)?,
        },
        Side::Right => Point {
            x: finite(rect.x + rect.width)?,
            y: finite(c.y + off)?,
        },
        Side::Top => Point {
            x: finite(c.x + off)?,
            y: rect.y,
        },
        Side::Bottom => Point {
            x: finite(c.x + off)?,
            y: finite(rect.y + rect.height)?,
        },
    };
    Ok(Port { at, side })
}

fn ring(fork: Point, outer: Point, across: Side, radius: f64) -> LayoutResult<[Point; 6]> {
    Ok([
        fork,
        advance(fork, across, -radius)?,
        advance(outer, across, -radius)?,
        advance(outer, across, radius)?,
        advance(fork, across, radius)?,
        fork,
    ])
}

#[allow(clippy::too_many_arguments)]
fn draw_slotted_loop(
    edge: &mut EdgeGeometry,
    ports: [Port; 2],
    spec: &EdgeSpec,
    depth: f64,
    slot: (usize, usize),
    spacing: &Spacing,
    walls: &RouteWalls,
    max_ortho_grid_nodes: usize,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    let [a, b] = ports;
    if a == b {
        let marker = MarkerMetrics {
            length: spec.start_marker.length.max(spec.end_marker.length),
            width: 0.0,
        };
        let path = coincident_loop_path(
            a,
            marker,
            depth,
            slot,
            spacing,
            walls,
            max_ortho_grid_nodes,
            work,
        )?;
        return write_route(edge, ports, &path, work);
    }
    let mut via = [advance(a.at, a.side, depth)?, advance(b.at, b.side, depth)?];
    for p in &mut via {
        let (mut blocked, mut far) = (false, projection(*p, a.side));
        for &wall in &walls.0 {
            work.visit(1)?;
            blocked |= wall.x[0] < p.x && p.x < wall.x[1] && wall.y[0] < p.y && p.y < wall.y[1];
            far = far.max(along_side(wall, a.side).1);
        }
        if blocked {
            *p = on_normal_line(*p, a.side, finite(far + spacing.edge)?);
        }
    }
    redraw(
        edge,
        ports,
        spec,
        &via,
        spacing.edge,
        walls,
        max_ortho_grid_nodes,
        work,
    )
}

#[allow(clippy::too_many_arguments)]
fn coincident_loop_path(
    port: Port,
    marker: MarkerMetrics,
    depth: f64,
    (nth, side_total): (usize, usize),
    spacing: &Spacing,
    walls: &RouteWalls,
    max_ortho_grid_nodes: usize,
    work: &mut Work<'_>,
) -> LayoutResult<Vec<Point>> {
    let side = port.side;
    let across = match side.axis() {
        Axis::Horizontal => Side::Bottom,
        Axis::Vertical => Side::Right,
    };
    let stacked = side_total > 1;
    let step = spacing
        .port_pitch
        .max(spacing.edge)
        .max(spacing.loop_gap)
        .max(8.0);
    let base_radius = spacing
        .loop_gap
        .max(spacing.edge)
        .max(spacing.port_pitch / 2.0)
        .max(if stacked { 8.0 } else { depth / 4.0 });
    let radius = if stacked {
        finite(base_radius + nth as f64 * step)?
    } else {
        base_radius
    };
    let gap = if marker.length == 0.0 && spacing.edge == 0.0 {
        radius
    } else {
        spacing.edge
    };
    let lead = port.stub(marker, gap, walls, work)?;
    let (fork, outer) = if stacked {
        let fork_inset = finite((side_total - 1 - nth) as f64 * step)?;
        let fork = if fork_inset > 0.0 {
            advance(lead, side, fork_inset)?
        } else {
            lead
        };
        let min_outer = advance(
            lead,
            side,
            finite((side_total - 1) as f64 * step + base_radius + nth as f64 * step)?,
        )?;
        let nominal = advance(port.at, side, depth)?;
        let outer = if projection(nominal, side) > projection(min_outer, side) {
            nominal
        } else {
            min_outer
        };
        (fork, outer)
    } else {
        let nominal = advance(port.at, side, depth)?;
        let outer = if projection(nominal, side) > projection(lead, side) {
            nominal
        } else {
            advance(lead, side, radius)?
        };
        (lead, outer)
    };
    let local = ring(fork, outer, across, radius)?;
    if (fork == lead || walls.clear_leg(lead, fork, work)?) && walls.clear_path(&local, work)? {
        work.charge(local.len())?;
        let mut path = reserved(local.len())?;
        path.extend(local);
        return Ok(path);
    }
    let count = walls
        .0
        .len()
        .checked_add(1)
        .ok_or(WorkError::ArithmeticOverflow)?;
    work.charge(count)?;
    let mut blockers = reserved(count)?;
    let mut far = projection(lead, side);
    for &wall in &walls.0 {
        work.visit(1)?;
        far = far.max(along_side(wall, side).1);
        blockers.push(wall);
    }
    let mut shaft = Bounds::between(port.at, lead);
    if side.axis() == Axis::Horizontal {
        shaft.y = [finite(port.at.y.next_down())?, finite(port.at.y.next_up())?];
    } else {
        shaft.x = [finite(port.at.x.next_down())?, finite(port.at.x.next_up())?];
    }
    match side {
        Side::Right => shaft.x[0] = finite(shaft.x[0].next_down())?,
        Side::Left => shaft.x[1] = finite(shaft.x[1].next_up())?,
        Side::Top => shaft.y[1] = finite(shaft.y[1].next_up())?,
        Side::Bottom => shaft.y[0] = finite(shaft.y[0].next_down())?,
    }
    blockers.push(shaft);
    let fork_extra = if stacked {
        finite((side_total - 1 - nth) as f64 * step)?
    } else {
        0.0
    };
    let exit = finite((far + spacing.edge + fork_extra).max(far.next_up()))?;
    let mut path = corridor_path(
        lead,
        on_normal_line(lead, side, exit),
        &[],
        &RouteWalls(blockers),
        spacing.edge,
        max_ortho_grid_nodes,
        work,
    )?;
    let mut used = 0;
    for p in &mut path {
        work.visit(1)?;
        used += 1;
        if projection(*p, side) >= exit {
            *p = on_normal_line(*p, side, exit);
            break;
        }
    }
    path.truncate(used);
    let fork = path.last().copied().ok_or(NO_CORRIDOR)?;
    let outer_dist = if stacked {
        finite(base_radius + (2 * nth) as f64 * step)?
    } else {
        radius
    };
    let closed = ring(fork, advance(fork, side, outer_dist)?, across, radius)?;
    let extra = used
        .checked_add(closed.len() - 2)
        .ok_or(WorkError::ArithmeticOverflow)?;
    work.charge(extra)?;
    path.try_reserve_exact(extra)
        .map_err(|_| LayoutError::AllocationLimit)?;
    path.extend_from_slice(&closed[1..]);
    for i in (0..used - 1).rev() {
        path.push(path[i]);
    }
    Ok(path)
}

fn place_coincident_loop_label(
    id: u32,
    edge: &EdgeGeometry,
    ports: [Port; 2],
    size: Size,
    gap: f64,
    walls: &Obstacles,
    work: &mut Work<'_>,
) -> LayoutResult<Point> {
    let side = ports[0].side;
    let at = Point {
        x: ports[0].at.x.midpoint(ports[1].at.x),
        y: ports[0].at.y.midpoint(ports[1].at.y),
    };
    let mut front = projection(at, side);
    for &knot in &edge.points {
        work.visit(1)?;
        front = front.max(projection(point(knot), side));
    }
    place_coincident_loop_label_at_front(id, front, ports, size, gap, walls, work)
}

fn place_coincident_loop_label_at_front(
    id: u32,
    front: f64,
    [a, b]: [Port; 2],
    size: Size,
    gap: f64,
    walls: &Obstacles,
    work: &mut Work<'_>,
) -> LayoutResult<Point> {
    let side = a.side;
    let at = Point {
        x: a.at.x.midpoint(b.at.x),
        y: a.at.y.midpoint(b.at.y),
    };
    let half = if side.axis() == Axis::Horizontal {
        size.width / 2.0
    } else {
        size.height / 2.0
    };
    loop_label(
        id,
        on_normal_line(at, side, finite(front + gap + half)?),
        size,
        side,
        walls,
        work,
    )
}

fn loop_geometry(
    rect: Rect,
    node: &NodeSpec,
    l: &super::Loop,
    (nth, side_total, marker_half_width): (usize, usize, f64),
    spec: &EdgeSpec,
    dir: Direction,
    options: &Options,
) -> LayoutResult<EdgeGeometry> {
    let side = l.side;
    let (lo, hi, tangent) = match side.axis() {
        Axis::Horizontal => (rect.y, finite(rect.y + rect.height)?, Axis::Vertical),
        Axis::Vertical => (rect.x, finite(rect.x + rect.width)?, Axis::Horizontal),
    };
    let center = resolve(
        on_face(rect, side, 0.0)?,
        PortSideHint::Auto,
        node,
        rect,
        dir,
    )?
    .at;
    let ordinate = if tangent == Axis::Vertical {
        center.y
    } else {
        center.x
    };
    let extent = (ordinate - lo).min(hi - ordinate).max(0.0);
    let span = measured_face_span(node, side.axis())
        .unwrap_or(hi - lo)
        .min(2.0 * extent);
    let inset = options.spacing.corner_clearance.min((hi - lo) * 0.25);
    let safe = (extent - marker_half_width - inset).max(0.0);
    let offset = if side_total <= 1 {
        (span * 0.25).min(safe)
    } else {
        (span * 0.5).min(safe) * (2 * nth + 1) as f64 / (2 * side_total - 1) as f64
    };
    let shift = |d| -> LayoutResult<Point> {
        Ok(if tangent == Axis::Vertical {
            Point {
                y: finite(center.y + d)?,
                ..center
            }
        } else {
            Point {
                x: finite(center.x + d)?,
                ..center
            }
        })
    };
    let [a, b] = [shift(-offset)?, shift(offset)?];
    let label = spec.label.map(|s| canonical_size(dir, s));
    let label_span = label.map_or(0.0, |s| {
        if side.axis() == Axis::Horizontal {
            s.width
        } else {
            s.height
        }
    });
    let depth = (l.reach - label_span - options.spacing.loop_gap).max(0.0);
    let label_center = label
        .map(|_| advance(center, side, l.reach - label_span / 2.0))
        .transpose()?;
    let axis = side.axis();
    let mut points = reserved(4)?;
    points.extend([
        route_point(a, axis),
        route_point(advance(a, side, depth)?, axis),
        route_point(advance(b, side, depth)?, tangent),
        route_point(b, axis),
    ]);
    Ok(EdgeGeometry {
        points,
        ports: (side, side),
        label_center,
        start_label_center: None,
        end_label_center: None,
        shared_bus: false,
        corridor_clearance: 0.0,
        reversed_for_ranking: false,
    })
}

fn loop_depth(edge: &EdgeGeometry) -> f64 {
    let (a, b) = (edge.points[0], edge.points[1]);
    if edge.ports.0.axis() == Axis::Horizontal {
        (b.x - a.x).abs()
    } else {
        (b.y - a.y).abs()
    }
}

fn shortest_slide(
    at: Point,
    size: Size,
    sides: [Side; 2],
    id: u32,
    walls: &Obstacles,
    work: &mut Work<'_>,
) -> LayoutResult<Point> {
    let slide = |side, work: &mut Work<'_>| {
        walls
            .slide(
                at,
                size,
                side,
                None,
                |owner| owner != Owner::Stroke(id),
                work,
            )
            .and_then(|seat| seat.ok_or(PRECISION))
    };
    let (a, da) = slide(sides[0], work)?;
    if da == 0.0 {
        return Ok(a);
    }
    let (b, db) = slide(sides[1], work)?;
    Ok(if db < da { b } else { a })
}

fn loop_label(
    id: u32,
    at: Point,
    size: Size,
    side: Side,
    walls: &Obstacles,
    work: &mut Work<'_>,
) -> LayoutResult<Point> {
    if walls.fits(centered_bounds(at, size)?, Some(id), work)? {
        return Ok(at);
    }
    let dirs = if side.axis() == Axis::Horizontal {
        [Side::Top, Side::Bottom]
    } else {
        [Side::Left, Side::Right]
    };
    shortest_slide(at, size, dirs, id, walls, work)
}

fn choose_direct_label(
    id: u32,
    a: Point,
    b: Point,
    size: Size,
    gap: f64,
    walls: &Obstacles,
    work: &mut Work<'_>,
) -> LayoutResult<Point> {
    let mid = Point {
        x: a.x.midpoint(b.x),
        y: a.y.midpoint(b.y),
    };
    if walls.fits(centered_bounds(mid, size)?, Some(id), work)? {
        return Ok(mid);
    }
    let p = shortest_slide(mid, size, [Side::Left, Side::Right], id, walls, work)?;
    let padded = advance(p, if p.x < mid.x { Side::Left } else { Side::Right }, gap)?;
    Ok(
        if walls.fits(centered_bounds(padded, size)?, Some(id), work)? {
            padded
        } else {
            p
        },
    )
}

#[allow(clippy::too_many_arguments)]
fn redraw(
    edge: &mut EdgeGeometry,
    ports: [Port; 2],
    spec: &EdgeSpec,
    via: &[Point],
    gap: f64,
    walls: &RouteWalls,
    max_ortho_grid_nodes: usize,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    let start = ports[0].stub(spec.start_marker, gap, walls, work)?;
    let end = ports[1].stub(spec.end_marker, gap, walls, work)?;
    let path = corridor_path(start, end, via, walls, gap, max_ortho_grid_nodes, work)?;
    write_route(edge, ports, &path, work)
}

fn write_route(
    edge: &mut EdgeGeometry,
    [a, b]: [Port; 2],
    path: &[Point],
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    let mut simple = Vec::new();
    simplify_knots(path.iter().copied(), &mut simple, work)?;
    let count = simple
        .len()
        .checked_add(2)
        .ok_or(WorkError::ArithmeticOverflow)?;
    work.charge(count)?;
    let mut points = reserved(count)?;
    points.push(route_point(a.at, a.side.axis()));
    let mut prev = a.at;
    for (i, p) in simple.into_iter().enumerate() {
        work.visit(1)?;
        let axis = if i == 0 {
            a.side.axis()
        } else if prev.y == p.y {
            Axis::Horizontal
        } else {
            Axis::Vertical
        };
        points.push(route_point(p, axis));
        prev = p;
    }
    points.push(route_point(b.at, b.side.axis()));
    edge.points = points;
    edge.corridor_clearance = 0.0;
    edge.ports = (a.side, b.side);
    Ok(())
}

/// Shared route + exterior-label fallback + coincident-loop label placement used by `finish` and `BoundaryRoutes::draw`.
#[allow(clippy::too_many_arguments)]
fn route_with_label_fallback(
    id: u32,
    edge: &mut EdgeGeometry,
    pair: [Port; 2],
    spec: &EdgeSpec,
    same_side_loop: bool,
    depth: f64,
    loop_slot: (usize, usize),
    loop_spacing: &Spacing,
    gap: f64,
    fallback_label: Option<Size>,
    coincident_label: Option<Size>,
    blockers: &RouteWalls,
    walls: &Obstacles,
    max_ortho_grid_nodes: usize,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    let label = edge.label_center;
    let result = if same_side_loop {
        draw_slotted_loop(
            edge,
            pair,
            spec,
            depth,
            loop_slot,
            loop_spacing,
            blockers,
            max_ortho_grid_nodes,
            work,
        )
    } else {
        redraw(
            edge,
            pair,
            spec,
            label.as_slice(),
            gap,
            blockers,
            max_ortho_grid_nodes,
            work,
        )
    };
    if let (Err(NO_CORRIDOR), Some(size), Some(mid)) = (result, fallback_label, label) {
        let outside = walls.exterior(mid, size, gap, work)?;
        redraw(
            edge,
            pair,
            spec,
            std::slice::from_ref(&outside),
            gap,
            blockers,
            max_ortho_grid_nodes,
            work,
        )?;
        edge.label_center = Some(outside);
    } else {
        result?;
    }
    if same_side_loop && let Some(size) = coincident_label {
        edge.label_center = Some(place_coincident_loop_label(
            id,
            edge,
            pair,
            size,
            loop_spacing.loop_gap,
            walls,
            work,
        )?);
    }
    Ok(())
}

fn end_label(
    (id, edge): (u32, &EdgeGeometry),
    end: bool,
    size: Size,
    spec: &EdgeSpec,
    options: &Options,
    walls: &Obstacles,
    work: &mut Work<'_>,
) -> LayoutResult<Point> {
    let [first, last] = old_ports(edge)?;
    let port = if end { last } else { first };
    let marker = if end {
        spec.end_marker
    } else {
        spec.start_marker
    };
    let vertical = port.side.axis() == Axis::Vertical;
    let (depth, width) = if vertical {
        (size.height, size.width)
    } else {
        (size.width, size.height)
    };
    let along = finite(marker.length + options.spacing.end_label_along + depth / 2.0)?;
    let start = advance(port.at, port.side, along)?;
    let cross = finite(options.spacing.end_label_across + width / 2.0)?;
    let mut positive = true;
    for j in 1..edge.points.len() {
        work.visit(1)?;
        let p = edge.points[if end { edge.points.len() - 1 - j } else { j }];
        let (a, b) = if vertical {
            (p.x, port.at.x)
        } else {
            (p.y, port.at.y)
        };
        if a != b {
            positive = a < b;
            break;
        }
    }
    let sides = match (vertical, positive) {
        (true, true) => [Side::Right, Side::Left],
        (true, false) => [Side::Left, Side::Right],
        (false, true) => [Side::Bottom, Side::Top],
        (false, false) => [Side::Top, Side::Bottom],
    };
    let origins = [
        advance(start, sides[0], cross)?,
        advance(start, sides[1], cross)?,
    ];
    for at in origins {
        if walls.fits(centered_bounds(at, size)?, None, work)? {
            return Ok(at);
        }
    }
    let span = if spec.source == spec.target {
        let mut span = 0.0;
        for pair in edge.points.windows(2) {
            work.visit(1)?;
            span += (pair[1].x - pair[0].x).hypot(pair[1].y - pair[0].y);
            if span >= 64.0 / 0.35 {
                break;
            }
        }
        span
    } else {
        (first.at.x - last.at.x).hypot(first.at.y - last.at.y)
    };
    let radius = (0.35 * span).min(64.0);
    let max_slide = ((radius * radius - cross * cross).max(0.0).sqrt() - along).max(0.0);
    for (limit, own_shaft) in [
        (Some(max_slide), true),
        (Some(max_slide), false),
        (None, true),
    ] {
        if limit == Some(0.0) && own_shaft {
            continue;
        }
        let mut best = None;
        for origin in origins {
            if let Some((p, d)) = walls.slide(
                origin,
                size,
                port.side,
                limit,
                |owner| own_shaft || owner != Owner::Stroke(id),
                work,
            )? && best.is_none_or(|(_, old)| d < old)
            {
                best = Some((p, d));
                if d == 0.0 {
                    break;
                }
            }
        }
        if let Some((p, _)) = best {
            return Ok(p);
        }
    }
    Err(PRECISION)
}

fn place_edge_end_labels(
    id: u32,
    edge: &mut EdgeGeometry,
    spec: &EdgeSpec,
    direction: Option<Direction>,
    options: &Options,
    walls: &mut Obstacles,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    for (end, label) in [(false, spec.start_label), (true, spec.end_label)] {
        if let Some(size) = label {
            let size = direction.map_or(size, |dir| canonical_size(dir, size));
            let center = end_label((id, edge), end, size, spec, options, walls, work)?;
            if end {
                edge.end_label_center = Some(center);
            } else {
                edge.start_label_center = Some(center);
            }
            walls.add(Owner::End, centered_bounds(center, size)?, work)?;
        }
    }
    Ok(())
}

fn ports_for(
    edge: &EdgeGeometry,
    spec: &EdgeSpec,
    index: usize,
    c: &Component,
    nodes: &[Rect],
    dir: Direction,
) -> LayoutResult<[Port; 2]> {
    let old = old_ports(edge)?;
    let [a, b] = edge_nodes(c, index);
    let port = |old: Port, hint, node| {
        let canonical = to_canonical_port(dir, hint);
        if index >= c.links.len()
            && (canonical == PortSideHint::Auto || canonical == PortSideHint::Side(old.side))
        {
            Ok(old)
        } else {
            resolve(old, hint, &c.nodes[node], nodes[node], dir)
        }
    };
    Ok([
        port(old[0], spec.source_port, a)?,
        port(old[1], spec.target_port, b)?,
    ])
}

#[derive(Clone, Copy)]
struct SidePortItem {
    node: usize,
    side: Side,
    other_cross: f64,
    other_node: usize,
    same_side: bool,
    edge_id: u32,
    edge_idx: usize,
    end: usize,
    marker_width: f64,
    moved: bool,
}

impl SidePortItem {
    fn tie_edge_id(self) -> u32 {
        if self.same_side && self.node > self.other_node {
            u32::MAX - self.edge_id
        } else {
            self.edge_id
        }
    }
}

#[derive(Clone, Copy)]
struct FixedPortItem {
    node: usize,
    side: Side,
    offset: f64,
    marker_width: f64,
}

fn face_offset(rect: Rect, side: Side, at: Point) -> f64 {
    let center = rect.center();
    let offset = if side.axis() == Axis::Horizontal {
        at.y - center.y
    } else {
        at.x - center.x
    };
    if offset == 0.0 { 0.0 } else { offset }
}

fn slot_bounds(
    slot: usize,
    anchors: &[FixedPortItem],
    half_bound: f64,
    first_mw: f64,
    last_mw: f64,
    scale: f64,
    pair_step: impl Fn(f64, f64) -> f64,
) -> (f64, f64) {
    let lo = if slot == 0 {
        -half_bound
    } else {
        let a = anchors[slot - 1];
        let step = pair_step(a.marker_width, first_mw) * scale;
        let shifted = if step > 0.0 {
            a.offset + step
        } else {
            a.offset.next_up()
        };
        shifted.max(-half_bound)
    };
    let hi = if slot == anchors.len() {
        half_bound
    } else {
        let a = anchors[slot];
        let step = pair_step(last_mw, a.marker_width) * scale;
        let shifted = if step > 0.0 {
            a.offset - step
        } else {
            a.offset.next_down()
        };
        shifted.min(half_bound)
    };
    (lo, hi)
}

fn can_pack_around_anchors(
    group: &[SidePortItem],
    anchors: &[FixedPortItem],
    half_bound: f64,
    scale: f64,
    pair_step: &impl Fn(f64, f64) -> f64,
) -> bool {
    let num_slots = anchors.len() + 1;
    let mut slot = 0usize;
    let mut in_slot = false;
    let mut prev_pos = 0.0_f64;
    for (i, item) in group.iter().enumerate() {
        let placed = loop {
            if slot >= num_slots {
                break false;
            }
            let (lo, hi) = slot_bounds(
                slot,
                anchors,
                half_bound,
                item.marker_width,
                item.marker_width,
                scale,
                pair_step,
            );
            let pos = if in_slot {
                let step = pair_step(group[i - 1].marker_width, item.marker_width) * scale;
                if step > 0.0 {
                    prev_pos + step
                } else {
                    prev_pos.next_up()
                }
            } else {
                lo
            };
            if pos <= hi && pos.is_finite() {
                prev_pos = pos;
                in_slot = true;
                break true;
            }
            slot += 1;
            in_slot = false;
        };
        if !placed {
            return false;
        }
    }
    true
}

#[allow(clippy::too_many_arguments)]
fn place_around_anchors(
    group: &[SidePortItem],
    anchors: &[FixedPortItem],
    half_bound: f64,
    face_center: f64,
    pair_step: &impl Fn(f64, f64) -> f64,
    out: &mut Vec<f64>,
    work: &mut Work<'_>,
) -> LayoutResult<bool> {
    let scale = if can_pack_around_anchors(group, anchors, half_bound, 1.0, pair_step) {
        1.0
    } else if !can_pack_around_anchors(group, anchors, half_bound, 0.0, pair_step) {
        return Ok(false);
    } else {
        let (mut lo, mut hi) = (0.0_f64, 1.0_f64);
        for _ in 0..28 {
            work.visit(group.len())?;
            let mid = lo.midpoint(hi);
            if can_pack_around_anchors(group, anchors, half_bound, mid, pair_step) {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        lo
    };

    let k = group.len();
    let num_slots = anchors.len() + 1;
    work.charge(k.saturating_mul(3))?;
    let mut latest_slot = filled(k, 0usize)?;
    let mut latest_pos = filled(k, 0.0_f64)?;
    // Right-to-left greedy pack gives each item its rightmost feasible slot and offset.
    let mut slot = num_slots - 1;
    let mut in_slot = false;
    let mut next_pos = 0.0_f64;
    for i in (0..k).rev() {
        work.visit(1)?;
        let item = group[i];
        loop {
            let (lo, hi) = slot_bounds(
                slot,
                anchors,
                half_bound,
                item.marker_width,
                item.marker_width,
                scale,
                pair_step,
            );
            let pos = if in_slot {
                let step = pair_step(item.marker_width, group[i + 1].marker_width) * scale;
                let shifted = if step > 0.0 {
                    next_pos - step
                } else {
                    next_pos.next_down()
                };
                shifted.min(hi)
            } else {
                hi
            };
            if pos >= lo {
                latest_slot[i] = slot;
                latest_pos[i] = pos;
                next_pos = pos;
                in_slot = true;
                break;
            }
            if slot == 0 {
                return Ok(false);
            }
            slot -= 1;
            in_slot = false;
        }
    }

    // Left-to-right assignment picks the feasible slot closest to each item's desired offset.
    let mut chosen_slot = filled(k, 0usize)?;
    let mut cur_slot = 0usize;
    let mut has_prev = false;
    let mut prev_min = 0.0_f64;
    for (i, item) in group.iter().enumerate() {
        work.visit(1)?;
        let want = (item.other_cross - face_center).clamp(-half_bound, half_bound);
        let max_slot = latest_slot[i];
        let mut best: Option<(f64, usize, f64)> = None;
        for s in cur_slot..=max_slot {
            work.visit(1)?;
            let (lo, hi) = slot_bounds(
                s,
                anchors,
                half_bound,
                item.marker_width,
                item.marker_width,
                scale,
                pair_step,
            );
            let min_pos = if has_prev && s == cur_slot {
                let step = pair_step(group[i - 1].marker_width, item.marker_width) * scale;
                if step > 0.0 {
                    prev_min + step
                } else {
                    prev_min.next_up()
                }
            } else {
                lo
            };
            let max_pos = if s == max_slot {
                latest_pos[i].min(hi)
            } else {
                hi
            };
            if min_pos > max_pos {
                continue;
            }
            let dist = if want < min_pos {
                min_pos - want
            } else if want > max_pos {
                want - max_pos
            } else {
                0.0
            };
            if best.is_none_or(|(old_dist, _, _)| dist < old_dist) {
                best = Some((dist, s, min_pos));
            }
        }
        let Some((_, s, min_pos)) = best else {
            return Ok(false);
        };
        chosen_slot[i] = s;
        cur_slot = s;
        prev_min = min_pos;
        has_prev = true;
    }

    // Place each slot's assigned run cleanly around its mean desired offset within [lo, hi].
    out.clear();
    out.try_reserve(k)
        .map_err(|_| LayoutError::AllocationLimit)?;
    let mut start = 0usize;
    while start < k {
        let s = chosen_slot[start];
        let mut end = start + 1;
        while end < k && chosen_slot[end] == s {
            end += 1;
        }
        let run = &group[start..end];
        let (lo, hi) = slot_bounds(
            s,
            anchors,
            half_bound,
            run[0].marker_width,
            run[run.len() - 1].marker_width,
            scale,
            pair_step,
        );
        let mut total_span = 0.0_f64;
        for pair in run.windows(2) {
            total_span += pair_step(pair[0].marker_width, pair[1].marker_width) * scale;
        }
        let mean_want = run
            .iter()
            .map(|item| (item.other_cross - face_center).clamp(-half_bound, half_bound))
            .sum::<f64>()
            / run.len() as f64;
        let max_origin = (hi - total_span).max(lo);
        let mut cursor = (mean_want - total_span * 0.5).clamp(lo, max_origin);
        for (idx, item) in run.iter().enumerate() {
            work.visit(1)?;
            if idx > 0 {
                let step = pair_step(run[idx - 1].marker_width, item.marker_width) * scale;
                cursor = if step > 0.0 {
                    (cursor + step).min(hi)
                } else {
                    cursor.next_up().min(hi)
                };
            }
            out.push(cursor);
        }
        start = end;
    }
    Ok(true)
}

fn spread_side_ports(
    drawing: &Drawing,
    g: &Expanded,
    c: &Component,
    graph: &Graph,
    options: &Options,
    ports: &mut [([Port; 2], bool)],
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    let mut items = Vec::<SidePortItem>::new();
    let mut fixed = Vec::<FixedPortItem>::new();
    for i in 0..c.links.len() {
        work.visit(1)?;
        let (id, edge) = &drawing.edges[i];
        let spec = &graph.edges[*id as usize];
        let old = old_ports(edge)?;
        let ends = edge_nodes(c, i);
        let pair = ports[i].0;
        let same_side = pair[0].side == pair[1].side;
        let direct = g.direct.get(i).copied().unwrap_or(false);
        for (end, hint, marker_width) in [
            (0usize, spec.source_port, spec.start_marker.width),
            (1usize, spec.target_port, spec.end_marker.width),
        ] {
            let node = ends[end];
            if let PortSideHint::Side(side) = to_canonical_port(graph.direction, hint)
                && face_anchor_offset(&c.nodes[node], side, graph.direction).is_none()
            {
                let other = pair[1 - end].at;
                let other_cross = if side.axis() == Axis::Horizontal {
                    other.y
                } else {
                    other.x
                };
                push(
                    &mut items,
                    SidePortItem {
                        node,
                        side,
                        other_cross,
                        other_node: ends[1 - end],
                        same_side,
                        edge_id: *id,
                        edge_idx: i,
                        end,
                        marker_width,
                        moved: side != old[end].side || direct,
                    },
                )?;
            } else {
                let port = pair[end];
                push(
                    &mut fixed,
                    FixedPortItem {
                        node,
                        side: port.side,
                        offset: face_offset(drawing.nodes[node], port.side, port.at),
                        marker_width,
                    },
                )?;
            }
        }
    }
    if items.is_empty() {
        return Ok(());
    }
    for (k, l) in c.loops.iter().enumerate() {
        work.visit(1)?;
        let i = c.links.len() + k;
        let node = l.node as usize;
        let rect = drawing.nodes[node];
        let pair = ports[i].0;
        let spec = &graph.edges[l.edge as usize];
        if pair[0] == pair[1] {
            push(
                &mut fixed,
                FixedPortItem {
                    node,
                    side: pair[0].side,
                    offset: face_offset(rect, pair[0].side, pair[0].at),
                    marker_width: spec.start_marker.width.max(spec.end_marker.width),
                },
            )?;
        } else {
            for (port, mw) in [
                (pair[0], spec.start_marker.width),
                (pair[1], spec.end_marker.width),
            ] {
                push(
                    &mut fixed,
                    FixedPortItem {
                        node,
                        side: port.side,
                        offset: face_offset(rect, port.side, port.at),
                        marker_width: mw,
                    },
                )?;
            }
        }
    }
    work.charge_sort(items.len())?;
    items.sort_unstable_by(|a, b| {
        a.node
            .cmp(&b.node)
            .then_with(|| (a.side as usize).cmp(&(b.side as usize)))
            .then_with(|| a.other_cross.total_cmp(&b.other_cross))
            .then_with(|| a.other_node.cmp(&b.other_node))
            .then_with(|| a.tie_edge_id().cmp(&b.tie_edge_id()))
            .then_with(|| a.end.cmp(&b.end))
    });
    if !fixed.is_empty() {
        work.charge_sort(fixed.len())?;
        fixed.sort_unstable_by(|a, b| {
            a.node
                .cmp(&b.node)
                .then_with(|| (a.side as usize).cmp(&(b.side as usize)))
                .then_with(|| a.offset.total_cmp(&b.offset))
        });
        let mut write = 0usize;
        for read in 0..fixed.len() {
            work.visit(1)?;
            let item = fixed[read];
            if write > 0
                && fixed[write - 1].node == item.node
                && fixed[write - 1].side == item.side
                && norm_bits(fixed[write - 1].offset) == norm_bits(item.offset)
            {
                fixed[write - 1].marker_width =
                    fixed[write - 1].marker_width.max(item.marker_width);
            } else {
                fixed[write] = item;
                write += 1;
            }
        }
        fixed.truncate(write);
    }
    let base_pitch = options
        .spacing
        .port_pitch
        .max(options.spacing.min_port_pitch);
    let pair_step = |a: f64, b: f64| base_pitch.max(marker_pair_clearance(a, b));
    let mut placed_offsets = Vec::<f64>::new();
    for group in items.chunk_by(|a, b| a.node == b.node && a.side == b.side) {
        let (node, side) = (group[0].node, group[0].side);
        let key = (node, side as usize);
        let first_fixed = fixed.partition_point(|f| (f.node, f.side as usize) < key);
        let end_fixed = first_fixed
            + fixed[first_fixed..].partition_point(|f| (f.node, f.side as usize) == key);
        let anchors = &fixed[first_fixed..end_fixed];
        let rect = drawing.nodes[node];
        let face_len = if side.axis() == Axis::Horizontal {
            rect.height
        } else {
            rect.width
        };
        let contour_half = measured_face_span(&c.nodes[node], side.axis())
            .unwrap_or(face_len)
            .min(face_len)
            * 0.5;
        let inset = options.spacing.corner_clearance.min(face_len * 0.25);
        let max_marker_half = group
            .iter()
            .map(|i| i.marker_width * 0.5)
            .fold(0.0_f64, f64::max);
        let half_bound = contour_half.min((face_len * 0.5 - max_marker_half - inset).max(0.0));
        let usable = 2.0 * half_bound;
        if !(usable > 0.0 && usable.is_finite()) {
            continue;
        }
        if anchors.is_empty() {
            if group.len() < 2 || !group.iter().any(|item| item.moved) {
                continue;
            }
            let desired: f64 = group
                .windows(2)
                .map(|p| pair_step(p[0].marker_width, p[1].marker_width))
                .sum();
            let uniform = usable / (group.len() - 1) as f64;
            let use_uniform = !(desired > 0.0 && desired.is_finite());
            let scale = if use_uniform || desired <= usable {
                1.0
            } else {
                usable / desired
            };
            let mut cursor = -(if use_uniform { usable } else { desired * scale }) * 0.5;
            for (idx, item) in group.iter().enumerate() {
                work.visit(1)?;
                if idx > 0 {
                    cursor += if use_uniform {
                        uniform
                    } else {
                        pair_step(group[idx - 1].marker_width, item.marker_width) * scale
                    };
                }
                ports[item.edge_idx].0[item.end] = on_face(rect, side, cursor)?;
                let old = old_ports(&drawing.edges[item.edge_idx].1)?;
                ports[item.edge_idx].1 |= old != ports[item.edge_idx].0;
            }
            continue;
        }
        let any_moved = group.iter().any(|item| item.moved);
        let mut collides = false;
        if !any_moved {
            for (idx, item) in group.iter().enumerate() {
                work.visit(1)?;
                let off = face_offset(rect, side, ports[item.edge_idx].0[item.end].at);
                for anchor in anchors {
                    work.visit(1)?;
                    let min_sep = pair_step(item.marker_width, anchor.marker_width);
                    if (off - anchor.offset).abs() + 1e-9 < min_sep {
                        collides = true;
                        break;
                    }
                }
                if collides {
                    break;
                }
                for other in &group[idx + 1..] {
                    let other_off = face_offset(rect, side, ports[other.edge_idx].0[other.end].at);
                    let min_sep = pair_step(item.marker_width, other.marker_width);
                    if (off - other_off).abs() + 1e-9 < min_sep {
                        collides = true;
                        break;
                    }
                }
                if collides {
                    break;
                }
            }
            if !collides {
                continue;
            }
        }
        let face_center = if side.axis() == Axis::Horizontal {
            rect.center().y
        } else {
            rect.center().x
        };
        if place_around_anchors(
            group,
            anchors,
            half_bound,
            face_center,
            &pair_step,
            &mut placed_offsets,
            work,
        )? {
            for (item, &offset) in group.iter().zip(&placed_offsets) {
                work.visit(1)?;
                ports[item.edge_idx].0[item.end] = on_face(rect, side, offset)?;
                let old = old_ports(&drawing.edges[item.edge_idx].1)?;
                ports[item.edge_idx].1 |= old != ports[item.edge_idx].0;
            }
        }
    }
    Ok(())
}

pub(super) fn finish(
    drawing: &mut Drawing,
    g: &Expanded,
    c: &Component,
    graph: &Graph,
    options: &Options,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    work.check()?;
    let (mut extra, mut has_end_labels, mut side_port_count) = (!c.loops.is_empty(), false, 0usize);
    for (i, l) in c.links.iter().enumerate() {
        work.visit(1)?;
        let spec = &graph.edges[l.edge as usize];
        has_end_labels |= spec.start_label.is_some() || spec.end_label.is_some();
        side_port_count += usize::from(matches!(spec.source_port, PortSideHint::Side(_)))
            + usize::from(matches!(spec.target_port, PortSideHint::Side(_)));
        extra |= g.direct[i]
            || spec.source_port != PortSideHint::Auto
            || spec.target_port != PortSideHint::Auto
            || c.nodes[l.from as usize].anchor_y.is_some()
            || c.nodes[l.to as usize].anchor_y.is_some();
    }
    if !extra && !has_end_labels {
        return Ok(());
    }
    let mut walls = Obstacles::new();
    for &r in &drawing.nodes {
        walls.add(Owner::Node, rect_bounds(r)?, work)?;
    }
    for (i, (id, edge)) in drawing.edges.iter().enumerate() {
        work.visit(1)?;
        let spec = &graph.edges[*id as usize];
        if !g.direct[i]
            && let (Some(size), Some(p)) = (spec.label, edge.label_center)
        {
            walls.add(
                Owner::Middle(*id),
                centered_bounds(p, canonical_size(graph.direction, size))?,
                work,
            )?;
        }
    }
    if !c.loops.is_empty() {
        work.charge(
            c.nodes
                .len()
                .checked_add(c.loops.len())
                .ok_or(WorkError::ArithmeticOverflow)?,
        )?;
        drawing
            .edges
            .try_reserve(c.loops.len())
            .map_err(|_| LayoutError::AllocationLimit)?;
        let mut totals = filled(c.nodes.len(), [(0usize, 0.0_f64); 4])?;
        for l in &c.loops {
            work.visit(1)?;
            let (count, width) = &mut totals[l.node as usize][l.side as usize];
            let edge = &graph.edges[l.edge as usize];
            *count += 1;
            *width = width
                .max(edge.start_marker.width)
                .max(edge.end_marker.width);
        }
        let mut counts = filled(c.nodes.len(), [0usize; 4])?;
        for l in &c.loops {
            work.visit(1)?;
            let (n, s) = (l.node as usize, l.side as usize);
            let spec = &graph.edges[l.edge as usize];
            let (total, width) = totals[n][s];
            let edge = loop_geometry(
                drawing.nodes[n],
                &c.nodes[n],
                l,
                (counts[n][s], total, width * 0.5),
                spec,
                graph.direction,
                options,
            )?;
            counts[n][s] += 1;
            drawing.edges.push((l.edge, edge));
            has_end_labels |= spec.start_label.is_some() || spec.end_label.is_some();
        }
    }
    work.charge(drawing.edges.len())?;
    let mut ports = reserved(drawing.edges.len())?;
    let mut placing_labels = has_end_labels;
    for (i, (id, edge)) in drawing.edges.iter().enumerate() {
        work.visit(1)?;
        let spec = &graph.edges[*id as usize];
        let pair = ports_for(edge, spec, i, c, &drawing.nodes, graph.direction)?;
        let direct = g.direct.get(i).copied().unwrap_or(false);
        let is_loop = i >= c.links.len();
        placing_labels |= spec.label.is_some() && (direct || is_loop);
        ports.push((
            pair,
            direct || old_ports(edge)? != pair || (is_loop && pair[0] == pair[1]),
        ));
    }
    if side_port_count >= 1 {
        spread_side_ports(drawing, g, c, graph, options, &mut ports, work)?;
    }
    for ((id, _), &(pair, _)) in drawing.edges.iter().zip(&ports) {
        let spec = &graph.edges[*id as usize];
        for (port, m) in pair.into_iter().zip([spec.start_marker, spec.end_marker]) {
            if m.length > 0.0 && m.width > 0.0 {
                walls.add(Owner::Marker(*id, port.side), port.marker(m)?, work)?;
            }
        }
    }
    let mut loop_slots = filled(c.loops.len(), (0usize, 1usize))?;
    let mut loop_groups = filled(c.loops.len(), None::<usize>)?;
    let mut group_fronts = Vec::<f64>::new();
    if c.loops.len() >= 2 {
        let mut coincident = Vec::<(usize, u32, usize, u64, u64)>::new();
        for (k, &(pair, _)) in ports[c.links.len()..].iter().enumerate() {
            work.visit(1)?;
            if pair[0] == pair[1] {
                let p = pair[0];
                push(
                    &mut coincident,
                    (
                        k,
                        c.loops[k].node,
                        p.side as usize,
                        norm_bits(p.at.x),
                        norm_bits(p.at.y),
                    ),
                )?;
            }
        }
        if coincident.len() >= 2 {
            work.charge_sort(coincident.len())?;
            coincident.sort_unstable_by_key(|&(k, node, side, x, y)| (node, side, x, y, k));
            for group in coincident.chunk_by(|a, b| (a.1, a.2, a.3, a.4) == (b.1, b.2, b.3, b.4)) {
                let group_id = if group.len() > 1 {
                    let id = group_fronts.len();
                    push(&mut group_fronts, f64::NEG_INFINITY)?;
                    Some(id)
                } else {
                    None
                };
                for (nth, &(k, ..)) in group.iter().enumerate() {
                    loop_slots[k] = (nth, group.len());
                    loop_groups[k] = group_id;
                }
            }
        }
    }
    if placing_labels {
        for ((id, edge), (_, redraw)) in drawing.edges.iter().zip(&ports) {
            work.visit(1)?;
            if !redraw {
                walls.add_stroke(*id, edge, work)?;
            }
        }
    }
    for ((id, edge), &(pair, changed)) in drawing.edges[c.links.len()..]
        .iter_mut()
        .zip(&ports[c.links.len()..])
    {
        work.visit(1)?;
        let spec = &graph.edges[*id as usize];
        if pair[0] != pair[1]
            && let (Some(at), Some(size)) = (edge.label_center, spec.label)
        {
            let size = canonical_size(graph.direction, size);
            let mut side = edge.ports.0;
            let at = if changed && pair[0].side == pair[1].side {
                side = pair[0].side;
                let center = Point {
                    x: pair[0].at.x.midpoint(pair[1].at.x),
                    y: pair[0].at.y.midpoint(pair[1].at.y),
                };
                let half = if side.axis() == Axis::Horizontal {
                    size.width / 2.0
                } else {
                    size.height / 2.0
                };
                advance(
                    center,
                    side,
                    finite(loop_depth(edge) + options.spacing.loop_gap + half)?,
                )?
            } else {
                at
            };
            let p = loop_label(*id, at, size, side, &walls, work)?;
            edge.label_center = Some(p);
            walls.add(Owner::Middle(*id), centered_bounds(p, size)?, work)?;
        }
    }
    let gap = options.spacing.edge;
    let max_ortho_grid_nodes = options.caps.max_ortho_grid_nodes;
    let mut deferred_coincident_labels = Vec::<(usize, u32, [Port; 2], Size, usize)>::new();
    for (i, ((id, edge), (pair, changed))) in drawing.edges.iter_mut().zip(ports).enumerate() {
        work.visit(1)?;
        let direct = g.direct.get(i).copied().unwrap_or(false);
        let is_loop = i >= c.links.len();
        if !changed && !is_loop {
            continue;
        }
        let spec = &graph.edges[*id as usize];
        let deferred = spec
            .label
            .filter(|_| direct)
            .map(|s| canonical_size(graph.direction, s));
        if let Some(size) = deferred {
            edge.label_center = Some(choose_direct_label(
                *id, pair[0].at, pair[1].at, size, gap, &walls, work,
            )?);
        }
        let blockers = walls.for_route(*id, pair, work)?;
        if is_loop && !changed && pair[0].at != pair[1].at {
            let mut clear = true;
            for leg in edge.points.windows(2) {
                if !blockers.clear_leg(point(leg[0]), point(leg[1]), work)? {
                    clear = false;
                    break;
                }
            }
            if clear {
                continue;
            }
        }
        let same_side_loop = is_loop && pair[0].side == pair[1].side;
        let loop_slot = if same_side_loop {
            loop_slots[i - c.links.len()]
        } else {
            (0, 1)
        };
        let coincident_group = if same_side_loop && pair[0] == pair[1] {
            loop_groups[i - c.links.len()]
        } else {
            None
        };
        let coincident_label = (same_side_loop && pair[0] == pair[1])
            .then_some(spec.label)
            .flatten()
            .map(|s| canonical_size(graph.direction, s));
        let immediate_coincident_label = coincident_label.filter(|_| coincident_group.is_none());
        route_with_label_fallback(
            *id,
            edge,
            pair,
            spec,
            same_side_loop,
            if same_side_loop {
                loop_depth(edge)
            } else {
                0.0
            },
            loop_slot,
            &options.spacing,
            gap,
            deferred,
            immediate_coincident_label,
            &blockers,
            &walls,
            max_ortho_grid_nodes,
            work,
        )?;
        if let Some(gid) = coincident_group {
            let side = pair[0].side;
            let front = &mut group_fronts[gid];
            *front = front.max(projection(pair[0].at, side));
            for &knot in &edge.points {
                work.visit(1)?;
                *front = front.max(projection(point(knot), side));
            }
            if let Some(size) = coincident_label {
                push(&mut deferred_coincident_labels, (i, *id, pair, size, gid))?;
            }
        }
        if let (Some(size), Some(p)) = (immediate_coincident_label.or(deferred), edge.label_center)
        {
            walls.add(Owner::Middle(*id), centered_bounds(p, size)?, work)?;
        }
        if placing_labels {
            walls.add_stroke(*id, edge, work)?;
        }
    }
    for (edge_idx, id, pair, size, gid) in deferred_coincident_labels {
        work.visit(1)?;
        let p = place_coincident_loop_label_at_front(
            id,
            group_fronts[gid],
            pair,
            size,
            options.spacing.loop_gap,
            &walls,
            work,
        )?;
        drawing.edges[edge_idx].1.label_center = Some(p);
        walls.add(Owner::Middle(id), centered_bounds(p, size)?, work)?;
    }
    if has_end_labels {
        for (id, edge) in &mut drawing.edges {
            work.visit(1)?;
            place_edge_end_labels(
                *id,
                edge,
                &graph.edges[*id as usize],
                Some(graph.direction),
                options,
                &mut walls,
                work,
            )?;
        }
    }
    Ok(())
}

/// Route explicit shell endpoints in the final coordinate frame.
pub(crate) struct BoundaryRoutes(Obstacles);

impl BoundaryRoutes {
    pub(crate) fn new() -> Self {
        Self(Obstacles::new())
    }

    pub(crate) fn obstacle(&mut self, rect: Rect, work: &mut Work<'_>) -> LayoutResult<()> {
        self.0.add(Owner::Node, rect_bounds(rect)?, work)
    }

    pub(crate) fn record(
        &mut self,
        id: u32,
        edge: &EdgeGeometry,
        spec: &EdgeSpec,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        for (center, size) in [
            (edge.label_center, spec.label),
            (edge.start_label_center, spec.start_label),
            (edge.end_label_center, spec.end_label),
        ] {
            if let (Some(center), Some(size)) = (center, size) {
                self.0
                    .add(Owner::End, centered_bounds(center, size)?, work)?;
            }
        }
        for (port, marker) in old_ports(edge)?
            .into_iter()
            .zip([spec.start_marker, spec.end_marker])
        {
            if marker.length > 0.0 && marker.width > 0.0 {
                self.0
                    .add(Owner::LaneMarker(id, port.side), port.marker(marker)?, work)?;
            }
        }
        self.0.add_stroke(id, edge, work)
    }

    pub(crate) fn reserve_lead(
        &mut self,
        id: u32,
        (at, side): (Point, Side),
        marker: MarkerMetrics,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        self.0.add(
            Owner::LaneMarker(id, side),
            Port { at, side }.marker(lead_metrics(marker))?,
            work,
        )
    }

    pub(crate) fn blocked_contacts(
        &self,
        id: u32,
        (at, side): (Point, Side),
        marker: MarkerMetrics,
        blocked: &mut Vec<(f64, f64)>,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        blocked.clear();
        let lead = lead_metrics(marker);
        let (start, end) = along_side(Port { at, side }.marker(lead)?, side);
        let half = lead.width / 2.0;
        for wall in self.0.for_route(id, [Port { at, side }; 2], work)?.0 {
            work.visit(1)?;
            let (wall_start, wall_end) = along_side(wall, side);
            if wall_start >= end || wall_end <= start {
                continue;
            }
            let [low, high] = if side.axis() == Axis::Vertical {
                wall.x
            } else {
                wall.y
            };
            push(
                blocked,
                (
                    finite(low - half)?.next_down(),
                    finite(high + half)?.next_up(),
                ),
            )?;
        }
        Ok(())
    }

    pub(crate) fn marker_clear(
        &self,
        id: u32,
        (at, side): (Point, Side),
        marker: MarkerMetrics,
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        self.0
            .clear_lane_marker(id, side, Port { at, side }.marker(marker)?, work)
    }

    pub(crate) fn draw(
        &mut self,
        id: u32,
        spec: &EdgeSpec,
        contacts: [(Point, Side); 2],
        options: &Options,
        work: &mut Work<'_>,
    ) -> LayoutResult<EdgeGeometry> {
        let pair = contacts.map(|(at, side)| Port { at, side });
        let gap = options.spacing.edge.max(1.0);
        let blockers = self.0.for_route(id, pair, work)?;
        for (port, marker) in pair.into_iter().zip([spec.start_marker, spec.end_marker]) {
            if marker.length > 0.0
                && marker.width > 0.0
                && !self.marker_clear(id, (port.at, port.side), marker, work)?
            {
                return Err(LayoutError::InvalidInput(
                    "swimlane marker overlaps an obstacle",
                ));
            }
        }
        let same_side_loop = spec.source == spec.target && pair[0].side == pair[1].side;
        let label_center = spec
            .label
            .filter(|_| !same_side_loop)
            .map(|size| choose_direct_label(id, pair[0].at, pair[1].at, size, gap, &self.0, work))
            .transpose()?;
        let mut edge = EdgeGeometry {
            points: Vec::new(),
            ports: (pair[0].side, pair[1].side),
            label_center,
            start_label_center: None,
            end_label_center: None,
            shared_bus: false,
            corridor_clearance: 0.0,
            reversed_for_ranking: false,
        };
        let depth = finite(
            options.spacing.port_pitch.max(gap)
                + spec.start_marker.length.max(spec.end_marker.length)
                + gap,
        )?;
        let loop_spacing = Spacing {
            edge: gap,
            ..options.spacing
        };
        route_with_label_fallback(
            id,
            &mut edge,
            pair,
            spec,
            same_side_loop,
            depth,
            (0, 1),
            &loop_spacing,
            gap,
            spec.label.filter(|_| spec.source != spec.target),
            same_side_loop.then_some(spec.label).flatten(),
            &blockers,
            &self.0,
            options.caps.max_ortho_grid_nodes,
            work,
        )?;
        if let (Some(center), Some(size)) = (edge.label_center, spec.label) {
            self.0
                .add(Owner::End, centered_bounds(center, size)?, work)?;
        }
        self.0.add_stroke(id, &edge, work)?;
        place_edge_end_labels(id, &mut edge, spec, None, options, &mut self.0, work)?;
        Ok(edge)
    }
}

fn lead_metrics(marker: MarkerMetrics) -> MarkerMetrics {
    MarkerMetrics {
        length: marker.length.max(1.0),
        width: if marker.length == 0.0 {
            0.0
        } else {
            marker.width
        },
    }
}
