//! Route compound border legs with direct 1-point projection for aligned boundary dummies.

mod channels;

use super::*;
use crate::compound::clearance::Corridor;
use crate::flat::curve::{self, ARC_STEPS, ArcTable};
use crate::geom::{Bounds, BoundsIndex, Bvh, BvhEntry};
use crate::scratch::clear_reserve;
use crate::work::push;
use crate::{MarkerMetrics, Options, RoutingStyle};
use fit_title::blocks;
use std::ops::ControlFlow;

pub(in crate::compound) fn opposite(side: Side) -> Side {
    match side {
        Side::Top => Side::Bottom,
        Side::Right => Side::Left,
        Side::Bottom => Side::Top,
        Side::Left => Side::Right,
    }
}

fn travel(wire: &Wire, end: usize) -> Contact {
    let c = wire.contacts[end].expect("resolved contact");
    if matches!(wire.ends[end], End::Border { .. }) {
        Contact {
            side: opposite(c.side),
            ..c
        }
    } else {
        c
    }
}

pub(in crate::compound) fn snap(edge: &mut EdgeGeometry, end: usize, contact: Contact) {
    let idx = if end == 0 { 0 } else { edge.points.len() - 1 };
    let next = if end == 0 { 1 } else { idx - 1 };
    let old = point(edge.points[idx]);
    let old_side = if end == 0 { edge.ports.0 } else { edge.ports.1 };
    let kind = if contact.side == old_side && edge.points[idx].kind == crate::KnotKind::SmoothSweep
    {
        crate::KnotKind::SmoothSweep
    } else {
        crate::KnotKind::Free
    };
    if edge.points.len() > 2 {
        let near = &mut edge.points[next];
        if contact.side.axis() == Axis::Vertical && near.x == old.x {
            near.x = contact.at.x;
        } else if contact.side.axis() == Axis::Horizontal && near.y == old.y {
            near.y = contact.at.y;
        }
    }
    edge.points[idx] = RoutePoint {
        x: contact.at.x,
        y: contact.at.y,
        axis: contact.side.axis(),
        kind,
    };
    if end == 0 {
        edge.ports.0 = contact.side;
    } else {
        edge.ports.1 = contact.side;
    }
}

pub(in crate::compound) fn marker_rect(port: Contact, m: MarkerMetrics) -> Rect {
    let tip = towards(port.at, port.side, m.length);
    if port.side.axis() == Axis::Vertical {
        Rect {
            x: port.at.x - m.width / 2.0,
            y: port.at.y.min(tip.y),
            width: m.width,
            height: m.length,
        }
    } else {
        Rect {
            x: port.at.x.min(tip.x),
            y: port.at.y - m.width / 2.0,
            width: m.length,
            height: m.width,
        }
    }
}

pub(super) fn item_boxes(
    nodes: &[Rect],
    wires: &[Wire],
    work: &mut Work<'_>,
) -> LayoutResult<Vec<Rect>> {
    work.charge(nodes.len())?;
    let mut boxes = reserved(nodes.len())?;
    boxes.extend(
        nodes
            .iter()
            .copied()
            .filter(|r| r.width > 0.0 && r.height > 0.0),
    );
    for w in wires {
        work.visit(1)?;
        for r in w.label_rects().into_iter().flatten() {
            push(&mut boxes, r)?;
        }
    }
    Ok(boxes)
}

#[derive(Clone, Copy)]
struct SeamWall {
    rect: Rect,
    body: Option<usize>,
    marker: Option<(usize, Contact)>,
}

impl SeamWall {
    fn label(rect: Rect) -> Self {
        Self {
            rect,
            body: None,
            marker: None,
        }
    }
}

struct RouteWalls {
    node_boxes: usize,
    boxes: Vec<SeamWall>,
    markers: Vec<(usize, Contact, Rect)>,
    title: Option<Rect>,
    index: Option<Bvh<SeamWall>>,
}

impl RouteWalls {
    fn new(
        nodes: &[Rect],
        wires: &[Wire],
        title: Option<Rect>,
        work: &mut Work<'_>,
    ) -> LayoutResult<Self> {
        work.charge(nodes.len())?;
        let mut boxes = reserved(nodes.len())?;
        for (slot, &rect) in nodes.iter().enumerate() {
            if rect.width > 0.0 && rect.height > 0.0 {
                boxes.push(SeamWall {
                    rect,
                    body: Some(slot),
                    marker: None,
                });
            }
        }
        let node_boxes = boxes.len();
        let mut markers = Vec::new();
        for (i, w) in wires.iter().enumerate() {
            work.visit(1)?;
            for rect in w.label_rects().into_iter().flatten() {
                push(&mut boxes, SeamWall::label(rect))?;
            }
            for (end, m) in [w.spec.start_marker, w.spec.end_marker]
                .into_iter()
                .enumerate()
            {
                if m.width > 0.0 && m.length > 0.0 {
                    let p = travel(w, end);
                    push(&mut markers, (i, p, marker_rect(p, m)))?;
                }
            }
        }
        Ok(Self {
            node_boxes,
            boxes,
            markers,
            title,
            index: None,
        })
    }

    fn index(&mut self, work: &mut Work<'_>) -> LayoutResult<&Bvh<SeamWall>> {
        if self.index.is_none() {
            let count = self
                .boxes
                .len()
                .checked_add(self.markers.len())
                .ok_or(WorkError::ArithmeticOverflow)?;
            work.charge(count)?;
            let mut items = reserved(count)?;
            items.extend_from_slice(&self.boxes);
            items.extend(self.markers.iter().map(|&(i, p, rect)| SeamWall {
                rect,
                body: None,
                marker: Some((i, p)),
            }));
            self.index = Some(Bvh::build_with_work(items, |w| Bounds::of(w.rect), work)?);
        }
        Ok(self.index.as_ref().unwrap())
    }

    fn certify(
        &mut self,
        wires: &[Wire],
        legs: &mut [EdgeGeometry],
        fit: &fit_title::Fit,
        options: &Options,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        let frame = Rect {
            width: fit.size.width,
            height: fit.size.height,
            ..Rect::default()
        };
        let title = self.title.filter(|&r| Bounds::of(r).has_area());
        for (id, (wire, route)) in wires.iter().zip(legs).enumerate() {
            work.visit(1)?;
            route.corridor_clearance = 0.0;
            let [
                End::Item {
                    slot: source,
                    child: None,
                    ..
                },
                End::Item {
                    slot: target,
                    child: None,
                    ..
                },
            ] = wire.ends
            else {
                continue;
            };
            if options.routing != RoutingStyle::Curved || source == target {
                continue;
            }
            let Some(mut proof) = Corridor::new(
                route,
                wire.spec.marker_runways(),
                options.spacing.edge.max(1.0),
                work,
            )?
            else {
                continue;
            };
            proof.contain(frame);
            if let Some(title) = title {
                proof.limit(Bounds::of(title));
            }
            proof.search(
                self.index(work)?,
                |proof, wall| {
                    if wall.body != Some(source)
                        && wall.body != Some(target)
                        && wall.marker.is_none_or(|(owner, _)| owner != id)
                    {
                        proof.limit(Bounds::of(wall.rect));
                    }
                },
                work,
            )?;
            route.corridor_clearance = proof.radius();
        }
        Ok(())
    }

    fn for_leg(
        &mut self,
        edge: usize,
        pair: [Contact; 2],
        title: Option<Rect>,
        title_margin: f64,
        work: &mut Work<'_>,
    ) -> LayoutResult<(LegWalls<'_>, Option<Rect>)> {
        let title = title.filter(|t| {
            t.width > 0.0 && t.height > 0.0 && !pair.iter().any(|p| contains(*t, p.at))
        });
        let padded = title.map(|t| pad_rect(t, title_margin)).transpose()?;
        Ok((
            LegWalls {
                index: self.index(work)?,
                edge,
                pair,
                titles: [title, None],
            },
            padded,
        ))
    }
}

#[derive(Clone, Copy)]
struct LegWalls<'a> {
    index: &'a Bvh<SeamWall>,
    edge: usize,
    pair: [Contact; 2],
    titles: [Option<Rect>; 2],
}

impl LegWalls<'_> {
    fn includes(&self, w: &SeamWall) -> bool {
        w.marker.is_none_or(|(owner, m)| {
            self.edge != owner
                && !self.pair.iter().any(|p| {
                    p.side == m.side
                        && along(m.side, p.at) == along(m.side, m.at)
                        && contains(w.rect, p.at)
                })
        })
    }

    fn hits(
        &self,
        query: Bounds,
        mut f: impl FnMut(Rect) -> bool,
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        for t in self.titles.into_iter().flatten() {
            work.visit(1)?;
            if f(t) {
                return Ok(true);
            }
        }
        Ok(self
            .index
            .visit(|e| -> LayoutResult<_> {
                work.visit(1)?;
                Ok(match e {
                    BvhEntry::Node(b) => ControlFlow::Continue(b.overlaps_strictly(query)),
                    BvhEntry::Item(w)
                        if Bounds::of(w.rect).overlaps_strictly(query)
                            && self.includes(w)
                            && f(w.rect) =>
                    {
                        ControlFlow::Break(())
                    }
                    BvhEntry::Item(_) => ControlFlow::Continue(true),
                })
            })?
            .is_break())
    }

    fn clear(&self, path: &[Point], work: &mut Work<'_>) -> LayoutResult<bool> {
        for leg in path.windows(2) {
            if self.hits(
                Bounds::between(leg[0], leg[1]),
                |w| blocks(w, leg[0], leg[1]),
                work,
            )? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn collect(&self, work: &mut Work<'_>) -> LayoutResult<Vec<Rect>> {
        let count = self.index.items().len() + 2;
        work.charge(count)?;
        let mut out = reserved(count)?;
        for w in self.index {
            work.visit(1)?;
            if self.includes(w) {
                out.push(w.rect);
            }
        }
        out.extend(self.titles.into_iter().flatten());
        Ok(out)
    }
}

fn dist(a: Point, b: Point) -> f64 {
    (a.x - b.x).abs() + (a.y - b.y).abs()
}

fn stub(
    port: Contact,
    [runway, marker]: [f64; 2],
    gap: f64,
    walls: LegWalls<'_>,
    bounds: Size,
    work: &mut Work<'_>,
) -> LayoutResult<Point> {
    let mut tip = towards(port.at, port.side, finite(runway.max(marker + gap))?);
    tip.x = tip.x.clamp(0.0, bounds.width);
    tip.y = tip.y.clamp(0.0, bounds.height);
    walls.hits(
        Bounds::between(port.at, tip),
        |w| {
            if blocks(w, port.at, tip) {
                match port.side {
                    Side::Top => tip.y = (w.y + w.height).min(port.at.y),
                    Side::Right => tip.x = w.x.max(port.at.x),
                    Side::Bottom => tip.y = w.y.max(port.at.y),
                    Side::Left => tip.x = (w.x + w.width).min(port.at.x),
                }
            }
            tip == port.at
        },
        work,
    )?;
    let room = dist(port.at, tip);
    if room < runway
        && runway - room > f64::EPSILON * (1.0 + port.at.x.abs() + port.at.y.abs()) * 4.0
    {
        return Err(LayoutError::Unroutable(
            "compound port has no room for its marker shaft",
        ));
    }
    Ok(tip)
}

fn push_knot(pts: &mut Vec<Point>, p: Point) -> LayoutResult<()> {
    if pts.last() == Some(&p) {
        return Ok(());
    }
    if let [.., a, b] = pts.as_mut_slice()
        && ((a.x == b.x && b.x == p.x && b.y >= a.y.min(p.y) && b.y <= a.y.max(p.y))
            || (a.y == b.y && b.y == p.y && b.x >= a.x.min(p.x) && b.x <= a.x.max(p.x)))
    {
        *b = p;
        return Ok(());
    }
    push(pts, p)
}

fn leg_conflict(
    path: &[Point],
    prev_legs: &[EdgeGeometry],
    min_gap: f64,
    work: &mut Work<'_>,
) -> LayoutResult<bool> {
    let limit = min_gap - 1e-6;
    if prev_legs.is_empty() {
        return Ok(false);
    }
    for leg in path.windows(2) {
        let [a, b] = [leg[0], leg[1]];
        let (horiz, fixed, lo, hi) = if a.y == b.y && a.x != b.x {
            (true, a.y, a.x.min(b.x), a.x.max(b.x))
        } else if a.x == b.x && a.y != b.y {
            (false, a.x, a.y.min(b.y), a.y.max(b.y))
        } else {
            continue;
        };
        for prev in prev_legs {
            for pair in prev.points.windows(2) {
                work.visit(1)?;
                let (pa, pb) = (point(pair[0]), point(pair[1]));
                let p_horiz = if pa.y == pb.y && pa.x != pb.x {
                    true
                } else if pa.x == pb.x && pa.y != pb.y {
                    false
                } else {
                    continue;
                };
                if horiz == p_horiz {
                    let (pf, plo, phi) = if horiz {
                        (pa.y, pa.x.min(pb.x), pa.x.max(pb.x))
                    } else {
                        (pa.x, pa.y.min(pb.y), pa.y.max(pb.y))
                    };
                    if limit > 0.0 && (fixed - pf).abs() < limit && hi.min(phi) - lo.max(plo) > 1e-6
                    {
                        return Ok(true);
                    }
                } else {
                    let (pf, plo, phi) = if p_horiz {
                        (pa.y, pa.x.min(pb.x), pa.x.max(pb.x))
                    } else {
                        (pa.x, pa.y.min(pb.y), pa.y.max(pb.y))
                    };
                    if lo + 1e-6 < pf && pf < hi - 1e-6 && plo + 1e-6 < fixed && fixed < phi - 1e-6
                    {
                        return Ok(true);
                    }
                }
            }
        }
    }
    Ok(false)
}

fn connect(
    fit: &fit_title::Fit,
    walls: LegWalls<'_>,
    prev_legs: &[EdgeGeometry],
    (gap, min_sep, protected_title, raw_title, item): (
        f64,
        f64,
        Option<Rect>,
        Option<Rect>,
        Option<Rect>,
    ),
    (inner, outer, leads): (Contact, Contact, [[f64; 2]; 2]),
    max_ortho_grid_nodes: usize,
    work: &mut Work<'_>,
) -> LayoutResult<Vec<Point>> {
    let run = |walls: LegWalls<'_>, work: &mut Work<'_>| -> LayoutResult<Vec<Point>> {
        let mut pts = reserved(6)?;
        pts.push(inner.at);
        let len = dist(inner.at, outer.at);
        if inner.side == opposite(outer.side)
            && cross(inner.side, inner.at) == cross(inner.side, outer.at)
            && towards(inner.at, inner.side, len) == outer.at
            && len >= leads[0][0] + leads[1][0]
            && walls.clear(&[inner.at, outer.at], work)?
        {
            pts.push(outer.at);
            return Ok(pts);
        }
        let rim = fit.corridor[opposite(outer.side) as usize];
        let start = stub(inner, leads[0], gap, walls, fit.size, work)?;
        let end = stub(outer, leads[1], gap.max(rim), walls, fit.size, work)?;
        let try_z_levels = |avoid_title: Option<Rect>,
                            require_sep: bool,
                            work: &mut Work<'_>|
         -> LayoutResult<Option<[Point; 4]>> {
            if inner.side != opposite(outer.side) {
                return Ok(None);
            }
            let sign = if matches!(inner.side, Side::Top | Side::Left) {
                -1.0
            } else {
                1.0
            };
            let (near, far) = (along(inner.side, start), along(inner.side, end));
            let outer_lim = along(
                inner.side,
                towards(outer.at, outer.side, leads[1][0].max(leads[1][1] + min_sep)),
            );
            let outer_stub = along(
                inner.side,
                towards(outer.at, outer.side, leads[1][0].max(leads[1][1] + gap)),
            );
            let inner_lim = along(inner.side, towards(inner.at, inner.side, leads[0][0]));
            if (outer_lim - inner_lim) * sign < 0.0 {
                return Ok(None);
            }
            let mut fallback: Option<[Point; 4]> = None;
            let mut had_conflict = require_sep;
            if (far - near) * sign >= 0.0 {
                for lv in [near, near.midpoint(far), far] {
                    if (lv - inner_lim) * sign < 0.0 || (lv - outer_lim) * sign > 0.0 {
                        continue;
                    }
                    let via = [
                        inner.at,
                        with_along(inner.side, start, lv),
                        with_along(inner.side, end, lv),
                        outer.at,
                    ];
                    if avoid_title.is_none_or(|t| via.windows(2).all(|s| !blocks(t, s[0], s[1])))
                        && walls.clear(&via, work)?
                    {
                        if !leg_conflict(&via, prev_legs, min_sep, work)? {
                            return Ok(Some(via));
                        }
                        had_conflict = true;
                        if !require_sep {
                            fallback.get_or_insert(via);
                        }
                    }
                }
            }
            if had_conflict {
                for lv in [
                    far + sign * min_sep,
                    far - sign * min_sep,
                    outer_stub,
                    outer_lim,
                    near.midpoint(outer_stub),
                ] {
                    if (lv - inner_lim) * sign < 0.0 || (lv - outer_lim) * sign > 0.0 {
                        continue;
                    }
                    let via = [
                        inner.at,
                        with_along(inner.side, start, lv),
                        with_along(inner.side, end, lv),
                        outer.at,
                    ];
                    if avoid_title.is_none_or(|t| via.windows(2).all(|s| !blocks(t, s[0], s[1])))
                        && walls.clear(&via, work)?
                        && !leg_conflict(&via, prev_legs, min_sep, work)?
                    {
                        return Ok(Some(via));
                    }
                }
            }
            Ok(fallback)
        };
        if let Some(title) = protected_title
            && let Some(via) = try_z_levels(Some(title), false, work)?
        {
            for p in via {
                push_knot(&mut pts, p)?;
            }
            return Ok(pts);
        }
        push_knot(&mut pts, start)?;
        if let Some(item) = item
            && rim > 0.0
            && inner.side == opposite(outer.side)
        {
            let near = cross(
                outer.side,
                Point {
                    x: item.x,
                    y: item.y,
                },
            );
            let far = near
                + across(
                    outer.side,
                    Size {
                        width: item.width,
                        height: item.height,
                    },
                );
            let mut ch = [
                (near - gap).max(0.0),
                (far + gap).min(across(outer.side, fit.size)),
            ];
            let cost =
                |v: f64| (v - cross(outer.side, start)).abs() + (v - cross(outer.side, end)).abs();
            if cost(ch[1]) < cost(ch[0]) {
                ch.swap(0, 1);
            }
            for line in ch {
                let via = [
                    start,
                    with_cross(outer.side, start, line),
                    with_cross(outer.side, end, line),
                    end,
                ];
                if walls.clear(&via, work)? {
                    for p in via {
                        push_knot(&mut pts, p)?;
                    }
                    push_knot(&mut pts, outer.at)?;
                    return Ok(pts);
                }
            }
        }
        let all = walls.collect(work)?;
        for p in flat::corridor(start, end, &[], &all, gap, max_ortho_grid_nodes, work)? {
            work.visit(1)?;
            push_knot(
                &mut pts,
                Point {
                    x: p.x.clamp(0.0, fit.size.width),
                    y: p.y.clamp(0.0, fit.size.height),
                },
            )?;
        }
        push_knot(&mut pts, outer.at)?;
        if pts.len() == 1 {
            pts.push(outer.at);
        }
        if leg_conflict(&pts, prev_legs, min_sep, work)?
            && let Some(via) = try_z_levels(protected_title.or(raw_title), true, work)?
        {
            pts.clear();
            for p in via {
                push_knot(&mut pts, p)?;
            }
        }
        Ok(pts)
    };
    let base = run(walls, work)?;
    let Some(title) = protected_title else {
        return Ok(base);
    };
    if base.windows(2).all(|s| !blocks(title, s[0], s[1]))
        || blocks(title, inner.at, inner.at)
        || blocks(title, outer.at, outer.at)
    {
        return Ok(base);
    }
    let strict = LegWalls {
        titles: [walls.titles[0], Some(title)],
        ..walls
    };
    match run(strict, work) {
        Ok(path) if strict.clear(&path, work)? => Ok(path),
        Ok(_) | Err(LayoutError::Unroutable(_)) => Ok(base),
        Err(e) => Err(e),
    }
}

fn to_knots(
    mut path: Vec<Point>,
    reverse: bool,
    first: Axis,
    work: &mut Work<'_>,
) -> LayoutResult<Vec<RoutePoint>> {
    work.charge(path.len())?;
    if reverse {
        path.reverse();
    }
    let mut out = reserved(path.len())?;
    let mut prev = path[0];
    for (i, at) in path.into_iter().enumerate() {
        let axis = if i == 0 || at == prev {
            first
        } else if at.y == prev.y {
            Axis::Horizontal
        } else {
            Axis::Vertical
        };
        out.push(RoutePoint::new(at.x, at.y, axis));
        prev = at;
    }
    Ok(out)
}

struct TitleSweep {
    points: [Point; 3],
    remaining: usize,
    depth: f64,
    join_axis: Axis,
}

fn inward_sign(side: Side) -> f64 {
    match side {
        Side::Right | Side::Bottom => 1.0,
        Side::Top | Side::Left => -1.0,
    }
}

fn guarded_jog(port: Point, join: Point, side: Side, [start, end]: [f64; 2]) -> [Point; 6] {
    let middle = start.midpoint(end);
    [
        port,
        with_along(side, port, start),
        with_along(side, port, middle),
        with_along(side, join, middle),
        with_along(side, join, end),
        join,
    ]
}

fn jog_clear(walls: LegWalls<'_>, path: &[Point; 6], work: &mut Work<'_>) -> LayoutResult<bool> {
    // Guard knots bound both rounded corners to these two rectangles.
    Ok(walls.clear(path, work)?
        && walls.clear(&[path[1], path[3]], work)?
        && walls.clear(&[path[2], path[4]], work)?)
}

fn orthogonal_jog_knots(
    path: [Point; 6],
    axis: Axis,
    reverse: bool,
) -> impl Iterator<Item = RoutePoint> {
    let mut pts = [path[0], path[2], path[3], path[5]];
    if reverse {
        pts.reverse();
    }
    let across = match axis {
        Axis::Vertical => Axis::Horizontal,
        Axis::Horizontal => Axis::Vertical,
    };
    (0..4).filter_map(move |i| {
        let p = pts[i];
        match i {
            1 if p == pts[0] => None,
            2 if p == pts[3] => None,
            2 => Some(RoutePoint::new(p.x, p.y, across)),
            _ => Some(RoutePoint::new(p.x, p.y, axis)),
        }
    })
}

fn jog_knots(mut path: [Point; 6], axis: Axis, reverse: bool) -> impl Iterator<Item = RoutePoint> {
    if reverse {
        path.reverse();
    }
    let across = match axis {
        Axis::Vertical => Axis::Horizontal,
        Axis::Horizontal => Axis::Vertical,
    };
    (0..6).filter_map(move |i| {
        let p = path[i];
        match i {
            1 if p == path[0] => None,
            4 if p == path[5] => None,
            1 | 4 => Some(RoutePoint::gap_boundary(p.x, p.y, axis)),
            3 => Some(RoutePoint::new(p.x, p.y, across)),
            _ => Some(RoutePoint::new(p.x, p.y, axis)),
        }
    })
}

fn title_jog_depth(options: &Options) -> f64 {
    options.spacing.edge.max(2.0 * crate::MIN_CROSSBAR_ARM)
}

fn title_runways(wire: &Wire, border: usize, options: &Options) -> [f64; 2] {
    let runways = wire.spec.marker_runways();
    let member = 1 - border;
    let marker = [wire.spec.start_marker, wire.spec.end_marker][member];
    [
        runways[border],
        runways[member].max(marker.length + options.spacing.edge),
    ]
}

fn title_sweep(
    edge: &EdgeGeometry,
    border: usize,
    outer: Contact,
    title: Rect,
    [lead, shaft]: [f64; 2],
    clearance: f64,
    work: &mut Work<'_>,
) -> LayoutResult<Option<TitleSweep>> {
    if title.width == 0.0 || title.height == 0.0 {
        return Ok(None);
    }
    let title = pad_rect(title, clearance)?;
    let low = Point {
        x: title.x,
        y: title.y,
    };
    let high = Point {
        x: title.x + title.width,
        y: title.y + title.height,
    };
    let lane = cross(outer.side, outer.at);
    if cross(outer.side, low) < lane && lane < cross(outer.side, high) {
        return Ok(None);
    }
    let len = edge.points.len();
    let idx = |s: usize| if border == 0 { s } else { len - 1 - s };
    let dummy = point(edge.points[idx(0)]);
    let inner_lane = cross(outer.side, dummy);
    if inner_lane == lane
        || inner_lane.max(lane) <= cross(outer.side, low)
        || inner_lane.min(lane) >= cross(outer.side, high)
    {
        return Ok(None);
    }
    let inward = inward_sign(outer.side);
    let far = if inward > 0.0 { high } else { low };
    let depth = (along(outer.side, far) - along(outer.side, outer.at)) * inward;
    if depth <= 0.0 {
        return Ok(None);
    }
    let exit = if depth >= lead {
        with_along(outer.side, outer.at, along(outer.side, far))
    } else {
        towards(outer.at, outer.side, lead)
    };
    let (mut run, mut last) = (0, dummy);
    while run + 1 < len {
        work.visit(1)?;
        let next = point(edge.points[idx(run + 1)]);
        if cross(outer.side, next) != inner_lane
            || (along(outer.side, next) - along(outer.side, last)) * inward < 0.0
        {
            break;
        }
        last = next;
        run += 1;
    }
    let join = if run + 1 == len {
        with_along(outer.side, last, along(outer.side, last) - inward * shaft)
    } else {
        last
    };
    let join_axis = if border == 1 && join == last {
        edge.points[idx(run)].axis
    } else {
        outer.side.axis()
    };
    Ok(Some(TitleSweep {
        points: [outer.at, exit, join],
        remaining: run + usize::from(join == last),
        depth: (along(outer.side, join) - along(outer.side, exit)) * inward,
        join_axis,
    }))
}

pub(super) fn title_room(
    wires: &[Wire],
    ports: &[Point],
    side: Side,
    fit: &fit_title::Fit,
    mut title: Rect,
    options: &Options,
    work: &mut Work<'_>,
) -> LayoutResult<f64> {
    if options.routing != RoutingStyle::Curved {
        return Ok(0.0);
    }
    title.x -= fit.offset.x;
    title.y -= fit.offset.y;
    let mut extra = 0.0_f64;
    for w in wires {
        work.visit(1)?;
        let Some((end, slot, phys)) = w.border() else {
            continue;
        };
        if phys != side || w.uses_caption_band() {
            continue;
        }
        let Some(edge) = &w.route else { continue };
        let outer = Contact {
            at: Point {
                x: ports[slot].x - fit.offset.x,
                y: ports[slot].y - fit.offset.y,
            },
            side: opposite(side),
        };
        if let Some(sw) = title_sweep(
            edge,
            end,
            outer,
            title,
            title_runways(w, end, options),
            fit.title_margin(),
            work,
        )? {
            extra = extra.max(title_jog_depth(options) - sw.depth);
        }
    }
    finite(extra)
}

fn guard_title_corner(
    route: &mut Vec<RoutePoint>,
    end: usize,
    side: Side,
    title: Rect,
    margin: f64,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    let (port, corner, across_p, idx) = match route.as_slice() {
        [p, c, a, ..] if end == 0 => (*p, *c, *a, 1),
        [.., a, c, p] => (*p, *c, *a, route.len() - 1),
        _ => return Ok(()),
    };
    if port.x != corner.x
        || corner.y != across_p.y
        || (port.x - title.center().x).abs() < title.width / 2.0 + margin
        || !blocks(title, point(port), point(across_p))
    {
        return Ok(());
    }
    let exit = match side {
        Side::Top => title.y + title.height,
        Side::Bottom => title.y,
        Side::Left | Side::Right => return Ok(()),
    };
    if port.y.min(corner.y) < exit && exit < port.y.max(corner.y) {
        work.charge(route.len() - idx + 1)?;
        route
            .try_reserve(1)
            .map_err(|_| LayoutError::AllocationLimit)?;
        route.insert(idx, RoutePoint::gap_boundary(port.x, exit, Axis::Vertical));
    }
    Ok(())
}

fn boundary_leg(
    index: usize,
    wire: &mut Wire,
    nodes: &[Rect],
    walls: &mut RouteWalls,
    prev_legs: &[EdgeGeometry],
    (fit, options): (&fit_title::Fit, &Options),
    work: &mut Work<'_>,
) -> LayoutResult<(EdgeGeometry, bool)> {
    let (border, _, side) = wire.border().expect("leg has border");
    let member = 1 - border;
    let (outer, inner) = (travel(wire, border), travel(wire, member));
    let title = walls.title.filter(|t| {
        side != Side::Top
            || !fit.adaptive_top_title
            || (outer.at.x - t.center().x).abs()
                >= t.width / 2.0 + wire.title_clearance(border, fit.title_margin())
    });
    let runways = wire.spec.marker_runways();
    let marker_lengths = [wire.spec.start_marker.length, wire.spec.end_marker.length];
    let leads = [0, 1].map(|end| [runways[end], marker_lengths[end]]);
    let ports = (
        wire.contacts[0].unwrap().side,
        wire.contacts[1].unwrap().side,
    );
    if wire.flat() && !wire.uses_caption_band() {
        let mut edge = wire.route.take().expect("flat border route");
        let at = point(
            edge.points[if border == 0 {
                0
            } else {
                edge.points.len() - 1
            }],
        );
        if at != outer.at {
            let dummy = Contact { at, side };
            let len = dist(at, outer.at);
            let title_clear = title.is_none_or(|t| {
                let mut b = Bounds::of(t);
                let m = fit.title_margin();
                b.x = [b.x[0] - m, b.x[1] + m];
                b.y = [b.y[0] - m, b.y[1] + m];
                !b.overlaps_strictly(Bounds::between(at, outer.at))
            });
            // Direct 1-point projection straight onto the group face (zero border-zone Z-bend).
            if cross(side, at) == cross(side, outer.at)
                && towards(at, side, len) == outer.at
                && len >= runways[border]
                && title_clear
                && (LegWalls {
                    index: walls.index(work)?,
                    edge: index,
                    pair: [dummy, outer],
                    titles: [None; 2],
                })
                .clear(&[at, outer.at], work)?
            {
                let axis = side.axis();
                let bp = RoutePoint::new(outer.at.x, outer.at.y, axis);
                work.charge(if border == 0 {
                    edge.points.len() + 1
                } else {
                    1
                })?;
                edge.points
                    .try_reserve(1)
                    .map_err(|_| LayoutError::AllocationLimit)?;
                if border == 0 {
                    edge.points[0].axis = axis;
                    edge.points.insert(0, bp);
                } else {
                    edge.points.push(bp);
                }
                if options.routing == RoutingStyle::Curved
                    && let Some(t) = title
                {
                    guard_title_corner(
                        &mut edge.points,
                        border,
                        side,
                        t,
                        wire.title_clearance(border, fit.title_margin()),
                        work,
                    )?;
                }
                edge.ports = ports;
                return Ok((edge, false));
            }
            let raw_title = walls.title;
            let (blockers, protected_title) =
                walls.for_leg(index, [dummy, outer], title, fit.title_margin(), work)?;
            if options.routing == RoutingStyle::Curved
                && let Some(t) = title
                && let Some(sw) = title_sweep(
                    &edge,
                    border,
                    outer,
                    t,
                    title_runways(wire, border, options),
                    fit.title_margin(),
                    work,
                )?
                && sw.depth > 0.0
            {
                let [port, exit, join] = sw.points;
                let (near, far) = (along(side, exit), along(side, join));
                let travel = inward_sign(outer.side) * sw.depth.min(title_jog_depth(options));
                let blockers = LegWalls {
                    titles: [blockers.titles[0], protected_title],
                    ..blockers
                };
                for band in [[near, near + travel], [far - travel, far]] {
                    let path = guarded_jog(port, join, side, band);
                    if !jog_clear(blockers, &path, work)? {
                        continue;
                    }
                    let (len, rem) = (edge.points.len(), sw.remaining);
                    let cap = (len - rem) + path.len();
                    work.charge(cap)?;
                    let mut pts = reserved(cap)?;
                    if border == 0 {
                        pts.extend(jog_knots(path, side.axis(), false));
                        pts.extend_from_slice(&edge.points[rem..]);
                    } else {
                        pts.extend_from_slice(&edge.points[..len - rem]);
                        pts.extend(jog_knots(path, side.axis(), true));
                        pts[len - rem].axis = sw.join_axis;
                    }
                    edge.points = pts;
                    edge.ports = ports;
                    return Ok((edge, true));
                }
            }
            let seam_depth = (along(side, at) - along(side, outer.at)).abs();
            let gap = options
                .spacing
                .edge
                .min((seam_depth - runways[border]).max(0.0) * 0.5);
            let min_sep = options.spacing.edge.min(options.spacing.port_pitch);
            let path = connect(
                fit,
                blockers,
                prev_legs,
                (gap, min_sep, protected_title, raw_title, None),
                (dummy, outer, [[0.0; 2], leads[border]]),
                options.caps.max_ortho_grid_nodes,
                work,
            )?;
            let mut ext = to_knots(path, border == 0, side.axis(), work)?;
            if border == 0 {
                if let Some(last) = ext.pop() {
                    edge.points[0].axis = last.axis;
                }
                ext.try_reserve(edge.points.len())
                    .map_err(|_| LayoutError::AllocationLimit)?;
                ext.append(&mut edge.points);
                edge.points = ext;
            } else {
                edge.points
                    .try_reserve(ext.len())
                    .map_err(|_| LayoutError::AllocationLimit)?;
                edge.points.extend(ext.into_iter().skip(1));
            }
        }
        if options.routing == RoutingStyle::Curved
            && let Some(t) = title
        {
            guard_title_corner(
                &mut edge.points,
                border,
                side,
                t,
                wire.title_clearance(border, fit.title_margin()),
                work,
            )?;
        }
        edge.ports = ports;
        return Ok((edge, false));
    }
    let End::Item { slot, .. } = wire.ends[member] else {
        unreachable!()
    };
    let raw_title = walls.title;
    let (blockers, protected_title) =
        walls.for_leg(index, [inner, outer], title, fit.title_margin(), work)?;
    let min_sep = options.spacing.edge.min(options.spacing.port_pitch);
    let path = connect(
        fit,
        blockers,
        prev_legs,
        (
            options.spacing.edge,
            min_sep,
            protected_title,
            raw_title,
            Some(nodes[slot]),
        ),
        (inner, outer, [leads[member], leads[border]]),
        options.caps.max_ortho_grid_nodes,
        work,
    )?;
    let dir = if border == 0 {
        side.axis()
    } else {
        inner.side.axis()
    };
    Ok((
        EdgeGeometry {
            points: to_knots(path, border == 0, dir, work)?,
            ports,
            label_center: None,
            start_label_center: None,
            end_label_center: None,
            shared_bus: false,
            corridor_clearance: 0.0,
            reversed_for_ranking: wire.route.as_ref().is_some_and(|e| e.reversed_for_ranking),
        },
        false,
    ))
}

pub(super) fn title_struck(
    title: Rect,
    legs: &[EdgeGeometry],
    routing: RoutingStyle,
    work: &mut Work<'_>,
) -> LayoutResult<bool> {
    if title.width == 0.0 || title.height == 0.0 {
        return Ok(false);
    }
    for leg in legs {
        work.visit(1)?;
        for (i, pair) in leg.points.windows(2).enumerate() {
            work.visit(1)?;
            let [a, b] = [point(pair[0]), point(pair[1])];
            if blocks(title, a, b)
                || (routing != RoutingStyle::Polyline
                    && leg.points.get(i + 2).is_some_and(|&n| {
                        let c = point(n);
                        ((a.x == b.x && b.y == c.y) || (a.y == b.y && b.x == c.x))
                            && blocks(title, a, c)
                    }))
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

#[derive(Clone, Copy)]
enum CapOwner {
    Fixed,
    Seat(usize),
    Shaft(usize, usize),
}

struct CapScene {
    bvh: Bvh<(Bounds, CapOwner)>,
    moved: Vec<bool>,
    placed: BoundsIndex,
}

impl CapScene {
    fn new<'a>(
        fixed: impl Iterator<Item = Rect>,
        seats: &[Rect],
        routes: impl Iterator<Item = (usize, &'a EdgeGeometry)>,
        work: &mut Work<'_>,
    ) -> LayoutResult<Self> {
        let mut walls = Vec::new();
        for r in fixed {
            work.visit(1)?;
            push(&mut walls, (Bounds::of(r), CapOwner::Fixed))?;
        }
        for (s, &r) in seats.iter().enumerate() {
            work.visit(1)?;
            push(&mut walls, (Bounds::of(r), CapOwner::Seat(s)))?;
        }
        for (ei, r) in routes {
            for (seg, pair) in r.points.windows(2).enumerate() {
                work.visit(1)?;
                push(
                    &mut walls,
                    (
                        Bounds::between(point(pair[0]), point(pair[1])),
                        CapOwner::Shaft(ei, seg),
                    ),
                )?;
            }
        }
        work.charge(seats.len())?;
        Ok(Self {
            bvh: Bvh::build_with_work(walls, |w| w.0, work)?,
            moved: filled(seats.len(), false)?,
            placed: BoundsIndex::default(),
        })
    }

    fn clear(
        &self,
        rect: Rect,
        own_seat: Option<usize>,
        host: Option<(usize, usize)>,
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        let b = Bounds::of(rect);
        let ok = self
            .bvh
            .visit(|e| -> LayoutResult<_> {
                work.visit(1)?;
                Ok(match e {
                    BvhEntry::Node(n) => ControlFlow::Continue(b.overlaps_strictly(n)),
                    BvhEntry::Item((wb, own)) if b.overlaps_strictly(*wb) => {
                        let active = match *own {
                            CapOwner::Fixed => true,
                            CapOwner::Seat(s) => Some(s) != own_seat && !self.moved[s],
                            CapOwner::Shaft(e, s) => {
                                rect.width > 0.0 && rect.height > 0.0 && Some((e, s)) != host
                            }
                        };
                        if active {
                            ControlFlow::Break(())
                        } else {
                            ControlFlow::Continue(true)
                        }
                    }
                    BvhEntry::Item(_) => ControlFlow::Continue(true),
                })
            })?
            .is_continue();
        Ok(ok
            && !self
                .placed
                .visit_overlaps_with_work(b, work, |w, _| Ok(b.overlaps_strictly(w)))?)
    }

    fn place(&mut self, rect: Rect, slot: Option<usize>, work: &mut Work<'_>) -> LayoutResult<()> {
        self.placed.insert_with_work(Bounds::of(rect), work)?;
        if let Some(s) = slot {
            self.moved[s] = true;
        }
        Ok(())
    }
}

fn rect_seg_dist(rect: Rect, a: Point, b: Point) -> f64 {
    if blocks(rect, a, b) {
        return 0.0;
    }
    let (x0, x1, y0, y1) = (rect.x, rect.x + rect.width, rect.y, rect.y + rect.height);
    let p_dist = |p: Point| {
        (x0 - p.x)
            .max(p.x - x1)
            .max(0.0)
            .hypot((y0 - p.y).max(p.y - y1).max(0.0))
    };
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let lsq = dx * dx + dy * dy;
    let c_dist = |x: f64, y: f64| {
        let t = if lsq > 0.0 {
            (((x - a.x) * dx + (y - a.y) * dy) / lsq).clamp(0.0, 1.0)
        } else {
            0.0
        };
        (x - (a.x + t * dx)).hypot(y - (a.y + t * dy))
    };
    let mut best = p_dist(a)
        .min(p_dist(b))
        .min(c_dist(x0, y0))
        .min(c_dist(x1, y0))
        .min(c_dist(x0, y1))
        .min(c_dist(x1, y1));
    if (a.x - b.x).abs() <= 1e-9 && a.y.max(b.y) >= y0 && a.y.min(b.y) <= y1 {
        best = best.min((x0 - a.x).max(a.x - x1).max(0.0));
    } else if (a.y - b.y).abs() <= 1e-9 && a.x.max(b.x) >= x0 && a.x.min(b.x) <= x1 {
        best = best.min((y0 - a.y).max(a.y - y1).max(0.0));
    }
    best
}

struct CaptionLeg {
    host: usize,
    start: f64,
    length: f64,
    samples: Option<usize>,
}

impl CaptionLeg {
    fn anchor(
        &self,
        route: &[RoutePoint],
        arcs: &[ArcTable],
        distance: f64,
        style: RoutingStyle,
    ) -> curve::Anchor {
        let t = self.samples.map_or_else(
            || distance / self.length,
            |i| curve::parameter(&arcs[i], distance),
        );
        curve::anchor(
            route[self.host],
            route[self.host + 1],
            t,
            style,
            distance / self.length,
        )
    }
}

/// Sample diagonal legs once for both detachment testing and arc inversion.
fn caption_path(
    route: &[RoutePoint],
    style: RoutingStyle,
    current: Rect,
    gap: f64,
    segs: &mut Vec<CaptionLeg>,
    arcs: &mut Vec<ArcTable>,
    work: &mut Work<'_>,
) -> LayoutResult<Option<f64>> {
    segs.clear();
    arcs.clear();
    let mut total = 0.;
    for (host, pair) in route.windows(2).enumerate() {
        work.visit(1)?;
        let (a, b) = (pair[0], pair[1]);
        let mut distance = f64::INFINITY;
        let (length, samples) = if style == RoutingStyle::Curved && a.x != b.x && a.y != b.y {
            work.visit(ARC_STEPS)?;
            let arc = curve::sample_leg(a, b, style, |p, q| {
                distance = distance.min(rect_seg_dist(current, p, q));
            });
            let slot = arcs.len();
            push(arcs, arc)?;
            (arc[ARC_STEPS], Some(slot))
        } else {
            distance = rect_seg_dist(current, point(a), point(b));
            ((b.x - a.x).hypot(b.y - a.y), None)
        };
        if distance <= gap + 6. {
            return Ok(None);
        }
        if length > 1e-6 && length.is_finite() {
            work.visit(1)?;
            push(
                segs,
                CaptionLeg {
                    host,
                    start: total,
                    length,
                    samples,
                },
            )?;
            total += length;
        }
    }
    Ok((total > 0. && total.is_finite()).then_some(total))
}

/// Straighten unpinned (`Auto`) group-proxy contacts whose flat route immediately jogs
/// perpendicularly onto a corridor already within the group face, eliminating spurious
/// jog crossings around sibling stitched child ports.
pub(super) fn straighten_group_contacts(
    graph: &Graph,
    rects: &[Rect],
    wires: &mut [Wire],
    options: &Options,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    if !graph
        .nodes
        .iter()
        .take(rects.len())
        .any(|n| n.solver.group_proxy)
    {
        return Ok(());
    }
    let pitch = options.spacing.port_pitch;
    for wi in 0..wires.len() {
        work.visit(1)?;
        if !wires[wi].flat() || wires[wi].uses_caption_band() || wires[wi].spec.label.is_some() {
            continue;
        }
        for end in 0..2 {
            let End::Item {
                slot,
                hint: PortSideHint::Auto,
                child: None,
            } = wires[wi].ends[end]
            else {
                continue;
            };
            if !graph.nodes[slot].solver.group_proxy
                || [wires[wi].spec.start_label, wires[wi].spec.end_label][end].is_some()
            {
                continue;
            }
            let (Some(contact), Some(route)) = (wires[wi].contacts[end], wires[wi].route.as_ref())
            else {
                continue;
            };
            let pts = &route.points;
            if pts.len() < 4 {
                continue;
            }
            let side = contact.side;
            let get = |s: usize| point(pts[if end == 0 { s } else { pts.len() - 1 - s }]);
            let c0 = cross(side, get(0));
            let mut k = 1;
            while k + 2 < pts.len() && (cross(side, get(k)) - c0).abs() < 1e-6 {
                work.visit(1)?;
                k += 1;
            }
            if k + 1 >= pts.len() || (along(side, get(k - 1)) - along(side, get(k))).abs() > 1e-6 {
                continue;
            }
            let (new_c, next_pt) = (cross(side, get(k)), get(k + 1));
            if (new_c - c0).abs() < 1e-6 || (cross(side, next_pt) - new_c).abs() > 1e-6 {
                continue;
            }
            let rect = rects[slot];
            let width = wires[wi].spec.port_widths()[end];
            let inset = options.spacing.corner_clearance.max(width * 0.5);
            let lo = cross(
                side,
                Point {
                    x: rect.x,
                    y: rect.y,
                },
            ) + inset;
            let hi =
                lo + across(
                    side,
                    Size {
                        width: rect.width,
                        height: rect.height,
                    },
                ) - 2.0 * inset;
            if new_c < lo || new_c > hi {
                continue;
            }
            let new_port = face(rect, side, new_c);
            let run_len = dist(new_port, next_pt);
            if run_len < wires[wi].spec.marker_runways()[end]
                || towards(new_port, side, run_len) != next_pt
            {
                continue;
            }
            work.visit(wires.len() + rects.len())?;
            let blocked_contact = wires.iter().enumerate().any(|(oj, o)| {
                (0..2).any(|oe| {
                    (oj != wi || oe != end)
                        && matches!(o.ends[oe], End::Item { slot: os, .. } if os == slot)
                        && o.contacts[oe].is_some_and(|oc| {
                            let gap = pitch.max(width * 0.5 + o.spec.port_widths()[oe] * 0.5);
                            oc.side == side && (cross(side, oc.at) - new_c).abs() < gap
                        })
                })
            });
            let blocked_wall = blocked_contact
                || rects
                    .iter()
                    .enumerate()
                    .any(|(ni, &r)| ni != slot && blocks(r, new_port, next_pt))
                || wires.iter().enumerate().any(|(oj, o)| {
                    oj != wi
                        && o.label_rects()
                            .into_iter()
                            .flatten()
                            .any(|r| blocks(r, new_port, next_pt))
                });
            if blocked_wall {
                continue;
            }
            let knot = RoutePoint::new(new_port.x, new_port.y, side.axis());
            let r = wires[wi].route.as_mut().unwrap();
            if end == 0 {
                r.points.drain(0..=k);
                r.points.insert(0, knot);
            } else {
                r.points.truncate(r.points.len() - 1 - k);
                r.points.push(knot);
            }
            wires[wi].contacts[end] = Some(Contact { at: new_port, side });
        }
    }
    Ok(())
}

pub(super) fn finish(
    fit: &fit_title::Fit,
    title: Option<Rect>,
    nodes: &[Rect],
    wires: &mut [Wire],
    ports: &[Point],
    options: &Options,
    work: &mut Work<'_>,
) -> LayoutResult<Vec<EdgeGeometry>> {
    work.charge(wires.len())?;
    for w in &mut *wires {
        if let Some(r) = w.route.as_mut() {
            work.charge(r.points.len())?;
            for k in &mut r.points {
                k.x += fit.offset.x;
                k.y += fit.offset.y;
            }
            for c in [
                &mut r.label_center,
                &mut r.start_label_center,
                &mut r.end_label_center,
            ]
            .into_iter()
            .flatten()
            {
                *c = translated(*c, fit.offset);
            }
        }
        for end in 0..2 {
            let contact = match w.ends[end] {
                End::Border { slot, side, .. } => Contact {
                    at: ports[slot],
                    side,
                },
                End::Lane { .. } => unreachable!("lane contacts resolve in root"),
                End::Item { slot, child, .. } => {
                    let rect = nodes[slot];
                    let c = if let Some(c) = child {
                        Contact {
                            at: translated(
                                c.at,
                                Point {
                                    x: rect.x,
                                    y: rect.y,
                                },
                            ),
                            ..c
                        }
                    } else {
                        let inner = w.contacts[end].expect("resolved item");
                        Contact {
                            at: face(
                                rect,
                                inner.side,
                                cross(inner.side, translated(inner.at, fit.offset)),
                            ),
                            ..inner
                        }
                    };
                    if let Some(r) = w.route.as_mut() {
                        snap(r, end, c);
                    }
                    c
                }
            };
            w.contacts[end] = Some(contact);
        }
    }
    let mut legs = reserved(wires.len())?;
    if ports.is_empty() {
        let mut walls = (options.routing == RoutingStyle::Curved)
            .then(|| RouteWalls::new(nodes, wires, title, work))
            .transpose()?;
        legs.extend(
            wires
                .iter_mut()
                .map(|w| w.route.take().expect("flat route")),
        );
        if let Some(walls) = &mut walls {
            walls.certify(wires, &mut legs, fit, options, work)?;
        }
        return Ok(legs);
    }
    let mut walls = RouteWalls::new(nodes, wires, title, work)?;
    let base_boxes = walls.boxes.len();
    let mut placed = filled(wires.len(), [None; 3])?;
    let mut label_scene = None;
    for (i, seats) in fit.seats.iter().enumerate() {
        work.visit(1)?;
        for (lbl, &seat) in seats.iter().enumerate() {
            let Some(mut rect) = seat else { continue };
            if lbl > 0 {
                let end = lbl - 1;
                let w = &wires[i];
                let port = travel(w, end);
                let marker = [w.spec.start_marker, w.spec.end_marker][end];
                let sz = Size {
                    width: rect.width,
                    height: rect.height,
                };
                let base = towards(
                    port.at,
                    port.side,
                    marker.length + options.spacing.end_label_along + depth(port.side, sz) / 2.0,
                );
                let pos = adj_sides(port.side)[1];
                for s in [pos, opposite(pos)] {
                    let cand = centered(
                        towards(
                            base,
                            s,
                            across(port.side, sz) / 2.0 + options.spacing.end_label_across,
                        ),
                        sz,
                    );
                    if !in_bounds(cand, fit.size) {
                        continue;
                    }
                    let sc = match &mut label_scene {
                        Some(sc) => sc,
                        slot @ None => slot.insert(CapScene::new(
                            walls
                                .boxes
                                .iter()
                                .map(|wall| wall.rect)
                                .chain(walls.title)
                                .chain(walls.markers.iter().map(|e| e.2))
                                .chain(fit.seats.iter().flatten().flatten().copied()),
                            &[],
                            wires
                                .iter()
                                .enumerate()
                                .filter_map(|(e, w)| w.route.as_ref().map(|r| (e, r))),
                            work,
                        )?),
                    };
                    if sc.clear(cand, None, None, work)? {
                        if cand != rect {
                            sc.place(cand, None, work)?;
                        }
                        rect = cand;
                        break;
                    }
                }
            }
            placed[i][lbl] = Some(rect.center());
            push(&mut walls.boxes, SeamWall::label(rect))?;
        }
    }
    let (mut label_boxes, mut seat_idx, mut cur) = (
        reserved(wires.len())?,
        filled(wires.len(), None)?,
        base_boxes,
    );
    for (i, seats) in placed.iter().enumerate() {
        for (slot, s) in seats.iter().enumerate() {
            if s.is_some() {
                if slot == 0 {
                    seat_idx[i] = Some(label_boxes.len());
                }
                push(&mut label_boxes, walls.boxes[cur].rect)?;
                cur += 1;
            }
        }
    }
    let mut title_jogs = Vec::new();
    for (i, (w, seats)) in wires.iter_mut().zip(placed).enumerate() {
        work.visit(1)?;
        let mut edge = if w.border().is_some() {
            let (edge, title_jog) =
                boundary_leg(i, w, nodes, &mut walls, &legs, (fit, options), work)?;
            if title_jog {
                push(&mut title_jogs, i)?;
            }
            edge
        } else {
            w.route.take().expect("flat item route")
        };
        edge.label_center = seats[0].or(edge.label_center);
        edge.start_label_center = seats[1].or(edge.start_label_center);
        edge.end_label_center = seats[2].or(edge.end_label_center);
        legs.push(edge);
    }
    channels::coordinate(
        wires,
        &mut legs,
        &mut walls,
        fit.title_margin(),
        options,
        &title_jogs,
        work,
    )?;
    // Rehome detached captions only after channels and terminal seats are fixed.
    let gap = options.spacing.edge.max(4.0);
    let mut rehome_scene = None;
    let mut rehomed = false;
    let mut segs = Vec::new();
    let mut seg_order = Vec::new();
    let mut arcs = Vec::new();
    for i in 0..wires.len() {
        work.visit(1)?;
        let (Some(sz), Some(cur_c), Some(box_slot)) =
            (wires[i].spec.label, legs[i].label_center, seat_idx[i])
        else {
            continue;
        };
        if !wires[i].uses_caption_band() || legs[i].points.len() < 2 {
            continue;
        }
        let cur_r = centered(cur_c, sz);
        let route = &legs[i].points;
        let Some(total) = caption_path(
            route,
            options.routing,
            cur_r,
            gap,
            &mut segs,
            &mut arcs,
            work,
        )?
        else {
            continue;
        };
        let curved = options.routing == RoutingStyle::Curved;
        clear_reserve(&mut seg_order, segs.len())?;
        seg_order.extend(0..segs.len());
        if !curved {
            work.sort(&mut seg_order, |&a, &b| {
                segs[b].length.total_cmp(&segs[a].length).then(a.cmp(&b))
            })?;
        }
        let mut chosen = None;
        let mut best = None;
        'search: for beside in [false, true] {
            for &idx in &seg_order {
                work.visit(1)?;
                let leg = &segs[idx];
                let host = leg.host;
                let len = leg.length;
                let (a, b) = (route[host], route[host + 1]);
                let (dx, dy) = (b.x - a.x, b.y - a.y);
                let projected =
                    |v: Point| (v.x.abs() * sz.width + v.y.abs() * sz.height) * 0.5 + gap;
                let inset = if beside {
                    0.
                } else {
                    let middle = leg.anchor(route, &arcs, len * 0.5, options.routing);
                    projected(middle.tangent) / len
                };
                if inset > 0.5 {
                    continue;
                }
                // Keep local alternatives on every leg, including short legs
                // outside the optical window when the midpoint is obstructed.
                let fractions = curve::OPTICAL_FRACTIONS
                    .into_iter()
                    .take(if curved {
                        curve::OPTICAL_FRACTIONS.len()
                    } else {
                        0
                    })
                    .map(|f| (f * total - leg.start) / len)
                    .filter(|f| (0.0..=1.0).contains(f))
                    .chain([0.5, 0.35, 0.65]);
                for fraction in fractions {
                    work.visit(1)?;
                    let t = fraction.clamp(inset, 1. - inset);
                    let distance = t * len;
                    let (base, horiz, bend) = if curved {
                        let anchor = leg.anchor(route, &arcs, distance, options.routing);
                        (
                            anchor.at,
                            anchor.tangent.y.abs() <= anchor.tangent.x.abs(),
                            (projected(anchor.tangent) - anchor.bend_room).max(0.),
                        )
                    } else {
                        (
                            Point {
                                x: a.x + dx * t,
                                y: a.y + dy * t,
                            },
                            dy.abs() <= dx.abs(),
                            0.,
                        )
                    };
                    let mag = if horiz { sz.height } else { sz.width } * 0.5 + gap;
                    let offs: &[f64] = if beside { &[mag, -mag] } else { &[0.0] };
                    for &off in offs {
                        work.visit(1)?;
                        let shift = |v: f64| {
                            let s = v + off;
                            if off > 0.0 {
                                s.next_up()
                            } else if off < 0.0 {
                                s.next_down()
                            } else {
                                s
                            }
                        };
                        let center = if horiz {
                            Point {
                                y: shift(base.y),
                                ..base
                            }
                        } else {
                            Point {
                                x: shift(base.x),
                                ..base
                            }
                        };
                        let score = (
                            (leg.start + distance - total * 0.5).abs(),
                            bend,
                            off.abs(),
                            (center.x - cur_c.x).hypot(center.y - cur_c.y),
                        );
                        if best.is_some_and(|old| score >= old) {
                            continue;
                        }
                        let fp = centered(
                            center,
                            Size {
                                width: sz.width + 2.0 * gap,
                                height: sz.height + 2.0 * gap,
                            },
                        );
                        if !in_bounds(fp, fit.size) {
                            continue;
                        }
                        let sc = match &mut rehome_scene {
                            Some(sc) => sc,
                            slot @ None => slot.insert(CapScene::new(
                                walls.boxes[..base_boxes]
                                    .iter()
                                    .map(|wall| wall.rect)
                                    .chain(walls.title)
                                    .chain(walls.markers.iter().map(|e| e.2)),
                                &label_boxes,
                                legs.iter().enumerate(),
                                work,
                            )?),
                        };
                        if sc.clear(fp, Some(box_slot), (!beside).then_some((i, host)), work)? {
                            chosen = Some(center);
                            best = Some(score);
                            if !curved || score.0 == 0. && score.1 == 0. && !beside {
                                break 'search;
                            }
                        }
                    }
                }
            }
            if chosen.is_some() {
                break;
            }
        }
        if let Some(center) = chosen {
            let rect = centered(center, sz);
            rehome_scene
                .as_mut()
                .unwrap()
                .place(rect, Some(box_slot), work)?;
            legs[i].label_center = Some(center);
            label_boxes[box_slot] = rect;
            rehomed = true;
        }
    }
    if options.routing == RoutingStyle::Curved {
        if rehomed {
            walls.boxes.truncate(walls.node_boxes);
            walls.index = None;
            for (wire, leg) in wires.iter().zip(&legs) {
                work.visit(1)?;
                for rect in label_rects(leg, &wire.spec).into_iter().flatten() {
                    push(&mut walls.boxes, SeamWall::label(rect))?;
                }
            }
        }
        walls.certify(wires, &mut legs, fit, options, work)?;
    }
    Ok(legs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NoopWorkControl;

    fn rect(x: f64, y: f64, width: f64, height: f64) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn detached_caption_uses_the_sweep_instead_of_its_chord() {
        let route = [
            RoutePoint::new(20., 20., Axis::Vertical),
            RoutePoint::new(200., 220., Axis::Vertical),
        ];
        let mut legs = Vec::new();
        let mut arcs = Vec::new();
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let style = RoutingStyle::Curved;
        let length = caption_path(
            &route,
            style,
            rect(240., 10., 20., 10.),
            4.,
            &mut legs,
            &mut arcs,
            &mut work,
        )
        .unwrap()
        .unwrap();
        let chosen = legs[0].anchor(&route, &arcs, 0.35 * length, style).at;
        let chord = Point { x: 83., y: 90. };
        let controls = crate::sweep_controls(point(route[0]), route[1], 1.);
        let distance = |p: Point| {
            (0..=10000)
                .map(|i| {
                    let t = i as f64 / 10000.;
                    let u = 1. - t;
                    let cubic = |[a, b, c, d]: [f64; 4]| {
                        a * u * u * u + 3. * b * t * u * u + 3. * c * t * t * u + d * t * t * t
                    };
                    (p.x - cubic(controls.map(|q| q.x))).hypot(p.y - cubic(controls.map(|q| q.y)))
                })
                .fold(f64::INFINITY, f64::min)
        };
        assert!(distance(chord) > 5.);
        assert!(distance(chosen) < 0.02);
    }

    fn path_len(points: &[RoutePoint]) -> f64 {
        points
            .windows(2)
            .map(|s| (s[1].x - s[0].x).abs() + (s[1].y - s[0].y).abs())
            .sum()
    }

    #[test]
    fn a_caption_and_a_flat_boundary_leg_bend_in_port_order_on_every_face() {
        let options = Options::default();
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        for side in SIDES {
            let origin = face(rect(0.0, 0.0, 240.0, 240.0), side, 0.0);
            let at = |lane, d| with_cross(side, towards(origin, opposite(side), d), lane);
            let box_at = |a: Point, b: Point| {
                rect(
                    a.x.min(b.x),
                    a.y.min(b.y),
                    (b.x - a.x).abs(),
                    (b.y - a.y).abs(),
                )
            };
            let nodes = [box_at(at(100.0, 132.0), at(220.0, 185.0))];
            let title = box_at(at(125.0, 14.0), at(145.0, 35.0));
            let fit = fit_title::Fit::new(
                None,
                Size {
                    width: 240.0,
                    height: 240.0,
                },
                &nodes,
                &[],
                0.0,
                &options,
                &mut work,
            )
            .unwrap();
            let axis = side.axis();
            let knot = |p: Point| RoutePoint::new(p.x, p.y, axis);
            let make_wire = |slot, to, caption, reverse: bool| {
                let inner = at(to, 132.0);
                let item = End::Item {
                    slot: 0,
                    hint: PortSideHint::Side(side),
                    child: Some(Contact {
                        at: Point {
                            x: inner.x - nodes[0].x,
                            y: inner.y - nodes[0].y,
                        },
                        side,
                    }),
                };
                let boundary = End::Border {
                    slot,
                    side,
                    flat: Some(NodeId((slot + 1) as u32)),
                    hint: PortSideHint::Auto,
                };
                let mut spec = EdgeSpec::new(GroupId(0).into(), NodeId(slot as u32).into());
                let route = if caption {
                    spec.label = Some(Size {
                        width: 24.0,
                        height: 12.0,
                    });
                    None
                } else {
                    Some(EdgeGeometry {
                        points: vec![knot(at(to, 60.0)), knot(inner)],
                        ports: (side, side),
                        label_center: None,
                        start_label_center: None,
                        end_label_center: None,
                        shared_bus: false,
                        corridor_clearance: 0.0,
                        reversed_for_ranking: false,
                    })
                };
                if reverse {
                    std::mem::swap(&mut spec.source, &mut spec.target);
                }
                Wire {
                    ends: if reverse {
                        [item, boundary]
                    } else {
                        [boundary, item]
                    },
                    spec,
                    route,
                    contacts: [None; 2],
                }
            };
            // The legacy independent crossbars were at depths 46 and 118. The caption
            // leg must bend first even though it is routed second in declaration order.
            let reverse = matches!(side, Side::Bottom | Side::Right);
            let mut wires = [
                make_wire(0, 155.0, false, false),
                make_wire(1, 138.0, true, reverse),
            ];
            let legs = finish(
                &fit,
                Some(title),
                &nodes,
                &mut wires,
                &[at(170.0, 0.0), at(160.0, 0.0)],
                &options,
                &mut work,
            )
            .unwrap();
            let bend = |edge: &EdgeGeometry| {
                let turn = edge
                    .points
                    .windows(2)
                    .find(|p| cross(side, point(p[0])) != cross(side, point(p[1])))
                    .expect("each offset leg needs a crossbar");
                (along(side, point(turn[0])) - along(side, origin)).abs()
            };
            assert!(bend(&legs[1]) < bend(&legs[0]), "{side:?}: {legs:?}");
            assert!(bend(&legs[1]) >= 35.0 + fit.title_margin());
            let caption = &legs[1].points;
            let (first, last) = (point(caption[0]), point(*caption.last().unwrap()));
            let (outer, inner) = if reverse {
                (last, first)
            } else {
                (first, last)
            };
            assert_eq!((outer, inner), (at(160.0, 0.0), at(138.0, 132.0)));
            assert!(!title_struck(title, &legs, options.routing, &mut work).unwrap());
        }
    }

    #[test]
    fn boundary_leg_honors_options_max_ortho_grid_nodes_cap() {
        // Place `nodes[0]` inside an upward-opening pocket and the Right border port inside a
        // downward-opening pocket, framed by outer baffles well inside the shell.
        // With a generous `max_ortho_grid_nodes`, `flat::corridor` uses `OrthoRouter` to thread
        // directly between the pockets; with `max_ortho_grid_nodes = 0`, `OrthoRouter` is capped
        // out and `flat::corridor` falls back to the longer outer perimeter corridor.
        let nodes = vec![
            rect(70.0, 90.0, 20.0, 12.0), // slot 0: member node; Top contact at (80, 90)
            rect(54.0, 70.0, 12.0, 32.0), // left pocket wall around start
            rect(94.0, 70.0, 12.0, 32.0), // right pocket wall around start
            rect(144.0, 68.0, 12.0, 24.0), // left pocket wall blocking end from left (open below y=92)
            rect(144.0, 18.0, 72.0, 50.0), // tall upper wall blocking end from above (forces S-corridor below y=92)
            rect(20.0, 18.0, 180.0, 10.0), // upper baffle inside shell
            rect(20.0, 140.0, 180.0, 10.0), // lower baffle inside shell
        ];
        let run_with_cap = |cap: usize| -> EdgeGeometry {
            let mut options = Options::default();
            options.spacing.edge = 4.0;
            options.caps.max_ortho_grid_nodes = cap;
            let mut control = NoopWorkControl;
            let mut work = Work::new(&mut control);
            let fit = fit_title::Fit::new(
                None,
                Size {
                    width: 220.0,
                    height: 170.0,
                },
                &nodes,
                &[],
                0.0,
                &options,
                &mut work,
            )
            .unwrap();
            let inner = Contact {
                at: Point { x: 80.0, y: 90.0 },
                side: Side::Top,
            };
            let outer_border = Contact {
                at: Point {
                    x: fit.size.width,
                    y: 80.0,
                },
                side: Side::Right,
            };
            let mut wire = Wire {
                ends: [
                    End::Item {
                        slot: 0,
                        hint: PortSideHint::Auto,
                        child: None,
                    },
                    End::Border {
                        slot: 0,
                        side: Side::Right,
                        flat: None,
                        hint: PortSideHint::Auto,
                    },
                ],
                spec: EdgeSpec::new(NodeId(0).into(), NodeId(1).into()),
                route: None,
                contacts: [Some(inner), Some(outer_border)],
            };
            let mut walls =
                RouteWalls::new(&nodes, std::slice::from_ref(&wire), None, &mut work).unwrap();
            boundary_leg(
                0,
                &mut wire,
                &nodes,
                &mut walls,
                &[],
                (&fit, &options),
                &mut work,
            )
            .unwrap()
            .0
        };

        let ortho_leg = run_with_cap(Options::default().caps.max_ortho_grid_nodes);
        let capped_leg = run_with_cap(0);

        // Both routes must connect the exact endpoints and avoid every interior obstacle.
        for (name, leg) in [("ortho", &ortho_leg), ("capped", &capped_leg)] {
            assert_eq!(point(leg.points[0]), Point { x: 80.0, y: 90.0 });
            assert_eq!(
                point(*leg.points.last().unwrap()).y,
                80.0,
                "{name} route must end at border contact"
            );
            for seg in leg.points.windows(2) {
                let (a, b) = (point(seg[0]), point(seg[1]));
                assert!(
                    a.x == b.x || a.y == b.y,
                    "{name} non-orthogonal segment {seg:?}"
                );
                for &wall in &nodes {
                    assert!(
                        !Bounds::of(wall).overlaps_strictly(Bounds::between(a, b)),
                        "{name} segment {seg:?} intersected obstacle {wall:?}"
                    );
                }
            }
        }
        // OrthoRouter threads through the open interior gap (`y` in [50, 140] with every interior
        // knot strictly inside `x < fit.size.width`); with cap = 0 `flat::corridor` must detour
        // via `perimeter_fallback` (hitting the right perimeter rail / outer corridor) with a
        // strictly longer path.
        fn interior(leg: &EdgeGeometry) -> &[RoutePoint] {
            &leg.points[1..leg.points.len() - 1]
        }
        let ortho_min_y = ortho_leg
            .points
            .iter()
            .map(|p| p.y)
            .fold(f64::INFINITY, f64::min);
        let ortho_max_y = ortho_leg
            .points
            .iter()
            .map(|p| p.y)
            .fold(f64::NEG_INFINITY, f64::max);
        assert!(
            ortho_min_y > 50.0
                && ortho_max_y < 140.0
                && interior(&ortho_leg).iter().all(|p| p.x < 220.0),
            "expected interior OrthoRouter corridor, got {:?}",
            ortho_leg.points
        );
        assert!(
            capped_leg.points != ortho_leg.points
                && path_len(&ortho_leg.points) < path_len(&capped_leg.points)
                && interior(&capped_leg)
                    .iter()
                    .any(|p| p.x >= 220.0 || p.y < 50.0 || p.y > 140.0),
            "expected max_ortho_grid_nodes=0 to fall back to outer perimeter corridor: ortho={:?} ({}) vs capped={:?} ({})",
            ortho_leg.points,
            path_len(&ortho_leg.points),
            capped_leg.points,
            path_len(&capped_leg.points)
        );
    }
}
