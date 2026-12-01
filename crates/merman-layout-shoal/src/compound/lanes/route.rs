//! Swimlane handoff, end-wall apron, bypass, and same-lane feedback routing.

use super::*;
use crate::flat::lanes::LanePlacement;
use crate::geom::{Bounds, Bvh, BvhEntry};
use crate::{MIN_MARKER_LEAD, MarkerMetrics, Spacing, WorkError};
use std::ops::ControlFlow;

pub(super) fn runway(distance: f64, spacing: &Spacing) -> LayoutResult<f64> {
    finite(distance.max(MIN_MARKER_LEAD) + spacing.edge * 0.5)
}

fn apron_padding(lead: f64, inset: f64, spacing: &Spacing) -> LayoutResult<f64> {
    // Rail sits `inset` from the lane wall and must clear both the terminal marker runway
    // and non-terminal sibling bodies' `spacing.edge` guard zone; `flat::lanes` already
    // reserves `spacing.node * 0.5`.
    let clear = runway(lead, spacing)?.max(spacing.edge);
    let needed = finite(clear + inset + 0.5)?;
    Ok((needed - spacing.node * 0.5).max(0.0))
}

pub(super) struct Lanes<'a> {
    pub(super) axes: Axes,
    pub(super) owners: &'a [usize],
    pub(super) rects: Vec<(Rect, Option<Point>)>,
    pub(super) feedback: &'a LaneReservations,
}

pub(super) struct LaneReservations {
    rails: Vec<[Option<(Side, f64)>; 2]>,
}

pub(super) fn items(wire: &Wire, graph: &Graph) -> Option<[usize; 2]> {
    let [
        End::Item {
            slot: a,
            child: None,
            ..
        },
        End::Item {
            slot: b,
            child: None,
            ..
        },
    ] = wire.ends
    else {
        return None;
    };
    (a != b
        && !graph.nodes[a].group_proxy
        && !graph.nodes[b].group_proxy
        && wire.spec.start_label.is_none()
        && wire.spec.end_label.is_none())
    .then_some([a, b])
}

fn fits_runway(c: Contact, next: Point, len: f64) -> bool {
    let lim = towards(c.at, c.side, len);
    cross(c.side, next) == cross(c.side, c.at)
        && match c.side {
            Side::Top => next.y < lim.y,
            Side::Right => next.x > lim.x,
            Side::Bottom => next.y > lim.y,
            Side::Left => next.x < lim.x,
        }
}

/// Reserve side-rail padding ONLY for same-lane feedback edges on the single side chosen.
/// Non-adjacent handoffs (`|lane - peer| > 1`) NEVER inflate bilateral lane padding here.
pub(super) fn reserve_feedback(
    placement: LanePlacement<'_>,
    graph: &Graph,
    wires: &[Wire],
    owners: &[usize],
    shells: &mut [Shell],
    options: &Options,
    work: &mut Work<'_>,
) -> LayoutResult<(LaneReservations, bool)> {
    let axes = Axes::new(graph.direction);
    work.charge(wires.len() + shells.len())?;
    let mut feedback = filled(wires.len(), [None; 2])?;
    let pitch = options
        .spacing
        .port_pitch
        .max(options.spacing.edge)
        .max(1.0);
    let mut next_rail = filled(shells.len(), [pitch * 0.5; 2])?;
    let (mut alts, mut widened, mut occ) = (Vec::new(), false, 0);
    let mut reversed = placement.reversed_edges().peekable();
    for (id, wire) in wires.iter().enumerate() {
        work.visit(1)?;
        if !wire.flat() {
            continue;
        }
        let is_rev = reversed.next_if_eq(&occ).is_some();
        occ += 1;
        let Some(slots @ [a, b]) = items(wire, graph) else {
            continue;
        };
        let [lane, peer] = slots.map(|s| owners[s]);
        if lane != peer || !is_rev {
            continue;
        }
        let [s, e] = wire.spec.marker_runways();
        let stem = runway(s.max(e), &options.spacing)?;
        let near = usize::from(placement.nearer_after(lane, [a, b]));
        let mut sides = [near, 1 - near].into_iter().filter(|&i| {
            wire.ends
                .iter()
                .all(|end| named(end.port()).is_none_or(|h| h == axes.cross[i]))
        });
        let Some(i) = sides.next() else { continue };
        let side = axes.cross[i];
        let at = &mut next_rail[lane][i];
        feedback[id][0] = Some((side, *at));
        let req = finite(*at + stem + pitch * 0.5)?;
        widened |= shells[lane].padding[side as usize] < req;
        shells[lane].reserve(side, req);
        *at = finite(*at + pitch)?;
        if let Some(alt) = sides.next() {
            push(&mut alts, (id, lane, alt, stem))?;
        }
    }
    for (id, lane, i, stem) in alts {
        work.visit(1)?;
        let at = &mut next_rail[lane][i];
        let side = axes.cross[i];
        if finite(*at + stem + pitch * 0.5)? <= shells[lane].padding[side as usize] {
            feedback[id][1] = Some((side, *at));
            *at = finite(*at + pitch)?;
        }
    }
    Ok((LaneReservations { rails: feedback }, widened))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Owner {
    Body(usize),
    Header,
    Wire(usize),
}

#[derive(Clone, Copy)]
struct Shaft {
    axis: Axis,
    ends: [Option<(usize, usize)>; 2],
}

#[derive(Clone, Copy)]
enum Paint {
    Box,
    LaneHeader(usize),
    Shaft(Shaft),
    Marker { end: (usize, usize), at: Point },
}

struct Occupied {
    owner: Owner,
    bounds: Bounds,
    paint: Paint,
}

impl Paint {
    fn segment(a: Point, b: Point, nodes: [Option<usize>; 2]) -> Self {
        let (axis, fwd) = if a.y == b.y && a.x != b.x {
            (Axis::Horizontal, a.x < b.x)
        } else if a.x == b.x && a.y != b.y {
            (Axis::Vertical, a.y < b.y)
        } else {
            return Self::Box;
        };
        let mut ends = [nodes[0].map(|s| (s, 0)), nodes[1].map(|s| (s, 1))];
        if !fwd {
            ends.swap(0, 1);
        }
        Self::Shaft(Shaft { axis, ends })
    }
}

impl Shaft {
    fn coords(self, b: Bounds) -> ([f64; 2], f64) {
        if self.axis == Axis::Horizontal {
            (b.x, b.y[0])
        } else {
            (b.y, b.x[0])
        }
    }

    fn parallel_clear(self, b: Bounds, other: Self, ob: Bounds, gap: f64) -> bool {
        let ([lo, hi], line) = self.coords(b);
        let ([a, c], oline) = other.coords(ob);
        if line != oline {
            return (line - oline).abs() >= gap || hi <= a || c <= lo;
        }
        hi < a
            || c < lo
            || [(lo, a), (hi, c)]
                .into_iter()
                .enumerate()
                .any(|(i, (x, y))| {
                    x == y && self.ends[i].is_some() && self.ends[i] == other.ends[i]
                })
    }

    fn leaves_marker(self, b: Bounds, end: (usize, usize), at: Point) -> bool {
        let ([lo, hi], line) = self.coords(b);
        let (par, perp) = if self.axis == Axis::Horizontal {
            (at.x, at.y)
        } else {
            (at.y, at.x)
        };
        line == perp
            && ((par == lo && self.ends[0] == Some(end))
                || (par == hi && self.ends[1] == Some(end)))
    }
}

fn add_fp(out: &mut Vec<Occupied>, owner: Owner, bounds: Bounds, paint: Paint) -> LayoutResult<()> {
    if !bounds.finite() {
        return Err(WorkError::ArithmeticOverflow.into());
    }
    push(
        out,
        Occupied {
            owner,
            bounds,
            paint,
        },
    )
}

fn inflate(Bounds { x, y }: Bounds, g: f64) -> Bounds {
    Bounds {
        x: [x[0] - g, x[1] + g],
        y: [y[0] - g, y[1] + g],
    }
}

fn wire_clearance((ink, paint): (Bounds, Paint), item: &Occupied, gap: f64) -> Option<usize> {
    let mut crossings = 0;
    let clear = match (paint, item.paint) {
        (Paint::Shaft(s), Paint::Shaft(o)) if s.axis == o.axis => {
            s.parallel_clear(ink, o, item.bounds, gap * 0.5)
        }
        (Paint::Shaft(_), Paint::Shaft(_)) if ink.overlaps_strictly(item.bounds) => {
            crossings = 1;
            true
        }
        (Paint::Shaft(s), Paint::Marker { end, at }) => {
            !ink.overlaps(item.bounds) || s.leaves_marker(ink, end, at)
        }
        (Paint::Marker { end, at }, Paint::Shaft(s)) => {
            !ink.overlaps(item.bounds) || s.leaves_marker(item.bounds, end, at)
        }
        (Paint::Marker { end, at }, Paint::Marker { end: oe, at: oa }) => {
            !ink.overlaps(item.bounds) || (end == oe && at == oa && ink == item.bounds)
        }
        _ => !ink.overlaps(item.bounds),
    };
    clear.then_some(crossings)
}

fn clear_bvh(
    bvh: &Bvh<Occupied>,
    bounds: Bounds,
    mut ignore: impl FnMut(&Occupied) -> bool,
    work: &mut Work<'_>,
) -> LayoutResult<bool> {
    Ok(bvh
        .visit(|e| -> LayoutResult<_> {
            work.visit(1)?;
            Ok(match e {
                BvhEntry::Node(n) => ControlFlow::Continue(bounds.overlaps(n)),
                BvhEntry::Item(it) if bounds.overlaps(it.bounds) && !ignore(it) => {
                    ControlFlow::Break(())
                }
                BvhEntry::Item(_) => ControlFlow::Continue(true),
            })
        })?
        .is_continue())
}

fn check_bvh(
    bvh: &Bvh<Occupied>,
    (ink, paint): (Bounds, Paint),
    gap: f64,
    terminals: &[usize],
    ignore: impl Fn(Owner) -> bool,
    allow_crossings: bool,
    work: &mut Work<'_>,
) -> LayoutResult<Option<usize>> {
    if !ink.finite() {
        return Ok(None);
    }
    let guarded = inflate(ink, gap);
    let mut crossings = 0_usize;
    let ok = clear_bvh(
        bvh,
        guarded,
        |it| {
            if ignore(it.owner) {
                return true;
            }
            match it.owner {
                Owner::Body(slot) if terminals.contains(&slot) => !ink.overlaps_strictly(it.bounds),
                Owner::Body(_) => !guarded.overlaps_strictly(it.bounds),
                Owner::Header => !ink.overlaps(it.bounds),
                Owner::Wire(_) if !allow_crossings => !ink.overlaps(it.bounds),
                Owner::Wire(_) => match wire_clearance((ink, paint), it, gap) {
                    Some(c) => {
                        crossings = crossings.saturating_add(c);
                        true
                    }
                    None => false,
                },
            }
        },
        work,
    )?;
    Ok(ok.then_some(crossings))
}

fn marker_fp(
    c: Contact,
    m: MarkerMetrics,
    item: Option<(&crate::NodeSpec, Rect)>,
) -> Option<Bounds> {
    if m.width <= 0.0 || m.length <= 0.0 {
        return None;
    }
    let at = item.map_or(c.at, |(node, rect)| {
        let off = cross(c.side, c.at) - cross(c.side, rect.center());
        towards(
            c.at,
            routes::opposite(c.side),
            node.contour.inset_at(node.size, c.side, off),
        )
    });
    Bounds::marker_footprint(at, c.side, m)
}

fn build_occupied(
    ctx: &Pass<'_>,
    graph: &Graph,
    nodes: &[Rect],
    lanes: &Lanes<'_>,
    frames: &[Option<Rc<Frame>>],
    (wires, deferred): (&[Wire], &[bool]),
    work: &mut Work<'_>,
) -> LayoutResult<Bvh<Occupied>> {
    let mut occ = reserved(nodes.len())?;
    let root = &ctx.hierarchy.levels[ctx.graph.groups.len()];
    for (slot, (&rect, item)) in nodes.iter().zip(&root.items).enumerate() {
        work.visit(1)?;
        let b = Bounds::of(rect);
        if let crate::Endpoint::Group(id) = item {
            let child = frames[id.0 as usize].as_ref().expect("solved lane group");
            if let (Some(t), Some(sz)) = (&child.title, ctx.graph.groups[id.0 as usize].title) {
                add_fp(
                    &mut occ,
                    Owner::Header,
                    Bounds::centered(
                        translated(
                            t.center,
                            Point {
                                x: rect.x,
                                y: rect.y,
                            },
                        ),
                        sz,
                    ),
                    Paint::Box,
                )?;
            }
        }
        if b.has_area() {
            add_fp(&mut occ, Owner::Body(slot), b, Paint::Box)?;
        }
    }
    for (lane, (&id, &(_, title))) in ctx.graph.lane_order.iter().zip(&lanes.rects).enumerate() {
        work.visit(1)?;
        if let (Some(at), Some(sz)) = (title, ctx.graph.groups[id.0 as usize].title) {
            add_fp(
                &mut occ,
                Owner::Header,
                Bounds::centered(at, sz),
                Paint::LaneHeader(lane),
            )?;
        }
    }
    for (id, w) in wires.iter().enumerate() {
        work.visit(1)?;
        if deferred.get(id).copied().unwrap_or(false) {
            continue;
        }
        let route = w.route.as_ref().expect("resolved lane route");
        let owner = Owner::Wire(id);
        let terms = w.ends.map(|e| e.node().map(|n| n.0 as usize));
        if let Some((first, rest)) = route.points.split_first() {
            let (mut a, mut from_p) = (point(*first), terms[0]);
            for (i, &k) in rest.iter().enumerate() {
                work.visit(1)?;
                let (b, next) = (point(k), rest.get(i + 1));
                let cont = next.is_some_and(|n| {
                    let c = point(*n);
                    (a.y == b.y
                        && b.y == c.y
                        && ((a.x < b.x && b.x <= c.x) || (a.x > b.x && b.x >= c.x)))
                        || (a.x == b.x
                            && b.x == c.x
                            && ((a.y < b.y && b.y <= c.y) || (a.y > b.y && b.y >= c.y)))
                });
                if a == b || cont {
                    continue;
                }
                let ends = [from_p.take(), terms[1].filter(|_| next.is_none())];
                add_fp(
                    &mut occ,
                    owner,
                    Bounds::between(a, b),
                    Paint::segment(a, b, ends),
                )?;
                a = b;
            }
        }
        for r in w.label_rects().into_iter().flatten() {
            add_fp(&mut occ, owner, Bounds::of(r), Paint::Box)?;
        }
        for (end, term) in terms.into_iter().enumerate() {
            let m = [w.spec.start_marker, w.spec.end_marker][end];
            if let Some(b) = marker_fp(travel(w, end), m, term.map(|s| (&graph.nodes[s], nodes[s])))
            {
                let paint = term.map_or(Paint::Box, |s| Paint::Marker {
                    end: (s, end),
                    at: travel(w, end).at,
                });
                add_fp(&mut occ, owner, b, paint)?;
            }
        }
    }
    Bvh::build_with_work(occ, |it| it.bounds, work)
}

#[derive(Clone, Copy)]
struct OuterRail {
    side: usize,
    boundary: f64,
}

impl OuterRail {
    fn lane(self, count: usize) -> usize {
        if self.side == 0 { 0 } else { count - 1 }
    }

    fn place(
        self,
        axes: Axes,
        (mut rect, title): (Rect, Option<Point>),
    ) -> LayoutResult<(Rect, Option<Point>)> {
        let (orig, span) = if axes.start.axis() == Axis::Vertical {
            (&mut rect.x, &mut rect.width)
        } else {
            (&mut rect.y, &mut rect.height)
        };
        if self.side == 0 {
            *span = finite((*orig - self.boundary) + *span)?;
            *orig = self.boundary;
        } else {
            *span = finite(self.boundary - *orig)?;
        }
        let at = match title {
            Some(at) => {
                Some(axes.physical(finite(cross(axes.start, rect.center()))?, axes.along(at)))
            }
            None => None,
        };
        Ok((rect, at))
    }
}

struct Proposal {
    id: usize,
    slots: [usize; 2],
    contacts: [Contact; 2],
    points: Vec<crate::RoutePoint>,
    label: Option<Point>,
    ink: [Option<Bounds>; 3],
    crossings: usize,
    outer: Option<OuterRail>,
    side_margins: [Option<(usize, usize, f64)>; 2],
}

impl Proposal {
    fn footprints(&self) -> impl Iterator<Item = (Bounds, Paint)> + '_ {
        let len = self.points.len();
        self.points
            .windows(2)
            .enumerate()
            .map(move |(i, leg)| {
                let [a, b] = [point(leg[0]), point(leg[1])];
                let ends = [
                    (i == 0).then_some(self.slots[0]),
                    (i + 2 == len).then_some(self.slots[1]),
                ];
                (Bounds::between(a, b), Paint::segment(a, b, ends))
            })
            .chain(
                self.ink
                    .into_iter()
                    .enumerate()
                    .filter_map(move |(end, b)| {
                        let p = if end < 2 {
                            Paint::Marker {
                                end: (self.slots[end], end),
                                at: self.contacts[end].at,
                            }
                        } else {
                            Paint::Box
                        };
                        b.map(|b| (b, p))
                    }),
            )
    }

    fn apply(self, wire: &mut Wire) {
        wire.contacts = self.contacts.map(Some);
        let r = wire.route.as_mut().expect("resolved lane route");
        r.ports = (self.contacts[0].side, self.contacts[1].side);
        r.points = self.points;
        r.label_center = self.label;
        r.corridor_clearance = 0.0;
        r.shared_bus = false;
    }

    fn length(&self) -> f64 {
        self.points
            .windows(2)
            .map(|l| (l[1].x - l[0].x).abs() + (l[1].y - l[0].y).abs())
            .sum()
    }
}

pub(super) struct Handoffs {
    pub(super) accepted: Vec<bool>,
    pub(super) used_margins: Vec<[f64; 2]>,
    outside: [Option<f64>; 2],
}

impl Handoffs {
    pub(super) fn reserve_rails(&self, lanes: &mut Lanes<'_>) -> LayoutResult<()> {
        for (side, boundary) in self.outside.into_iter().enumerate() {
            let Some(boundary) = boundary else { continue };
            let rail = OuterRail { side, boundary };
            let lane = rail.lane(lanes.rects.len());
            lanes.rects[lane] = rail.place(lanes.axes, lanes.rects[lane])?;
        }
        Ok(())
    }
}

struct Scene<'a> {
    graph: &'a Graph,
    nodes: &'a [Rect],
    spacing: &'a Spacing,
    occupied: Bvh<Occupied>,
    live_owners: Vec<bool>,
    live_fp: Vec<Occupied>,
}

struct ApronState<'a> {
    needed: &'a mut [[f64; 2]],
    current: &'a [[f64; 2]],
    side_used: &'a [[usize; 2]],
}

struct BestApron {
    key: (usize, usize, usize),
    proposal: Proposal,
    side: usize,
    end_pos: f64,
}

impl Scene<'_> {
    fn record_live(&mut self, p: &Proposal, work: &mut Work<'_>) -> LayoutResult<()> {
        for (b, paint) in p.footprints() {
            work.visit(1)?;
            add_fp(&mut self.live_fp, Owner::Wire(p.id), b, paint)?;
        }
        self.live_owners[p.id] = true;
        Ok(())
    }

    fn route_clearance(
        &self,
        (ink, paint): (Bounds, Paint),
        terminals: &[usize],
        ignore: impl Fn(Owner) -> bool,
        allow_crossings: bool,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<usize>> {
        let gap = self.spacing.edge;
        let ignored = |o| {
            ignore(o)
                || matches!(o, Owner::Wire(id) if self.live_owners.get(id).copied().unwrap_or(false))
        };
        let Some(mut crossings) = check_bvh(
            &self.occupied,
            (ink, paint),
            gap,
            terminals,
            ignored,
            allow_crossings,
            work,
        )?
        else {
            return Ok(None);
        };
        let guarded = inflate(ink, gap);
        for it in &self.live_fp {
            work.visit(1)?;
            if !guarded.overlaps(it.bounds) || ignore(it.owner) {
                continue;
            }
            let c = if allow_crossings {
                wire_clearance((ink, paint), it, gap)
            } else {
                (!ink.overlaps(it.bounds)).then_some(0)
            };
            let Some(c) = c else { return Ok(None) };
            crossings = crossings.saturating_add(c);
        }
        Ok(Some(crossings))
    }

    fn contact(&self, wire: &Wire, end: usize, slot: usize, side: Side) -> Option<Contact> {
        let old = travel(wire, end);
        if side == old.side {
            return Some(old);
        }
        if named(wire.ends[end].port()).is_some() {
            return None;
        }
        let rect = self.nodes[slot];
        let at = if side.axis() == Axis::Horizontal {
            self.graph.nodes[slot]
                .anchor_y
                .map_or(rect.center().y, |y| rect.y + y)
        } else {
            rect.center().x
        };
        Some(Contact {
            at: face(rect, side, at),
            side,
        })
    }

    fn label(
        &self,
        id: usize,
        size: Size,
        points: &[Point],
        guards: [f64; 2],
        prefer_cross: Option<Axis>,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Point>> {
        let (mut best, mut best_key) = (None, (false, 0.0_f64));
        for (i, leg) in points.windows(2).enumerate() {
            let [a, b] = [leg[0], leg[1]];
            let horiz = a.y == b.y;
            let leg_axis = if horiz {
                Axis::Horizontal
            } else {
                Axis::Vertical
            };
            let dist = if horiz {
                (b.x - a.x).abs()
            } else {
                (b.y - a.y).abs()
            };
            let before = if i == 0 { guards[0] } else { 0.0 } + self.spacing.edge;
            let after = if i + 2 == points.len() {
                guards[1]
            } else {
                0.0
            } + self.spacing.edge;
            let room = dist - before - after;
            let preferred = prefer_cross == Some(leg_axis);
            if room <= if horiz { size.width } else { size.height } || (preferred, room) <= best_key
            {
                continue;
            }
            let mut at = Point {
                x: a.x.midpoint(b.x),
                y: a.y.midpoint(b.y),
            };
            if horiz {
                at.x += (b.x - a.x).signum() * (before - after) * 0.5;
            } else {
                at.y += (b.y - a.y).signum() * (before - after) * 0.5;
            }
            if self
                .route_clearance(
                    (Bounds::centered(at, size), Paint::Box),
                    &[],
                    |o| o == Owner::Wire(id),
                    false,
                    work,
                )?
                .is_some()
            {
                (best, best_key) = (Some(at), (preferred, room));
            }
        }
        Ok(best)
    }

    fn propose(
        &self,
        id: usize,
        wire: &Wire,
        (slots, rects): ([usize; 2], [Rect; 2]),
        (contacts, corners): ([Contact; 2], &[Point]),
        prefer_label_axis: Option<Axis>,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Proposal>> {
        let [source, target] = contacts;
        let mut raw = [target.at; 6];
        raw[0] = source.at;
        raw[1..1 + corners.len()].copy_from_slice(corners);
        let points = &raw[..corners.len() + 2];
        let metrics = [wire.spec.start_marker, wire.spec.end_marker];
        let runways = wire.spec.marker_runways();
        let (mut guards, mut ink) = ([0.0; 2], [None; 3]);
        for (end, next) in [points[1], points[points.len() - 2]]
            .into_iter()
            .enumerate()
        {
            let (c, req, slot) = (
                contacts[end],
                runway(runways[end], self.spacing)?,
                slots[end],
            );
            if !fits_runway(c, next, req) {
                return Ok(None);
            }
            if let Some(fp) =
                marker_fp(c, metrics[end], Some((&self.graph.nodes[slot], rects[end])))
            {
                let ignore = |o| o == Owner::Wire(id) || o == Owner::Body(slot);
                let paint = Paint::Marker {
                    end: (slot, end),
                    at: c.at,
                };
                if self
                    .route_clearance((fp, paint), &slots, ignore, true, work)?
                    .is_none()
                {
                    return Ok(None);
                }
                ink[end] = Some(fp);
            }
            guards[end] = req;
        }
        let mut crossings = 0_usize;
        for (i, leg) in points.windows(2).enumerate() {
            let [a, b] = [leg[0], leg[1]];
            let bounds = Bounds::between(a, b);
            if a == b || bounds.has_area() {
                return Ok(None);
            }
            let ends = [
                (i == 0).then_some(slots[0]),
                (i + 2 == points.len()).then_some(slots[1]),
            ];
            let Some(c) = self.route_clearance(
                (bounds, Paint::segment(a, b, ends)),
                &slots,
                |o| o == Owner::Wire(id),
                true,
                work,
            )?
            else {
                return Ok(None);
            };
            crossings = crossings.saturating_add(c);
        }
        let mut label = None;
        if let Some(sz) = wire.spec.label {
            let Some(at) = self.label(id, sz, points, guards, prefer_label_axis, work)? else {
                return Ok(None);
            };
            let b = Bounds::centered(at, sz);
            if ink.iter().flatten().any(|&m| b.overlaps(m)) {
                return Ok(None);
            }
            ink[2] = Some(b);
            label = Some(at);
        }
        work.charge(points.len())?;
        let mut knots = reserved(points.len())?;
        knots.push(crate::RoutePoint::new(
            source.at.x,
            source.at.y,
            source.side.axis(),
        ));
        for leg in points.windows(2) {
            let [a, b] = [leg[0], leg[1]];
            let axis = if a.x == b.x {
                Axis::Vertical
            } else {
                Axis::Horizontal
            };
            knots.push(crate::RoutePoint::new(b.x, b.y, axis));
        }
        Ok(Some(Proposal {
            id,
            slots,
            contacts,
            points: knots,
            label,
            ink,
            crossings,
            outer: None,
            side_margins: [None; 2],
        }))
    }

    /// Connect non-adjacent lanes (`|from - to| > 1`) via end-wall aprons (`axes.start`/`axes.finish`).
    /// Prefers direct end-face exits (0 extra cross-axis width, 0 foreign-lane crossings).
    fn apron(
        &self,
        (id, wire): (usize, &Wire),
        slots: [usize; 2],
        (lanes, options): (&Lanes<'_>, &Options),
        tracks: &mut [Option<f64>; 2],
        state: ApronState<'_>,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Proposal>> {
        let ApronState {
            needed: needed_margins,
            current: current_margins,
            side_used,
        } = state;
        let axes = lanes.axes;
        let rects = slots.map(|s| self.nodes[s]);
        let shells = slots.map(|s| lanes.rects[lanes.owners[s]].0);
        let spacing = self.spacing.edge.max(1.0);
        let half_cap = wire
            .spec
            .label
            .map_or(0.0, |sz| depth(axes.start, sz) * 0.5);
        let runways = wire.spec.marker_runways();
        let lead = runway(runways[0].max(runways[1]), self.spacing)?;
        let mut best: Option<BestApron> = None;
        let mut direct_clear = [[false; 2]; 2];
        for (retry, (i, side)) in [false, true].into_iter().flat_map(|r| {
            [axes.start, axes.finish]
                .into_iter()
                .enumerate()
                .map(move |s| (r, s))
        }) {
            if retry && i == 0 && best.as_ref().is_some_and(|b| b.key.0 == 0) {
                break;
            }
            let sign = if matches!(side, Side::Top | Side::Left) {
                -1.0
            } else {
                1.0
            };
            let wall = axes.along(face(shells[0], side, 0.0));
            let base = finite(wall + sign * (spacing + half_cap).max(lead + 1.0))?;
            let rail = match tracks[i] {
                Some(prev) => {
                    let s = finite(prev + sign * (spacing + half_cap))?;
                    if sign < 0.0 { s.min(base) } else { s.max(base) }
                }
                None => base,
            };
            if !retry {
                for end in 0..2 {
                    if let Some(c) = self.contact(wire, end, slots[end], side) {
                        let b = Bounds::between(c.at, axes.physical(cross(axes.start, c.at), rail));
                        if !b.has_area()
                            && clear_bvh(
                                &self.occupied,
                                b,
                                |it| {
                                    matches!(it.owner, Owner::Wire(_))
                                        || it.owner == Owner::Body(slots[end])
                                },
                                work,
                            )?
                        {
                            direct_clear[i][end] = true;
                        }
                    }
                }
            }
            let gates = |end: usize| {
                let (slot, owner) = (slots[end], lanes.owners[slots[end]]);
                let sides = [side, axes.cross[0], axes.cross[1]];
                let marker = [wire.spec.start_marker, wire.spec.end_marker][end];
                std::array::from_fn::<_, 9, _>(|gate| {
                    let (face_side, alt, far) = (sides[gate % 3], gate >= 3, gate >= 6);
                    let mut contact = self.contact(wire, end, slot, face_side)?;
                    if alt {
                        if !retry {
                            return None;
                        }
                        let (rect, span) = movable_span(
                            wire.ends[end],
                            face_side,
                            marker,
                            self.nodes,
                            &lanes.rects,
                            self.graph,
                            options,
                        )?;
                        if span <= 0.0 {
                            return None;
                        }
                        let dir = if face_side == side {
                            if owner < lanes.owners[slots[1 - end]] {
                                1.0
                            } else {
                                -1.0
                            }
                        } else {
                            sign
                        };
                        let step = if face_side == side && far {
                            span * 0.5
                        } else {
                            (span * 0.5).min(self.spacing.port_pitch)
                        };
                        let at = cross(face_side, rect.center()) + dir * step;
                        contact.at = face(rect, face_side, at);
                    }
                    let (across_at, elbow, side_req) = if face_side == side {
                        (cross(axes.start, contact.at), None, None)
                    } else {
                        let s_idx = usize::from(face_side == axes.cross[1]);
                        let w = cross(axes.start, face(shells[end], face_side, 0.0));
                        let inset = spacing * if far { 1.02 } else { 0.5 };
                        let at = w + if s_idx == 0 { inset } else { -inset };
                        let req = apron_padding(runways[end], inset, self.spacing).ok()?;
                        (
                            at,
                            Some(axes.physical(at, axes.along(contact.at))),
                            Some((owner, s_idx, req)),
                        )
                    };
                    Some((contact, axes.physical(across_at, rail), elbow, side_req))
                })
            };
            let [sources, targets] = [gates(0), gates(1)];
            for (si, (source, a, first, s_req)) in sources
                .into_iter()
                .enumerate()
                .filter_map(|(k, g)| Some((k, g?)))
            {
                for (ti, (target, b, last, t_req)) in targets
                    .into_iter()
                    .enumerate()
                    .filter_map(|(k, g)| Some((k, g?)))
                {
                    if (retry && si < 3 && ti < 3) || a == b {
                        continue;
                    }
                    work.visit(1)?;
                    let mut corners = [a, b, b, b];
                    let mut count = 2;
                    if let Some(f) = first {
                        corners = [f, a, b, b];
                        count += 1;
                    }
                    if let Some(l) = last {
                        corners[count] = l;
                        count += 1;
                    }
                    let Some(mut cand) = self.propose(
                        id,
                        wire,
                        (slots, rects),
                        ([source, target], &corners[..count]),
                        Some(axes.cross[0].axis()),
                        work,
                    )?
                    else {
                        continue;
                    };
                    cand.side_margins = [s_req, t_req];
                    let side_count = usize::from(s_req.is_some()) + usize::from(t_req.is_some());
                    let inner_count = usize::from(si >= 6 && s_req.is_some())
                        + usize::from(ti >= 6 && t_req.is_some());
                    let key = (side_count, inner_count, cand.crossings);
                    if best.as_ref().is_none_or(|prev| {
                        key.cmp(&prev.key)
                            .then_with(|| cand.length().total_cmp(&prev.proposal.length()))
                            .is_lt()
                    }) {
                        best = Some(BestApron {
                            key,
                            proposal: cand,
                            side: i,
                            end_pos: finite(rail + sign * half_cap)?,
                        });
                    }
                }
            }
        }
        if let Some(best) = best {
            tracks[best.side] = Some(best.end_pos);
            return Ok(Some(best.proposal));
        }
        let [from, to] = slots.map(|s| lanes.owners[s]);
        let pref_side = |owner: usize, peer: usize| {
            if owner == 0 {
                0
            } else if owner + 1 == lanes.rects.len() {
                1
            } else {
                usize::from(owner < peer)
            }
        };
        let apron_req = |ai: usize| {
            let (mut cost, mut maxed) = (0usize, true);
            for e in 0..2 {
                if !direct_clear[ai][e] {
                    let (o, p) = ([from, to][e], [to, from][e]);
                    let pref = pref_side(o, p);
                    let used = side_used[o][pref];
                    cost += 1 + used;
                    let inset = spacing * if used > 0 { 1.02 } else { 0.5 };
                    let have = current_margins
                        .get(o)
                        .map_or(0.0, |m| m[pref])
                        .max(needed_margins[o][pref]);
                    if apron_padding(runways[e], inset, self.spacing).is_ok_and(|req| req > have) {
                        maxed = false;
                    }
                }
            }
            (maxed, cost)
        };
        let chosen_apron = usize::from(apron_req(1) < apron_req(0));
        for end in 0..2 {
            if direct_clear[chosen_apron][end] {
                continue;
            }
            let (owner, peer) = ([from, to][end], [to, from][end]);
            let pref = pref_side(owner, peer);
            let inset = spacing
                * if side_used[owner][pref] > 0 {
                    1.02
                } else {
                    0.5
                };
            let req = apron_padding(runways[end], inset, self.spacing)?;
            if named(wire.ends[end].port()).is_none_or(|h| h == axes.cross[pref]) {
                needed_margins[owner][pref] = needed_margins[owner][pref].max(req);
            }
        }
        Ok(None)
    }

    fn handoff(
        &self,
        id: usize,
        wire: &Wire,
        slots: [usize; 2],
        (lanes, allow_outer): (&Lanes<'_>, bool),
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Proposal>> {
        let [a, b] = slots.map(|s| self.nodes[s].center());
        let [from, to] = slots.map(|s| lanes.owners[s]);
        let across_s = lanes.axes.cross[usize::from(from < to)];
        let flow = match (
            lanes.axes.along(a) < lanes.axes.along(b),
            lanes.axes.start.axis(),
        ) {
            (true, Axis::Vertical) => Side::Bottom,
            (true, Axis::Horizontal) => Side::Right,
            (false, Axis::Vertical) => Side::Top,
            (false, Axis::Horizontal) => Side::Left,
        };
        let mut best: Option<Proposal> = None;
        for (leave, enter) in [
            (across_s, routes::opposite(flow)),
            (flow, routes::opposite(across_s)),
        ] {
            let [Some(source), Some(target)] = [
                self.contact(wire, 0, slots[0], leave),
                self.contact(wire, 1, slots[1], enter),
            ] else {
                continue;
            };
            let turn = if leave.axis() == Axis::Horizontal {
                Point {
                    x: target.at.x,
                    y: source.at.y,
                }
            } else {
                Point {
                    x: source.at.x,
                    y: target.at.y,
                }
            };
            if let Some(cand) = self.propose(
                id,
                wire,
                (slots, slots.map(|s| self.nodes[s])),
                ([source, target], &[turn]),
                None,
                work,
            )? {
                if cand.crossings == 0 {
                    return Ok(Some(cand));
                }
                if best.as_ref().is_none_or(|o| cand.crossings < o.crossings) {
                    best = Some(cand);
                }
            }
        }
        if best.is_some() {
            return Ok(best);
        }
        if let Some(b) = self.bypass(id, wire, slots, (lanes, false), work)? {
            return Ok(Some(b));
        }
        if allow_outer {
            return self.bypass(id, wire, slots, (lanes, true), work);
        }
        Ok(None)
    }

    fn bypass(
        &self,
        id: usize,
        wire: &Wire,
        slots: [usize; 2],
        (lanes, outside): (&Lanes<'_>, bool),
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Proposal>> {
        let axes = lanes.axes;
        let rects = slots.map(|s| self.nodes[s]);
        let owners = slots.map(|s| lanes.owners[s]);
        let end_spans = rects.map(|r| axes.cross.map(|s| cross(axes.start, face(r, s, 0.0))));
        let inset = self.spacing.edge.max(1.0) * 0.5;
        let runways = wire.spec.marker_runways();
        let mut best: Option<((usize, usize), Proposal)> = None;
        for lane in owners {
            for (i, (side, inward)) in [(axes.cross[0], 1.0), (axes.cross[1], -1.0)]
                .into_iter()
                .enumerate()
            {
                work.visit(1)?;
                let boundary = cross(axes.start, face(lanes.rects[lane].0, side, 0.0));
                let (rail, outer) = if outside {
                    if lane != if i == 0 { 0 } else { lanes.rects.len() - 1 } {
                        continue;
                    }
                    let mut reach = inward * boundary;
                    for (end, span) in end_spans.iter().enumerate() {
                        reach = reach.min(inward * span[i] - runway(runways[end], self.spacing)?);
                    }
                    let rail = inward * (reach - inset);
                    let b = rail - inward * inset;
                    if !b.is_finite() {
                        continue;
                    }
                    (
                        rail,
                        Some(OuterRail {
                            side: i,
                            boundary: b,
                        }),
                    )
                } else {
                    (boundary + inward * inset, None)
                };
                let [Some(s_side), Some(t_side)] = end_spans.map(|[lo, hi]| {
                    if rail < lo {
                        Some(axes.cross[0])
                    } else if rail > hi {
                        Some(axes.cross[1])
                    } else {
                        None
                    }
                }) else {
                    continue;
                };
                let [Some(source), Some(target)] = [
                    self.contact(wire, 0, slots[0], s_side),
                    self.contact(wire, 1, slots[1], t_side),
                ] else {
                    continue;
                };
                let contacts = [source, target];
                let corners = contacts.map(|c| axes.physical(rail, axes.along(c.at)));
                let Some(mut cand) =
                    self.propose(id, wire, (slots, rects), (contacts, &corners), None, work)?
                else {
                    continue;
                };
                cand.outer = outer;
                let shared = self.shared_contacts(id, slots, contacts, work)?;
                let score = (shared.saturating_add(cand.crossings), cand.crossings);
                if best.as_ref().is_none_or(|(os, op)| {
                    score
                        .cmp(os)
                        .then_with(|| cand.length().total_cmp(&op.length()))
                        .is_lt()
                }) {
                    best = Some((score, cand));
                }
            }
        }
        Ok(best.map(|(_, c)| c))
    }

    fn shared_contacts(
        &self,
        id: usize,
        slots: [usize; 2],
        contacts: [Contact; 2],
        work: &mut Work<'_>,
    ) -> LayoutResult<usize> {
        let mut shared = 0_usize;
        for (end, c) in contacts.into_iter().enumerate() {
            let at = Bounds::between(c.at, c.at);
            let _ = self.occupied.visit::<LayoutError>(|e| {
                work.visit(1)?;
                Ok(match e {
                    BvhEntry::Node(n) => ControlFlow::Continue(at.overlaps(n)),
                    BvhEntry::Item(it) => {
                        if it.owner != Owner::Wire(id)
                            && !matches!(it.owner, Owner::Wire(w) if self.live_owners.get(w).copied().unwrap_or(false))
                            && let Paint::Shaft(s) = it.paint
                            && s.leaves_marker(it.bounds, (slots[end], end), c.at)
                        {
                            shared = shared.saturating_add(1);
                        }
                        ControlFlow::<(), bool>::Continue(true)
                    }
                })
            })?;
        }
        Ok(shared)
    }

    fn feedback(
        &self,
        id: usize,
        wire: &Wire,
        slots: [usize; 2],
        lanes: &Lanes<'_>,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Proposal>> {
        let axes = lanes.axes;
        let shell = lanes.rects[lanes.owners[slots[0]]].0;
        for (side, inset) in lanes.feedback.rails[id].into_iter().flatten() {
            let [Some(source), Some(target)] = [
                self.contact(wire, 0, slots[0], side),
                self.contact(wire, 1, slots[1], side),
            ] else {
                continue;
            };
            let border = cross(axes.start, face(shell, side, 0.0));
            let track = border + if side == axes.cross[0] { inset } else { -inset };
            let corners = [source, target].map(|c| axes.physical(track, axes.along(c.at)));
            if let Some(cand) = self.propose(
                id,
                wire,
                (slots, slots.map(|s| self.nodes[s])),
                ([source, target], &corners),
                None,
                work,
            )? {
                return Ok(Some(cand));
            }
        }
        Ok(None)
    }
}

pub(super) fn improve(
    ctx: &Pass<'_>,
    graph: &Graph,
    nodes: &[Rect],
    lanes: &mut Lanes<'_>,
    frames: &[Option<Rc<Frame>>],
    (wires, deferred, current_margins, allow_outer): (&mut [Wire], &[bool], &[[f64; 2]], bool),
    work: &mut Work<'_>,
) -> LayoutResult<Handoffs> {
    let mut used_margins = filled(lanes.rects.len(), [0.0_f64; 2])?;
    let mut cands = Vec::new();
    for (id, w) in wires.iter().enumerate() {
        work.visit(1)?;
        if let Some(slots) = items(w, graph) {
            let [a, b] = slots.map(|s| lanes.owners[s]);
            if a != b || lanes.feedback.rails[id][0].is_some() {
                push(&mut cands, (id, slots, a == b))?;
            }
        }
    }
    if cands.is_empty() {
        return Ok(Handoffs {
            accepted: Vec::new(),
            used_margins,
            outside: [None; 2],
        });
    }
    if !deferred.is_empty() {
        work.charge_sort(cands.len())?;
        cands.sort_unstable_by_key(|&(id, _, _)| (!deferred[id], id));
    }
    work.charge(wires.len())?;
    let mut scene = Scene {
        graph,
        nodes,
        spacing: &ctx.options.spacing,
        occupied: build_occupied(ctx, graph, nodes, lanes, frames, (wires, deferred), work)?,
        live_owners: filled(wires.len(), false)?,
        live_fp: Vec::new(),
    };
    let mut apron_tracks = [None; 2];
    let mut side_used = filled(lanes.rects.len(), [0usize; 2])?;
    for &(id, slots, _) in &cands {
        let [from, to] = slots.map(|s| lanes.owners[s]);
        if from.abs_diff(to) > 1
            && let Some(prop) = scene.apron(
                (id, &wires[id]),
                slots,
                (lanes, ctx.options),
                &mut apron_tracks,
                ApronState {
                    needed: &mut used_margins,
                    current: current_margins,
                    side_used: &side_used,
                },
                work,
            )?
        {
            for (lane, side_i, req) in prop.side_margins.into_iter().flatten() {
                used_margins[lane][side_i] = used_margins[lane][side_i].max(req);
                side_used[lane][side_i] += 1;
            }
            scene.record_live(&prop, work)?;
            prop.apply(&mut wires[id]);
        }
    }
    let (mut proposals, mut bounds) = (reserved(cands.len())?, Vec::new());
    for (id, slots, feedback) in cands {
        work.visit(1)?;
        if scene.live_owners[id] {
            continue;
        }
        let [from, to] = slots.map(|s| lanes.owners[s]);
        let prop = if feedback {
            scene.feedback(id, &wires[id], slots, lanes, work)?
        } else if from.abs_diff(to) == 1 {
            scene.handoff(id, &wires[id], slots, (lanes, allow_outer), work)?
        } else {
            None
        };
        if let Some(prop) = prop {
            for (b, s) in prop.footprints() {
                work.visit(1)?;
                add_fp(&mut bounds, Owner::Wire(id), b, s)?;
            }
            proposals.push(prop);
        }
    }
    let index = Bvh::build_with_work(bounds, |it| it.bounds, work)?;
    let mut accepted = std::mem::take(&mut scene.live_owners);
    let (mut outside, mut outer_titles) = ([None; 2], [None; 2]);
    'proposals: for prop in proposals {
        for fp in prop.footprints() {
            if check_bvh(
                &index,
                fp,
                scene.spacing.edge,
                &[],
                |o| matches!(o, Owner::Wire(id) if !accepted[id]),
                true,
                work,
            )?
            .is_none()
            {
                continue 'proposals;
            }
        }
        let id = prop.id;
        let wider = prop.outer.filter(|r| {
            outside[r.side].is_none_or(|b| {
                if r.side == 0 {
                    r.boundary < b
                } else {
                    r.boundary > b
                }
            })
        });
        let (mut titles, mut placement) = (outer_titles, None);
        if let Some(rail) = wider {
            let lane = rail.lane(lanes.rects.len());
            let group = ctx.graph.lane_order[lane];
            if let Some(sz) = ctx.graph.groups[group.0 as usize].title
                && let (_, Some(center)) = rail.place(lanes.axes, lanes.rects[lane])?
            {
                let title = Bounds::centered(center, sz);
                work.visit(scene.live_fp.len())?;
                if !title.finite()
                    || scene.live_fp.iter().any(|p| title.overlaps(p.bounds))
                    || titles[1 - rail.side].is_some_and(|o| title.overlaps(o))
                    || !clear_bvh(
                        &scene.occupied,
                        title,
                        |it| match it.owner {
                            Owner::Header => matches!(it.paint, Paint::LaneHeader(i) if i == lane),
                            Owner::Wire(w) => w == id || accepted[w],
                            Owner::Body(_) => false,
                        },
                        work,
                    )?
                    || !clear_bvh(
                        &index,
                        title,
                        |it| matches!(it.owner, Owner::Wire(w) if !accepted[w]),
                        work,
                    )?
                {
                    continue;
                }
                titles[rail.side] = Some(title);
                placement = Some((lane, center));
            }
        }
        if titles.iter().any(Option::is_some) {
            for (ink, _) in prop.footprints() {
                work.visit(1)?;
                if titles.iter().flatten().any(|t| ink.overlaps(*t)) {
                    continue 'proposals;
                }
            }
        }
        if let Some(rail) = wider {
            outside[rail.side] = Some(rail.boundary);
            outer_titles = titles;
        }
        if let Some((lane, center)) = placement {
            lanes.rects[lane].1 = Some(center);
        }
        accepted[id] = true;
        prop.apply(&mut wires[id]);
    }
    Ok(Handoffs {
        accepted,
        used_margins,
        outside,
    })
}
