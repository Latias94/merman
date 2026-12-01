//! Shared face-port spans, marker-aware port spreading, PAVA projection, spine centering,
//! exterior side-port docking, and parallel-pair balancing.

use super::{
    Component, Csr, Expanded, Kind, acyclic::Orientation, diamond_offset, position,
    to_canonical_port,
};
use crate::scratch::{capacity_bytes, clear_reserve};
use crate::work::{LayoutResult, Work, filled, push, reserved};
use crate::{
    Axis, Direction, Graph, LayoutError, MIN_MARKER_LEAD as LEAD, NodeSpec, Options, PortSideHint,
    Rect, ShapeContourHint, Side, Spacing, WorkError,
};

#[derive(Clone, Copy, Debug)]
pub(super) struct Interval {
    pub(super) lo: f64,
    pub(super) hi: f64,
}

impl Interval {
    pub(super) const ALL: Self = Self {
        lo: f64::NEG_INFINITY,
        hi: f64::INFINITY,
    };

    pub(super) fn intersect(self, other: Self) -> Self {
        Self {
            lo: self.lo.max(other.lo),
            hi: self.hi.min(other.hi),
        }
    }

    pub(super) fn closest(self, x: f64) -> Option<f64> {
        (self.lo <= self.hi).then(|| x.clamp(self.lo, self.hi))
    }

    pub(super) fn contains(self, x: f64) -> bool {
        self.lo <= x && x <= self.hi
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PortRole {
    Leaves,
    Arrives,
    Held,
}

#[derive(Debug)]
pub(super) struct Pool {
    mean: f64,
    count: usize,
    weight: f64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ZeroGap {
    Equal,
    Ordered,
}

pub(super) fn pava(
    values: &mut [f64],
    gap: &[f64],
    bounds: Interval,
    zero_gap: ZeroGap,
    pools: &mut Vec<Pool>,
) -> bool {
    weighted_pava(values, gap, bounds, zero_gap, pools, |_| 1.0)
}

/// Subtract cumulative separations to turn ordered coordinates into an isotonic sequence.
pub(super) fn weighted_pava(
    values: &mut [f64],
    gap: &[f64],
    bounds: Interval,
    zero_gap: ZeroGap,
    pools: &mut Vec<Pool>,
    weight: impl Fn(usize) -> f64,
) -> bool {
    if values.is_empty() {
        return true;
    }
    if bounds.contains(values[0])
        && bounds.contains(values[values.len() - 1])
        && values.windows(2).zip(gap.iter().skip(1)).all(|(pair, &g)| {
            if zero_gap == ZeroGap::Equal && g == 0.0 {
                pair[0] == pair[1]
            } else {
                pair[1] - pair[0] >= g
            }
        })
    {
        return true;
    }
    let total = gap.iter().skip(1).sum::<f64>();
    let hi = bounds.hi - total;
    if bounds.lo.is_nan() || hi.is_nan() || bounds.lo > hi {
        return false;
    }
    pools.clear();
    let mut before = 0.0;
    for (i, &target) in values.iter().enumerate() {
        if i > 0 {
            before += gap[i];
        }
        pools.push(Pool {
            mean: target - before,
            count: 1,
            weight: weight(i),
        });
        let mut together = zero_gap == ZeroGap::Equal && i > 0 && gap[i] == 0.0;
        while pools.len() > 1 {
            let last = pools.len() - 1;
            if !together && pools[last - 1].mean <= pools[last].mean {
                break;
            }
            let right = pools.pop().unwrap();
            let left = pools.last_mut().unwrap();
            left.count += right.count;
            left.weight += right.weight;
            left.mean += (right.mean - left.mean) * (right.weight / left.weight);
            together = false;
        }
    }
    before = 0.0;
    let mut i = 0;
    for pool in pools.iter() {
        let level = pool.mean.clamp(bounds.lo, hi);
        for _ in 0..pool.count {
            if i > 0 {
                before += gap[i];
            }
            values[i] = level + before;
            i += 1;
        }
    }
    true
}

#[inline]
pub(super) fn marker_pair_clearance(a: f64, b: f64) -> f64 {
    if a > 0.0 || b > 0.0 {
        0.5 * a + 0.5 * b + 4.0
    } else {
        0.0
    }
}

#[inline]
pub(super) fn measured_face_span(node: &NodeSpec, side_axis: Axis) -> Option<f64> {
    if side_axis == Axis::Horizontal {
        node.perpendicular_port_span.or(node.port_span)
    } else {
        node.port_span
    }
}

#[inline]
pub(super) fn face_port_span(
    node: &NodeSpec,
    side_axis: Axis,
    face_len: f64,
    corner_clearance: f64,
) -> f64 {
    measured_face_span(node, side_axis)
        .unwrap_or((face_len - 2.0 * corner_clearance).max(0.0))
        .min(face_len)
}

#[inline]
pub(super) fn flow_port_span(node: &NodeSpec, width: f64, corner_clearance: f64) -> f64 {
    face_port_span(node, Axis::Vertical, width, corner_clearance)
}

/// A perpendicular attachment contributes the face's x to BK; its offset along y belongs
/// to the terminal stub router. An explicit zero is just as fixed as a nonzero offset.
pub(super) fn held_offset(
    dir: Direction,
    node: &NodeSpec,
    width: f64,
    natural: Side,
    hint: PortSideHint,
) -> Option<f64> {
    let (face, fixed) = match to_canonical_port(dir, hint) {
        PortSideHint::Auto => (natural, None),
        PortSideHint::Side(s) => (s, None),
        PortSideHint::FixedOffset { side, offset } => (side, Some(offset)),
    };
    match face {
        Side::Left => Some(-width * 0.5),
        Side::Right => Some(width * 0.5),
        Side::Top | Side::Bottom => fixed.or_else(|| {
            if let Some(y) = node.anchor_y
                && matches!(dir, Direction::Left | Direction::Right)
            {
                Some(y - node.size.height * 0.5)
            } else {
                (face != natural).then_some(0.0)
            }
        }),
    }
}

/// Proportionally expand positive adjacent port gaps whose marker clearance exceeds `requested`,
/// staying within `avail` (and optionally trimming ULP overshoot against `trim_bounds`).
pub(super) fn expand_marker_gaps(
    gaps: &mut [f64],
    avail: f64,
    requested: f64,
    trim_bounds: Option<Interval>,
    marker_clear: impl Fn(usize) -> f64,
) {
    if gaps.is_empty() || avail <= 0.0 || avail.is_nan() {
        return;
    }
    let pair_need = |idx: usize, base: f64| {
        if base > 0.0 {
            let clear = marker_clear(idx);
            if clear > requested {
                return base.max(clear.min(avail));
            }
        }
        base
    };
    let (mut base_sum, mut target_sum) = (0.0, 0.0);
    for (idx, &base) in gaps.iter().enumerate() {
        base_sum += base;
        target_sum += pair_need(idx, base);
    }
    if !(target_sum > base_sum && target_sum.is_finite()) {
        return;
    }
    let scale = if target_sum > avail {
        ((avail - base_sum).max(0.0) / (target_sum - base_sum)).clamp(0.0, 1.0)
    } else {
        1.0
    };
    for (idx, step) in gaps.iter_mut().enumerate() {
        let need = pair_need(idx, *step);
        if need > *step {
            *step += scale * (need - *step);
        }
    }
    let Some(bounds) = trim_bounds else {
        return;
    };
    for _ in 0..8 {
        let total: f64 = gaps.iter().sum();
        if bounds.lo <= bounds.hi - total {
            break;
        }
        let excess = (bounds.lo - (bounds.hi - total)).max(0.0);
        let mut count = gaps
            .iter()
            .enumerate()
            .filter(|&(i, &step)| step > 0.0 && marker_clear(i) > requested)
            .count();
        let only_expanded = count > 0;
        if !only_expanded {
            count = gaps.iter().filter(|&&step| step > 0.0).count();
        }
        if count == 0 {
            break;
        }
        let trim = excess / count as f64;
        for (i, step) in gaps.iter_mut().enumerate() {
            if *step > 0.0 && (!only_expanded || marker_clear(i) > requested) {
                let shrunk = (*step - trim).max(0.0);
                *step = if shrunk < *step {
                    shrunk
                } else {
                    step.next_down().max(0.0)
                };
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Spine port centering (prefer the short forward path when exterior lanes exist)
// ---------------------------------------------------------------------------

#[derive(Debug, Default)]
pub(super) struct SpinePorts {
    anchors: Vec<[Option<u32>; 2]>,
    pending: Vec<PendingFace>,
}

#[derive(Debug)]
struct PendingFace {
    side: usize,
    anchor: u32,
    span: f64,
    ports: Vec<FacePort>,
}

#[derive(Clone, Copy, Debug)]
struct FacePort {
    segment: u32,
    natural_offset: f64,
    marker_width: f64,
    lane: Option<usize>,
}

#[derive(Clone, Copy, Default)]
struct SpineSegment {
    short_forward: bool,
    marker_width: [f64; 2],
    lane: Option<usize>,
}

#[derive(Clone, Copy)]
struct Centering {
    slot: usize,
    pitch: f64,
}

impl Centering {
    fn fit(
        ports: impl Iterator<Item = FacePort>,
        anchor: u32,
        span: f64,
        spacing: &Spacing,
    ) -> Option<Self> {
        let (mut slot, mut count, mut prev_w) = (None, 0, None::<f64>);
        let mut required = spacing.min_port_pitch;
        for port in ports {
            if port.segment == anchor {
                slot = Some(count);
            }
            if let Some(w) = prev_w {
                required = required.max(w * 0.5 + port.marker_width * 0.5);
            }
            prev_w = Some(port.marker_width);
            count += 1;
        }
        let slot = slot?;
        let steps = slot.max(count - 1 - slot);
        if steps == 0 {
            return Some(Self { slot, pitch: 0.0 });
        }
        let pitch = spacing
            .port_pitch
            .max(required)
            .min(span * 0.5 / steps as f64);
        (pitch > 0.0 && pitch >= required).then_some(Self { slot, pitch })
    }

    fn apply(self, segments: impl Iterator<Item = u32>, offsets: &mut [f64]) {
        for (i, edge) in segments.enumerate() {
            offsets[edge as usize] = (i as f64 - self.slot as f64) * self.pitch;
        }
    }
}

impl SpinePorts {
    #[cfg(test)]
    pub(super) fn reserve_for_test(&mut self, slots: usize) {
        self.anchors.reserve_exact(slots);
    }

    pub(super) fn clear(&mut self) {
        self.anchors.clear();
        self.pending.clear();
    }

    pub(super) fn retained_bytes(&self) -> usize {
        capacity_bytes(&self.anchors)
            + capacity_bytes(&self.pending)
            + self
                .pending
                .iter()
                .map(|face| capacity_bytes(&face.ports))
                .sum::<usize>()
    }

    pub(super) fn centered(&self, node: usize, side: usize, segment: usize) -> bool {
        self.anchors
            .get(node)
            .is_some_and(|sides| sides[side] == Some(segment as u32))
    }

    pub(super) fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    pub(super) fn resolve(
        &mut self,
        mut offsets: [&mut [f64]; 2],
        spacing: &Spacing,
        docked: impl Fn(usize, usize) -> bool,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        for face in self.pending.drain(..) {
            work.visit(2 * face.ports.len())?;
            let end = 1 - face.side;
            let on_face = || {
                face.ports
                    .iter()
                    .copied()
                    .filter(|port| port.lane.is_none_or(|edge| !docked(edge, end)))
            };
            let offsets = &mut offsets[face.side];
            if let Some(centered) = Centering::fit(on_face(), face.anchor, face.span, spacing) {
                centered.apply(on_face().map(|port| port.segment), offsets);
            } else {
                for port in on_face() {
                    offsets[port.segment as usize] = port.natural_offset;
                }
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn center_face(
        &mut self,
        (vertex, side, span): (usize, usize, f64),
        ids: &[u32],
        roles: &[PortRole],
        offsets: &mut [f64],
        segments: &[SpineSegment],
        spacing: &Spacing,
        allow_side: bool,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        if ids.len() < 2 || span <= 0.0 || ids.iter().any(|&e| roles[e as usize] == PortRole::Held)
        {
            return Ok(());
        }
        let mut forwards = ids
            .iter()
            .enumerate()
            .filter(|&(_, &e)| segments[e as usize].short_forward);
        let Some((slot, &anchor)) = forwards.next() else {
            return Ok(());
        };
        if forwards.next().is_some() {
            return Ok(());
        }
        work.visit(3 * ids.len())?;
        let ports = || {
            ids.iter().map(|&segment| {
                let info = segments[segment as usize];
                FacePort {
                    segment,
                    natural_offset: offsets[segment as usize],
                    marker_width: info.marker_width[side],
                    lane: info.lane,
                }
            })
        };
        let centered = if let Some(centered) = Centering::fit(ports(), anchor, span, spacing) {
            centered
        } else if allow_side
            && Centering::fit(ports().filter(|p| p.lane.is_none()), anchor, span, spacing).is_some()
        {
            work.charge(ids.len() + 1)?;
            let mut members = reserved(ids.len())?;
            members.extend(ports());
            push(
                &mut self.pending,
                PendingFace {
                    side,
                    anchor,
                    span,
                    ports: members,
                },
            )?;
            Centering {
                slot,
                pitch: span * 0.5 / slot.max(ids.len() - 1 - slot) as f64,
            }
        } else {
            return Ok(());
        };
        centered.apply(ids.iter().copied(), offsets);
        self.anchors[vertex][side] = Some(anchor);
        Ok(())
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn prefer_spine(
    pred: &mut Csr,
    succ: &mut Csr,
    g: &Expanded,
    (component, orientation): (&Component, &Orientation),
    graph: &Graph,
    spacing: &Spacing,
    (source, target): (&mut [f64], &mut [f64]),
    (starts, ends): (&[PortRole], &[PortRole]),
    spine: &mut SpinePorts,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    if g.exterior_lanes.is_empty() {
        return Ok(());
    }
    work.charge(g.layers.len() + g.from.len() * 2 + g.rank.len())?;
    let mut rank_count = reserved(g.layers.len())?;
    let mut node_ranks = 0;
    for row in &g.layers {
        work.visit(row.len())?;
        node_ranks += usize::from(row.iter().any(|&v| g.kind[v as usize] == Kind::Node));
        rank_count.push(node_ranks);
    }
    let mut keep = filled(g.from.len(), true)?;
    let mut segments = filled(g.from.len(), SpineSegment::default())?;
    for lane in &g.exterior_lanes {
        work.visit(1)?;
        let bends = &g.chains[lane.edge];
        for end in [g.pred.at(bends[1])[0], g.succ.at(bends[bends.len() - 2])[0]] {
            keep[end as usize] = false;
            segments[end as usize].lane = Some(lane.edge);
        }
    }
    let mut first = 0;
    for (edge, chain) in g.chains.iter().enumerate() {
        work.visit(1)?;
        if g.direct[edge] {
            continue;
        }
        let last = first + chain.len() - 2;
        let (from, to) = (chain[0], *chain.last().unwrap());
        let short = !orientation.reversed[edge]
            && rank_count[g.rank[to as usize] as usize]
                == rank_count[g.rank[from as usize] as usize] + 1;
        segments[first].short_forward = short;
        segments[last].short_forward = short;
        let spec = &graph.edges[component.links[edge].edge as usize];
        let mut widths = [spec.end_marker.width, spec.start_marker.width];
        if orientation.reversed[edge] {
            widths.swap(0, 1);
        }
        segments[first].marker_width[1] = widths[1];
        segments[last].marker_width[0] = widths[0];
        first = last + 1;
    }
    let can_center = !g.direct.contains(&true);
    let allow_side = can_center && side_docking_allowed(g, component, graph, work)?;
    if can_center {
        work.charge(component.nodes.len())?;
        clear_reserve(&mut spine.anchors, component.nodes.len())?;
        spine.anchors.resize(component.nodes.len(), [None; 2]);
    }
    for (vertex, node) in component.nodes.iter().enumerate() {
        work.visit(1)?;
        if g.kind[vertex] != Kind::Node {
            continue;
        }
        let span = flow_port_span(node, g.width[vertex], spacing.corner_clearance);
        for (side, (ids, roles, offsets)) in [
            (pred.at(vertex as u32), ends, &mut *target),
            (succ.at(vertex as u32), starts, &mut *source),
        ]
        .into_iter()
        .enumerate()
        {
            work.visit(ids.len() * 2)?;
            if can_center {
                spine.center_face(
                    (vertex, side, span),
                    ids,
                    roles,
                    offsets,
                    &segments,
                    spacing,
                    allow_side,
                    work,
                )?;
            }
            if ids.iter().any(|&e| segments[e as usize].short_forward) {
                for &e in ids {
                    keep[e as usize] &= segments[e as usize].short_forward;
                }
            }
        }
    }
    for list in [pred, succ] {
        let mut write = 0;
        for v in 0..g.rank.len() {
            work.visit(1)?;
            let (start, end) = (list.start[v] as usize, list.start[v + 1] as usize);
            list.start[v] = write as u32;
            work.visit(end - start)?;
            for read in start..end {
                let edge = list.entries[read];
                if keep[edge as usize] {
                    list.entries[write] = edge;
                    write += 1;
                }
            }
        }
        *list.start.last_mut().unwrap() = write as u32;
        list.entries.truncate(write);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Exterior side-port docking
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
pub(super) struct SidePort {
    pub(super) side: Side,
    pub(super) rail: f64,
}

impl SidePort {
    pub(super) fn contact(self, node: Rect) -> f64 {
        match self.side {
            Side::Left => node.x,
            Side::Right => node.x + node.width,
            _ => unreachable!("exterior side ports are horizontal"),
        }
    }
}

pub(super) fn side_docking_allowed(
    g: &Expanded,
    c: &Component,
    graph: &Graph,
    work: &mut Work<'_>,
) -> LayoutResult<bool> {
    work.visit(g.direct.len() + c.links.len())?;
    Ok(c.loops.is_empty()
        && !g.direct.contains(&true)
        && c.links.iter().all(|link| {
            let edge = &graph.edges[link.edge as usize];
            edge.source_port == PortSideHint::Auto
                && edge.target_port == PortSideHint::Auto
                && edge.start_label.is_none()
                && edge.end_label.is_none()
        }))
}

struct SideChannels<'a> {
    component: &'a Component,
    options: &'a Options,
    x: &'a [f64],
    used: Vec<(u32, f64, f64)>,
}

impl SideChannels<'_> {
    fn reserve(
        &mut self,
        g: &mut Expanded,
        vertex: u32,
        port: SidePort,
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        let rank = g.rank[vertex as usize];
        let row = &g.layers[rank as usize];
        let half_width = g.width[vertex as usize] * 0.5;
        let contact = self.x[vertex as usize]
            + if port.side == Side::Left {
                -half_width
            } else {
                half_width
            };
        let (lo, hi) = (contact.min(port.rail), contact.max(port.rail));
        let pad = self.options.spacing.edge * 0.5;
        work.visit(row.len() + self.used.len())?;
        if row.iter().any(|&peer| {
            if peer == vertex {
                return false;
            }
            let (left, right) = position::extents(g, self.component, self.options, peer);
            let p = self.x[peer as usize];
            lo - pad <= p + right && p - left <= hi + pad
        }) || self
            .used
            .iter()
            .any(|&(r, left, right)| r == rank && lo - pad <= right && left <= hi + pad)
        {
            return Ok(false);
        }
        work.charge(1)?;
        push(&mut self.used, (rank, lo, hi))?;
        work.visit(row.len())?;
        for &peer in row {
            g.keep[peer as usize] = true;
        }
        Ok(true)
    }
}

pub(super) fn attach_side_ports(
    g: &mut Expanded,
    c: &Component,
    orientation: &Orientation,
    graph: &Graph,
    options: &Options,
    x: &[f64],
    work: &mut Work<'_>,
) -> LayoutResult<Vec<[Option<SidePort>; 2]>> {
    let mut side_ports = Vec::new();
    let mut channels = SideChannels {
        component: c,
        options,
        x,
        used: Vec::new(),
    };
    let allow_side = !g.exterior_lanes.is_empty() && side_docking_allowed(g, c, graph, work)?;
    if allow_side {
        work.charge(c.links.len())?;
        side_ports = filled(c.links.len(), [None; 2])?;
    }
    let half_separation = options.spacing.edge * 0.5;
    for i in 0..g.exterior_lanes.len() {
        let lane = &g.exterior_lanes[i];
        let edge = lane.edge;
        let chain = &g.chains[edge];
        let last = chain.len() - 1;
        let vertices = [chain[0], chain[last]];
        let segments = [g.pred.at(chain[1])[0], g.succ.at(chain[last - 1])[0]];
        let rail = x[chain[1] as usize];
        let spec = &graph.edges[c.links[edge].edge as usize];
        let mut markers = [spec.start_marker, spec.end_marker];
        let mut hints = [spec.source_port, spec.target_port];
        if orientation.reversed[edge] {
            markers.swap(0, 1);
            hints.swap(0, 1);
        }
        let side = if lane.right { Side::Right } else { Side::Left };
        let sign = if lane.right { 1.0 } else { -1.0 };
        for end in 0..2 {
            work.visit(1)?;
            let v = vertices[end];
            let i = v as usize;
            let node = &c.nodes[i];
            if hints[end] != PortSideHint::Auto || node.anchor_y.is_some() {
                continue;
            }
            let want = rail - x[i];
            let span = flow_port_span(node, g.width[i], options.spacing.corner_clearance);
            let segment = segments[end];
            let (siblings, offsets) = if end == 0 {
                (g.succ.at(v), &mut g.source_offset)
            } else {
                (g.pred.at(v), &mut g.target_offset)
            };
            let offset = offsets[segment as usize];
            if want.abs() <= span * 0.5 {
                work.visit(siblings.len())?;
                if siblings.iter().all(|&sibling| {
                    if sibling == segment {
                        return true;
                    }
                    let old = offsets[sibling as usize] - offset;
                    let new = offsets[sibling as usize] - want;
                    old != 0.0 && new.signum() == old.signum() && new.abs() >= old.abs()
                }) {
                    offsets[segment as usize] = want;
                }
                continue;
            }
            let marker = markers[end];
            let side_span = face_port_span(
                node,
                Axis::Horizontal,
                g.height[i],
                options.spacing.corner_clearance,
            );
            if !allow_side
                || side_span < marker.width
                || g.height[i] == 0.0
                || sign * want - g.width[i] * 0.5
                    <= marker.length.max(LEAD) + half_separation.max(LEAD)
            {
                continue;
            }
            work.visit(siblings.len())?;
            if siblings.iter().any(|&sibling| {
                sibling != segment && sign * (offset - offsets[sibling as usize]) <= 0.0
            }) {
                continue;
            }
            let port = SidePort { side, rail };
            if channels.reserve(g, v, port, work)? {
                side_ports[edge][end] = Some(port);
            }
        }
    }
    attach_terminal_ports(g, orientation, graph, &mut channels, &mut side_ports, work)?;
    Ok(side_ports)
}

#[derive(Clone, Copy)]
struct Arrival {
    edge: usize,
    end: usize,
    port: SidePort,
    reach: f64,
}

#[derive(Clone, Copy, Default)]
struct TerminalFan {
    incoming: usize,
    held: [bool; 2],
    choices: [Option<Arrival>; 2],
}

fn attach_terminal_ports(
    g: &mut Expanded,
    orientation: &Orientation,
    graph: &Graph,
    channels: &mut SideChannels<'_>,
    side_ports: &mut Vec<[Option<SidePort>; 2]>,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    if graph.direction.axis() != Axis::Horizontal {
        return Ok(());
    }
    let c = channels.component;
    let spacing = channels.options.spacing;
    let small_circle = |node: &NodeSpec| {
        node.split_incoming_ports
            && node.contour == ShapeContourHint::Ellipse
            && node.size.width == node.size.height
            && node.size.width > 0.0
            && node.size.width <= 2.0 * spacing.port_pitch
            && node.anchor_y.is_none()
    };
    work.visit(c.nodes.len())?;
    if !c.nodes.iter().any(small_circle) {
        return Ok(());
    }
    work.charge(c.nodes.len())?;
    let mut fans = reserved(c.nodes.len())?;
    fans.extend(
        c.nodes
            .iter()
            .map(|node| small_circle(node).then(TerminalFan::default)),
    );
    for edge in &c.loops {
        work.visit(1)?;
        fans[edge.node as usize] = None;
    }
    for (edge, link) in c.links.iter().enumerate() {
        work.visit(1)?;
        let spec = &graph.edges[link.edge as usize];
        let reversed = orientation.reversed[edge];
        let ranked_side = side_ports.get(edge).copied().unwrap_or_default();
        for (semantic_end, (vertex, hint)) in
            [(link.from, spec.source_port), (link.to, spec.target_port)]
                .into_iter()
                .enumerate()
        {
            let Some(fan) = &mut fans[vertex as usize] else {
                continue;
            };
            let end = semantic_end ^ usize::from(reversed);
            let side = ranked_side[end].map(|port| port.side).or(
                match to_canonical_port(graph.direction, hint) {
                    PortSideHint::Auto => None,
                    PortSideHint::Side(side) | PortSideHint::FixedOffset { side, .. } => Some(side),
                },
            );
            match side {
                Some(Side::Left) => fan.held[0] = true,
                Some(Side::Right) => fan.held[1] = true,
                _ => {}
            }
            if semantic_end == 0 {
                continue;
            }
            fan.incoming += 1;
            let v = vertex as usize;
            if side.is_some() || g.direct[edge] || spec.end_marker.width > g.height[v] {
                continue;
            }
            let chain = &g.chains[edge];
            let previous = chain[if reversed { 1 } else { chain.len() - 2 }] as usize;
            let center = channels.x[v];
            let delta = channels.x[previous] - center;
            let lead = spec.marker_runways()[1].max(LEAD) + spacing.edge * 0.5;
            let reach = delta.abs() - g.width[v] * 0.5 - lead;
            if reach < 0.0 {
                continue;
            }
            let right = delta > 0.0;
            let choice = &mut fan.choices[usize::from(right)];
            if choice.is_none_or(|old| reach > old.reach) {
                let rail = center + (g.width[v] * 0.5 + lead).copysign(delta);
                if !rail.is_finite() {
                    return Err(WorkError::ArithmeticOverflow.into());
                }
                let side = if right { Side::Right } else { Side::Left };
                *choice = Some(Arrival {
                    edge,
                    end,
                    port: SidePort { side, rail },
                    reach,
                });
            }
        }
    }
    for (vertex, fan) in fans.into_iter().enumerate() {
        work.visit(1)?;
        let Some(fan) = fan.filter(|fan| fan.incoming >= 2) else {
            continue;
        };
        for (choice, held) in fan.choices.into_iter().zip(fan.held) {
            if let Some(choice) = choice
                && !held
                && channels.reserve(g, vertex as u32, choice.port, work)?
            {
                if side_ports.is_empty() {
                    work.charge(c.links.len())?;
                    *side_ports = filled(c.links.len(), [None; 2])?;
                }
                side_ports[choice.edge][choice.end] = Some(choice.port);
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Parallel-pair port balancing (deterministic, HashMap-free)
// ---------------------------------------------------------------------------

struct ParallelMember {
    nodes: [u32; 2],
    edge: usize,
    segments: Option<[usize; 2]>,
    order: [(f64, f64); 2],
}

fn contiguous_contacts(
    cache: &mut Vec<(u32, Vec<f64>)>,
    (indices, offsets): (&[u32], &[f64]),
    node: u32,
    [lo, hi]: [f64; 2],
    members: usize,
    work: &mut Work<'_>,
) -> LayoutResult<bool> {
    let pos = match cache.binary_search_by_key(&node, |&(id, _)| id) {
        Ok(pos) => pos,
        Err(pos) => {
            work.charge(indices.len())?;
            let mut contacts = reserved(indices.len())?;
            for &index in indices {
                work.visit(1)?;
                contacts.push(offsets[index as usize]);
            }
            work.charge_sort(contacts.len())?;
            contacts.sort_unstable_by(f64::total_cmp);
            work.check()?;
            cache
                .try_reserve(1)
                .map_err(|_| LayoutError::AllocationLimit)?;
            cache.insert(pos, (node, contacts));
            pos
        }
    };
    let contacts = &cache[pos].1;
    work.visit(2 * (contacts.len().ilog2() as usize + 1))?;
    let first = contacts.partition_point(|&x| x < lo);
    let last = contacts.partition_point(|&x| x <= hi);
    Ok(last - first == members)
}

/// Share one centered slot sequence between both ranked faces of a parallel pair, including
/// reverse occurrences and edges that bypass expansion when the dummy budget is exhausted.
pub(super) fn balance_parallel_ports(
    g: &mut Expanded,
    c: &Component,
    graph: &Graph,
    options: &Options,
    x: &[f64],
    side_ports: &[[Option<SidePort>; 2]],
    work: &mut Work<'_>,
) -> LayoutResult<Vec<[f64; 2]>> {
    if !g.has_local_parallel_links {
        return Ok(Vec::new());
    }
    work.visit(g.direct.len())?;
    let has_direct = g.direct.contains(&true);
    if g.rank.len() == c.nodes.len() && !has_direct {
        return Ok(Vec::new());
    }
    let mut direct_counts = Vec::new();
    if has_direct {
        work.charge(c.nodes.len())?;
        direct_counts = filled(c.nodes.len(), [0usize; 2])?;
        for (edge, chain) in g.chains.iter().enumerate() {
            work.visit(1)?;
            if g.direct[edge] {
                direct_counts[chain[0] as usize][0] += 1;
                direct_counts[*chain.last().unwrap() as usize][1] += 1;
            }
        }
    }
    let degree = |a: u32, b: u32| {
        [
            g.succ.at(a).len() + direct_counts.get(a as usize).map_or(0, |ends| ends[0]),
            g.pred.at(b).len() + direct_counts.get(b as usize).map_or(0, |ends| ends[1]),
        ]
    };
    let mut members = Vec::new();
    let mut next = 0;
    for (edge, chain) in g.chains.iter().enumerate() {
        work.visit(1)?;
        let last = chain.len() - 1;
        let [a, b] = [chain[0], chain[last]];
        let segments = if g.direct[edge] {
            None
        } else {
            let first = next;
            next += last;
            Some([first, next - 1])
        };
        if [a, b]
            .iter()
            .any(|&node| !c.nodes[node as usize].allows_local_routing())
            || degree(a, b).into_iter().any(|count| count < 2)
        {
            continue;
        }
        let order = segments.map_or([(0.0, x[a as usize]), (0.0, x[b as usize])], |[s, t]| {
            [
                (g.source_offset[s], x[chain[1] as usize]),
                (g.target_offset[t], x[chain[chain.len() - 2] as usize]),
            ]
        });
        push(
            &mut members,
            ParallelMember {
                nodes: [a, b],
                edge,
                segments,
                order,
            },
        )?;
    }
    if members.len() < 2 {
        return Ok(Vec::new());
    }
    let cmp = |(a, ax): (f64, f64), (b, bx): (f64, f64)| a.total_cmp(&b).then(ax.total_cmp(&bx));
    work.charge_sort(members.len())?;
    members.sort_unstable_by(|a, b| {
        a.nodes
            .cmp(&b.nodes)
            .then(cmp(a.order[0], b.order[0]))
            .then(a.edge.cmp(&b.edge))
    });
    work.check()?;

    let mut direct = Vec::new();
    let mut face_contacts: [Vec<(u32, Vec<f64>)>; 2] = [Vec::new(), Vec::new()];
    'pair: for pair in members.chunk_by(|a, b| a.nodes == b.nodes) {
        work.visit(1)?;
        let [a, b] = pair[0].nodes;
        if pair.len() < 2 {
            continue;
        }
        let nodes = [a as usize, b as usize];
        if nodes.into_iter().any(|v| c.nodes[v].anchor_y.is_some()) {
            continue;
        }
        let mut existing = [[f64::INFINITY, f64::NEG_INFINITY]; 2];
        let mut previous = None::<[(f64, f64); 2]>;
        let mut widths = None::<[f64; 2]>;
        let mut required: f64 = 0.0;
        for member in pair {
            work.visit(1)?;
            let link = c.links[member.edge];
            let spec = &graph.edges[link.edge as usize];
            if spec.source_port != PortSideHint::Auto
                || spec.target_port != PortSideHint::Auto
                || side_ports
                    .get(member.edge)
                    .is_some_and(|ports| ports.iter().any(Option::is_some))
                || member.segments.is_some_and(|[s, t]| {
                    g.spine_ports.centered(nodes[0], 1, s) || g.spine_ports.centered(nodes[1], 0, t)
                })
            {
                continue 'pair;
            }
            if member.segments.is_some() {
                if previous.is_some_and(|old| cmp(old[1], member.order[1]).is_gt()) {
                    continue 'pair;
                }
                previous = Some(member.order);
                for (range, (offset, _)) in existing.iter_mut().zip(member.order) {
                    range[0] = range[0].min(offset);
                    range[1] = range[1].max(offset);
                }
            }
            let mut marker_width = [spec.start_marker.width, spec.end_marker.width];
            if link.from != a {
                marker_width.swap(0, 1);
            }
            if let Some(prev_w) = widths {
                for (before, after) in prev_w.into_iter().zip(marker_width) {
                    required = required.max(before * 0.5 + after * 0.5);
                }
            }
            widths = Some(marker_width);
        }
        let steps = (pair.len() - 1) as f64;
        let span = |node: u32| {
            let i = node as usize;
            let width = g.width[i];
            let spec = &c.nodes[i];
            let outline = diamond_offset(spec.contour, graph.direction)
                .map_or(width, |shift| width - 2.0 * shift.x.abs());
            spec.port_span
                .unwrap_or(width - 2.0 * options.spacing.corner_clearance)
                .min(outline)
        };
        let mut ranges = [a, b].map(|node| {
            let half = span(node) * 0.5;
            [-half, half]
        });
        let degrees = degree(a, b);
        for (side, node, contacts) in [
            (0, a, (g.succ.at(a), g.source_offset.as_slice())),
            (1, b, (g.pred.at(b), g.target_offset.as_slice())),
        ] {
            if degrees[side] == pair.len() {
                continue;
            }
            let [lo, hi] = existing[side];
            if lo >= hi
                || direct_counts
                    .get(node as usize)
                    .is_some_and(|ends| ends[side] > 0)
                || !contiguous_contacts(
                    &mut face_contacts[side],
                    contacts,
                    node,
                    [lo, hi],
                    pair.len(),
                    work,
                )?
            {
                continue 'pair;
            }
            ranges[side][0] = ranges[side][0].max(lo);
            ranges[side][1] = ranges[side][1].min(hi);
        }
        let usable = ranges.map(|[lo, hi]| hi - lo);
        let center = ranges.map(|[lo, hi]| lo.midpoint(hi));
        let pitch = options
            .spacing
            .port_pitch
            .max(required)
            .min(usable[0].min(usable[1]) / steps);
        if pitch <= 0.0 || pitch < required {
            continue;
        }
        for (slot, member) in pair.iter().enumerate() {
            work.visit(1)?;
            let shift = (slot as f64 - steps * 0.5) * pitch;
            let [source, target] = center.map(|offset| offset + shift);
            if let Some([s, t]) = member.segments {
                g.source_offset[s] = source;
                g.target_offset[t] = target;
            } else {
                if direct.is_empty() {
                    work.charge(c.links.len())?;
                    direct = filled(c.links.len(), [0.0; 2])?;
                }
                direct[member.edge] = [source, target];
            }
        }
    }
    Ok(direct)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NoopWorkControl;

    #[test]
    fn narrow_face_centers_only_with_a_confirmed_side_terminal() {
        let spacing = Spacing::default();
        let segments = [
            SpineSegment {
                short_forward: true,
                marker_width: [14.0; 2],
                lane: None,
            },
            SpineSegment {
                marker_width: [14.0; 2],
                ..SpineSegment::default()
            },
            SpineSegment {
                lane: Some(3),
                ..SpineSegment::default()
            },
        ];
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        for docked in [false, true] {
            let mut spine = SpinePorts {
                anchors: vec![[None; 2]],
                ..Default::default()
            };
            let mut offsets = [-14.0, 0.0, 14.0];
            spine
                .center_face(
                    (0, 0, 28.0),
                    &[0, 1, 2],
                    &[PortRole::Arrives; 3],
                    &mut offsets,
                    &segments,
                    &spacing,
                    true,
                    &mut work,
                )
                .unwrap();
            assert!(spine.centered(0, 0, 0));
            spine
                .resolve(
                    [&mut offsets, &mut []],
                    &spacing,
                    |edge, end| docked && edge == 3 && end == 1,
                    &mut work,
                )
                .unwrap();
            if docked {
                assert_eq!(offsets[..2], [0.0, 14.0]);
            } else {
                assert_eq!(offsets, [-14.0, 0.0, 14.0]);
            }
        }
    }
}
