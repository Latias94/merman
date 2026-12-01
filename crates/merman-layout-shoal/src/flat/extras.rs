//! Specialized flat routes and labels, after placement in canonical Down coordinates.
//!
//! Ordinary links take a linear eligibility pass. For each exceptional route, elbow and
//! exterior-corridor checks scan the B obstacle boxes. Only blocked corridors build the
//! coordinate grid; its checked product is charged before allocation. A halo that seals a
//! passage can retry once with exact walls. A deferred label in an unreachable pocket can
//! retry once outside the drawing. Both retries consume the same work budget.
//!
//! Label placement checks boxes and previously routed segment envelopes. With K such
//! obstacles, one outward slide sorts at most K intervals in O(K log K) time and O(K)
//! temporary storage. No search advances one drawing unit at a time.

mod boundary;
mod corridor;
pub(crate) use corridor::NO_CORRIDOR;
mod loops;
mod obstacles;
#[cfg(test)]
mod tests;

use super::{Component, Drawing, Expanded, canonical_size, to_canonical_port};
use crate::geom::Bounds;
use crate::work::{LayoutResult, Work, filled, push, reserved};
use crate::{
    Axis, Direction, EdgeGeometry, EdgeSpec, Graph, LayoutError, MarkerMetrics, NodeSpec, Options,
    Point, PortSideHint, Rect, RoutePoint, Side, Size, WorkError,
};
pub(crate) use boundary::BoundaryRoutes;
use obstacles::{Obstacles, Owner, RouteWalls};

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
        bounds.push(Bounds::checked_rect(rect)?);
    }
    corridor::path(start, end, via, &RouteWalls(bounds), gap, work)
}

const PRECISION: LayoutError =
    LayoutError::InvalidInput("extra route exceeds coordinate precision");
fn finite(v: f64) -> LayoutResult<f64> {
    if v.is_finite() {
        Ok(v)
    } else {
        Err(WorkError::ArithmeticOverflow.into())
    }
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
fn point(p: RoutePoint) -> Point {
    Point { x: p.x, y: p.y }
}
fn route_point(p: Point, axis: Axis) -> RoutePoint {
    RoutePoint::new(p.x, p.y, axis)
}

#[derive(Clone, Copy, PartialEq)]
struct Port {
    at: Point,
    side: Side,
}
impl Port {
    fn marker(self, m: MarkerMetrics) -> LayoutResult<Bounds> {
        let tip = advance(self.at, self.side, m.length)?;
        let half = m.width / 2.0;
        let bounds = match self.side.axis() {
            Axis::Horizontal => Bounds {
                x: [self.at.x.min(tip.x), self.at.x.max(tip.x)],
                y: [finite(self.at.y - half)?, finite(self.at.y + half)?],
            },
            Axis::Vertical => Bounds {
                x: [finite(self.at.x - half)?, finite(self.at.x + half)?],
                y: [self.at.y.min(tip.y), self.at.y.max(tip.y)],
            },
        };
        if m.width > 0.0
            && m.length > 0.0
            && (bounds.x[0] >= bounds.x[1] || bounds.y[0] >= bounds.y[1])
        {
            return Err(PRECISION);
        }
        Ok(bounds)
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
            if b.blocks(self.at, tip) {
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
fn named(hint: PortSideHint) -> Option<Side> {
    match hint {
        PortSideHint::Auto => None,
        PortSideHint::Side(s) | PortSideHint::FixedOffset { side: s, .. } => Some(s),
    }
}

fn face_anchor_offset(node: &NodeSpec, side: Side, dir: Direction) -> Option<f64> {
    // anchor_y is measured from the physical top, even when rank coordinates are reflected.
    let anchor = node.anchor_y?;
    for s in [Side::Left, Side::Right] {
        if let PortSideHint::FixedOffset { side: face, offset } = to_canonical_port(
            dir,
            PortSideHint::FixedOffset {
                side: s,
                offset: anchor - node.size.height / 2.0,
            },
        ) && face == side
        {
            return Some(offset);
        }
    }
    None
}

fn resolve(
    old: Port,
    hint: PortSideHint,
    node: &NodeSpec,
    rect: Rect,
    dir: Direction,
) -> LayoutResult<Port> {
    let hint = to_canonical_port(dir, hint);
    let side = named(hint).unwrap_or(old.side);
    let mut offset = if let PortSideHint::FixedOffset { offset, .. } = hint {
        Some(offset)
    } else {
        None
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
    let center = rect.center();
    let at = match side {
        Side::Left => Point {
            x: rect.x,
            y: finite(center.y + off)?,
        },
        Side::Right => Point {
            x: finite(rect.x + rect.width)?,
            y: finite(center.y + off)?,
        },
        Side::Top => Point {
            x: finite(center.x + off)?,
            y: rect.y,
        },
        Side::Bottom => Point {
            x: finite(center.x + off)?,
            y: finite(rect.y + rect.height)?,
        },
    };
    Ok(Port { at, side })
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
    let ordinate = match tangent {
        Axis::Vertical => center.y,
        Axis::Horizontal => center.x,
    };
    let extent = (ordinate - lo).min(hi - ordinate).max(0.0);
    let measured_span = if side.axis() == Axis::Horizontal {
        node.perpendicular_port_span.or(node.port_span)
    } else {
        node.port_span
    };
    let span = measured_span.unwrap_or(hi - lo).min(2.0 * extent);
    // The contour span limits where contacts can land. Marker clearance comes from the
    // distance of the anchor to the actual face corners, including off-center anchors.
    let inset = options.spacing.corner_clearance.min((hi - lo) * 0.25);
    let safe = (extent - marker_half_width - inset).max(0.0);
    let offset = if side_total <= 1 {
        (span * 0.25).min(safe)
    } else {
        // Spread multiple same-side self-loops symmetrically across the full usable
        // [-half, +half] interval so short faces keep non-overlapping contact slots.
        let half = (span * 0.5).min(safe);
        let fraction = (2 * nth + 1) as f64 / (2 * side_total - 1) as f64;
        half * fraction
    };
    let shift = |distance| -> LayoutResult<Point> {
        let at = match tangent {
            Axis::Vertical => Point {
                y: finite(center.y + distance)?,
                ..center
            },
            Axis::Horizontal => Point {
                x: finite(center.x + distance)?,
                ..center
            },
        };
        Ok(at)
    };
    let [a, b] = [shift(-offset)?, shift(offset)?];
    let label = spec.label.map(|s| canonical_size(dir, s));
    let label_span = label.map_or(0.0, |label| match side.axis() {
        Axis::Horizontal => label.width,
        Axis::Vertical => label.height,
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
    let a = edge.points[0];
    let b = edge.points[1];
    match edge.ports.0.axis() {
        Axis::Horizontal => (b.x - a.x).abs(),
        Axis::Vertical => (b.y - a.y).abs(),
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
    if walls.fits(Bounds::checked_centered(at, size)?, Some(id), work)? {
        return Ok(at);
    }
    let directions = match side.axis() {
        Axis::Horizontal => [Side::Top, Side::Bottom],
        Axis::Vertical => [Side::Left, Side::Right],
    };
    shortest_slide(at, size, directions, id, walls, work)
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
    if walls.fits(Bounds::checked_centered(mid, size)?, Some(id), work)? {
        return Ok(mid);
    }
    shortest_slide(mid, size, [Side::Left, Side::Right], id, walls, work).and_then(|p| {
        // Leave an aisle along the chosen side of a blocking node when space permits.
        let side = if p.x < mid.x { Side::Left } else { Side::Right };
        let padded = advance(p, side, gap)?;
        Ok(
            if walls.fits(Bounds::checked_centered(padded, size)?, Some(id), work)? {
                padded
            } else {
                p
            },
        )
    })
}

fn redraw(
    edge: &mut EdgeGeometry,
    ports: [Port; 2],
    spec: &EdgeSpec,
    via: &[Point],
    gap: f64,
    walls: &RouteWalls,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    let [a, b] = ports;
    let start = a.stub(spec.start_marker, gap, walls, work)?;
    let end = b.stub(spec.end_marker, gap, walls, work)?;
    let path = corridor::path(start, end, via, walls, gap, work)?;
    write_route(edge, ports, &path, work)
}

fn write_route(
    edge: &mut EdgeGeometry,
    [a, b]: [Port; 2],
    path: &[Point],
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    // Remove strictly collinear intermediate grid points. Keep the terminals and both stubs
    // explicit so marker trimming cannot move the first or last bend onto a box face.
    let count = path
        .len()
        .checked_add(2)
        .ok_or(WorkError::ArithmeticOverflow)?;
    work.charge(count)?;
    let mut points = reserved(count)?;
    points.push(route_point(a.at, a.side.axis()));
    let mut prev = a.at;
    for (i, &p) in path.iter().enumerate() {
        work.visit(1)?;
        if i > 0 && i + 1 < path.len() {
            let n = path[i + 1];
            if (prev.x == p.x && p.x == n.x && p.y >= prev.y.min(n.y) && p.y <= prev.y.max(n.y))
                || (prev.y == p.y && p.y == n.y && p.x >= prev.x.min(n.x) && p.x <= prev.x.max(n.x))
            {
                continue;
            }
        }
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
        if walls.fits(Bounds::checked_centered(at, size)?, None, work)? {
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
    // A label may sit on its own shaft if the local corridor is crowded. Keep every marker,
    // node, foreign shaft, and other caption active across all passes.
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
            let blocks = |owner| own_shaft || owner != Owner::Stroke(id);
            if let Some((p, d)) = walls.slide(origin, size, port.side, limit, blocks, work)?
                && best.is_none_or(|(_, old)| d < old)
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

fn endpoints(index: usize, c: &Component) -> [usize; 2] {
    if let Some(e) = c.links.get(index) {
        [e.from as usize, e.to as usize]
    } else {
        [c.loops[index - c.links.len()].node as usize; 2]
    }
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
    let [a, b] = endpoints(index, c);
    let port = |old: Port, hint, node| {
        // A side-only loop contact already seated on its requested face keeps its slot.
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
    edge_id: u32,
    edge_idx: usize,
    end: usize,
    marker_width: f64,
    moved: bool,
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
    for i in 0..c.links.len() {
        work.visit(1)?;
        let (id, edge) = &drawing.edges[i];
        let spec = &graph.edges[*id as usize];
        let old = old_ports(edge)?;
        let ends = endpoints(i, c);
        let pair = ports[i].0;
        let direct = g.direct.get(i).copied().unwrap_or(false);
        for (end, hint, marker_width) in [
            (0usize, spec.source_port, spec.start_marker.width),
            (1usize, spec.target_port, spec.end_marker.width),
        ] {
            let PortSideHint::Side(side) = to_canonical_port(graph.direction, hint) else {
                continue;
            };
            let node = ends[end];
            if face_anchor_offset(&c.nodes[node], side, graph.direction).is_some() {
                continue;
            }
            let other_at = pair[1 - end].at;
            let other_cross = match side.axis() {
                Axis::Horizontal => other_at.y,
                Axis::Vertical => other_at.x,
            };
            let moved = side != old[end].side || direct;
            push(
                &mut items,
                SidePortItem {
                    node,
                    side,
                    other_cross,
                    edge_id: *id,
                    edge_idx: i,
                    end,
                    marker_width,
                    moved,
                },
            )?;
        }
    }
    if items.len() < 2 {
        return Ok(());
    }
    work.charge_sort(items.len())?;
    items.sort_unstable_by(|a, b| {
        a.node
            .cmp(&b.node)
            .then_with(|| (a.side as usize).cmp(&(b.side as usize)))
            .then_with(|| a.other_cross.total_cmp(&b.other_cross))
            .then_with(|| a.edge_id.cmp(&b.edge_id))
            .then_with(|| a.end.cmp(&b.end))
    });
    let base_pitch = options
        .spacing
        .port_pitch
        .max(options.spacing.min_port_pitch);
    let pair_step = |a: f64, b: f64| -> f64 {
        let marker_clear = if a > 0.0 || b > 0.0 {
            0.5 * a + 0.5 * b + 4.0
        } else {
            0.0
        };
        base_pitch.max(marker_clear)
    };
    for group in items.chunk_by(|a, b| a.node == b.node && a.side == b.side) {
        if group.len() < 2 || !group.iter().any(|item| item.moved) {
            continue;
        }
        let node = group[0].node;
        let side = group[0].side;
        let rect = drawing.nodes[node];
        let spec_node = &c.nodes[node];
        let face_len = match side.axis() {
            Axis::Horizontal => rect.height,
            Axis::Vertical => rect.width,
        };
        let measured_span = if side.axis() == Axis::Horizontal {
            spec_node.perpendicular_port_span.or(spec_node.port_span)
        } else {
            spec_node.port_span
        };
        let contour_half = measured_span.unwrap_or(face_len).min(face_len) * 0.5;
        let inset = options.spacing.corner_clearance.min(face_len * 0.25);
        let max_marker_half = group
            .iter()
            .map(|item| item.marker_width * 0.5)
            .fold(0.0_f64, f64::max);
        let safe = (face_len * 0.5 - max_marker_half - inset).max(0.0);
        let half = contour_half.min(safe);
        let usable = 2.0 * half;
        if !(usable > 0.0 && usable.is_finite()) {
            continue;
        }
        let mut desired = 0.0_f64;
        for pair in group.windows(2) {
            desired += pair_step(pair[0].marker_width, pair[1].marker_width);
        }
        let uniform = usable / (group.len() - 1) as f64;
        let use_uniform = !(desired > 0.0 && desired.is_finite());
        let scale = if use_uniform || desired <= usable {
            1.0
        } else {
            usable / desired
        };
        let total = if use_uniform { usable } else { desired * scale };
        let mut cursor = -total * 0.5;
        for (idx, item) in group.iter().enumerate() {
            work.visit(1)?;
            if idx > 0 {
                let step = if use_uniform {
                    uniform
                } else {
                    pair_step(group[idx - 1].marker_width, item.marker_width) * scale
                };
                cursor += step;
            }
            let port = on_face(rect, side, cursor)?;
            ports[item.edge_idx].0[item.end] = port;
            let old = old_ports(&drawing.edges[item.edge_idx].1)?;
            ports[item.edge_idx].1 |= old != ports[item.edge_idx].0;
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
    let mut extra = !c.loops.is_empty();
    let mut has_end_labels = false;
    let mut side_port_count = 0usize;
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
    for &rect in &drawing.nodes {
        walls.add(Owner::Node, Bounds::checked_rect(rect)?, work)?;
    }
    for (i, (id, edge)) in drawing.edges.iter().enumerate() {
        work.visit(1)?;
        let spec = &graph.edges[*id as usize];
        if !g.direct[i]
            && let (Some(size), Some(p)) = (spec.label, edge.label_center)
        {
            walls.add(
                Owner::Middle(*id),
                Bounds::checked_centered(p, canonical_size(graph.direction, size))?,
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
            let n = l.node as usize;
            let side_idx = l.side as usize;
            let count = &mut counts[n][side_idx];
            let spec = &graph.edges[l.edge as usize];
            let (total, width) = totals[n][side_idx];
            let edge = loop_geometry(
                drawing.nodes[n],
                &c.nodes[n],
                l,
                (*count, total, width * 0.5),
                spec,
                graph.direction,
                options,
            )?;
            *count += 1;
            drawing.edges.push((l.edge, edge));
            has_end_labels |= spec.start_label.is_some() || spec.end_label.is_some();
        }
    }
    // Resolve all contacts, spread shared explicit PortSideHint::Side faces, and only then
    // collect marker walls so every marker sits at its final contact point.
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
    if side_port_count >= 2 {
        spread_side_ports(drawing, g, c, graph, options, &mut ports, work)?;
    }
    // `drawing.edges.len()` visits were already charged in the contact-resolution loop above.
    for ((id, _), &(pair, _)) in drawing.edges.iter().zip(&ports) {
        let spec = &graph.edges[*id as usize];
        for (port, m) in pair.into_iter().zip([spec.start_marker, spec.end_marker]) {
            if m.length > 0.0 && m.width > 0.0 {
                walls.add(Owner::Marker(*id), port.marker(m)?, work)?;
            }
        }
    }
    let mut loop_slots = filled(c.loops.len(), (0usize, 1usize))?;
    if c.loops.len() >= 2 {
        let mut coincident = Vec::<(usize, u32, usize, u64, u64)>::new();
        let norm_bits = |v: f64| {
            if v == 0.0 {
                0.0_f64.to_bits()
            } else {
                v.to_bits()
            }
        };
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
                let total = group.len();
                for (nth, &(k, ..)) in group.iter().enumerate() {
                    loop_slots[k] = (nth, total);
                }
            }
        }
    }
    // A deferred box must also clear ordinary dummy-chain strokes, which are already final.
    // Segment envelopes conservatively include the monotone curve between two route knots.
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
        if pair[0] == pair[1] {
            // The closed path can extend beyond the nominal reach, so place its label after routing.
            continue;
        }
        if let (Some(at), Some(size)) = (edge.label_center, spec.label) {
            let size = canonical_size(graph.direction, size);
            let mut side = edge.ports.0;
            let at = if changed && pair[0].side == pair[1].side {
                side = pair[0].side;
                let center = Point {
                    x: pair[0].at.x.midpoint(pair[1].at.x),
                    y: pair[0].at.y.midpoint(pair[1].at.y),
                };
                let depth = loop_depth(edge);
                let half = if side.axis() == Axis::Horizontal {
                    size.width / 2.0
                } else {
                    size.height / 2.0
                };
                advance(
                    center,
                    side,
                    finite(depth + options.spacing.loop_gap + half)?,
                )?
            } else {
                at
            };
            let p = loop_label(*id, at, size, side, &walls, work)?;
            edge.label_center = Some(p);
            walls.add(Owner::Middle(*id), Bounds::checked_centered(p, size)?, work)?;
        }
    }
    let gap = options.spacing.edge;
    for (i, ((id, edge), (pair, changed))) in drawing.edges.iter_mut().zip(ports).enumerate() {
        work.visit(1)?;
        let direct = g.direct.get(i).copied().unwrap_or(false);
        let is_loop = i >= c.links.len();
        if !changed && !is_loop {
            continue;
        }
        let spec = &graph.edges[*id as usize];
        if direct && let Some(size) = spec.label {
            let size = canonical_size(graph.direction, size);
            let p = choose_direct_label(*id, pair[0].at, pair[1].at, size, gap, &walls, work)?;
            edge.label_center = Some(p);
        }
        let blockers = walls.for_route(*id, pair, work)?;
        let label = edge.label_center;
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
        let result = if is_loop && pair[0].side == pair[1].side {
            let depth = loop_depth(edge);
            let slot = loop_slots[i - c.links.len()];
            loops::draw_slotted(
                edge,
                pair,
                spec,
                depth,
                slot,
                &options.spacing,
                &blockers,
                work,
            )
        } else {
            redraw(edge, pair, spec, label.as_slice(), gap, &blockers, work)
        };
        let deferred = spec
            .label
            .filter(|_| direct)
            .map(|size| canonical_size(graph.direction, size));
        if let (Err(NO_CORRIDOR), Some(size), Some(mid)) = (result, deferred, label) {
            // A free label box may sit inside a sealed pocket. An exterior anchor is
            // reachable from the unbounded corridor and reserves the full measured width.
            let outside = walls.exterior(mid, size, gap, work)?;
            redraw(
                edge,
                pair,
                spec,
                std::slice::from_ref(&outside),
                gap,
                &blockers,
                work,
            )?;
            edge.label_center = Some(outside);
        } else {
            result?;
        }
        if is_loop
            && pair[0] == pair[1]
            && let Some(size) = spec.label
        {
            let size = canonical_size(graph.direction, size);
            let p = loops::place_label(
                *id,
                edge,
                pair,
                size,
                options.spacing.loop_gap,
                &walls,
                work,
            )?;
            edge.label_center = Some(p);
            walls.add(Owner::Middle(*id), Bounds::checked_centered(p, size)?, work)?;
        }
        if let (Some(size), Some(p)) = (deferred, edge.label_center) {
            walls.add(Owner::Middle(*id), Bounds::checked_centered(p, size)?, work)?;
        }
        if placing_labels {
            walls.add_stroke(*id, edge, work)?;
        }
    }
    if has_end_labels {
        for (id, edge) in &mut drawing.edges {
            work.visit(1)?;
            let spec = &graph.edges[*id as usize];
            for (end, label) in [(false, spec.start_label), (true, spec.end_label)] {
                if let Some(size) = label {
                    let size = canonical_size(graph.direction, size);
                    let p = end_label((*id, edge), end, size, spec, options, &walls, work)?;
                    if end {
                        edge.end_label_center = Some(p)
                    } else {
                        edge.start_label_center = Some(p)
                    }
                    walls.add(Owner::End, Bounds::checked_centered(p, size)?, work)?;
                }
            }
        }
    }
    Ok(())
}
