//! Shared face-port spans, marker-aware port spreading, PAVA projection, spine centering,
//! exterior side-port docking, and parallel-pair balancing.

use super::corridor::{PRECISION, RouteWalls, advance, finite, norm_bits};
use super::route_scene::{blocks_ortho, edge_nodes, point};
use super::{
    Component, Csr, Drawing, Expanded, Kind, acyclic::Orientation, diamond_offset, position,
    to_canonical_port,
};
use crate::geom::Bounds;
use crate::scratch::{capacity_bytes, clear_reserve};
use crate::work::{LayoutResult, Work, filled, push, reserved};
use crate::{
    Axis, Direction, EdgeGeometry, EdgeSpec, Graph, LayoutError, MIN_MARKER_LEAD as LEAD,
    MarkerMetrics, NodeSpec, Options, PORT_INK_GAP, Point, PortSideHint, Rect, ShapeContourHint,
    Side, Spacing, WorkError,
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
        0.5 * a + 0.5 * b + PORT_INK_GAP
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

crate::scratch::retention_weights! {
    PortRole => 1,
    Pool => 24,
    Interval => 16,
    PendingFace => 48,
    FacePort => 40,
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
        let mut widths = spec.port_widths();
        if !orientation.reversed[edge] {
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

#[derive(Clone, Copy)]
pub(super) struct ParallelFan {
    pub(super) contact: f64,
    pub(super) depth: f64,
}

#[derive(Default)]
pub(super) struct ParallelPorts {
    pub(super) direct: Vec<Option<[f64; 2]>>,
    pub(super) fans: Vec<[Option<ParallelFan>; 2]>,
}

fn contiguous_contacts(
    cached: &mut Option<Vec<f64>>,
    (indices, offsets): (&[u32], &[f64]),
    [lo, hi]: [f64; 2],
    members: usize,
    work: &mut Work<'_>,
) -> LayoutResult<bool> {
    let contacts = match cached {
        Some(contacts) => contacts,
        slot => {
            work.charge(indices.len())?;
            let mut contacts = reserved(indices.len())?;
            for &index in indices {
                work.visit(1)?;
                contacts.push(offsets[index as usize]);
            }
            work.charge_sort(contacts.len())?;
            contacts.sort_unstable_by(f64::total_cmp);
            work.check()?;
            slot.insert(contacts)
        }
    };
    work.visit(2 * (contacts.len().checked_ilog2().unwrap_or(0) as usize + 1))?;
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
) -> LayoutResult<ParallelPorts> {
    if !g.has_local_parallel_links {
        return Ok(ParallelPorts::default());
    }
    work.visit(g.direct.len())?;
    let has_direct = g.direct.contains(&true);
    if g.rank.len() == c.nodes.len() && !has_direct {
        return Ok(ParallelPorts::default());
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
        return Ok(ParallelPorts::default());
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

    let mut result = ParallelPorts::default();
    let mut face_contacts: [Vec<Option<Vec<f64>>>; 2] = [Vec::new(), Vec::new()];
    let mut ink_gaps = Vec::new();
    work.visit(members.len())?;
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
        let mut max_width = [0.0_f64; 2];
        let mut lead = [0.0_f64; 2];
        let mut fan_safe = [true; 2];
        let mut required = 0.0_f64;
        let mut reserves_ink = false;
        let mut ink_span = 0.0;
        ink_gaps.clear();
        let port_widths = |member: &ParallelMember| {
            let link = c.links[member.edge];
            let mut widths = graph.edges[link.edge as usize].port_widths();
            if link.from != a {
                widths.swap(0, 1);
            }
            widths
        };
        let half_width_sum =
            |a: [f64; 2], b: [f64; 2]| (a[0] * 0.5 + b[0] * 0.5).max(a[1] * 0.5 + b[1] * 0.5);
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
            // Adapters can supply lateral stroke ink without an axial marker footprint.
            reserves_ink |= spec.shaft_width > 0.0
                || [spec.start_marker, spec.end_marker]
                    .into_iter()
                    .any(|marker| marker.length == 0.0 && marker.width > 0.0);
            let port_width = port_widths(member);
            max_width = std::array::from_fn(|end| max_width[end].max(port_width[end]));
            let mut runways = spec.marker_runways();
            let mut hard_ports = [
                spec.start_marker.length > 0.0 || spec.start_label.is_some(),
                spec.end_marker.length > 0.0 || spec.end_label.is_some(),
            ];
            if link.from != a {
                runways.swap(0, 1);
                hard_ports.swap(0, 1);
            }
            for end in 0..2 {
                lead[end] = lead[end].max(runways[end]);
                fan_safe[end] &=
                    member.segments.is_some() && !hard_ports[end] && runways[end] <= LEAD;
            }
            if let Some(prev_w) = widths {
                let half_sum = half_width_sum(prev_w, port_width);
                required = required.max(half_sum);
                ink_span += half_sum + PORT_INK_GAP;
            }
            widths = Some(port_width);
        }
        if reserves_ink {
            required += PORT_INK_GAP;
            finite(ink_span)?;
        }
        let steps = (pair.len() - 1) as f64;
        let corner = options.spacing.corner_clearance;
        let degrees = degree(a, b);
        let ink_fits = |ranges: &[[f64; 2]; 2]| ranges.iter().all(|[lo, hi]| hi - lo >= ink_span);
        let diamond_span = |v: usize| {
            diamond_offset(c.nodes[v].contour, graph.direction)
                .map(|shift| g.width[v] - 2.0 * shift.x.abs())
        };
        let measured = nodes.map(|v| {
            let width = g.width[v];
            let span = c.nodes[v]
                .port_span
                .unwrap_or(width - 2.0 * corner)
                .min(diamond_span(v).unwrap_or(width));
            [-span * 0.5, span * 0.5]
        });
        let mut ranges = measured;
        let mut fanned = [false; 2];
        if reserves_ink && !ink_fits(&ranges) {
            for (side, v) in nodes.into_iter().enumerate() {
                let authored = c.nodes[v].port_span;
                let outline = diamond_span(v)
                    .or_else(|| (authored.is_some() && fan_safe[side]).then_some(g.width[v]));
                if degrees[side] == pair.len()
                    && authored.is_none_or(|span| span > 0.0 && fan_safe[side])
                    && let Some(outline) = outline
                    && ranges[side][1] - ranges[side][0] < ink_span
                {
                    let half = outline * 0.5 - corner.max(max_width[side] * 0.5);
                    if half > ranges[side][1] {
                        ranges[side] = [-half, half];
                        fanned[side] = authored.is_some();
                    }
                }
            }
        }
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
            {
                continue 'pair;
            }
            let cache = &mut face_contacts[side];
            if cache.is_empty() {
                work.charge(c.nodes.len())?;
                *cache = filled(c.nodes.len(), None)?;
            }
            if !contiguous_contacts(
                &mut cache[node as usize],
                contacts,
                [lo, hi],
                pair.len(),
                work,
            )? {
                continue 'pair;
            }
            ranges[side][0] = ranges[side][0].max(lo);
            ranges[side][1] = ranges[side][1].min(hi);
        }
        let usable = (ranges[0][1] - ranges[0][0]).min(ranges[1][1] - ranges[1][0]);
        let center = ranges.map(|[lo, hi]| lo.midpoint(hi));
        // An all-direct bundle has no channel allocation to give it edge spacing.
        let preferred_pitch = if previous.is_none() {
            options.spacing.port_pitch.max(options.spacing.edge)
        } else {
            options.spacing.port_pitch
        };
        let pitch = preferred_pitch.max(required).min(usable / steps);
        let even = pitch > 0.0 && pitch >= required;
        let mut used = -usable * 0.5;
        let extra = if even {
            0.0
        } else {
            if !reserves_ink || ink_span > usable {
                continue;
            }
            // Fit the sum of the actual adjacent footprints. One thick pair must
            // have its full gap even when thinner neighbors can use less room.
            work.charge(pair.len() - 1)?;
            clear_reserve(&mut ink_gaps, pair.len() - 1)?;
            for [before, after] in pair.array_windows() {
                work.visit(1)?;
                ink_gaps
                    .push(half_width_sum(port_widths(before), port_widths(after)) + PORT_INK_GAP);
            }
            (usable - ink_span) / steps
        };
        for (slot, member) in pair.iter().enumerate() {
            work.visit(1)?;
            let shift = if even {
                (slot as f64 - steps * 0.5) * pitch
            } else {
                let shift = used;
                if let Some(gap) = ink_gaps.get(slot) {
                    used += gap + extra;
                }
                shift
            };
            let rails = center.map(|offset| offset + shift);
            let [source, target] = rails;
            for end in 0..2 {
                let rail = rails[end];
                if !fanned[end] || rail == 0.0 {
                    continue;
                }
                if result.fans.is_empty() {
                    work.charge(c.links.len())?;
                    result.fans = filled(c.links.len(), [None; 2])?;
                }
                let position = (rail / ranges[end][1]).clamp(-1.0, 1.0);
                result.fans[member.edge][end] = Some(ParallelFan {
                    contact: position * measured[end][1],
                    depth: lead[end] + 4.0 - 2.0 * position.abs(),
                });
            }
            if let Some([s, t]) = member.segments {
                g.source_offset[s] = source;
                g.target_offset[t] = target;
            } else {
                if result.direct.is_empty() {
                    work.charge(c.links.len())?;
                    result.direct = filled(c.links.len(), None)?;
                }
                result.direct[member.edge] = Some([source, target]);
            }
        }
    }
    Ok(result)
}

// ---------------------------------------------------------------------------
// Explicit face-port resolution and anchor-aware side-port spreading
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Port {
    pub(super) at: Point,
    pub(super) side: Side,
}

#[derive(Clone, Copy)]
pub(super) struct PortRunway {
    pub(super) preferred: f64,
    minimum: f64,
}

impl PortRunway {
    pub(super) fn for_edge(spec: &EdgeSpec) -> [Self; 2] {
        let preferred = spec.marker_runways();
        let measured = spec.raw_marker_runways();
        let markers = [spec.start_marker, spec.end_marker];
        std::array::from_fn(|end| Self {
            preferred: preferred[end],
            // A derived allowance can yield to a wall once the marker itself fits.
            minimum: if measured[end] > 0.0 && measured[end] == preferred[end] {
                preferred[end]
            } else {
                markers[end].length
            },
        })
    }

    pub(super) fn shared(self, other: Self) -> Self {
        Self {
            preferred: self.preferred.max(other.preferred),
            minimum: self.minimum.max(other.minimum),
        }
    }

    pub(super) fn stub(
        self,
        port: Port,
        gap: f64,
        walls: &RouteWalls,
        work: &mut Work<'_>,
    ) -> LayoutResult<Point> {
        let tip = port.stub(
            MarkerMetrics {
                length: self.minimum,
                width: 0.0,
            },
            self.preferred - self.minimum + gap,
            walls,
            work,
        )?;
        let room = (tip.x - port.at.x).abs() + (tip.y - port.at.y).abs();
        let fallback = self.minimum + gap;
        if fallback > 0.0 && fallback < room && room < self.preferred {
            advance(port.at, port.side, fallback)
        } else {
            Ok(tip)
        }
    }
}

impl Port {
    pub(super) fn marker(self, m: MarkerMetrics) -> LayoutResult<Bounds> {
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

    pub(super) fn stub(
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
            return Err(LayoutError::Unroutable(
                "requested port has no room for its marker shaft",
            ));
        }
        Ok(tip)
    }
}

pub(super) fn old_ports(edge: &EdgeGeometry) -> LayoutResult<[Port; 2]> {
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

pub(super) fn face_anchor_offset(node: &NodeSpec, side: Side, dir: Direction) -> Option<f64> {
    let offset = node.anchor_y? - node.size.height / 2.0;
    [Side::Left, Side::Right].into_iter().find_map(|s| {
        match to_canonical_port(dir, PortSideHint::FixedOffset { side: s, offset }) {
            PortSideHint::FixedOffset { side: face, offset } if face == side => Some(offset),
            _ => None,
        }
    })
}

pub(super) fn resolve(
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

pub(super) fn on_face(rect: Rect, side: Side, off: f64) -> LayoutResult<Port> {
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

pub(super) fn ports_for(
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
    work: &mut Work<'_>,
) -> LayoutResult<bool> {
    let num_slots = anchors.len() + 1;
    let mut slot = 0usize;
    let mut in_slot = false;
    let mut prev_pos = 0.0_f64;
    for (i, item) in group.iter().enumerate() {
        work.visit(1)?;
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
            work.visit(1)?;
            slot += 1;
            in_slot = false;
        };
        if !placed {
            return Ok(false);
        }
    }
    Ok(true)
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
    let scale = if can_pack_around_anchors(group, anchors, half_bound, 1.0, pair_step, work)? {
        1.0
    } else if !can_pack_around_anchors(group, anchors, half_bound, 0.0, pair_step, work)? {
        return Ok(false);
    } else {
        let iter_units = group
            .len()
            .checked_add(anchors.len())
            .ok_or(WorkError::ArithmeticOverflow)?;
        let (mut lo, mut hi) = (0.0_f64, 1.0_f64);
        for _ in 0..28 {
            work.charge(iter_units)?;
            let mid = lo.midpoint(hi);
            if can_pack_around_anchors(group, anchors, half_bound, mid, pair_step, work)? {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        lo
    };

    let k = group.len();
    let num_slots = anchors.len() + 1;
    work.charge(k.saturating_mul(4))?;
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
            work.visit(1)?;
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

pub(super) fn spread_side_ports(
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
        for (end, (hint, marker_width)) in [spec.source_port, spec.target_port]
            .into_iter()
            .zip(spec.port_widths())
            .enumerate()
        {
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
        let [start_width, end_width] = spec.port_widths();
        if pair[0] == pair[1] {
            push(
                &mut fixed,
                FixedPortItem {
                    node,
                    side: pair[0].side,
                    offset: face_offset(rect, pair[0].side, pair[0].at),
                    marker_width: start_width.max(end_width),
                },
            )?;
        } else {
            for (port, mw) in pair.into_iter().zip([start_width, end_width]) {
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
        work.visit(group.len())?;
        let (node, side) = (group[0].node, group[0].side);
        let key = (node, side as usize);
        if !fixed.is_empty() {
            work.visit(2 * (fixed.len().ilog2() as usize + 1))?;
        }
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
                    work.visit(1)?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flat::Link;
    use crate::{NodeId, NoopWorkControl, RoutePoint, Size, WorkControl};

    struct Budget {
        left: u64,
        used: u64,
    }

    impl WorkControl for Budget {
        fn check(&mut self) -> Result<(), WorkError> {
            Ok(())
        }
        fn charge(&mut self, units: u64) -> Result<(), WorkError> {
            self.left = self.left.checked_sub(units).ok_or(WorkError::Interrupted)?;
            self.used += units;
            Ok(())
        }
    }

    #[test]
    fn parallel_port_cache_accepts_reverse_discovered_target_nodes() {
        const TARGETS: u32 = 128;
        let real = (3 * TARGETS) as usize;
        let options = Options::default();
        let graph_nodes: Vec<_> = (0..real as u32)
            .map(|seq| {
                NodeSpec::new(
                    Size {
                        width: 160.0,
                        height: 24.0,
                    },
                    seq,
                )
            })
            .collect();
        let mut graph = Graph {
            nodes: graph_nodes.clone(),
            ..Graph::default()
        };
        let mut component = Component {
            ids: (0..real as u32).collect(),
            nodes: graph_nodes,
            ..Component::default()
        };
        let mut expanded = Expanded {
            has_local_parallel_links: true,
            rank: vec![0; real],
            width: vec![160.0; real],
            ..Expanded::default()
        };
        expanded.rank[(2 * TARGETS) as usize..].fill(2);
        // Pairs sort by source, then target. Visit the target faces in descending
        // order, then visit them again for the second pair sharing each face.
        let mut centers = Vec::new();
        for source in 0..2 * TARGETS {
            let target = 3 * TARGETS - 1 - source % TARGETS;
            let bias = if target.is_multiple_of(2) {
                -20.0
            } else {
                20.0
            };
            let center = bias + if source < TARGETS { -24.0 } else { 24.0 };
            centers.push(center);
            for offset in [-10.0, 10.0] {
                let edge = graph.edges.len() as u32;
                graph
                    .edges
                    .push(EdgeSpec::new(NodeId(source).into(), NodeId(target).into()));
                component.links.push(Link {
                    from: source,
                    to: target,
                    edge,
                    span: 2,
                    weight: 1.0,
                });
                let dummy = expanded.rank.len() as u32;
                expanded.rank.push(1);
                expanded.width.push(0.0);
                expanded.chains.push(vec![source, dummy, target].into());
                expanded.direct.push(false);
                expanded.from.extend([source, dummy]);
                expanded.to.extend([dummy, target]);
                expanded.source_offset.extend([offset, 0.0]);
                expanded.target_offset.extend([0.0, center + offset]);
            }
        }
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let vertices = expanded.rank.len();
        expanded.pred = Csr::new(vertices, expanded.to.iter().copied(), &mut work).unwrap();
        expanded.succ = Csr::new(vertices, expanded.from.iter().copied(), &mut work).unwrap();

        // Admit sorting and linear cache construction/reuse independently of CSR setup.
        let edges = graph.edges.len();
        let sort = edges * (edges.ilog2() as usize + 1);
        let mut budget = Budget {
            left: sort as u64 + 64 * TARGETS as u64,
            used: 0,
        };
        let x = vec![0.0; vertices];
        let mut work = Work::new(&mut budget);
        assert!(
            balance_parallel_ports(
                &mut expanded,
                &component,
                &graph,
                &options,
                &x,
                &[],
                &mut work,
            )
            .unwrap()
            .direct
            .is_empty()
        );
        work.finish().unwrap();
        for (i, center) in centers.into_iter().enumerate() {
            let base = 4 * i;
            assert_eq!(expanded.source_offset[base], -8.0);
            assert_eq!(expanded.source_offset[base + 2], 8.0);
            assert_eq!(expanded.target_offset[base + 1], center - 8.0);
            assert_eq!(expanded.target_offset[base + 3], center + 8.0);
        }
    }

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

    #[test]
    fn place_around_anchors_and_spread_side_ports_respect_tight_work_budgets() {
        // 1. Binary search in `place_around_anchors` charges `group.len() + anchors.len()` per
        //    iteration and visits each anchor advance, so a tight budget interrupts promptly.
        let group: Vec<SidePortItem> = (0..4)
            .map(|i| SidePortItem {
                node: 0,
                side: Side::Right,
                other_cross: i as f64 * 10.0,
                other_node: i + 1,
                same_side: false,
                edge_id: i as u32,
                edge_idx: i,
                end: 0,
                marker_width: 0.0,
                moved: true,
            })
            .collect();
        let anchors: Vec<FixedPortItem> = (0..80)
            .map(|i| FixedPortItem {
                node: 0,
                side: Side::Right,
                offset: -400.0 + i as f64 * 10.0,
                marker_width: 0.0,
            })
            .collect();
        let pair_step = |_: f64, _: f64| 12.0;
        let mut out = Vec::new();
        let mut full = Budget {
            left: u64::MAX,
            used: 0,
        };
        {
            let mut work = Work::new(&mut full);
            assert!(
                place_around_anchors(
                    &group, &anchors, 410.0, 0.0, &pair_step, &mut out, &mut work
                )
                .unwrap()
            );
            work.finish().unwrap();
        }
        // 28 binary-search iterations over 80 anchors must charge substantially more than O(group).
        assert!(
            full.used >= 28 * (group.len() + anchors.len()) as u64,
            "expected binary search metering >= {}, got {}",
            28 * (group.len() + anchors.len()),
            full.used
        );
        let mut tight = Budget {
            left: full.used / 4,
            used: 0,
        };
        let mut work = Work::new(&mut tight);
        let interrupted = place_around_anchors(
            &group, &anchors, 410.0, 0.0, &pair_step, &mut out, &mut work,
        );
        assert_eq!(interrupted, Err(LayoutError::Work(WorkError::Interrupted)));

        // 2. Quadratic non-moved pair scan in `spread_side_ports` visits every `(idx, other)` pair
        //    and interrupts when the budget falls below the quadratic pair count.
        let count = 64usize;
        let rect0 = Rect {
            x: 0.0,
            y: 0.0,
            width: 2000.0,
            height: 40.0,
        };
        let mut nodes = vec![rect0];
        let mut graph = Graph::default();
        graph.nodes.push(NodeSpec::new(
            Size {
                width: rect0.width,
                height: rect0.height,
            },
            0,
        ));
        let mut c = Component::default();
        c.ids.push(0);
        c.nodes.push(graph.nodes[0]);
        let mut edges = Vec::new();
        let mut ports = Vec::new();
        // One fixed anchor on Bottom plus `count` already-spaced non-moved `Side(Bottom)` ports.
        for i in 0..=count {
            let x = 20.0 + i as f64 * 25.0;
            let dst = Rect {
                x,
                y: 120.0,
                width: 20.0,
                height: 20.0,
            };
            nodes.push(dst);
            let dst_spec = NodeSpec::new(
                Size {
                    width: dst.width,
                    height: dst.height,
                },
                (i + 1) as u32,
            );
            graph.nodes.push(dst_spec);
            c.ids.push((i + 1) as u32);
            c.nodes.push(dst_spec);
            let mut spec = EdgeSpec::new(NodeId(0).into(), NodeId((i + 1) as u32).into());
            spec.source_port = if i == 0 {
                PortSideHint::FixedOffset {
                    side: Side::Bottom,
                    offset: x - rect0.center().x,
                }
            } else {
                PortSideHint::Side(Side::Bottom)
            };
            graph.edges.push(spec);
            c.links.push(super::super::Link {
                from: 0,
                to: (i + 1) as u32,
                edge: i as u32,
                span: 1,
                weight: 1.0,
            });
            let src_pt = Point {
                x,
                y: rect0.y + rect0.height,
            };
            let dst_pt = Point {
                x: dst.center().x,
                y: dst.y,
            };
            edges.push((
                i as u32,
                EdgeGeometry {
                    points: vec![
                        RoutePoint::new(src_pt.x, src_pt.y, Axis::Vertical),
                        RoutePoint::new(dst_pt.x, dst_pt.y, Axis::Vertical),
                    ],
                    ports: (Side::Bottom, Side::Top),
                    label_center: None,
                    start_label_center: None,
                    end_label_center: None,
                    shared_bus: false,
                    corridor_clearance: 0.0,
                    reversed_for_ranking: false,
                },
            ));
            ports.push((
                [
                    Port {
                        at: src_pt,
                        side: Side::Bottom,
                    },
                    Port {
                        at: dst_pt,
                        side: Side::Top,
                    },
                ],
                false,
            ));
        }
        let drawing = Drawing { nodes, edges };
        let mut g = Expanded::default();
        g.direct.resize(c.links.len(), false);
        let options = Options::default();

        let mut full_spread = Budget {
            left: u64::MAX,
            used: 0,
        };
        let mut ports_full = ports.clone();
        {
            let mut work = Work::new(&mut full_spread);
            spread_side_ports(
                &drawing,
                &g,
                &c,
                &graph,
                &options,
                &mut ports_full,
                &mut work,
            )
            .unwrap();
            work.finish().unwrap();
        }
        let pair_checks = count as u64 * (count as u64 - 1) / 2;
        assert!(
            full_spread.used >= pair_checks,
            "expected quadratic pair scan metering >= {pair_checks}, got {}",
            full_spread.used
        );
        let mut tight_spread = Budget {
            left: pair_checks / 2,
            used: 0,
        };
        let mut work = Work::new(&mut tight_spread);
        let res = spread_side_ports(&drawing, &g, &c, &graph, &options, &mut ports, &mut work)
            .and_then(|()| work.finish());
        assert_eq!(res, Err(LayoutError::Work(WorkError::Interrupted)));
    }
}
