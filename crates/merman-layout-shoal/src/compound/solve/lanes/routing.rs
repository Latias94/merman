//! Route simple handoffs and same-lane returns against the occupied drawing.

use super::*;
use crate::flat::lanes::LanePlacement;
use crate::geom::{Bounds, Bvh, BvhEntry};
use crate::{MIN_MARKER_LEAD, MarkerMetrics, Spacing};
use std::ops::ControlFlow;

mod align;
pub(super) use align::align;

pub(super) struct Lanes<'a> {
    pub(super) axes: Axes,
    pub(super) owners: &'a [usize],
    pub(super) rects: Vec<(Rect, Option<Point>)>,
    pub(super) feedback: &'a LaneReservations,
}

pub(super) struct LaneReservations {
    rails: Vec<[Option<(Side, f64)>; 2]>,
    padding: Vec<[f64; 4]>,
    depth_padding: [f64; 2],
}

impl Lanes<'_> {
    fn content(&self, lane: usize) -> Bounds {
        let mut padding = self.feedback.padding[lane];
        padding[self.axes.start as usize] = self.feedback.depth_padding[0];
        padding[self.axes.finish as usize] = self.feedback.depth_padding[1];
        let [top, right, bottom, left] = padding;
        let Bounds { x, y } = Bounds::of(self.rects[lane].0);
        Bounds {
            x: [x[0] + left, x[1] - right],
            y: [y[0] + top, y[1] - bottom],
        }
    }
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

pub(super) fn runway(distance: f64, spacing: &Spacing) -> LayoutResult<f64> {
    finite(distance.max(MIN_MARKER_LEAD) + spacing.edge * 0.5)
}

fn fits_runway(contact: Contact, next: Point, length: f64) -> bool {
    let limit = towards(contact.at, contact.side, length);
    cross(contact.side, next) == cross(contact.side, contact.at)
        && match contact.side {
            Side::Top => next.y < limit.y,
            Side::Right => next.x > limit.x,
            Side::Bottom => next.y > limit.y,
            Side::Left => next.x < limit.x,
        }
}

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
    let mut alternatives = Vec::new();
    let mut widened = false;
    let mut reversed = placement.reversed_edges().peekable();
    let mut occurrence = 0;
    for (id, wire) in wires.iter().enumerate() {
        work.visit(1)?;
        if !wire.flat() {
            continue;
        }
        let current = occurrence;
        occurrence += 1;
        if reversed.next_if_eq(&current).is_none() {
            continue;
        }
        let Some([a, b]) = items(wire, graph) else {
            continue;
        };
        let lane = owners[a];
        if lane != owners[b] {
            continue;
        }
        let [start, end] = wire.spec.marker_runways();
        let stem = runway(start.max(end), &options.spacing)?;
        let near = usize::from(placement.nearer_after(lane, [a, b]));
        let mut sides = [near, 1 - near].into_iter().filter(|&i| {
            wire.ends
                .iter()
                .all(|end| named(end.port()).is_none_or(|hint| hint == axes.cross[i]))
        });
        let Some(i) = sides.next() else { continue };
        let side = axes.cross[i];
        let at = &mut next_rail[lane][i];
        feedback[id][0] = Some((side, *at));
        let required = finite(*at + stem + pitch * 0.5)?;
        widened |= shells[lane].padding[side as usize] < required;
        shells[lane].reserve(side, required);
        *at = finite(*at + pitch)?;
        if let Some(alternate) = sides.next() {
            push(&mut alternatives, (id, lane, alternate, stem))?;
        }
    }
    for (id, lane, i, stem) in alternatives {
        work.visit(1)?;
        let at = &mut next_rail[lane][i];
        let side = axes.cross[i];
        if finite(*at + stem + pitch * 0.5)? <= shells[lane].padding[side as usize] {
            feedback[id][1] = Some((side, *at));
            *at = finite(*at + pitch)?;
        }
    }
    let mut padding = reserved(shells.len())?;
    let mut depth_padding = [0.0_f64; 2];
    for shell in shells {
        work.visit(1)?;
        padding.push(shell.padding);
        for (max, side) in depth_padding.iter_mut().zip([axes.start, axes.finish]) {
            *max = max.max(shell.padding[side as usize]);
        }
    }
    Ok((
        LaneReservations {
            rails: feedback,
            padding,
            depth_padding,
        },
        widened,
    ))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Owner {
    Body(usize),
    Header,
    Wire(usize),
}

struct Occupied {
    owner: Owner,
    bounds: Bounds,
    paint: Paint,
}

fn add(occupied: &mut Vec<Occupied>, owner: Owner, bounds: Bounds) -> LayoutResult<()> {
    add_footprint(occupied, owner, bounds, Paint::Box)
}

fn add_footprint(
    occupied: &mut Vec<Occupied>,
    owner: Owner,
    bounds: Bounds,
    paint: Paint,
) -> LayoutResult<()> {
    if !bounds.finite() {
        return Err(WorkError::ArithmeticOverflow.into());
    }
    push(
        occupied,
        Occupied {
            owner,
            bounds,
            paint,
        },
    )
}

fn clear(
    occupied: &Bvh<Occupied>,
    bounds: Bounds,
    mut ignore: impl FnMut(&Occupied) -> bool,
    work: &mut Work<'_>,
) -> LayoutResult<bool> {
    let visit = occupied.visit(|entry| -> LayoutResult<_> {
        work.visit(1)?;
        Ok(match entry {
            BvhEntry::Node(node) => ControlFlow::Continue(bounds.overlaps(node)),
            BvhEntry::Item(item) if bounds.overlaps(item.bounds) && !ignore(item) => {
                ControlFlow::Break(())
            }
            BvhEntry::Item(_) => ControlFlow::Continue(true),
        })
    })?;
    Ok(visit.is_continue())
}

fn inflate(Bounds { x, y }: Bounds, gap: f64) -> Bounds {
    Bounds {
        x: [x[0] - gap, x[1] + gap],
        y: [y[0] - gap, y[1] + gap],
    }
}

fn clear_ink(
    occupied: &Bvh<Occupied>,
    ink: Bounds,
    gap: f64,
    terminals: &[usize],
    ignore: impl Fn(Owner) -> bool,
    work: &mut Work<'_>,
) -> LayoutResult<bool> {
    inspect_ink(
        occupied,
        ink,
        gap,
        terminals,
        ignore,
        |item| !ink.overlaps(item.bounds),
        work,
    )
}

fn inspect_ink(
    occupied: &Bvh<Occupied>,
    ink: Bounds,
    gap: f64,
    terminals: &[usize],
    ignore: impl Fn(Owner) -> bool,
    mut clears_wire: impl FnMut(&Occupied) -> bool,
    work: &mut Work<'_>,
) -> LayoutResult<bool> {
    if !ink.finite() {
        return Ok(false);
    }
    let guarded = inflate(ink, gap);
    clear(
        occupied,
        guarded,
        |item| {
            if ignore(item.owner) {
                return true;
            }
            match item.owner {
                Owner::Body(slot) if terminals.contains(&slot) => {
                    !ink.overlaps_strictly(item.bounds)
                }
                Owner::Body(_) => !guarded.overlaps_strictly(item.bounds),
                Owner::Header => !ink.overlaps(item.bounds),
                Owner::Wire(_) => clears_wire(item),
            }
        },
        work,
    )
}

#[derive(Clone, Copy)]
struct Shaft {
    axis: Axis,
    // The low and high ends can share only the same start or the same finish node.
    ends: [Option<(usize, usize)>; 2],
}

#[derive(Clone, Copy)]
enum Paint {
    Box,
    LaneHeader(usize),
    Shaft(Shaft),
    Marker { end: (usize, usize), at: Point },
}

impl Paint {
    fn segment(a: Point, b: Point, nodes: [Option<usize>; 2]) -> Self {
        Shaft::between(a, b, nodes).map_or(Self::Box, Self::Shaft)
    }
}

impl Shaft {
    fn between(a: Point, b: Point, nodes: [Option<usize>; 2]) -> Option<Self> {
        let (axis, forward) = if a.y == b.y && a.x != b.x {
            (Axis::Horizontal, a.x < b.x)
        } else if a.x == b.x && a.y != b.y {
            (Axis::Vertical, a.y < b.y)
        } else {
            return None;
        };
        let mut ends = [
            nodes[0].map(|slot| (slot, 0)),
            nodes[1].map(|slot| (slot, 1)),
        ];
        if !forward {
            ends.swap(0, 1);
        }
        Some(Self { axis, ends })
    }

    fn coordinates(self, bounds: Bounds) -> ([f64; 2], f64) {
        match self.axis {
            Axis::Horizontal => (bounds.x, bounds.y[0]),
            Axis::Vertical => (bounds.y, bounds.x[0]),
        }
    }

    fn parallel_clear(self, bounds: Bounds, other: Self, occupied: Bounds, gap: f64) -> bool {
        let ([lo, hi], line) = self.coordinates(bounds);
        let ([a, b], other_line) = other.coordinates(occupied);
        if line != other_line {
            return (line - other_line).abs() >= gap || hi <= a || b <= lo;
        }
        hi < a
            || b < lo
            || [(lo, a), (hi, b)]
                .into_iter()
                .enumerate()
                .any(|(i, (x, y))| {
                    x == y && self.ends[i].is_some() && self.ends[i] == other.ends[i]
                })
    }

    fn leaves_marker(self, bounds: Bounds, end: (usize, usize), at: Point) -> bool {
        let ([lo, hi], line) = self.coordinates(bounds);
        let (parallel, perpendicular) = match self.axis {
            Axis::Horizontal => (at.x, at.y),
            Axis::Vertical => (at.y, at.x),
        };
        line == perpendicular
            && ((parallel == lo && self.ends[0] == Some(end))
                || (parallel == hi && self.ends[1] == Some(end)))
    }
}

fn clear_handoff(
    occupied: &Bvh<Occupied>,
    (ink, paint): (Bounds, Paint),
    gap: f64,
    terminals: &[usize],
    ignore: impl Fn(Owner) -> bool,
    work: &mut Work<'_>,
) -> LayoutResult<Option<usize>> {
    let mut crossings = 0_usize;
    let clear = inspect_ink(
        occupied,
        ink,
        gap,
        terminals,
        ignore,
        |item| match (paint, item.paint) {
            (Paint::Shaft(shaft), Paint::Shaft(other)) if shaft.axis == other.axis => {
                shaft.parallel_clear(ink, other, item.bounds, gap * 0.5)
            }
            (Paint::Shaft(_), Paint::Shaft(_)) if ink.overlaps_strictly(item.bounds) => {
                crossings = crossings.saturating_add(1);
                true
            }
            (Paint::Shaft(shaft), Paint::Marker { end, at }) => {
                !ink.overlaps(item.bounds) || shaft.leaves_marker(ink, end, at)
            }
            (Paint::Marker { end, at }, Paint::Shaft(shaft)) => {
                !ink.overlaps(item.bounds) || shaft.leaves_marker(item.bounds, end, at)
            }
            (
                Paint::Marker { end, at },
                Paint::Marker {
                    end: other,
                    at: peer,
                },
            ) => !ink.overlaps(item.bounds) || (end == other && at == peer && ink == item.bounds),
            _ => !ink.overlaps(item.bounds),
        },
        work,
    )?;
    Ok(clear.then_some(crossings))
}

fn marker(
    contact: Contact,
    metrics: MarkerMetrics,
    item: Option<(&NodeSpec, Rect)>,
) -> Option<Bounds> {
    if metrics.width <= 0.0 || metrics.length <= 0.0 {
        return None;
    }
    let at = item.map_or(contact.at, |(node, rect)| {
        let side = contact.side;
        let offset = cross(side, contact.at) - cross(side, rect.center());
        let inset = node.contour.inset_at(node.size, side, offset);
        towards(contact.at, routes::opposite(side), inset)
    });
    Bounds::marker_footprint(at, contact.side, metrics)
}

fn terminal_marker(graph: &Graph, nodes: &[Rect], wire: &Wire, end: usize) -> Option<Bounds> {
    let metrics = [wire.spec.start_marker, wire.spec.end_marker][end];
    let item = wire.ends[end].node().map(|id| {
        let slot = id.0 as usize;
        (&graph.nodes[slot], nodes[slot])
    });
    marker(travel(wire, end), metrics, item)
}

fn continues_axis(a: Point, b: Point, c: Point) -> bool {
    (a.y == b.y && b.y == c.y && ((a.x < b.x && b.x <= c.x) || (a.x > b.x && b.x >= c.x)))
        || (a.x == b.x && b.x == c.x && ((a.y < b.y && b.y <= c.y) || (a.y > b.y && b.y >= c.y)))
}

fn occupied(
    ctx: &Pass<'_>,
    graph: &Graph,
    nodes: &[Rect],
    lanes: &Lanes<'_>,
    frames: &[Option<Frame>],
    (wires, deferred, outer_titles): (&[Wire], &[bool], &[Option<Bounds>; 2]),
    work: &mut Work<'_>,
) -> LayoutResult<Bvh<Occupied>> {
    let mut occupied = reserved(nodes.len())?;
    let root = &ctx.hierarchy.levels[ctx.graph.groups.len()];
    for (slot, (&rect, item)) in nodes.iter().zip(&root.items).enumerate() {
        work.visit(1)?;
        let bounds = Bounds::of(rect);
        if let Endpoint::Group(id) = item {
            let child = frames[id.0 as usize].as_ref().expect("solved lane group");
            if let (Some(title), Some(size)) = (&child.title, ctx.graph.groups[id.0 as usize].title)
            {
                let origin = Point {
                    x: rect.x,
                    y: rect.y,
                };
                add(
                    &mut occupied,
                    Owner::Header,
                    Bounds::centered(translated(title.center, origin), size),
                )?;
            }
        }
        if bounds.has_area() {
            add(&mut occupied, Owner::Body(slot), bounds)?;
        }
    }
    let &[first_title, last_title] = outer_titles;
    for (lane, (&id, &(_, title))) in ctx.graph.lane_order.iter().zip(&lanes.rects).enumerate() {
        work.visit(1)?;
        let moved = if lane == 0 {
            first_title
        } else if lane + 1 == lanes.rects.len() {
            last_title
        } else {
            None
        };
        let bounds = moved.or_else(|| {
            title
                .zip(ctx.graph.groups[id.0 as usize].title)
                .map(|(at, size)| Bounds::centered(at, size))
        });
        if let Some(bounds) = bounds {
            add_footprint(
                &mut occupied,
                Owner::Header,
                bounds,
                Paint::LaneHeader(lane),
            )?;
        }
    }
    for (id, wire) in wires.iter().enumerate() {
        work.visit(1)?;
        if deferred.get(id).copied().unwrap_or(false) {
            continue;
        }
        let route = wire.route.as_ref().expect("resolved lane route");
        let owner = Owner::Wire(id);
        let terminals = wire.ends.map(|end| end.node().map(|id| id.0 as usize));
        if let Some((start, rest)) = route.points.split_first() {
            let mut a = point(*start);
            let mut from_port = terminals[0];
            for (i, &knot) in rest.iter().enumerate() {
                work.visit(1)?;
                let b = point(knot);
                let next = rest.get(i + 1);
                if a == b || next.is_some_and(|next| continues_axis(a, b, point(*next))) {
                    continue;
                }
                let ends = [from_port.take(), terminals[1].filter(|_| next.is_none())];
                add_footprint(
                    &mut occupied,
                    owner,
                    Bounds::between(a, b),
                    Paint::segment(a, b, ends),
                )?;
                a = b;
            }
        }
        for (at, size) in [
            (route.label_center, wire.spec.label),
            (route.start_label_center, wire.spec.start_label),
            (route.end_label_center, wire.spec.end_label),
        ] {
            if let (Some(at), Some(size)) = (at, size) {
                add(&mut occupied, owner, Bounds::centered(at, size))?;
            }
        }
        for (end, terminal) in terminals.into_iter().enumerate() {
            if let Some(bounds) = terminal_marker(graph, nodes, wire, end) {
                let paint = terminal.map_or(Paint::Box, |slot| Paint::Marker {
                    end: (slot, end),
                    at: travel(wire, end).at,
                });
                add_footprint(&mut occupied, owner, bounds, paint)?;
            }
        }
    }
    Bvh::build_with_work(occupied, |item| item.bounds, work)
}

struct Proposal {
    id: usize,
    slots: [usize; 2],
    contacts: [Contact; 2],
    points: Vec<RoutePoint>,
    label: Option<Point>,
    ink: [Option<Bounds>; 3],
    crossings: usize,
    outer: Option<OuterRail>,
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
        (mut rect, mut title): (Rect, Option<Point>),
    ) -> LayoutResult<(Rect, Option<Point>)> {
        let (origin, span) = match axes.start.axis() {
            Axis::Vertical => (&mut rect.x, &mut rect.width),
            Axis::Horizontal => (&mut rect.y, &mut rect.height),
        };
        if self.side == 0 {
            *span = finite((*origin - self.boundary) + *span)?;
            *origin = self.boundary;
        } else {
            *span = finite(self.boundary - *origin)?;
        }
        if let Some(center) = &mut title {
            let across = finite(cross(axes.start, rect.center()))?;
            *center = axes.physical(across, axes.along(*center));
        }
        Ok((rect, title))
    }
}

pub(super) struct Handoffs {
    pub(super) accepted: Vec<bool>,
    outside: [Option<f64>; 2],
    // Alignment uses these obstacles with the original lane content margins.
    pub(super) outer_titles: [Option<Bounds>; 2],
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

impl Proposal {
    fn bounds(&self) -> impl Iterator<Item = Bounds> + '_ {
        self.footprints().map(|(bounds, _)| bounds)
    }

    fn clears_titles(
        &self,
        titles: [Option<Bounds>; 2],
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        if titles.iter().any(Option::is_some) {
            for ink in self.bounds() {
                work.visit(1)?;
                if titles.iter().flatten().any(|title| ink.overlaps(*title)) {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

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
                    .filter_map(move |(end, bounds)| {
                        let paint = if end < 2 {
                            Paint::Marker {
                                end: (self.slots[end], end),
                                at: self.contacts[end].at,
                            }
                        } else {
                            Paint::Box
                        };
                        bounds.map(|bounds| (bounds, paint))
                    }),
            )
    }

    fn apply(self, wire: &mut Wire) {
        wire.contacts = self.contacts.map(Some);
        let route = wire.route.as_mut().expect("resolved lane route");
        route.ports = (self.contacts[0].side, self.contacts[1].side);
        route.points = self.points;
        route.label_center = self.label;
        route.corridor_clearance = 0.0;
    }

    fn length(&self) -> f64 {
        self.points
            .windows(2)
            .map(|leg| (leg[1].x - leg[0].x).abs() + (leg[1].y - leg[0].y).abs())
            .sum()
    }
}

struct Scene<'a> {
    graph: &'a Graph,
    nodes: &'a [Rect],
    spacing: &'a Spacing,
    occupied: Bvh<Occupied>,
}

impl Scene<'_> {
    fn contact(&self, wire: &Wire, end: usize, slot: usize, side: Side) -> Option<Contact> {
        let old = travel(wire, end);
        if side == old.side {
            return Some(old);
        }
        if named(wire.ends[end].port()).is_some() {
            return None;
        }
        let rect = self.nodes[slot];
        let at = match side.axis() {
            Axis::Horizontal => self.graph.nodes[slot]
                .anchor_y
                .map_or(rect.center().y, |y| rect.y + y),
            Axis::Vertical => rect.center().x,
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
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Point>> {
        let mut best = None;
        let mut longest = 0.0;
        for (i, leg) in points.windows(2).enumerate() {
            let [a, b] = [leg[0], leg[1]];
            let horizontal = a.y == b.y;
            let distance = if horizontal {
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
            let room = distance - before - after;
            if room <= longest || room <= if horizontal { size.width } else { size.height } {
                continue;
            }
            let mut at = Point {
                x: a.x.midpoint(b.x),
                y: a.y.midpoint(b.y),
            };
            if horizontal {
                at.x += (b.x - a.x).signum() * (before - after) * 0.5;
            } else {
                at.y += (b.y - a.y).signum() * (before - after) * 0.5;
            }
            let bounds = Bounds::centered(at, size);
            if clear_ink(
                &self.occupied,
                bounds,
                self.spacing.edge,
                &[],
                |owner| owner == Owner::Wire(id),
                work,
            )? {
                best = Some(at);
                longest = room;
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
        allow_crossings: bool,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Proposal>> {
        let [source, target] = contacts;
        let mut raw = [source.at, target.at, target.at, target.at];
        raw[1..1 + corners.len()].copy_from_slice(corners);
        let points = &raw[..corners.len() + 2];
        let metrics = [wire.spec.start_marker, wire.spec.end_marker];
        let runways = wire.spec.marker_runways();
        let mut guards = [0.0; 2];
        let mut ink = [None; 3];
        for (end, next) in [points[1], points[points.len() - 2]]
            .into_iter()
            .enumerate()
        {
            let contact = contacts[end];
            let required = runway(runways[end], self.spacing)?;
            if !fits_runway(contact, next, required) {
                return Ok(None);
            }
            let slot = slots[end];
            if let Some(footprint) = marker(
                contact,
                metrics[end],
                Some((&self.graph.nodes[slot], rects[end])),
            ) {
                let ignore = |owner| owner == Owner::Wire(id) || owner == Owner::Body(slot);
                let clear = if allow_crossings {
                    let paint = Paint::Marker {
                        end: (slot, end),
                        at: contact.at,
                    };
                    clear_handoff(
                        &self.occupied,
                        (footprint, paint),
                        self.spacing.edge,
                        &slots,
                        ignore,
                        work,
                    )?
                    .is_some()
                } else {
                    clear_ink(
                        &self.occupied,
                        footprint,
                        self.spacing.edge,
                        &slots,
                        ignore,
                        work,
                    )?
                };
                if !clear {
                    return Ok(None);
                }
                ink[end] = Some(footprint);
            }
            guards[end] = required;
        }
        let mut crossings = 0_usize;
        for (i, leg) in points.windows(2).enumerate() {
            let a = leg[0];
            let b = leg[1];
            let bounds = Bounds::between(a, b);
            if a == b || bounds.has_area() {
                return Ok(None);
            }
            if allow_crossings {
                let ends = [
                    (i == 0).then_some(slots[0]),
                    (i + 2 == points.len()).then_some(slots[1]),
                ];
                let Some(count) = clear_handoff(
                    &self.occupied,
                    (bounds, Paint::segment(a, b, ends)),
                    self.spacing.edge,
                    &slots,
                    |owner| owner == Owner::Wire(id),
                    work,
                )?
                else {
                    return Ok(None);
                };
                crossings = crossings.saturating_add(count);
            } else if !clear_ink(
                &self.occupied,
                bounds,
                self.spacing.edge,
                &slots,
                |owner| owner == Owner::Wire(id),
                work,
            )? {
                return Ok(None);
            }
        }
        let mut label = None;
        if let Some(size) = wire.spec.label {
            let Some(at) = self.label(id, size, points, guards, work)? else {
                return Ok(None);
            };
            let bounds = Bounds::centered(at, size);
            if ink.iter().flatten().any(|&marker| bounds.overlaps(marker)) {
                return Ok(None);
            }
            ink[2] = Some(bounds);
            label = Some(at);
        }
        work.charge(points.len())?;
        let mut knots = reserved(points.len())?;
        knots.push(RoutePoint::new(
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
            knots.push(RoutePoint::new(b.x, b.y, axis));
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
        }))
    }

    fn handoff(
        &self,
        id: usize,
        wire: &Wire,
        slots: [usize; 2],
        (lanes, allow_outer): (&Lanes<'_>, bool),
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Proposal>> {
        let [a, b] = slots.map(|slot| self.nodes[slot].center());
        let [from, to] = slots.map(|slot| lanes.owners[slot]);
        let across = lanes.axes.cross[usize::from(from < to)];
        let flow = if lanes.axes.along(a) < lanes.axes.along(b) {
            match lanes.axes.start.axis() {
                Axis::Vertical => Side::Bottom,
                Axis::Horizontal => Side::Right,
            }
        } else {
            match lanes.axes.start.axis() {
                Axis::Vertical => Side::Top,
                Axis::Horizontal => Side::Left,
            }
        };
        let mut best: Option<Proposal> = None;
        for (leave, enter) in [
            (across, routes::opposite(flow)),
            (flow, routes::opposite(across)),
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
            if let Some(candidate) = self.propose(
                id,
                wire,
                (slots, slots.map(|slot| self.nodes[slot])),
                ([source, target], &[turn]),
                true,
                work,
            )? {
                if candidate.crossings == 0 {
                    return Ok(Some(candidate));
                }
                if best
                    .as_ref()
                    .is_none_or(|other| candidate.crossings < other.crossings)
                {
                    best = Some(candidate);
                }
            }
        }
        if best.is_some() {
            return Ok(best);
        }
        if let Some(bypass) = self.bypass(id, wire, slots, (lanes, false), work)? {
            return Ok(Some(bypass));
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
        let rects = slots.map(|slot| self.nodes[slot]);
        let owners = slots.map(|slot| lanes.owners[slot]);
        let across_at = |point| cross(axes.start, point);
        let end_spans = rects.map(|rect| axes.cross.map(|side| across_at(face(rect, side, 0.0))));
        let inset = self.spacing.edge.max(1.0) * 0.5;
        let runways = wire.spec.marker_runways();
        let mut best: Option<((usize, usize), Proposal)> = None;
        for lane in owners {
            for (i, (side, inward)) in [(axes.cross[0], 1.0), (axes.cross[1], -1.0)]
                .into_iter()
                .enumerate()
            {
                work.visit(1)?;
                let boundary = across_at(face(lanes.rects[lane].0, side, 0.0));
                let (rail, outer) = if outside {
                    if lane != if i == 0 { 0 } else { lanes.rects.len() - 1 } {
                        continue;
                    }
                    let mut reach = inward * boundary;
                    for (end, span) in end_spans.iter().enumerate() {
                        let required = runway(runways[end], self.spacing)?;
                        reach = reach.min(inward * span[i] - required);
                    }
                    let rail = inward * (reach - inset);
                    let boundary = rail - inward * inset;
                    if !boundary.is_finite() {
                        continue;
                    }
                    (rail, Some(OuterRail { side: i, boundary }))
                } else {
                    (boundary + inward * inset, None)
                };
                let [Some(source_side), Some(target_side)] = end_spans.map(|[lo, hi]| {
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
                    self.contact(wire, 0, slots[0], source_side),
                    self.contact(wire, 1, slots[1], target_side),
                ] else {
                    continue;
                };
                let contacts = [source, target];
                let corners = contacts.map(|contact| axes.physical(rail, axes.along(contact.at)));
                let Some(mut candidate) =
                    self.propose(id, wire, (slots, rects), (contacts, &corners), true, work)?
                else {
                    continue;
                };
                candidate.outer = outer;
                let shared = self.shared_contacts(id, slots, contacts, work)?;
                let score = (
                    shared.saturating_add(candidate.crossings),
                    candidate.crossings,
                );
                if best.as_ref().is_none_or(|(other_score, other)| {
                    score
                        .cmp(other_score)
                        .then_with(|| candidate.length().total_cmp(&other.length()))
                        .is_lt()
                }) {
                    best = Some((score, candidate));
                }
            }
        }
        Ok(best.map(|(_, candidate)| candidate))
    }

    fn shared_contacts(
        &self,
        id: usize,
        slots: [usize; 2],
        contacts: [Contact; 2],
        work: &mut Work<'_>,
    ) -> LayoutResult<usize> {
        let mut shared = 0_usize;
        for (end, contact) in contacts.into_iter().enumerate() {
            let at = Bounds::between(contact.at, contact.at);
            let _ = self.occupied.visit::<LayoutError>(|entry| {
                work.visit(1)?;
                Ok(match entry {
                    BvhEntry::Node(node) => ControlFlow::Continue(at.overlaps(node)),
                    BvhEntry::Item(item) => {
                        if item.owner != Owner::Wire(id)
                            && let Paint::Shaft(shaft) = item.paint
                            && shaft.leaves_marker(item.bounds, (slots[end], end), contact.at)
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
        let border = |side| cross(axes.start, face(shell, side, 0.0));
        for (side, inset) in lanes.feedback.rails[id].into_iter().flatten() {
            let [Some(source), Some(target)] = [
                self.contact(wire, 0, slots[0], side),
                self.contact(wire, 1, slots[1], side),
            ] else {
                continue;
            };
            let track = border(side) + if side == axes.cross[0] { inset } else { -inset };
            let corners =
                [source, target].map(|contact| axes.physical(track, axes.along(contact.at)));
            if let Some(candidate) = self.propose(
                id,
                wire,
                (slots, slots.map(|slot| self.nodes[slot])),
                ([source, target], &corners),
                true,
                work,
            )? {
                return Ok(Some(candidate));
            }
        }
        Ok(None)
    }
}

pub(super) fn improve(
    ctx: &Pass<'_>,
    graph: &Graph,
    nodes: &[Rect],
    lanes: &Lanes<'_>,
    frames: &[Option<Frame>],
    (wires, deferred, allow_outer): (&mut [Wire], &[bool], bool),
    work: &mut Work<'_>,
) -> LayoutResult<Handoffs> {
    let mut candidates = Vec::new();
    for (id, wire) in wires.iter().enumerate() {
        work.visit(1)?;
        let Some(slots) = items(wire, graph) else {
            continue;
        };
        let [a, b] = slots.map(|slot| lanes.owners[slot]);
        if a != b || lanes.feedback.rails[id][0].is_some() {
            push(&mut candidates, (id, slots, a == b))?;
        }
    }
    if candidates.is_empty() {
        return Ok(Handoffs {
            accepted: Vec::new(),
            outside: [None; 2],
            outer_titles: [None; 2],
        });
    }
    if !deferred.is_empty() {
        work.charge_sort(candidates.len())?;
        candidates.sort_unstable_by_key(|&(id, _, _)| (!deferred[id], id));
    }
    let scene = Scene {
        graph,
        nodes,
        spacing: &ctx.options.spacing,
        occupied: occupied(
            ctx,
            graph,
            nodes,
            lanes,
            frames,
            (wires, deferred, &[None; 2]),
            work,
        )?,
    };
    let mut proposals = reserved(candidates.len())?;
    let mut bounds = Vec::new();
    for (id, slots, feedback) in candidates {
        work.visit(1)?;
        let wire = &wires[id];
        let proposal = if feedback {
            scene.feedback(id, wire, slots, lanes, work)?
        } else {
            scene.handoff(id, wire, slots, (lanes, allow_outer), work)?
        };
        if let Some(proposal) = proposal {
            for (bounds_, shaft) in proposal.footprints() {
                work.visit(1)?;
                add_footprint(&mut bounds, Owner::Wire(id), bounds_, shaft)?;
            }
            proposals.push(proposal);
        }
    }
    // Each accepted route clears the original scene and all previously accepted replacements.
    let index = Bvh::build_with_work(bounds, |item| item.bounds, work)?;
    work.charge(wires.len())?;
    let mut accepted = filled(wires.len(), false)?;
    let mut outside = [None; 2];
    let mut outer_titles = [None; 2];
    for proposal in proposals {
        let mut safe = true;
        for footprint in proposal.footprints() {
            if clear_handoff(
                &index,
                footprint,
                scene.spacing.edge,
                &[],
                |owner| matches!(owner, Owner::Wire(id) if !accepted[id]),
                work,
            )?
            .is_none()
            {
                safe = false;
                break;
            }
        }
        if !safe {
            continue;
        }
        let id = proposal.id;
        let wider = proposal.outer.filter(|rail| {
            outside[rail.side].is_none_or(|before| {
                if rail.side == 0 {
                    rail.boundary < before
                } else {
                    rail.boundary > before
                }
            })
        });
        let mut titles = outer_titles;
        if let Some(rail) = wider {
            let lane = rail.lane(lanes.rects.len());
            let group = ctx.graph.lane_order[lane];
            let shell = lanes.rects[lane];
            if let Some(size) = ctx.graph.groups[group.0 as usize].title
                && let (_, Some(center)) = rail.place(lanes.axes, shell)?
            {
                let moved = Bounds::centered(center, size);
                let other = 1 - rail.side;
                let other_lane = if other == 0 { 0 } else { lanes.rects.len() - 1 };
                // The base scene contains the original headers and routes. Ignore only
                // geometry superseded by this proposal or an accepted one.
                if !moved.finite()
                    || titles[other].is_some_and(|bounds| moved.overlaps(bounds))
                    || !clear(
                        &scene.occupied,
                        moved,
                        |item| match item.owner {
                            Owner::Header => matches!(item.paint, Paint::LaneHeader(header)
                            if header == lane || (header == other_lane && titles[other].is_some())),
                            Owner::Wire(wire) => wire == id || accepted[wire],
                            Owner::Body(_) => false,
                        },
                        work,
                    )?
                    || !clear(
                        &index,
                        moved,
                        |item| matches!(item.owner, Owner::Wire(wire) if !accepted[wire]),
                        work,
                    )?
                {
                    continue;
                }
                titles[rail.side] = Some(moved);
            }
        }
        if !proposal.clears_titles(titles, work)? {
            continue;
        }
        if let Some(rail) = wider {
            outside[rail.side] = Some(rail.boundary);
            outer_titles = titles;
        }
        accepted[id] = true;
        proposal.apply(&mut wires[id]);
    }
    Ok(Handoffs {
        accepted,
        outside,
        outer_titles,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{GroupId, NoopWorkControl};

    fn point(x: f64, y: f64) -> Point {
        Point { x, y }
    }

    #[test]
    fn outer_handoffs_move_the_title_and_its_obstacle_or_keep_the_original_route() {
        for direction in [
            Direction::Down,
            Direction::Up,
            Direction::Right,
            Direction::Left,
        ] {
            let axes = Axes::new(direction);
            let from_start = |depth| match axes.start {
                Side::Top | Side::Left => depth,
                Side::Bottom | Side::Right => 140.0 - depth,
            };
            let rect = |across, along, breadth, depth| {
                let origin = axes.physical(across, along);
                let size = axes.physical(breadth, depth);
                Rect {
                    x: origin.x,
                    y: origin.y,
                    width: size.x,
                    height: size.y,
                }
            };
            let nodes = [
                rect(8.0, from_start(42.0) - 10.0, 24.0, 20.0),
                rect(48.0, from_start(100.0) - 10.0, 24.0, 20.0),
            ];
            let title_at = |across| axes.physical(across, from_start(26.0));
            let title = axes.physical(10.0, 5.0);
            let title_size = Size {
                width: title.x,
                height: title.y,
            };
            let shells = [
                (rect(0.0, 0.0, 40.0, 140.0), Some(title_at(20.0))),
                (rect(40.0, 0.0, 40.0, 140.0), Some(title_at(60.0))),
            ];

            for (outer, blocked) in [(0, false), (1, false), (0, true)] {
                // Named cross-axis contacts rule out elbows. Neither inner rail on the
                // named side has runway at both ends, so this candidate needs an outer rail.
                let side = axes.cross[outer];
                let hint = PortSideHint::Side(side);
                let mut edge = EdgeSpec::new(NodeId(0).into(), NodeId(1).into());
                edge.source_port = hint;
                edge.target_port = hint;
                let marker = MarkerMetrics {
                    length: 4.0,
                    width: if blocked { 34.0 } else { 6.0 },
                };
                if outer == 0 {
                    edge.start_marker = marker;
                } else {
                    edge.end_marker = marker;
                }
                let graph = Graph {
                    direction,
                    nodes: nodes
                        .iter()
                        .enumerate()
                        .map(|(i, rect)| {
                            let mut node = NodeSpec::new(
                                Size {
                                    width: rect.width,
                                    height: rect.height,
                                },
                                i as u32,
                            );
                            node.parent = Some(GroupId(i as u32));
                            node
                        })
                        .collect(),
                    groups: (0..2)
                        .map(|i| {
                            let mut group = GroupSpec::new(i);
                            group.title = Some(title_size);
                            group
                        })
                        .collect(),
                    lane_order: vec![GroupId(0), GroupId(1)],
                    edges: vec![edge],
                    ..Graph::default()
                };
                let mut control = NoopWorkControl;
                let mut work = Work::new(&mut control);
                let options = Options::default();
                let topology = crate::compound::Topology::new(&graph, &options, &mut work).unwrap();
                let ctx = Pass {
                    graph: &graph,
                    hierarchy: &topology.hierarchy,
                    options: &options,
                    sides: &[],
                    items: &[],
                    ports: &[],
                    ordered_by_editor: false,
                    lane_order_cache: None,
                };
                let reservations = LaneReservations {
                    rails: vec![[None; 2]],
                    padding: vec![[0.0; 4]; 2],
                    depth_padding: [0.0; 2],
                };
                let mut lanes = Lanes {
                    axes,
                    owners: &[0, 1],
                    rects: shells.to_vec(),
                    feedback: &reservations,
                };
                let contacts = nodes.map(|rect| Contact {
                    side,
                    at: face(rect, side, cross(side, rect.center())),
                });
                let original = EdgeGeometry {
                    points: contacts
                        .map(|contact| RoutePoint::new(contact.at.x, contact.at.y, side.axis()))
                        .to_vec(),
                    ports: (side, side),
                    label_center: None,
                    start_label_center: None,
                    end_label_center: None,
                    corridor_clearance: 0.0,
                    shared_bus: false,
                    reversed_for_ranking: false,
                };
                let mut wires = [Wire {
                    ends: [0, 1].map(|slot| End::Item {
                        slot,
                        hint,
                        child: None,
                    }),
                    spec: edge,
                    route: Some(original.clone()),
                    contacts: contacts.map(Some),
                }];
                let frames = [None, None];
                let handoffs = improve(
                    &ctx,
                    &graph,
                    &nodes,
                    &lanes,
                    &frames,
                    (&mut wires, &[], true),
                    &mut work,
                )
                .unwrap();
                let route = wires[0].route.as_ref().unwrap();
                assert_eq!(handoffs.accepted, [!blocked], "{direction:?} {side:?}");
                if blocked {
                    // Only the wider marker reaches the relocated title. The previous
                    // route and shell must still be the ones published by this pass.
                    assert_eq!(*route, original);
                    assert_eq!(handoffs.outer_titles, [None; 2]);
                    handoffs.reserve_rails(&mut lanes).unwrap();
                    assert_eq!(lanes.rects, shells);
                    continue;
                }

                assert_eq!(route.points.len(), 4);
                let scene = occupied(
                    &ctx,
                    &graph,
                    &nodes,
                    &lanes,
                    &frames,
                    (&wires, &[], &handoffs.outer_titles),
                    &mut work,
                )
                .unwrap();
                handoffs.reserve_rails(&mut lanes).unwrap();
                let (shell, title) = lanes.rects[outer];
                let title = title.unwrap();
                let old = shells[outer].1.unwrap();
                assert_eq!(cross(axes.start, title), cross(axes.start, shell.center()));
                assert_ne!(cross(axes.start, title), cross(axes.start, old));
                assert_eq!(axes.along(title), axes.along(old));
                assert_eq!(lanes.rects[1 - outer], shells[1 - outer]);
                let find_header = |item: &Occupied| !matches!(item.paint, Paint::LaneHeader(lane) if lane == outer);
                assert!(
                    !clear(
                        &scene,
                        Bounds::centered(title, title_size),
                        find_header,
                        &mut work
                    )
                    .unwrap()
                );
                assert!(
                    clear(
                        &scene,
                        Bounds::centered(old, title_size),
                        find_header,
                        &mut work
                    )
                    .unwrap()
                );
            }
        }
    }

    #[test]
    fn handoffs_allow_clean_crossings_but_keep_hard_paint_and_parallel_clearance() {
        let a = point(10.0, 30.0);
        let b = point(110.0, 30.0);
        let horizontal = Bounds::between(a, b);
        let crosses = |bounds, paint| {
            let index = Bvh::build(
                vec![Occupied {
                    owner: Owner::Wire(1),
                    bounds,
                    paint,
                }],
                |e| e.bounds,
            )
            .unwrap();
            clear_handoff(
                &index,
                (horizontal, Paint::segment(a, b, [Some(0), None])),
                8.0,
                &[0, 1],
                |_| false,
                &mut Work::new(&mut NoopWorkControl),
            )
            .unwrap()
        };
        let segment = |a, b, ends| crosses(Bounds::between(a, b), Paint::segment(a, b, ends));
        assert_eq!(
            segment(point(60.0, 0.0), point(60.0, 60.0), [None; 2]),
            Some(1)
        );
        assert_eq!(
            segment(point(60.0, 0.0), point(60.0, 30.0), [None; 2]),
            None
        );
        assert_eq!(
            segment(point(60.0, 0.0), point(70.0, 60.0), [None; 2]),
            None
        );
        assert_eq!(
            segment(point(40.0, 32.0), point(90.0, 32.0), [None; 2]),
            None
        );
        assert_eq!(
            segment(point(40.0, 34.0), point(90.0, 34.0), [None; 2]),
            Some(0)
        );
        assert_eq!(segment(a, point(90.0, 30.0), [Some(0), None]), Some(0));
        assert_eq!(segment(a, point(90.0, 30.0), [Some(2), None]), None);
        assert_eq!(segment(point(90.0, 30.0), a, [None, Some(0)]), None);
        let caption = Bounds::between(point(52.0, 24.0), point(72.0, 36.0));
        assert_eq!(crosses(caption, Paint::Box), None);
        assert_eq!(
            crosses(
                caption,
                Paint::Marker {
                    end: (2, 0),
                    at: point(52.0, 30.0)
                }
            ),
            None
        );
        let shared_marker = Bounds::between(point(10.0, 25.0), point(20.0, 35.0));
        assert_eq!(
            crosses(shared_marker, Paint::Marker { end: (0, 0), at: a }),
            Some(0)
        );
    }
}
