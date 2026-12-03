//! Unified spatial obstacle scene for swimlane routing, incremental wire replacement, and alignment.

use super::route::{Lanes, runway};
use super::*;
use crate::geom::{Bounds, Bvh, BvhEntry};
use crate::{MarkerMetrics, Spacing, WorkError};
use std::ops::ControlFlow;

/// Number of live wire footprints accumulated before freezing a fixed-size chunk into a BVH.
const LIVE_CHUNK_SIZE: usize = 64;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Owner {
    Body(usize),
    Header,
    Wire(usize),
}

#[derive(Clone, Copy)]
pub(super) struct Shaft {
    axis: Axis,
    ends: [Option<(usize, usize)>; 2],
    half_width: f64,
}

#[derive(Clone, Copy)]
pub(super) enum Paint {
    Box,
    LaneHeader(usize),
    Shaft(Shaft),
    Diagonal(f64),
    Marker { end: (usize, usize), at: Point },
}

pub(super) type Footprint = (Bounds, Paint);

#[derive(Clone, Copy)]
struct Occupied {
    owner: Owner,
    bounds: Bounds,
    paint: Paint,
}

#[derive(Clone, Copy)]
struct LiveEntry {
    generation: u32,
    item: Occupied,
}

impl Paint {
    pub(super) fn segment(a: Point, b: Point, nodes: [Option<usize>; 2], half_width: f64) -> Self {
        let (axis, fwd) = if a.y == b.y && a.x != b.x {
            (Axis::Horizontal, a.x < b.x)
        } else if a.x == b.x && a.y != b.y {
            (Axis::Vertical, a.y < b.y)
        } else if a != b && half_width > 0.0 {
            return Self::Diagonal(half_width);
        } else {
            return Self::Box;
        };
        let mut ends = [nodes[0].map(|s| (s, 0)), nodes[1].map(|s| (s, 1))];
        if !fwd {
            ends.swap(0, 1);
        }
        Self::Shaft(Shaft {
            axis,
            ends,
            half_width,
        })
    }

    pub(super) fn footprint(self, mut b: Bounds) -> Bounds {
        if let Self::Diagonal(half_width) = self {
            return inflate(b, half_width);
        }
        if let Self::Shaft(s) = self
            && s.half_width > 0.0
        {
            let across = if s.axis == Axis::Horizontal {
                &mut b.y
            } else {
                &mut b.x
            };
            across[0] -= s.half_width;
            across[1] += s.half_width;
        }
        b
    }
}

impl Occupied {
    fn footprint(&self) -> Bounds {
        self.paint.footprint(self.bounds)
    }
}

impl Shaft {
    fn edge_clearance(self, _other_half: f64, gap: f64) -> f64 {
        gap * 0.5
    }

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
        let widths = self.half_width + other.half_width;
        if line != oline {
            return (line - oline).abs() >= widths + self.edge_clearance(other.half_width, gap)
                || hi <= a
                || c <= lo;
        }
        hi < a
            || c < lo
            || (widths == 0.0
                && [(lo, a), (hi, c)]
                    .into_iter()
                    .enumerate()
                    .any(|(i, (x, y))| {
                        x == y && self.ends[i].is_some() && self.ends[i] == other.ends[i]
                    }))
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

pub(super) fn inflate(Bounds { x, y }: Bounds, g: f64) -> Bounds {
    Bounds {
        x: [x[0] - g, x[1] + g],
        y: [y[0] - g, y[1] + g],
    }
}

pub(super) fn fits_runway(c: Contact, next: Point, len: f64) -> bool {
    let lim = towards(c.at, c.side, len);
    cross(c.side, next) == cross(c.side, c.at)
        && match c.side {
            Side::Top => next.y < lim.y,
            Side::Right => next.x > lim.x,
            Side::Bottom => next.y > lim.y,
            Side::Left => next.x < lim.x,
        }
}

pub(super) fn doubles_back(a: Point, join: Point, b: Point) -> bool {
    let same_side = |a, join, b| (a < join && b < join) || (a > join && b > join);
    (a.x == join.x && b.x == join.x && same_side(a.y, join.y, b.y))
        || (a.y == join.y && b.y == join.y && same_side(a.x, join.x, b.x))
}

pub(super) fn marker_fp(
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

/// Bound a settled marker through any contour inset within its measured box.
pub(in crate::compound) fn marker_envelope(
    contact: Contact,
    marker: MarkerMetrics,
    inset_limit: Point,
) -> Option<Bounds> {
    let ink = marker_fp(contact, marker, None)?;
    Some(ink.union(Bounds::marker(inset_limit, contact.side, marker)))
}

pub(super) fn build_knots(
    points: &[Point],
    source_axis: Axis,
    work: &mut Work<'_>,
) -> LayoutResult<Vec<crate::RoutePoint>> {
    work.charge(points.len())?;
    let mut knots = reserved(points.len())?;
    knots.push(crate::RoutePoint::new(
        points[0].x,
        points[0].y,
        source_axis,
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
    Ok(knots)
}

fn add_fp(out: &mut Vec<Occupied>, owner: Owner, bounds: Bounds, paint: Paint) -> LayoutResult<()> {
    let item = Occupied {
        owner,
        bounds,
        paint,
    };
    if !item.footprint().finite() {
        return Err(WorkError::ArithmeticOverflow.into());
    }
    push(out, item)
}

fn wire_clearance((ink, paint): (Bounds, Paint), item: &Occupied, gap: f64) -> Option<usize> {
    let mut crossings = 0;
    let clear = match (paint, item.paint) {
        (Paint::Shaft(s), Paint::Shaft(o)) if s.axis == o.axis => {
            s.parallel_clear(ink, o, item.bounds, gap)
        }
        (Paint::Shaft(_), Paint::Shaft(_)) if ink.overlaps_strictly(item.bounds) => {
            crossings = 1;
            true
        }
        (Paint::Shaft(s), Paint::Marker { end, at }) => {
            !paint.footprint(ink).overlaps(item.bounds) || s.leaves_marker(ink, end, at)
        }
        (Paint::Marker { end, at }, Paint::Shaft(s)) => {
            !ink.overlaps(item.footprint()) || s.leaves_marker(item.bounds, end, at)
        }
        (Paint::Marker { end, at }, Paint::Marker { end: oe, at: oa }) => {
            !ink.overlaps(item.bounds) || (end == oe && at == oa && ink == item.bounds)
        }
        _ => !paint.footprint(ink).overlaps(item.footprint()),
    };
    clear.then_some(crossings)
}

pub(super) fn strict_separation(first: Footprint, second: Footprint, gap: f64) -> bool {
    let ((a, paint), (b, other)) = (first, second);
    match (paint, other) {
        (Paint::Shaft(s), Paint::Shaft(t))
            if s.axis == t.axis && (s.half_width > 0.0 || t.half_width > 0.0) =>
        {
            s.parallel_clear(a, t, b, gap)
        }
        _ => !paint.footprint(a).overlaps(other.footprint(b)),
    }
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
                BvhEntry::Item(it) if bounds.overlaps(it.footprint()) && !ignore(it) => {
                    ControlFlow::Break(())
                }
                BvhEntry::Item(_) => ControlFlow::Continue(true),
            })
        })?
        .is_continue())
}

fn check_bvh(
    bvh: &Bvh<Occupied>,
    ink: Bounds,
    gap: f64,
    terminals: &[usize],
    ignore: impl Fn(Owner) -> bool,
    wire_clear: impl Fn(&Occupied) -> Option<usize>,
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
                Owner::Wire(_) => match wire_clear(it) {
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

#[derive(Clone, Copy)]
pub(super) struct OuterRail {
    pub(super) side: usize,
    pub(super) boundary: f64,
}

impl OuterRail {
    pub(super) fn lane(self, count: usize) -> usize {
        if self.side == 0 { 0 } else { count - 1 }
    }

    pub(super) fn place(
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

pub(super) struct Proposal {
    pub(super) id: usize,
    pub(super) slots: [usize; 2],
    pub(super) contacts: [Contact; 2],
    pub(super) points: Vec<crate::RoutePoint>,
    pub(super) label: Option<Point>,
    pub(super) ink: [Option<Bounds>; 3],
    pub(super) half_width: f64,
    pub(super) crossings: usize,
    pub(super) outer: Option<OuterRail>,
    pub(super) side_margins: [Option<(usize, usize, f64)>; 2],
}

impl Proposal {
    pub(super) fn footprints(&self) -> impl Iterator<Item = (Bounds, Paint)> + '_ {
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
                (
                    Bounds::between(a, b),
                    Paint::segment(a, b, ends, self.half_width),
                )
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

    pub(super) fn apply(self, wire: &mut Wire) {
        wire.contacts = self.contacts.map(Some);
        let r = wire.route.as_mut().expect("resolved lane route");
        r.ports = (self.contacts[0].side, self.contacts[1].side);
        r.points = self.points;
        r.label_center = self.label;
        r.corridor_clearance = 0.0;
        r.shared_bus = false;
    }

    pub(super) fn length(&self) -> f64 {
        self.points
            .windows(2)
            .map(|l| (l[1].x - l[0].x).abs() + (l[1].y - l[0].y).abs())
            .sum()
    }

    pub(super) fn excessive_detour(&self) -> bool {
        let [a, b] = self.contacts.map(|c| c.at);
        let direct = (a.x - b.x).abs() + (a.y - b.y).abs();
        let length = self.length();
        length > 3.0 * direct && length - direct > 140.0
    }
}

pub(super) struct Handoffs {
    pub(super) accepted: Vec<bool>,
    pub(super) used_margins: Vec<[f64; 2]>,
    pub(super) next_margins: Vec<[f64; 2]>,
    pub(super) blocked_exits: usize,
    pub(super) long_exits: usize,
    pub(super) outside: [Option<f64>; 2],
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

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct LiveMark(u32);

/// Snapshot returned by [`LaneScene::replace_wire`] enabling rollback of a wire replacement.
pub(super) struct WireSnapshot {
    #[cfg(test)]
    wire_id: usize,
    #[cfg(test)]
    prev_gen: u32,
    #[cfg(test)]
    prev_next_gen: u32,
    #[cfg(test)]
    prev_live_len: usize,
    #[cfg(test)]
    prev_mask: u64,
    #[cfg(test)]
    prev_indexed: usize,
    #[cfg(test)]
    displaced: Vec<(u8, Bvh<LiveEntry>)>,
}

/// Authoritative spatial obstacle index owning static node/header obstacles and incremental
/// live wire footprints with generation-tracked replacement, rollback, and an `O(log R)`
/// binary-counter live BVH forest.
pub(super) struct LaneScene<'a> {
    pub(super) graph: &'a Graph,
    pub(super) nodes: &'a [Rect],
    pub(super) spacing: &'a Spacing,
    base: Bvh<Occupied>,
    wires: std::borrow::Cow<'a, [WireInfo]>,
    wire_gen: Vec<u32>,
    next_gen: u32,
    live: Vec<LiveEntry>,
    live_levels: Vec<Option<Bvh<LiveEntry>>>,
    live_mask: u64,
    live_indexed: usize,
}

#[derive(Clone, Copy, Default)]
struct WireInfo {
    pair: Option<[usize; 2]>,
    half_width: f64,
}

#[derive(Default)]
pub(super) struct WireTopology(std::cell::OnceCell<Vec<WireInfo>>);

impl WireTopology {
    fn prepare(
        &self,
        graph: &Graph,
        wires: &[Wire],
        work: &mut Work<'_>,
    ) -> LayoutResult<&[WireInfo]> {
        if let Some(info) = self.0.get() {
            return Ok(info);
        }
        work.charge(wires.len())?;
        let mut info = reserved(wires.len())?;
        for wire in wires {
            work.visit(1)?;
            info.push(WireInfo {
                pair: super::route::items(wire, graph).map(|[a, b]| [a.min(b), a.max(b)]),
                half_width: wire.spec.shaft_width * 0.5,
            });
        }
        Ok(self.0.get_or_init(|| info))
    }
}

impl<'a> LaneScene<'a> {
    pub(super) fn build(
        ctx: &Pass<'a>,
        graph: &'a Graph,
        nodes: &'a [Rect],
        lanes: &Lanes<'_>,
        frames: FrameView<'_>,
        (wires, deferred, topology): (&[Wire], &[bool], &'a WireTopology),
        work: &mut Work<'_>,
    ) -> LayoutResult<Self> {
        work.charge(wires.len())?;
        let info = topology.prepare(graph, wires, work)?;
        let base = build_base_bvh(
            ctx,
            graph,
            nodes,
            lanes,
            frames,
            (wires, deferred, info),
            work,
        )?;
        Ok(Self {
            graph,
            nodes,
            spacing: &ctx.options.spacing,
            base,
            wires: std::borrow::Cow::Borrowed(info),
            wire_gen: filled(wires.len(), 0)?,
            next_gen: 0,
            live: Vec::new(),
            live_levels: Vec::new(),
            live_mask: 0,
            live_indexed: 0,
        })
    }

    #[cfg(test)]
    pub(super) fn live_len(&self) -> usize {
        self.live.len()
    }

    #[cfg(test)]
    pub(super) fn live_tree_count(&self) -> u32 {
        self.live_mask.count_ones()
    }

    pub(super) fn is_wire_live(&self, id: usize) -> bool {
        self.wire_gen.get(id).copied().unwrap_or(0) != 0
    }

    #[cfg(test)]
    pub(super) fn live_mark(&self) -> LiveMark {
        LiveMark(self.next_gen)
    }

    pub(super) fn accepted_wires(&self, work: &mut Work<'_>) -> LayoutResult<Vec<bool>> {
        work.charge(self.wire_gen.len())?;
        let mut accepted = reserved(self.wire_gen.len())?;
        for &g in &self.wire_gen {
            accepted.push(g != 0);
        }
        Ok(accepted)
    }

    /// Replaces `id`'s footprint in the scene with `footprints`, superseding its base (or prior
    /// live) entries atomically and returning a [`WireSnapshot`] that restores the prior state.
    pub(super) fn replace_wire(
        &mut self,
        id: usize,
        footprints: impl IntoIterator<Item = (Bounds, Paint)>,
        work: &mut Work<'_>,
    ) -> LayoutResult<WireSnapshot> {
        #[cfg(test)]
        let prev_gen = self.wire_gen[id];
        #[cfg(test)]
        let prev_next_gen = self.next_gen;
        let prev_live_len = self.live.len();
        #[cfg(test)]
        let prev_mask = self.live_mask;
        #[cfg(test)]
        let prev_indexed = self.live_indexed;
        let Some(next_gen) = self.next_gen.checked_add(1) else {
            return Err(WorkError::ArithmeticOverflow.into());
        };
        let iter = footprints.into_iter();
        let (hint, _) = iter.size_hint();
        if hint > 0 {
            work.charge(hint)?;
            self.live
                .try_reserve(hint)
                .map_err(|_| LayoutError::AllocationLimit)?;
        }
        let mut appended = 0usize;
        for (bounds, paint) in iter {
            appended += 1;
            if appended > hint
                && let Err(err) = work.visit(1)
            {
                self.live.truncate(prev_live_len);
                return Err(err);
            }
            let item = Occupied {
                owner: Owner::Wire(id),
                bounds,
                paint,
            };
            if !item.footprint().finite() {
                self.live.truncate(prev_live_len);
                return Err(WorkError::ArithmeticOverflow.into());
            }
            if let Err(err) = push(
                &mut self.live,
                LiveEntry {
                    generation: next_gen,
                    item,
                },
            ) {
                self.live.truncate(prev_live_len);
                return Err(err);
            }
        }
        if appended > hint
            && let Err(err) = work.charge(0)
        {
            self.live.truncate(prev_live_len);
            return Err(err);
        }
        #[cfg(test)]
        let displaced = match self.freeze_live_chunks(work) {
            Ok(displaced) => displaced,
            Err(err) => {
                self.live.truncate(prev_live_len);
                return Err(err);
            }
        };
        #[cfg(not(test))]
        if let Err(err) = self.freeze_live_chunks(work) {
            self.live.truncate(prev_live_len);
            return Err(err);
        }
        self.next_gen = next_gen;
        self.wire_gen[id] = next_gen;
        Ok(WireSnapshot {
            #[cfg(test)]
            wire_id: id,
            #[cfg(test)]
            prev_gen,
            #[cfg(test)]
            prev_next_gen,
            #[cfg(test)]
            prev_live_len,
            #[cfg(test)]
            prev_mask,
            #[cfg(test)]
            prev_indexed,
            #[cfg(test)]
            displaced,
        })
    }

    /// Reverts the most recent [`Self::replace_wire`] call represented by `snapshot`.
    #[cfg(test)]
    pub(super) fn rollback(&mut self, snapshot: WireSnapshot) {
        self.live.truncate(snapshot.prev_live_len);
        let mut clear = self.live_mask & !snapshot.prev_mask;
        while clear != 0 {
            let lvl = clear.trailing_zeros() as usize;
            clear &= clear - 1;
            self.live_levels[lvl] = None;
        }
        for (lvl, tree) in snapshot.displaced {
            self.live_levels[lvl as usize] = Some(tree);
        }
        self.live_mask = snapshot.prev_mask;
        self.live_indexed = snapshot.prev_indexed;
        self.wire_gen[snapshot.wire_id] = snapshot.prev_gen;
        self.next_gen = snapshot.prev_next_gen;
    }

    fn freeze_live_chunks(
        &mut self,
        work: &mut Work<'_>,
    ) -> LayoutResult<Vec<(u8, Bvh<LiveEntry>)>> {
        let old_k = self.live_indexed / LIVE_CHUNK_SIZE;
        let new_k = self.live.len() / LIVE_CHUNK_SIZE;
        if new_k <= old_k {
            return Ok(Vec::new());
        }
        let old_mask = self.live_mask;
        let new_mask = u64::try_from(new_k).map_err(|_| WorkError::ArithmeticOverflow)?;
        let changed = old_mask ^ new_mask;
        let top_changed = (u64::BITS - 1 - changed.leading_zeros()) as usize;
        let keep_mask = if top_changed + 1 >= u64::BITS as usize {
            0
        } else {
            !((1u64 << (top_changed + 1)) - 1)
        };
        let prefix_chunks =
            usize::try_from(old_mask & keep_mask).map_err(|_| WorkError::ArithmeticOverflow)?;
        let mut cursor = prefix_chunks
            .checked_mul(LIVE_CHUNK_SIZE)
            .ok_or(WorkError::ArithmeticOverflow)?;
        let build_mask = new_mask & !keep_mask;
        let mut built = reserved(build_mask.count_ones() as usize)?;
        for lvl in (0..=top_changed).rev() {
            if (build_mask & (1u64 << lvl)) == 0 {
                continue;
            }
            let span = LIVE_CHUNK_SIZE
                .checked_shl(lvl as u32)
                .ok_or(WorkError::ArithmeticOverflow)?;
            let end = cursor
                .checked_add(span)
                .ok_or(WorkError::ArithmeticOverflow)?;
            work.charge(span)?;
            let mut chunk_items = reserved(span)?;
            chunk_items.extend_from_slice(&self.live[cursor..end]);
            let chunk = Bvh::build_with_work(chunk_items, |e| e.item.footprint(), work)?;
            built.push((lvl as u8, chunk));
            cursor = end;
        }
        let displaced_mask = old_mask & !keep_mask;
        #[cfg(test)]
        let mut displaced = reserved(displaced_mask.count_ones() as usize)?;
        #[cfg(not(test))]
        let displaced = Vec::new();
        let needed_levels = top_changed + 1;
        if self.live_levels.len() < needed_levels {
            self.live_levels
                .try_reserve(needed_levels - self.live_levels.len())
                .map_err(|_| LayoutError::AllocationLimit)?;
            self.live_levels.resize_with(needed_levels, || None);
        }
        // Commit infallibly now that all trees and rollback storage are allocated.
        let mut clear = displaced_mask;
        while clear != 0 {
            let lvl = clear.trailing_zeros() as usize;
            clear &= clear - 1;
            let old_tree = self.live_levels[lvl].take();
            #[cfg(test)]
            if let Some(old_tree) = old_tree {
                displaced.push((lvl as u8, old_tree));
            }
            #[cfg(not(test))]
            drop(old_tree);
        }
        for (lvl, tree) in built {
            self.live_levels[lvl as usize] = Some(tree);
        }
        self.live_mask = new_mask;
        self.live_indexed = cursor;
        Ok(displaced)
    }

    fn is_live_entry_active(&self, entry: &LiveEntry) -> bool {
        match entry.item.owner {
            Owner::Wire(id) => self.wire_gen.get(id).copied() == Some(entry.generation),
            _ => true,
        }
    }

    fn visit_live(
        &self,
        query: Bounds,
        min_gen: u32,
        mut f: impl FnMut(&Occupied) -> ControlFlow<()>,
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        let mut mask = self.live_mask;
        while mask != 0 {
            let lvl = mask.trailing_zeros() as usize;
            mask &= mask - 1;
            let chunk = self.live_levels[lvl]
                .as_ref()
                .expect("occupied live BVH level");
            let flow = chunk.visit(|e| -> LayoutResult<_> {
                work.visit(1)?;
                Ok(match e {
                    BvhEntry::Node(n) => ControlFlow::Continue(query.overlaps(n)),
                    BvhEntry::Item(entry)
                        if entry.generation > min_gen
                            && query.overlaps(entry.item.footprint())
                            && self.is_live_entry_active(entry) =>
                    {
                        match f(&entry.item) {
                            ControlFlow::Continue(()) => ControlFlow::Continue(true),
                            ControlFlow::Break(()) => ControlFlow::Break(()),
                        }
                    }
                    BvhEntry::Item(_) => ControlFlow::Continue(true),
                })
            })?;
            if flow.is_break() {
                return Ok(false);
            }
        }
        for entry in &self.live[self.live_indexed..] {
            work.visit(1)?;
            if entry.generation > min_gen
                && query.overlaps(entry.item.footprint())
                && self.is_live_entry_active(entry)
                && f(&entry.item).is_break()
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Returns whether the straight orthogonal segment `start -> end` clears all static
    /// obstacles (sibling bodies with `spacing.edge` guard, terminal bodies strictly, and headers),
    /// ignoring wires.
    pub(super) fn direct_clear(
        &self,
        start: Point,
        end: Point,
        terminals: [usize; 2],
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        let b = Bounds::between(start, end);
        if !b.finite() || b.has_area() {
            return Ok(false);
        }
        let guarded = inflate(b, self.spacing.edge);
        clear_bvh(
            &self.base,
            guarded,
            |it| match it.owner {
                Owner::Wire(_) => true,
                Owner::Body(slot) if terminals.contains(&slot) => !b.overlaps_strictly(it.bounds),
                Owner::Body(_) => !guarded.overlaps_strictly(it.bounds),
                Owner::Header => !b.overlaps(it.bounds),
            },
            work,
        )
    }

    /// Maximal intervals for a shaft swept across a lane. Project obstacles onto the
    /// cross axis once, then test exact gate and marker geometry at the proposed slots.
    pub(super) fn free_shaft_tracks(
        &self,
        axes: Axes,
        profile: ([f64; 2], [f64; 2]),
        id: usize,
        terminals: [usize; 2],
        work: &mut Work<'_>,
    ) -> LayoutResult<Vec<[f64; 2]>> {
        let (range, sweep) = profile;
        let world = axes.start.axis();
        let gap = self.spacing.edge;
        let half_width = self.wire_info(id).half_width;
        let query = inflate(
            Bounds::between(
                axes.physical(range[0], sweep[0]),
                axes.physical(range[1], sweep[1]),
            ),
            gap + half_width,
        );
        let mut blocked = Vec::new();
        let mut project = |item: &Occupied| -> LayoutResult<()> {
            let paint = match item.owner {
                Owner::Body(slot) if terminals.contains(&slot) => return Ok(()),
                Owner::Body(_) => inflate(item.bounds, gap),
                Owner::Wire(other) if other == id => return Ok(()),
                _ => match item.paint {
                    Paint::Shaft(shaft) if shaft.axis != world => return Ok(()),
                    Paint::Shaft(shaft) => {
                        let clearance = shaft.edge_clearance(half_width, gap) + half_width;
                        inflate(item.footprint(), clearance)
                    }
                    _ => item.footprint(),
                },
            };
            let (across, along) = match world {
                Axis::Vertical => (paint.x, paint.y),
                Axis::Horizontal => (paint.y, paint.x),
            };
            if across[0] <= range[1]
                && range[0] <= across[1]
                && along[0] <= sweep[1]
                && sweep[0] <= along[1]
            {
                push(&mut blocked, across)?;
            }
            Ok(())
        };
        let _ = self.base.visit(|entry| -> LayoutResult<_> {
            work.visit(1)?;
            Ok(ControlFlow::Continue(match entry {
                BvhEntry::Node(bounds) => query.overlaps(bounds),
                BvhEntry::Item(item) => {
                    if query.overlaps(item.footprint())
                        && !matches!(item.owner, Owner::Wire(wire) if self.is_wire_live(wire))
                    {
                        project(item)?;
                    }
                    true
                }
            }))
        })?;
        let mut error = None;
        self.visit_live(
            query,
            0,
            |item| match project(item) {
                Ok(()) => ControlFlow::Continue(()),
                Err(err) => {
                    error = Some(err);
                    ControlFlow::Break(())
                }
            },
            work,
        )?;
        if let Some(error) = error {
            return Err(error);
        }
        work.charge_sort(blocked.len())?;
        blocked.sort_unstable_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
        let mut free = reserved(blocked.len() + 1)?;
        let mut cursor = range[0];
        for [lo, hi] in blocked {
            work.visit(1)?;
            if lo > cursor {
                free.push([cursor, lo.next_down()]);
            }
            cursor = cursor.max(hi.next_up());
        }
        if cursor <= range[1] {
            free.push([cursor, range[1]]);
        }
        Ok(free)
    }

    /// Checks a wire footprint `(ink, paint)` against the unified scene (static bodies/headers +
    /// non-replaced base wires + all active live wires), returning crossing count if clear.
    fn route_clearance(
        &self,
        ink: Bounds,
        terminals: &[usize],
        ignore: impl Fn(Owner) -> bool,
        wire_clear: impl Fn(&Occupied) -> Option<usize>,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<usize>> {
        let gap = self.spacing.edge;
        let ignored_base = |o| ignore(o) || matches!(o, Owner::Wire(id) if self.is_wire_live(id));
        let Some(mut crossings) = check_bvh(
            &self.base,
            ink,
            gap,
            terminals,
            ignored_base,
            &wire_clear,
            work,
        )?
        else {
            return Ok(None);
        };
        let guarded = inflate(ink, gap);
        let ok = self.visit_live(
            guarded,
            0,
            |it| {
                if ignore(it.owner) {
                    return ControlFlow::Continue(());
                }
                match wire_clear(it) {
                    Some(c) => {
                        crossings = crossings.saturating_add(c);
                        ControlFlow::Continue(())
                    }
                    None => ControlFlow::Break(()),
                }
            },
            work,
        )?;
        Ok(ok.then_some(crossings))
    }

    /// Validates an orthogonal route segment `a -> b` and returns its crossing count if clear.
    pub(super) fn segment_clearance(
        &self,
        a: Point,
        b: Point,
        wire_id: usize,
        terminals: [usize; 2],
        ends: [Option<usize>; 2],
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<usize>> {
        let bounds = Bounds::between(a, b);
        if a == b || bounds.has_area() {
            return Ok(None);
        }
        let WireInfo { pair, half_width } = self.wire_info(wire_id);
        let paint = Paint::segment(a, b, ends, half_width);
        self.route_clearance(
            paint.footprint(bounds),
            &terminals,
            |o| o == Owner::Wire(wire_id),
            |it| {
                if let Owner::Wire(other) = it.owner
                    && pair.is_some()
                    && self.wire_info(other).pair == pair
                    && let (Paint::Shaft(s), Paint::Shaft(o)) = (paint, it.paint)
                    && s.axis != o.axis
                    && bounds.overlaps(it.bounds)
                    && !s
                        .ends
                        .iter()
                        .flatten()
                        .any(|&(node, _)| o.ends.iter().flatten().any(|&(other, _)| other == node))
                {
                    // Rounded corners can turn a bend touching a sibling shaft into a cross.
                    return None;
                }
                wire_clearance((bounds, paint), it, self.spacing.edge)
            },
            work,
        )
    }

    fn wire_info(&self, wire: usize) -> WireInfo {
        self.wires.get(wire).copied().unwrap_or_default()
    }

    /// Validates a terminal marker footprint, returning `Ok(Some(footprint))` when clear or
    /// `Ok(None)` when blocked.
    pub(super) fn marker_clearance(
        &self,
        (wire_id, end): (usize, usize),
        contact: Contact,
        metric: MarkerMetrics,
        (terminals, rect): ([usize; 2], Rect),
        strict_markers: bool,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Option<Bounds>>> {
        let slot = terminals[end];
        let Some(fp) = marker_fp(contact, metric, Some((&self.graph.nodes[slot], rect))) else {
            return Ok(Some(None));
        };
        let ignore = |o| o == Owner::Wire(wire_id) || o == Owner::Body(slot);
        let paint = Paint::Marker {
            end: (slot, end),
            at: contact.at,
        };
        if self
            .route_clearance(
                fp,
                &terminals,
                ignore,
                |it| {
                    if strict_markers && matches!(it.paint, Paint::Marker { .. }) {
                        (!fp.overlaps(it.bounds)).then_some(0)
                    } else {
                        wire_clearance((fp, paint), it, self.spacing.edge)
                    }
                },
                work,
            )?
            .is_none()
        {
            return Ok(None);
        }
        Ok(Some(Some(fp)))
    }

    /// Checks a footprint strictly against live wires committed strictly after `mark`.
    #[cfg(test)]
    pub(super) fn live_clearance_since(
        &self,
        mark: LiveMark,
        (ink, paint): (Bounds, Paint),
        wire_id: usize,
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        if !ink.finite() {
            return Ok(false);
        }
        let gap = self.spacing.edge;
        let guarded = inflate(paint.footprint(ink), gap);
        self.visit_live(
            guarded,
            mark.0,
            |it| {
                if it.owner == Owner::Wire(wire_id) {
                    return ControlFlow::Continue(());
                }
                if wire_clearance((ink, paint), it, gap).is_some() {
                    ControlFlow::Continue(())
                } else {
                    ControlFlow::Break(())
                }
            },
            work,
        )
    }

    /// Checks a box footprint strictly (zero crossings permitted) against the unified scene.
    pub(super) fn strict_clear(
        &self,
        ink: Bounds,
        terminals: &[usize],
        ignore: impl Fn(Owner) -> bool,
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        self.strict_footprint_clear((ink, Paint::Box), terminals, ignore, work)
    }

    pub(super) fn strict_footprint_clear(
        &self,
        (bounds, paint): Footprint,
        terminals: &[usize],
        ignore: impl Fn(Owner) -> bool,
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        Ok(self
            .route_clearance(
                paint.footprint(bounds),
                terminals,
                ignore,
                |it| {
                    strict_separation((bounds, paint), (it.bounds, it.paint), self.spacing.edge)
                        .then_some(0)
                },
                work,
            )?
            .is_some())
    }

    /// Checks whether a candidate shifted node `body` clears sibling nodes (`spacing.node`),
    /// headers (`spacing.edge`), and active wires (`spacing.edge`) across base and live layers.
    pub(super) fn body_clear(
        &self,
        body: Bounds,
        node_slot: usize,
        ignore_wire_a: usize,
        ignore_wire_b: Option<usize>,
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        let body_nodes = inflate(body, self.spacing.node);
        let body_ink = inflate(body, self.spacing.edge);
        let query = body_nodes.union(body_ink);
        let wire_ignored = |wid| wid == ignore_wire_a || ignore_wire_b == Some(wid);
        let base_ok = clear_bvh(
            &self.base,
            query,
            |it| match it.owner {
                Owner::Body(o) => o == node_slot || !body_nodes.overlaps_strictly(it.bounds),
                Owner::Header => !body_ink.overlaps_strictly(it.bounds),
                Owner::Wire(wid) => {
                    wire_ignored(wid)
                        || self.is_wire_live(wid)
                        || !body_ink.overlaps_strictly(it.footprint())
                }
            },
            work,
        )?;
        if !base_ok {
            return Ok(false);
        }
        self.visit_live(
            body_ink,
            0,
            |it| {
                if matches!(it.owner, Owner::Wire(wid) if wire_ignored(wid))
                    || !body_ink.overlaps_strictly(it.footprint())
                {
                    ControlFlow::Continue(())
                } else {
                    ControlFlow::Break(())
                }
            },
            work,
        )
    }

    /// Checks whether a shifted outer-rail lane title clears all static obstacles, opposite outer
    /// title, and all active wires (both base and live).
    pub(super) fn title_clear(
        &self,
        title: Bounds,
        lane: usize,
        wire_id: usize,
        opposite_title: Option<Bounds>,
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        if !title.finite() || opposite_title.is_some_and(|o| title.overlaps(o)) {
            return Ok(false);
        }
        let base_ok = clear_bvh(
            &self.base,
            title,
            |it| match it.owner {
                Owner::Header => matches!(it.paint, Paint::LaneHeader(i) if i == lane),
                Owner::Wire(w) => w == wire_id || self.is_wire_live(w),
                Owner::Body(_) => false,
            },
            work,
        )?;
        if !base_ok {
            return Ok(false);
        }
        self.visit_live(
            title,
            0,
            |it| {
                if it.owner == Owner::Wire(wire_id) {
                    ControlFlow::Continue(())
                } else {
                    ControlFlow::Break(())
                }
            },
            work,
        )
    }

    pub(super) fn contact(
        &self,
        wire: &Wire,
        end: usize,
        slot: usize,
        side: Side,
    ) -> Option<Contact> {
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

    pub(super) fn place_label(
        &self,
        id: usize,
        size: Size,
        points: &[Point],
        guards: [f64; 2],
        prefer_cross: Option<Axis>,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Point>> {
        let mut cands = [(false, 0.0_f64, Point::default()); 7];
        let mut count = 0;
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
            if room <= if horiz { size.width } else { size.height } {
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
            let preferred = prefer_cross == Some(leg_axis);
            cands[count] = (preferred, room, at);
            count += 1;
            if count == cands.len() {
                break;
            }
        }
        // Check highest-scoring legs first; the first clear leg is guaranteed optimal.
        cands[..count].sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.total_cmp(&a.1)));
        for &(_, _, at) in &cands[..count] {
            if self.strict_clear(
                Bounds::centered(at, size),
                &[],
                |o| o == Owner::Wire(id),
                work,
            )? {
                return Ok(Some(at));
            }
        }
        Ok(None)
    }

    pub(super) fn propose(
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
            let req = runway(runways[end], self.spacing)?;
            if !fits_runway(contacts[end], next, req) {
                return Ok(None);
            }
            let Some(fp) = self.marker_clearance(
                (id, end),
                contacts[end],
                metrics[end],
                (slots, rects[end]),
                false,
                work,
            )?
            else {
                return Ok(None);
            };
            ink[end] = fp;
            guards[end] = req;
        }
        let mut crossings = 0_usize;
        for (i, leg) in points.windows(2).enumerate() {
            let [a, b] = [leg[0], leg[1]];
            let ends = [
                (i == 0).then_some(slots[0]),
                (i + 2 == points.len()).then_some(slots[1]),
            ];
            let Some(c) = self.segment_clearance(a, b, id, slots, ends, work)? else {
                return Ok(None);
            };
            crossings = crossings.saturating_add(c);
        }
        let mut label = None;
        if let Some(sz) = wire.spec.label {
            let Some(at) = self.place_label(id, sz, points, guards, prefer_label_axis, work)?
            else {
                return Ok(None);
            };
            let b = Bounds::centered(at, sz);
            if ink.iter().flatten().any(|&m| b.overlaps(m)) {
                return Ok(None);
            }
            ink[2] = Some(b);
            label = Some(at);
        }
        let knots = build_knots(points, source.side.axis(), work)?;
        Ok(Some(Proposal {
            id,
            slots,
            contacts,
            points: knots,
            label,
            ink,
            half_width: wire.spec.shaft_width * 0.5,
            crossings,
            outer: None,
            side_margins: [None; 2],
        }))
    }

    #[cfg(test)]
    pub(super) fn for_test(
        graph: &'a Graph,
        nodes: &'a [Rect],
        spacing: &'a Spacing,
        wire_count: usize,
        base_wires: &[(usize, Point, Point)],
        work: &mut Work<'_>,
    ) -> LayoutResult<Self> {
        let mut occ = reserved(nodes.len() + base_wires.len())?;
        for (slot, &rect) in nodes.iter().enumerate() {
            let b = Bounds::of(rect);
            if b.has_area() {
                add_fp(&mut occ, Owner::Body(slot), b, Paint::Box)?;
            }
        }
        for &(wire_id, a, b) in base_wires {
            let half_width = graph
                .edges
                .get(wire_id)
                .map_or(0.0, |edge| edge.shaft_width * 0.5);
            add_fp(
                &mut occ,
                Owner::Wire(wire_id),
                Bounds::between(a, b),
                Paint::segment(a, b, [None, None], half_width),
            )?;
        }
        let base = Bvh::build_with_work(occ, Occupied::footprint, work)?;
        let mut wires = reserved(graph.edges.len())?;
        wires.extend(graph.edges.iter().map(|edge| WireInfo {
            pair: None,
            half_width: edge.shaft_width * 0.5,
        }));
        Ok(Self {
            graph,
            nodes,
            spacing,
            base,
            wires: std::borrow::Cow::Owned(wires),
            wire_gen: filled(wire_count, 0)?,
            next_gen: 0,
            live: Vec::new(),
            live_levels: Vec::new(),
            live_mask: 0,
            live_indexed: 0,
        })
    }
}

fn build_base_bvh(
    ctx: &Pass<'_>,
    graph: &Graph,
    nodes: &[Rect],
    lanes: &Lanes<'_>,
    frames: FrameView<'_>,
    (wires, deferred, info): (&[Wire], &[bool], &[WireInfo]),
    work: &mut Work<'_>,
) -> LayoutResult<Bvh<Occupied>> {
    let mut occ = reserved(nodes.len())?;
    let root = &ctx.hierarchy.levels[ctx.graph.groups.len()];
    for (slot, (&rect, item)) in nodes.iter().zip(&root.items).enumerate() {
        work.visit(1)?;
        let b = Bounds::of(rect);
        if let crate::Endpoint::Group(id) = item {
            let child = frames.get(id.0 as usize).expect("solved lane group");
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
    for (id, (w, spec)) in wires.iter().zip(info).enumerate() {
        work.visit(1)?;
        // Compound boundary routes have already been solved around the foreign shells.
        if deferred.get(id).copied().unwrap_or(false) && spec.pair.is_some() {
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
                    Paint::segment(a, b, ends, spec.half_width),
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
    Bvh::build_with_work(occ, Occupied::footprint, work)
}

/// Mutual-clearance spatial index for greedy acceptance of node-alignment plans.
pub(super) struct AlignmentConflictIndex {
    bvh: Bvh<Occupied>,
}

#[derive(Default)]
pub(super) struct AlignmentConflictBuilder {
    items: Vec<Occupied>,
}

impl AlignmentConflictBuilder {
    pub(super) fn record_plan(
        &mut self,
        plan_index: usize,
        body: Rect,
        straight: &Proposal,
        tail: &[Option<Footprint>],
    ) -> LayoutResult<()> {
        add_fp(
            &mut self.items,
            Owner::Body(plan_index),
            Bounds::of(body),
            Paint::Box,
        )?;
        for (b, p) in straight.footprints() {
            add_fp(&mut self.items, Owner::Wire(plan_index), b, p)?;
        }
        for &(b, paint) in tail.iter().flatten() {
            add_fp(&mut self.items, Owner::Wire(plan_index), b, paint)?;
        }
        Ok(())
    }

    pub(super) fn build(self, work: &mut Work<'_>) -> LayoutResult<AlignmentConflictIndex> {
        Ok(AlignmentConflictIndex {
            bvh: Bvh::build_with_work(self.items, Occupied::footprint, work)?,
        })
    }
}

impl AlignmentConflictIndex {
    pub(super) fn plan_clear(
        &self,
        body_rect: Rect,
        straight: &Proposal,
        tail: &[Option<Footprint>],
        spacing: &Spacing,
        accepted: &[bool],
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        let inactive = |o| match o {
            Owner::Body(p) | Owner::Wire(p) => !accepted[p],
            Owner::Header => true,
        };
        let body = Bounds::of(body_rect);
        let body_nodes = inflate(body, spacing.node);
        let body_ink = inflate(body, spacing.edge);
        let body_ok = clear_bvh(
            &self.bvh,
            body_nodes.union(body_ink),
            |it| {
                let guard = match it.owner {
                    Owner::Body(_) => body_nodes,
                    _ => body_ink,
                };
                inactive(it.owner) || !guard.overlaps_strictly(it.footprint())
            },
            work,
        )?;
        if !body_ok {
            return Ok(false);
        }
        for (bounds, paint) in straight.footprints().chain(tail.iter().flatten().copied()) {
            if check_bvh(
                &self.bvh,
                paint.footprint(bounds),
                spacing.edge,
                &[],
                inactive,
                |it| {
                    strict_separation((bounds, paint), (it.bounds, it.paint), spacing.edge)
                        .then_some(0)
                },
                work,
            )?
            .is_none()
            {
                return Ok(false);
            }
        }
        Ok(true)
    }
}
