//! Port spreading and four-way Brandes-Kopf coordinate assignment on the ordered ranks.

use super::ports::{
    PortRole as End, SpinePorts, expand_marker_gaps, flow_port_span, held_offset,
    marker_pair_clearance, prefer_spine,
};
use super::{Component, Csr, Expanded, Kind, acyclic::Orientation};
use crate::scratch::{capacity_bytes, clear_reserve};
use crate::work::{LayoutResult, Work, filled};
#[cfg(test)]
use crate::{Direction, NodeSpec, PortSideHint};
use crate::{Graph, LayoutError, Options, Side, Spacing, WorkError};

pub(super) fn extents(g: &Expanded, c: &Component, opts: &Options, v: u32) -> (f64, f64) {
    let v = v as usize;
    let half = g.width[v] * 0.5;
    if g.kind[v] == Kind::Node {
        let gap = opts.spacing.node * 0.5;
        (
            half + c.margin_left[v] + gap,
            half + c.margin_right[v] + gap,
        )
    } else {
        let extent = half + opts.spacing.edge * 0.5;
        (extent, extent)
    }
}

/// Use one straight column for each exterior lane that the order pass reserved.
pub(super) fn straighten_exterior_lanes(
    g: &mut Expanded,
    c: &Component,
    options: &Options,
    x: &mut [f64],
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    if g.exterior_lanes.is_empty() {
        return Ok(());
    }
    work.charge(x.len())?;
    let mut reserved = filled(x.len(), false)?;
    for lane in &g.exterior_lanes {
        let chain = &g.chains[lane.edge];
        work.visit(chain.len())?;
        for &v in &chain[1..chain.len() - 1] {
            reserved[v as usize] = true;
        }
    }

    // The order pass reserves outer lanes first. Place the innermost lane first so each
    // outer lane can read its neighbor's final position wherever their ranks overlap.
    let pitch = options.spacing.edge;
    // A label needs the full pitch past its box. Extents already include each half-gap.
    let label_clearance = |inner: u32, outer: u32| {
        let kind = g.kind[inner as usize];
        if kind != Kind::Label && g.kind[outer as usize] != Kind::Label {
            return 0.0;
        }
        let inner_gap = if kind == Kind::Node {
            options.spacing.node
        } else {
            options.spacing.edge
        };
        (pitch - inner_gap * 0.5 - options.spacing.edge * 0.5).max(0.0)
    };
    work.charge(g.layers.len())?;
    let mut outside = filled(g.layers.len(), [None; 2])?;
    work.charge(g.layers.len())?;
    let mut interior = crate::work::reserved(g.layers.len())?;
    for row in &g.layers {
        let mut ends = [None; 2];
        for &vertex in row {
            work.visit(1)?;
            if !reserved[vertex as usize] {
                ends[0].get_or_insert(vertex);
                ends[1] = Some(vertex);
            }
        }
        interior.push(ends);
    }
    for lane in g.exterior_lanes.iter().rev() {
        let chain = &g.chains[lane.edge];
        let bends = &chain[1..chain.len() - 1];
        let side = usize::from(lane.right);
        let sign = if lane.right { 1.0 } else { -1.0 };
        let mut axis = f64::NEG_INFINITY;
        for &v in bends {
            work.visit(1)?;
            let rank = g.rank[v as usize] as usize;
            let own = if lane.right {
                extents(g, c, options, v).0
            } else {
                extents(g, c, options, v).1
            };
            if let Some(other) = interior[rank][side] {
                let extent = extents(g, c, options, other);
                let edge = if lane.right { extent.1 } else { extent.0 };
                axis = axis.max(sign * x[other as usize] + edge + own + label_clearance(other, v));
            }
            if let Some(other) = outside[rank][side] {
                let extent = extents(g, c, options, other);
                let edge = if lane.right { extent.1 } else { extent.0 };
                let distance = pitch.max(edge + own + label_clearance(other, v));
                axis = axis.max(sign * x[other as usize] + distance);
            }
        }
        let center = finite(axis)?;
        for &v in bends {
            work.visit(1)?;
            let rank = g.rank[v as usize] as usize;
            outside[rank][side] = Some(v);
            x[v as usize] = sign * center;
            g.keep[v as usize] = true;
        }
    }
    Ok(())
}

fn finite(x: f64) -> LayoutResult<f64> {
    if x.is_finite() {
        Ok(x)
    } else {
        Err(LayoutError::Precision(
            "horizontal coordinates exceed finite precision",
        ))
    }
}

/// Visiting opposite ranks in order is a counting sort for all incident lists at once.
/// Ties at the same peer follow its original CSR order (segment occurrence).
fn by_peer(
    g: &Expanded,
    ends: &Csr,
    peers: &Csr,
    vertex: &[u32],
    Csr { start, entries }: &mut Csr,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    work.charge(ends.start.len())?;
    work.charge(vertex.len())?;
    clear_reserve(start, ends.start.len())?;
    start.extend_from_slice(&ends.start);
    clear_reserve(entries, vertex.len())?;
    entries.resize(vertex.len(), 0);
    for &peer in g.layers.iter().flatten() {
        work.visit(1)?;
        for &e in peers.at(peer) {
            work.visit(1)?;
            let at = &mut start[vertex[e as usize] as usize];
            entries[*at as usize] = e;
            *at += 1;
        }
    }
    start.copy_within(..g.rank.len(), 1);
    start[0] = 0;
    Ok(())
}

#[derive(Debug, Default)]
struct Ports {
    source: Vec<f64>,
    target: Vec<f64>,
    starts: Vec<End>,
    ends: Vec<End>,
    start_markers: Vec<f64>,
    end_markers: Vec<f64>,
    free_edges: Vec<usize>,
    steps: Vec<f64>,
    spine: SpinePorts,
}

#[allow(
    clippy::too_many_arguments,
    reason = "Reuses scratch buffers across every node face in one spread pass."
)]
fn spread_face(
    ids: &[u32],
    role: &[End],
    markers: &[f64],
    offsets: &mut [f64],
    span: f64,
    spacing: &Spacing,
    (free_edges, steps): (&mut Vec<usize>, &mut Vec<f64>),
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    if ids.len() < 2 || span <= 0.0 {
        return Ok(());
    }
    let free = || {
        ids.iter()
            .map(|&v| v as usize)
            .filter(|&i| role[i] != End::Held)
    };
    let mut last = None;
    let (mut gaps, mut twin_tails, mut mixed) = (0usize, 0usize, 0usize);
    work.visit(ids.len())?;
    for e in free() {
        if let Some(prev) = last {
            gaps += 1;
            twin_tails += usize::from(prev == End::Leaves && role[e] == End::Leaves);
            mixed += usize::from(prev != role[e]);
        }
        last = Some(role[e]);
    }
    if gaps == 0 {
        return Ok(());
    }
    let all = gaps as f64;
    let half_tails = all - 0.5 * twin_tails as f64;
    let (tail_gap, head_gap, units) = if span / all >= spacing.min_port_pitch {
        (1.0, 1.0, all)
    } else if span / half_tails >= spacing.min_port_pitch {
        (0.5, 1.0, half_tails)
    } else if span / all >= 2.5 {
        (1.0, 1.0, all)
    } else {
        (0.0, 0.0, mixed as f64)
    };
    if units == 0.0 {
        return Ok(());
    }
    let desired = if mixed == 0 {
        spacing.port_pitch
    } else {
        spacing.port_pitch.max(spacing.min_port_pitch)
    };
    let pitch = desired.min(span / units);
    clear_reserve(free_edges, gaps + 1)?;
    free_edges.extend(free());
    clear_reserve(steps, gaps)?;
    work.visit(free_edges.len())?;
    for pair in free_edges.windows(2) {
        let factor = if role[pair[0]] != role[pair[1]] {
            1.0
        } else if role[pair[0]] == End::Leaves {
            tail_gap
        } else {
            head_gap
        };
        steps.push(factor * pitch);
    }
    expand_marker_gaps(steps, span, desired, None, |i| {
        marker_pair_clearance(markers[free_edges[i]], markers[free_edges[i + 1]])
    });
    let total_width: f64 = steps.iter().sum();
    let mut used = 0.0;
    work.visit(free_edges.len())?;
    for (i, &e) in free_edges.iter().enumerate() {
        if i > 0 {
            used += steps[i - 1];
        }
        offsets[e] = used - total_width * 0.5;
    }
    Ok(())
}

fn spread(
    g: &Expanded,
    (c, o): (&Component, &Orientation),
    graph: &Graph,
    spacing: &Spacing,
    lists: &Neighbours,
    Ports {
        source,
        target,
        starts,
        ends,
        start_markers,
        end_markers,
        free_edges,
        steps,
        spine,
    }: &mut Ports,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    spine.clear();
    let m = g.from.len();
    work.charge(m.checked_mul(6).ok_or(WorkError::ArithmeticOverflow)?)?;
    for offsets in [
        &mut *source,
        &mut *target,
        &mut *start_markers,
        &mut *end_markers,
    ] {
        clear_reserve(offsets, m)?;
        offsets.resize(m, 0.0);
    }
    for roles in [&mut *starts, &mut *ends] {
        clear_reserve(roles, m)?;
        roles.resize(m, End::Held);
    }
    let mut first = 0;
    for (i, chain) in g.chains.iter().enumerate() {
        work.visit(1)?;
        if g.direct[i] {
            continue;
        }
        let last = first + (chain.len() - 2);
        let spec = &graph.edges[c.links[i].edge as usize];
        let [source_width, target_width] = spec.port_widths();
        let (tail, head, tail_role, head_role, tail_width, head_width) = if o.reversed[i] {
            (
                spec.target_port,
                spec.source_port,
                End::Arrives,
                End::Leaves,
                target_width,
                source_width,
            )
        } else {
            (
                spec.source_port,
                spec.target_port,
                End::Leaves,
                End::Arrives,
                source_width,
                target_width,
            )
        };
        start_markers[first] = tail_width;
        end_markers[last] = head_width;
        for (v, side, hint, role, slot, offset) in [
            (
                g.from[first],
                Side::Bottom,
                tail,
                tail_role,
                &mut starts[first],
                &mut source[first],
            ),
            (
                g.to[last],
                Side::Top,
                head,
                head_role,
                &mut ends[last],
                &mut target[last],
            ),
        ] {
            let v = v as usize;
            let node = &graph.nodes[c.ids[v] as usize];
            if let Some(dx) = held_offset(graph.direction, node, g.width[v], side, hint) {
                *offset = dx;
            } else {
                *slot = role;
            }
        }
        first = last + 1;
    }
    for (v, &id) in c.ids.iter().enumerate() {
        work.visit(1)?;
        let span = flow_port_span(
            &graph.nodes[id as usize],
            g.width[v],
            spacing.corner_clearance,
        );
        spread_face(
            lists.succ.at(v as u32),
            starts,
            start_markers,
            source,
            span,
            spacing,
            (free_edges, steps),
            work,
        )?;
        spread_face(
            lists.pred.at(v as u32),
            ends,
            end_markers,
            target,
            span,
            spacing,
            (free_edges, steps),
            work,
        )?;
    }
    Ok(())
}

#[derive(Debug, Default)]
struct Neighbours {
    pred: Csr,
    succ: Csr,
}

fn retain_lane_neighbours(
    Csr { start, entries }: &mut Csr,
    peers: &[u32],
    lanes: &[usize],
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    let mut len = 0;
    for (v, &lane) in lanes.iter().enumerate() {
        work.visit(1)?;
        for index in start[v] as usize..start[v + 1] as usize {
            work.visit(1)?;
            let entry = entries[index];
            if lanes[peers[entry as usize] as usize] == lane {
                entries[len] = entry;
                len += 1;
            }
        }
        start[v] = len as u32;
    }
    start.copy_within(..lanes.len(), 1);
    start[0] = 0;
    entries.truncate(len);
    Ok(())
}

fn same_lane(lanes: Option<&[usize]>, a: u32, b: u32) -> bool {
    lanes.is_none_or(|owners| owners[a as usize] == owners[b as usize])
}

fn inner(g: &Expanded, v: u32) -> Option<u32> {
    if !g.kind[v as usize].interior() {
        return None;
    }
    let &e = g.pred.at(v).first()?;
    g.kind[g.from[e as usize] as usize].interior().then_some(e)
}

/// Prefix maxima on occupied slots; zero denotes an empty prefix.
fn prefix(tree: &[u32], mut end: usize) -> u32 {
    let mut high = 0;
    while end > 0 {
        high = high.max(tree[end]);
        end &= end - 1;
    }
    high
}

fn insert(tree: &mut [u32], slot: usize, value: u32) {
    let mut i = slot + 1;
    while i < tree.len() {
        tree[i] = tree[i].max(value);
        i = i.saturating_add(i & i.wrapping_neg());
    }
}

/// All inner segments span one rank gap. Keep the shorter lateral span, then the earlier
/// occurrence. In the usual monotone gap neither sorting nor these trees is needed.
fn guard_inner(
    g: &Expanded,
    pos: &[u32],
    row: &[u32],
    anchors: &mut [u32],
    blocked: &mut [bool],
    [left, right]: &mut [Vec<u32>; 2],
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    let slots = |e: u32| {
        (
            pos[g.from[e as usize] as usize],
            pos[g.to[e as usize] as usize],
        )
    };
    work.charge_sort(anchors.len())?;
    anchors.sort_unstable_by_key(|&e| {
        let (a, b) = slots(e);
        (a.abs_diff(b), e)
    });
    let len = row
        .len()
        .checked_add(1)
        .ok_or(WorkError::ArithmeticOverflow)?;
    work.charge(len.checked_mul(2).ok_or(WorkError::ArithmeticOverflow)?)?;
    for tree in [&mut *left, &mut *right] {
        clear_reserve(tree, len)?;
        tree.resize(len, 0);
    }
    for &e in anchors.iter() {
        work.visit(4 * (len.ilog2() as usize + 1))?;
        let (north, south) = slots(e);
        let at = south as usize;
        let rev = row.len() - 1 - at;
        let key = north + 1;
        let reverse_key = u32::MAX - north;
        if prefix(left, at) > key || prefix(right, rev) > reverse_key {
            blocked[e as usize] = true;
        } else {
            insert(left, at, key);
            insert(right, rev, reverse_key);
        }
    }
    Ok(())
}

#[derive(Debug, Default)]
struct Conflicts {
    blocked: Vec<bool>,
    anchors: Vec<u32>,
    trees: [Vec<u32>; 2],
}

fn find_conflicts(
    g: &Expanded,
    pos: &[u32],
    lanes: Option<&[usize]>,
    Conflicts {
        blocked,
        anchors,
        trees,
    }: &mut Conflicts,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    work.charge(g.from.len())?;
    clear_reserve(blocked, g.from.len())?;
    blocked.resize(g.from.len(), false);
    for row in g
        .layers
        .iter()
        .skip(1)
        .flat_map(|row| row.chunk_by(|&a, &b| same_lane(lanes, a, b)))
    {
        anchors.clear();
        let mut crossed = false;
        // A non-inner edge crosses an inner to its left if its upper endpoint lies to
        // the left of the largest upper endpoint seen. The reverse scan tests its right.
        for reverse in [false, true] {
            let mut boundary = None::<u32>;
            for i in 0..row.len() {
                work.visit(1)?;
                let v = row[if reverse { row.len() - 1 - i } else { i }];
                if let Some(e) = inner(g, v).filter(|&e| same_lane(lanes, v, g.from[e as usize])) {
                    let up = pos[g.from[e as usize] as usize];
                    if !reverse {
                        crossed |= boundary.is_some_and(|before| before > up);
                        crate::work::push(anchors, e)?;
                    }
                    boundary = Some(
                        boundary.map_or(up, |old| if reverse { old.min(up) } else { old.max(up) }),
                    );
                } else if let Some(limit) = boundary {
                    for &e in g.pred.at(v) {
                        work.visit(1)?;
                        if !same_lane(lanes, v, g.from[e as usize]) {
                            continue;
                        }
                        let up = pos[g.from[e as usize] as usize];
                        if if reverse { up > limit } else { up < limit } {
                            blocked[e as usize] = true;
                        }
                    }
                }
            }
        }
        if crossed {
            guard_inner(g, pos, row, anchors, blocked, trees, work)?;
        }
    }
    Ok(())
}

#[cfg(test)]
fn conflicts(g: &Expanded, pos: &[u32], work: &mut Work<'_>) -> LayoutResult<Vec<bool>> {
    let mut scratch = Conflicts::default();
    find_conflicts(g, pos, None, &mut scratch, work)?;
    Ok(scratch.blocked)
}

struct Sweep<'a> {
    pos: &'a [u32],
    blocked: &'a [bool],
    lists: &'a Csr,
    peer: &'a [u32],
    own_offset: &'a [f64],
    peer_offset: &'a [f64],
    fixed: Option<FixedPorts<'a>>,
    lanes: Option<&'a [usize]>,
}

struct FixedPorts<'a> {
    own: &'a [End],
    peer: &'a [End],
    weights: &'a [f32],
}

#[derive(Debug, Default)]
struct Blocks {
    root: Vec<u32>,
    shift: Vec<f64>,
    offsets: Vec<(f64, f32)>,
    bundle_interval: Vec<[f64; 2]>,
    bundle_stamp: Vec<u32>,
    bundle_gen: u32,
}

impl Blocks {
    fn prepare(&mut self, n: usize, work: &mut Work<'_>) -> LayoutResult<()> {
        work.charge(n.checked_mul(2).ok_or(WorkError::ArithmeticOverflow)?)?;
        clear_reserve(&mut self.root, n)?;
        self.root.resize(n, 0);
        clear_reserve(&mut self.shift, n)?;
        self.shift.resize(n, 0.0);
        Ok(())
    }

    fn prepare_bundles(&mut self, edge_count: usize, work: &mut Work<'_>) -> LayoutResult<()> {
        work.charge(
            edge_count
                .checked_mul(2)
                .ok_or(WorkError::ArithmeticOverflow)?,
        )?;
        if self.bundle_stamp.len() < edge_count {
            let added = edge_count - self.bundle_stamp.len();
            self.bundle_stamp
                .try_reserve(added)
                .map_err(|_| LayoutError::AllocationLimit)?;
            self.bundle_stamp.resize(edge_count, 0);
            self.bundle_interval
                .try_reserve(added)
                .map_err(|_| LayoutError::AllocationLimit)?;
            self.bundle_interval.resize(edge_count, [0.0; 2]);
        }
        match self.bundle_gen.checked_add(1) {
            Some(epoch) => self.bundle_gen = epoch,
            None => {
                self.bundle_stamp.fill(0);
                self.bundle_gen = 1;
            }
        }
        Ok(())
    }
}

impl Sweep<'_> {
    fn offset(
        &self,
        edges: &[u32],
        median: usize,
        blocks: &mut Blocks,
        work: &mut Work<'_>,
    ) -> LayoutResult<f64> {
        let e = edges[median] as usize;
        let delta = |e: usize| self.peer_offset[e] - self.own_offset[e];
        let Some(fixed) = &self.fixed else {
            return Ok(delta(e));
        };
        let cache_active = blocks.bundle_gen != 0 && e < blocks.bundle_stamp.len();
        if cache_active && blocks.bundle_stamp[e] == blocks.bundle_gen {
            let [lo, hi] = blocks.bundle_interval[e];
            return Ok(if lo == hi {
                lo
            } else if lo.is_finite() {
                finite(delta(e))?.clamp(lo, hi)
            } else {
                delta(e)
            });
        }
        let peer = self.peer[e];
        let matches = |edge: u32| self.peer[edge as usize] == peer;
        let mut first = median;
        let mut end = median + 1;
        while first > 0 && matches(edges[first - 1]) {
            work.visit(1)?;
            first -= 1;
        }
        while end < edges.len() && matches(edges[end]) {
            work.visit(1)?;
            end += 1;
        }
        if end - first == 1 {
            return Ok(delta(e));
        }
        let offsets = &mut blocks.offsets;
        clear_reserve(offsets, end - first)?;
        work.visit(end - first)?;
        for &edge in &edges[first..end] {
            let edge = edge as usize;
            if !self.blocked[edge] && fixed.own[edge] == End::Held && fixed.peer[edge] == End::Held
            {
                offsets.push((finite(delta(edge))?, fixed.weights[edge]));
            }
        }
        let interval = if offsets.len() < 2 {
            [f64::NEG_INFINITY, f64::INFINITY]
        } else {
            work.charge_sort(offsets.len())?;
            offsets.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)));
            work.check()?;
            work.visit(offsets.len())?;
            let halfway = offsets.iter().map(|&(_, w)| f64::from(w)).sum::<f64>() * 0.5;
            let mut sum = 0.0;
            let mut found = [f64::NEG_INFINITY, f64::INFINITY];
            for (i, &(offset, weight)) in offsets.iter().enumerate() {
                work.visit(1)?;
                sum += f64::from(weight);
                if sum >= halfway {
                    found = if sum == halfway && i + 1 < offsets.len() {
                        [offset, offsets[i + 1].0]
                    } else {
                        [offset, offset]
                    };
                    break;
                }
            }
            found
        };
        if cache_active {
            let epoch = blocks.bundle_gen;
            for &edge in &edges[first..end] {
                let edge = edge as usize;
                if edge < blocks.bundle_stamp.len() {
                    blocks.bundle_stamp[edge] = epoch;
                    blocks.bundle_interval[edge] = interval;
                }
            }
        }
        let [lo, hi] = interval;
        Ok(if lo == hi {
            lo
        } else if lo.is_finite() {
            // Every value in this interval minimizes weighted deviation. Preserve
            // the sweep's selected alignment when possible to keep a shaft straight.
            finite(delta(e))?.clamp(lo, hi)
        } else {
            delta(e)
        })
    }

    fn align(
        &self,
        layers: &[Vec<u32>],
        top_down: bool,
        right: bool,
        blocks: &mut Blocks,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        // Every vertex occurs once in the layers, and any selected peer is in a
        // layer already visited by this sweep. Assign the block and shift together
        // while visiting each vertex, reusing the storage from the previous sweep.
        for i in 0..layers.len() {
            let row = &layers[if top_down { i } else { layers.len() - 1 - i }];
            let mut previous = None;
            let mut previous_vertex = None;
            'vertex: for j in 0..row.len() {
                work.visit(1)?;
                let v = row[if right { row.len() - 1 - j } else { j }];
                if let Some(previous_vertex) = previous_vertex
                    && !same_lane(self.lanes, previous_vertex, v)
                {
                    previous = None;
                }
                previous_vertex = Some(v);
                let list = self.lists.at(v);
                let slot = v as usize;
                if !list.is_empty() {
                    let (lo, hi) = ((list.len() - 1) / 2, list.len() / 2);
                    let medians = if right { [hi, lo] } else { [lo, hi] };
                    for &median in &medians[..1 + usize::from(lo != hi)] {
                        let e = list[median] as usize;
                        let other = self.peer[e] as usize;
                        let place = self.pos[other];
                        if self.blocked[e]
                            || previous.is_some_and(|prev| {
                                if right { place >= prev } else { place <= prev }
                            })
                        {
                            continue;
                        }
                        let offset = self.offset(list, median, blocks, work)?;
                        blocks.root[slot] = blocks.root[other];
                        blocks.shift[slot] = finite(blocks.shift[other] + offset)?;
                        previous = Some(place);
                        continue 'vertex;
                    }
                }
                blocks.root[slot] = v;
                blocks.shift[slot] = 0.0;
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug)]
struct Constraint {
    to: u32,
    next: u32,
    gap: f64,
}

#[derive(Debug, Default)]
struct Compaction {
    edges: Vec<Constraint>,
    vertices: Vec<CompactVertex>,
    topo: Vec<u32>,
}

#[derive(Clone, Copy, Debug)]
struct CompactVertex {
    x: f64,
    degree: u32,
    outgoing: u32,
}

fn compact_into(
    g: &Expanded,
    ext: &[(f64, f64)],
    blocks: &Blocks,
    (right, lanes): (bool, Option<&[usize]>),
    Compaction {
        edges,
        vertices,
        topo,
    }: &mut Compaction,
    mut emit: impl FnMut(usize, f64) -> LayoutResult<()>,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    const NO_EDGE: u32 = u32::MAX;
    let n = g.rank.len();
    work.charge(n)?;
    clear_reserve(edges, n)?;
    clear_reserve(vertices, n)?;
    vertices.resize(
        n,
        CompactVertex {
            x: f64::NEG_INFINITY,
            degree: 0,
            outgoing: NO_EDGE,
        },
    );
    let sign = if right { -1.0 } else { 1.0 };
    // Prepending in reverse maintains rank order in each adjacency list and avoids
    // rebuilding an offset table over the same constraints after emitting them.
    for row in g.layers.iter().rev() {
        for pair in row.windows(2).rev() {
            work.visit(1)?;
            if !same_lane(lanes, pair[0], pair[1]) {
                continue;
            }
            let (l, r) = (pair[0] as usize, pair[1] as usize);
            let (a, b) = if right { (r, l) } else { (l, r) };
            let gap = finite(ext[l].1 + ext[r].0 + sign * (blocks.shift[a] - blocks.shift[b]))?;
            let from = blocks.root[a] as usize;
            let to = blocks.root[b];
            let next = std::mem::replace(&mut vertices[from].outgoing, edges.len() as u32);
            edges.push(Constraint { to, next, gap });
            vertices[to as usize].degree += 1;
        }
    }
    clear_reserve(topo, n)?;
    let mut roots = 0;
    for (i, &root) in blocks.root.iter().enumerate() {
        work.visit(1)?;
        if root == i as u32 {
            roots += 1;
            if vertices[i].degree == 0 {
                topo.push(root);
                vertices[i].x = 0.0;
            }
        }
    }
    let mut next = 0;
    while next < topo.len() {
        let v = topo[next] as usize;
        work.visit(1)?;
        let mut edge = vertices[v].outgoing;
        while edge != NO_EDGE {
            work.visit(1)?;
            let constraint = edges[edge as usize];
            let w = constraint.to as usize;
            vertices[w].x = vertices[w].x.max(finite(vertices[v].x + constraint.gap)?);
            vertices[w].degree -= 1;
            if vertices[w].degree == 0 {
                topo.push(constraint.to);
            }
            edge = constraint.next;
        }
        next += 1;
    }
    if roots != topo.len() {
        return Err(LayoutError::InvalidInput(
            "cyclic horizontal block constraints",
        ));
    }
    for &v in topo.iter().rev() {
        work.visit(1)?;
        let v = v as usize;
        let mut limit = f64::INFINITY;
        let mut edge = vertices[v].outgoing;
        while edge != NO_EDGE {
            work.visit(1)?;
            let constraint = edges[edge as usize];
            limit = limit.min(finite(vertices[constraint.to as usize].x - constraint.gap)?);
            edge = constraint.next;
        }
        if limit.is_finite() {
            vertices[v].x = vertices[v].x.max(limit);
        }
    }
    for (v, &root) in blocks.root.iter().enumerate() {
        work.visit(1)?;
        emit(
            v,
            finite(sign * vertices[root as usize].x + blocks.shift[v])?,
        )?;
    }
    Ok(())
}

#[cfg(test)]
fn compact(
    g: &Expanded,
    ext: &[(f64, f64)],
    blocks: &Blocks,
    right: bool,
    work: &mut Work<'_>,
) -> LayoutResult<Vec<f64>> {
    let mut result = crate::work::reserved(g.rank.len())?;
    compact_into(
        g,
        ext,
        blocks,
        (right, None),
        &mut Compaction::default(),
        |_, x| {
            result.push(x);
            Ok(())
        },
        work,
    )?;
    Ok(result)
}

fn middle([a, b, c, d]: [f64; 4]) -> f64 {
    let (a, b) = (a.min(b), a.max(b));
    let (c, d) = (c.min(d), c.max(d));
    let (b, c) = (b.min(d), a.max(c));
    b.min(c).midpoint(b.max(c))
}

#[derive(Debug, Default)]
pub(super) struct PositionScratch {
    pos: Vec<u32>,
    ext: Vec<(f64, f64)>,
    lists: Neighbours,
    ports: Ports,
    conflicts: Conflicts,
    blocks: Blocks,
    compaction: Compaction,
    alternatives: [Vec<f64>; 3],
    lane_extents: Vec<[(f64, f64); 4]>,
}

crate::scratch::retention_weights! {
    Constraint => 16,
    CompactVertex => 16,
}

impl PositionScratch {
    #[cfg_attr(not(feature = "compound"), allow(dead_code))]
    pub(super) fn spine_buffer(&mut self) -> &mut SpinePorts {
        &mut self.ports.spine
    }

    #[cfg_attr(not(feature = "compound"), allow(dead_code))]
    pub(super) fn swap_temporaries(&mut self, other: &mut Self) {
        use std::mem::swap;

        swap(self, other);
        // These allocations trade places with the positioned graph's output.
        swap(&mut self.ports.source, &mut other.ports.source);
        swap(&mut self.ports.target, &mut other.ports.target);
        swap(&mut self.ports.spine, &mut other.ports.spine);
    }

    pub(super) fn retained_bytes(&self) -> usize {
        let csr = |list: &Csr| capacity_bytes(&list.start) + capacity_bytes(&list.entries);
        let [left, right] = &self.conflicts.trees;
        capacity_bytes(&self.pos)
            + capacity_bytes(&self.ext)
            + csr(&self.lists.pred)
            + csr(&self.lists.succ)
            + capacity_bytes(&self.ports.source)
            + capacity_bytes(&self.ports.target)
            + capacity_bytes(&self.ports.starts)
            + capacity_bytes(&self.ports.ends)
            + capacity_bytes(&self.ports.start_markers)
            + capacity_bytes(&self.ports.end_markers)
            + capacity_bytes(&self.ports.free_edges)
            + capacity_bytes(&self.ports.steps)
            + self.ports.spine.retained_bytes()
            + capacity_bytes(&self.conflicts.blocked)
            + capacity_bytes(&self.conflicts.anchors)
            + capacity_bytes(left)
            + capacity_bytes(right)
            + capacity_bytes(&self.blocks.root)
            + capacity_bytes(&self.blocks.shift)
            + capacity_bytes(&self.blocks.offsets)
            + capacity_bytes(&self.blocks.bundle_interval)
            + capacity_bytes(&self.blocks.bundle_stamp)
            + capacity_bytes(&self.compaction.edges)
            + capacity_bytes(&self.compaction.vertices)
            + capacity_bytes(&self.compaction.topo)
            + self.alternatives.iter().map(capacity_bytes).sum::<usize>()
            + capacity_bytes(&self.lane_extents)
    }
}

pub(super) fn assign(
    g: &mut Expanded,
    c: &Component,
    spread_ends: Option<&Orientation>,
    graph: &Graph,
    options: &Options,
    work: &mut Work<'_>,
) -> LayoutResult<Vec<f64>> {
    assign_scoped(g, c, spread_ends, (graph, options), None, work)
}

pub(super) fn assign_scoped(
    g: &mut Expanded,
    c: &Component,
    spread_ends: Option<&Orientation>,
    graph_options: (&Graph, &Options),
    lanes: Option<(&[usize], usize)>,
    work: &mut Work<'_>,
) -> LayoutResult<Vec<f64>> {
    work.check()?;
    if g.rank.is_empty() {
        return Ok(Vec::new());
    }
    let mut scratch = std::mem::take(&mut g.position_scratch);
    let result = (|| {
        if lanes.is_none()
            && spread_ends.is_some()
            && let Some(centered) = centered_track(g, c, graph_options, &mut scratch.ports, work)?
        {
            return Ok(centered);
        }
        assign_with_scratch(g, c, spread_ends, graph_options, lanes, &mut scratch, work)
    })();
    // Keep both allocations for the next solve. Offsets become visible only after balance succeeds.
    if result.is_ok() && spread_ends.is_some() {
        std::mem::swap(&mut g.source_offset, &mut scratch.ports.source);
        std::mem::swap(&mut g.target_offset, &mut scratch.ports.target);
        std::mem::swap(&mut g.spine_ports, &mut scratch.ports.spine);
    }
    g.position_scratch = scratch;
    result
}

/// On a centered single track every sweep has one zero-shift block and no row constraints.
fn centered_track(
    g: &Expanded,
    c: &Component,
    (graph, options): (&Graph, &Options),
    ports: &mut Ports,
    work: &mut Work<'_>,
) -> LayoutResult<Option<Vec<f64>>> {
    use crate::PortSideHint::Auto;

    let count = g.rank.len();
    let segments = count - 1;
    if g.layers.len() != count
        || c.nodes.len() != count
        || c.links.len() != segments
        || g.from.len() != segments
        || c.boundaries
        || c.group_proxies
        || !c.loops.is_empty()
        || !g.exterior_lanes.is_empty()
        || g.has_parallel_links
    {
        return Ok(None);
    }
    let mut previous = None;
    for row in &g.layers {
        work.visit(1)?;
        let &[vertex] = row.as_slice() else {
            return Ok(None);
        };
        let slot = vertex as usize;
        if g.kind[slot] != Kind::Node
            || c.nodes[slot].anchor_y.is_some()
            || c.margin_left[slot] != 0.0
            || c.margin_right[slot] != 0.0
        {
            return Ok(None);
        }
        if let Some(upper) = previous {
            let &[segment] = g.pred.at(vertex) else {
                return Ok(None);
            };
            if g.from[segment as usize] != upper {
                return Ok(None);
            }
        }
        let (left, right) = extents(g, c, options, vertex);
        if !left.is_finite() || !right.is_finite() {
            return Ok(None);
        }
        previous = Some(vertex);
    }
    for (link, &direct) in c.links.iter().zip(&g.direct) {
        work.visit(1)?;
        let spec = &graph.edges[link.edge as usize];
        let [start, finish] = spec.sweep_runways();
        if direct
            || spec.source_port != Auto
            || spec.target_port != Auto
            || spec.label.is_some()
            || spec.start_label.is_some()
            || spec.end_label.is_some()
            || start + finish > options.spacing.rank
        {
            return Ok(None);
        }
    }
    work.charge(
        segments
            .checked_mul(2)
            .ok_or(WorkError::ArithmeticOverflow)?,
    )?;
    for offsets in [&mut ports.source, &mut ports.target] {
        clear_reserve(offsets, segments)?;
        offsets.resize(segments, 0.0);
    }
    ports.spine.clear();
    work.charge(count)?;
    let centered = filled(count, 0.0)?;
    work.finish()?;
    Ok(Some(centered))
}

fn assign_with_scratch(
    g: &Expanded,
    c: &Component,
    spread_ends: Option<&Orientation>,
    (graph, options): (&Graph, &Options),
    lane_layout: Option<(&[usize], usize)>,
    PositionScratch {
        pos,
        ext,
        lists,
        ports,
        conflicts,
        blocks,
        compaction,
        alternatives: [second, third, fourth],
        lane_extents,
    }: &mut PositionScratch,
    work: &mut Work<'_>,
) -> LayoutResult<Vec<f64>> {
    let n = g.rank.len();
    work.charge(n.checked_mul(2).ok_or(WorkError::ArithmeticOverflow)?)?;
    clear_reserve(pos, n)?;
    pos.resize(n, 0);
    clear_reserve(ext, n)?;
    ext.resize(n, (0.0, 0.0));
    let lanes = lane_layout.map(|(owners, _)| owners);
    for row in &g.layers {
        for run in row.chunk_by(|&a, &b| same_lane(lanes, a, b)) {
            for (index, &v) in run.iter().enumerate() {
                work.visit(1)?;
                pos[v as usize] = index as u32;
                let (left, right) = extents(g, c, options, v);
                ext[v as usize] = (finite(left)?, finite(right)?);
            }
        }
    }
    by_peer(g, &g.pred, &g.succ, &g.to, &mut lists.pred, work)?;
    by_peer(g, &g.succ, &g.pred, &g.from, &mut lists.succ, work)?;
    let (source, target) = if let Some(o) = spread_ends {
        spread(g, (c, o), graph, &options.spacing, lists, ports, work)?;
        prefer_spine(
            &mut lists.pred,
            &mut lists.succ,
            g,
            (c, o),
            graph,
            &options.spacing,
            (&mut ports.source, &mut ports.target),
            (&ports.starts, &ports.ends),
            &mut ports.spine,
            work,
        )?;
        (&ports.source, &ports.target)
    } else {
        (&g.source_offset, &g.target_offset)
    };
    if let Some(owners) = lanes {
        retain_lane_neighbours(&mut lists.pred, &g.from, owners, work)?;
        retain_lane_neighbours(&mut lists.succ, &g.to, owners, work)?;
    }
    find_conflicts(g, pos, lanes, conflicts, work)?;
    let mut result = Vec::new();
    let mut layouts = [&mut result, second, third, fourth];
    let count = lane_layout.map_or(1, |(_, count)| count);
    let empty = (f64::INFINITY, f64::NEG_INFINITY);
    let mut global = [[empty; 4]];
    let bounds = if lanes.is_some() {
        work.charge(count)?;
        clear_reserve(lane_extents, count)?;
        lane_extents.resize(count, [empty; 4]);
        lane_extents.as_mut_slice()
    } else {
        &mut global
    };
    blocks.prepare(n, work)?;
    let has_fixed_bundles = g.has_parallel_links && spread_ends.is_some();
    for (k, layout) in layouts.iter_mut().enumerate() {
        let top_down = k < 2;
        let right = k % 2 != 0;
        if has_fixed_bundles && !right {
            blocks.prepare_bundles(g.from.len(), work)?;
        }
        let (list, peer, own, other) = if top_down {
            (&lists.pred, &g.from, target, source)
        } else {
            (&lists.succ, &g.to, source, target)
        };
        let sweep = Sweep {
            pos,
            blocked: &conflicts.blocked,
            lists: list,
            peer,
            own_offset: own,
            peer_offset: other,
            fixed: has_fixed_bundles.then(|| {
                let (own, peer) = if top_down {
                    (&ports.ends, &ports.starts)
                } else {
                    (&ports.starts, &ports.ends)
                };
                FixedPorts {
                    own,
                    peer,
                    weights: &g.weight,
                }
            }),
            lanes,
        };
        sweep.align(&g.layers, top_down, right, blocks, work)?;
        clear_reserve(layout, n)?;
        let emit = |v, x| {
            let half = g.width[v] * 0.5;
            let (left, right) = if g.kind[v] == Kind::Node {
                (c.margin_left[v], c.margin_right[v])
            } else {
                (0.0, 0.0)
            };
            let (lo, hi) = &mut bounds[lanes.map_or(0, |owners| owners[v])][k];
            *lo = lo.min(finite(x - (half + left))?);
            *hi = hi.max(finite(x + (half + right))?);
            layout.push(x);
            Ok(())
        };
        compact_into(g, ext, blocks, (right, lanes), compaction, emit, work)?;
    }
    for bounds in bounds.iter_mut() {
        work.visit(1)?;
        if bounds[0] == empty {
            continue;
        }
        let mut narrow = 0;
        let mut best = f64::INFINITY;
        for (k, &(lo, hi)) in bounds.iter().enumerate() {
            let width = finite(hi - lo)?;
            if width < best {
                narrow = k;
                best = width;
            }
        }
        let reference = bounds[narrow];
        for (k, (lo, hi)) in bounds.iter_mut().enumerate() {
            *lo = if k % 2 == 0 {
                reference.0 - *lo
            } else {
                reference.1 - *hi
            };
        }
    }
    for v in 0..n {
        work.visit(1)?;
        let delta = &bounds[lanes.map_or(0, |owners| owners[v])];
        let candidates = std::array::from_fn(|k| layouts[k][v] + delta[k].0);
        if !candidates.iter().all(|x| x.is_finite()) {
            return Err(LayoutError::Precision(
                "horizontal balance exceeds finite precision",
            ));
        }
        layouts[0][v] = middle(candidates);
    }
    work.finish()?;
    Ok(result)
}

#[cfg(test)]
mod scratch_tests;
#[cfg(test)]
mod tests;
