//! Crossing reduction on adjacent expanded ranks. Each distinct offset on a vertex face is
//! a port. Incidences on the same port cannot cross each other at that end.

pub(super) mod cache;
mod exterior;
pub(crate) use cache::FlatOrder;
pub(super) use cache::{CaptionOrder, ComponentOrder, Prepared, SavedRanking, graph_hash};

use super::{Component, Csr, Expanded, Kind};
use crate::scratch::{capacity_bytes, clear_reserve};
use crate::work::{LayoutResult, Work, filled, push, reserved};
use crate::{GroupId, LayoutError, NodeSpec, Options, WorkError};
use std::cmp::Ordering;
use std::ops::Range;

pub(super) use exterior::{ExteriorLane, compound_corridors, reserve_exterior_lanes};

fn numeric_cmp(a: f64, b: f64) -> Ordering {
    if a == b {
        Ordering::Equal
    } else {
        a.total_cmp(&b)
    }
}

fn synthetic(node: &NodeSpec) -> bool {
    node.solver.boundary.is_some() || (node.solver.group_proxy && node.order_hint.is_none())
}

fn stateless_hint(node: &NodeSpec) -> Option<f64> {
    if node.editor_order_hint().is_some() {
        node.solver.internal_cross_key
    } else {
        node.effective_cross_key()
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Occurrence {
    index: u32,
    port_end: u32,
}

#[derive(Debug, Default)]
struct FaceBuf {
    start: Vec<usize>,
    segments: Vec<usize>,
    local: Vec<u32>,
    count: Vec<u32>,
    packed: Vec<Occurrence>,
    sweep_peer: Vec<u32>,
    sweep_shift: Vec<f64>,
    sweep_weight: Vec<f64>,
}

impl FaceBuf {
    fn retained_bytes(&self) -> usize {
        capacity_bytes(&self.start)
            + capacity_bytes(&self.segments)
            + capacity_bytes(&self.local)
            + capacity_bytes(&self.count)
            + capacity_bytes(&self.packed)
            + capacity_bytes(&self.sweep_peer)
            + capacity_bytes(&self.sweep_shift)
            + capacity_bytes(&self.sweep_weight)
    }
}

/// The CSR order within a face and the local contact of a segment survive every sweep.
struct Face<'a> {
    buf: FaceBuf,
    peer: &'a [u32],
    single_contacts: bool,
}

impl std::ops::Deref for Face<'_> {
    type Target = FaceBuf;

    fn deref(&self) -> &Self::Target {
        &self.buf
    }
}

impl<'a> Face<'a> {
    fn new(g: &'a Expanded, incoming: bool, work: &mut Work<'_>) -> LayoutResult<Self> {
        Self::populate(FaceBuf::default(), g, incoming, work)
    }

    fn populate(
        mut buf: FaceBuf,
        g: &'a Expanded,
        incoming: bool,
        work: &mut Work<'_>,
    ) -> LayoutResult<Self> {
        let (csr, peer, offset, peer_offset): (&Csr, _, _, _) = if incoming {
            (&g.pred, &g.from, &g.target_offset, &g.source_offset)
        } else {
            (&g.succ, &g.to, &g.source_offset, &g.target_offset)
        };
        let n = g.rank.len();
        let m = g.from.len();
        work.charge(n)?;
        work.charge(m)?;
        if incoming {
            work.charge(m)?;
        }
        clear_reserve(
            &mut buf.start,
            n.checked_add(1).ok_or(WorkError::ArithmeticOverflow)?,
        )?;
        clear_reserve(&mut buf.segments, m)?;
        clear_reserve(&mut buf.local, m)?;
        buf.local.resize(m, 0);
        clear_reserve(&mut buf.count, n)?;
        buf.count.resize(n, 0);
        let packed_len = if incoming { m } else { 0 };
        clear_reserve(&mut buf.packed, packed_len)?;
        buf.packed.resize(packed_len, Occurrence::default());
        clear_reserve(&mut buf.sweep_peer, m)?;
        clear_reserve(&mut buf.sweep_shift, m)?;
        clear_reserve(&mut buf.sweep_weight, m)?;
        let mut single_contacts = true;
        for v in 0..n {
            let first = buf.segments.len();
            buf.start.push(first);
            let incident = csr.at(v as u32);
            work.visit(incident.len() + 1)?;
            for &e in incident {
                let e = e as usize;
                // A capped, unexpanded long edge has no attachment on the intervening ranks.
                if g.rank[g.to[e] as usize].checked_sub(g.rank[g.from[e] as usize]) == Some(1) {
                    buf.segments.push(e);
                }
            }
            let edges = &mut buf.segments[first..];
            if let Some(&head) = edges.first() {
                work.visit(edges.len())?;
                let shared = edges.iter().all(|&e| offset[e] == offset[head]);
                if !shared {
                    single_contacts = false;
                    work.sort(edges, |&a, &b| {
                        numeric_cmp(offset[a], offset[b]).then(a.cmp(&b))
                    })?;
                }
                for &e in edges.iter() {
                    let p = peer[e];
                    let off = peer_offset[e];
                    let width = g.width[p as usize];
                    let shift = if off != 0.0 && width > 0.0 {
                        off / width
                    } else {
                        0.0
                    };
                    buf.sweep_peer.push(p);
                    buf.sweep_shift.push(shift);
                    buf.sweep_weight.push(f64::from(g.weight[e]));
                }
                if !incoming && shared {
                    buf.count[v] = 1;
                    continue;
                }
                work.visit(edges.len())?;
                let mut index = 0u32;
                for (port, group) in edges.chunk_by(|&a, &b| offset[a] == offset[b]).enumerate() {
                    let port_end = index + group.len() as u32;
                    for &e in group {
                        buf.local[e] = port as u32;
                        if incoming {
                            buf.packed[e] = Occurrence { index, port_end };
                        }
                        index += 1;
                    }
                    buf.count[v] = port as u32 + 1;
                }
            }
        }
        buf.start.push(buf.segments.len());
        Ok(Self {
            buf,
            peer,
            single_contacts,
        })
    }

    fn range(&self, v: u32) -> Range<usize> {
        let v = v as usize;
        self.buf.start[v]..self.buf.start[v + 1]
    }

    fn at(&self, v: u32) -> &[usize] {
        &self.buf.segments[self.range(v)]
    }
}

struct Ports<'a> {
    source: Face<'a>,
    target: Face<'a>,
}

#[derive(Clone, Copy, Debug, Default)]
struct Place {
    pos: usize,
    source: usize,
    target: usize,
    packed_target: usize,
}

/// Rank-contiguous snapshots let an attempt restore the entire order with one copy. The input
/// graph is published only after all work charges and cancellation checks succeed.
struct Order {
    start: Vec<usize>,
    ids: Vec<u32>,
    place: Vec<Place>,
}

impl Order {
    fn from_rows(g: &Expanded, ports: &Ports<'_>, work: &mut Work<'_>) -> LayoutResult<Self> {
        let n = g.rank.len();
        work.charge(n + g.layers.len())?;
        let mut order = Self {
            start: reserved(g.layers.len() + 1)?,
            ids: reserved(n)?,
            place: filled(n, Place::default())?,
        };
        for row in &g.layers {
            order.start.push(order.ids.len());
            order.ids.extend_from_slice(row);
        }
        order.start.push(n);
        for rank in 0..order.ranks() {
            order.reindex(rank, ports, work)?;
        }
        Ok(order)
    }

    fn range(&self, rank: usize) -> Range<usize> {
        self.start[rank]..self.start[rank + 1]
    }

    fn ranks(&self) -> usize {
        self.start.len() - 1
    }

    fn reindex(&mut self, rank: usize, ports: &Ports<'_>, work: &mut Work<'_>) -> LayoutResult<()> {
        self.reindex_span(rank, self.range(rank), ports, work)
    }

    fn reindex_span(
        &mut self,
        rank: usize,
        span: Range<usize>,
        ports: &Ports<'_>,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        work.visit(span.len() + 1)?;
        let first = span.start - self.start[rank];
        let mut place = if first == 0 {
            Place::default()
        } else {
            let previous = self.ids[span.start - 1];
            let mut prefix = self.place[previous as usize];
            prefix.advance(previous, ports);
            prefix
        };
        for &id in &self.ids[span] {
            let v = id as usize;
            self.place[v] = place;
            place.advance(id, ports);
        }
        Ok(())
    }

    fn restore(&mut self, ids: &[u32], ports: &Ports<'_>, work: &mut Work<'_>) -> LayoutResult<()> {
        self.restore_rows(ids, 0..self.ranks(), ports, work)
    }

    fn restore_rows(
        &mut self,
        ids: &[u32],
        ranks: Range<usize>,
        ports: &Ports<'_>,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        for rank in ranks {
            let row = self.range(rank);
            work.visit(row.len() + 1)?;
            if self.ids[row.clone()] != ids[row.clone()] {
                work.visit(row.len())?;
                self.ids[row.clone()].copy_from_slice(&ids[row]);
                self.reindex(rank, ports, work)?;
            }
        }
        Ok(())
    }

    fn swap(&mut self, i: usize, ports: &Ports<'_>) {
        let a = self.ids[i] as usize;
        let b = self.ids[i + 1];
        let mut left = self.place[a];
        self.place[b as usize] = left;
        left.advance(b, ports);
        self.place[a] = left;
        self.ids.swap(i, i + 1);
    }
}

impl Place {
    fn advance(&mut self, id: u32, ports: &Ports<'_>) {
        self.pos += 1;
        self.source += ports.source.count[id as usize] as usize;
        self.target += ports.target.count[id as usize] as usize;
        self.packed_target += ports.target.range(id).len();
    }
}

#[derive(Debug, Default)]
struct InitialScratch {
    start: Vec<usize>,
    next: Vec<usize>,
    place: Vec<Place>,
    seen: Vec<bool>,
    roots: Vec<usize>,
    stack: Vec<usize>,
    preference_slot: Vec<usize>,
}

impl InitialScratch {
    fn retained_bytes(&self) -> usize {
        capacity_bytes(&self.start)
            + capacity_bytes(&self.next)
            + capacity_bytes(&self.place)
            + capacity_bytes(&self.seen)
            + capacity_bytes(&self.roots)
            + capacity_bytes(&self.stack)
            + capacity_bytes(&self.preference_slot)
    }
}

#[cfg(test)]
fn initial_order(
    g: &Expanded,
    nodes: &[NodeSpec],
    ports: &Ports<'_>,
    work: &mut Work<'_>,
) -> LayoutResult<(Order, Vec<usize>, bool)> {
    let mut scratch = InitialScratch::default();
    let (order, has_editor_hint) = initial_order_with_scratch(g, nodes, ports, &mut scratch, work)?;
    Ok((order, scratch.preference_slot, has_editor_hint))
}

fn initial_order_with_scratch(
    g: &Expanded,
    nodes: &[NodeSpec],
    ports: &Ports<'_>,
    scratch: &mut InitialScratch,
    work: &mut Work<'_>,
) -> LayoutResult<(Order, bool)> {
    let n = g.rank.len();
    work.charge(n)?;
    clear_reserve(
        &mut scratch.start,
        g.layers
            .len()
            .checked_add(1)
            .ok_or(WorkError::ArithmeticOverflow)?,
    )?;
    scratch.start.push(0);
    for row in &g.layers {
        scratch
            .start
            .push(scratch.start.last().copied().unwrap() + row.len());
    }
    clear_reserve(&mut scratch.next, g.layers.len())?;
    scratch
        .next
        .extend_from_slice(&scratch.start[..g.layers.len()]);
    clear_reserve(&mut scratch.place, n)?;
    scratch.place.resize(n, Place::default());
    let mut order = Order {
        start: std::mem::take(&mut scratch.start),
        ids: filled(n, 0)?,
        place: std::mem::take(&mut scratch.place),
    };
    clear_reserve(&mut scratch.seen, n)?;
    scratch.seen.resize(n, false);
    clear_reserve(
        &mut scratch.roots,
        g.layers.iter().map(Vec::len).max().unwrap_or(0),
    )?;
    clear_reserve(&mut scratch.stack, n)?;
    let declared = |&v: &usize| (nodes.get(v).map_or(u32::MAX, |node| node.seq), v);
    // Visit disconnected sources on later ranks too. Sorting each set of children by sequence
    // makes the walk independent of the segment insertion order.
    for row in &g.layers {
        scratch.roots.clear();
        scratch.roots.extend(
            row.iter()
                .map(|&v| v as usize)
                .filter(|&v| !scratch.seen[v]),
        );
        work.sort(&mut scratch.roots, |a, b| declared(a).cmp(&declared(b)))?;
        for &root in &scratch.roots {
            scratch.stack.push(root);
            while let Some(v) = scratch.stack.pop() {
                work.visit(1)?;
                if std::mem::replace(&mut scratch.seen[v], true) {
                    continue;
                }
                let dest = &mut scratch.next[g.rank[v] as usize];
                order.ids[*dest] = v as u32;
                *dest += 1;
                let first = scratch.stack.len();
                let edges = ports.source.at(v as u32);
                let constraints = if !g.constraint_succ.entries.is_empty() && v < nodes.len() {
                    g.constraint_succ.at(v as u32)
                } else {
                    &[]
                };
                let successors = edges
                    .len()
                    .checked_add(constraints.len())
                    .ok_or(WorkError::ArithmeticOverflow)?;
                work.visit(successors)?;
                scratch
                    .stack
                    .try_reserve(successors)
                    .map_err(|_| LayoutError::AllocationLimit)?;
                scratch.stack.extend(
                    edges
                        .iter()
                        .map(|&e| g.to[e] as usize)
                        .chain(constraints.iter().map(|&v| v as usize))
                        .filter(|&v| !scratch.seen[v]),
                );
                work.sort(&mut scratch.stack[first..], |a, b| {
                    declared(b).cmp(&declared(a))
                })?;
            }
        }
    }

    let preference = |v: usize| {
        let node = &nodes[v];
        stateless_hint(node).unwrap_or(f64::from(node.seq))
    };
    let compare = |a: usize, b: usize| {
        numeric_cmp(preference(a), preference(b)).then(nodes[a].seq.cmp(&nodes[b].seq))
    };
    clear_reserve(&mut scratch.preference_slot, nodes.len())?;
    scratch.preference_slot.resize(nodes.len(), 0);
    let mut has_editor_hint = false;
    for r in 0..order.ranks() {
        let range = order.range(r);
        work.visit(range.len() + 1)?;
        scratch.roots.clear();
        scratch.roots.extend(
            order.ids[range.clone()]
                .iter()
                .map(|&v| v as usize)
                .filter(|&v| v < nodes.len()),
        );
        work.sort(&mut scratch.roots, |&a, &b| compare(a, b).then(a.cmp(&b)))?;
        let mut slot = 0;
        for (i, &v) in scratch.roots.iter().enumerate() {
            has_editor_hint |= nodes[v].editor_order_hint().is_some();
            if i > 0 && compare(scratch.roots[i - 1], v) != Ordering::Equal {
                slot += 1;
            }
            scratch.preference_slot[v] = slot;
        }
        if !scratch.roots.is_empty()
            && scratch
                .roots
                .iter()
                .all(|&v| stateless_hint(&nodes[v]).is_some())
        {
            let real_slots = order.ids[range]
                .iter_mut()
                .filter(|v| (**v as usize) < nodes.len());
            for (at, &v) in real_slots.zip(&scratch.roots) {
                *at = v as u32;
            }
        }
        order.reindex(r, ports, work)?;
    }
    Ok((order, has_editor_hint))
}

#[derive(Debug, Default)]
struct Fenwick {
    tree: Vec<u32>,
    seen: u32,
}

impl Fenwick {
    fn reset(&mut self, slots: usize, work: &mut Work<'_>) -> LayoutResult<()> {
        let size = slots
            .checked_next_power_of_two()
            .ok_or(WorkError::ArithmeticOverflow)?;
        if self.tree.capacity() < size {
            work.charge(size)?;
        } else {
            work.visit(size)?;
        }
        self.tree.clear();
        self.tree
            .try_reserve(size)
            .map_err(|_| LayoutError::AllocationLimit)?;
        self.tree.resize(size, 0);
        self.seen = 0;
        Ok(())
    }

    fn greater(&self, slot: usize) -> u64 {
        let mut count = self.seen;
        let mut i = slot + 1;
        while i > 0 {
            count -= self.tree[i - 1];
            i &= i - 1;
        }
        u64::from(count)
    }

    fn insert(&mut self, slot: usize) {
        self.seen += 1;
        let mut i = slot;
        while i < self.tree.len() {
            self.tree[i] += 1;
            i |= i + 1;
        }
    }

    fn charge_entries(&self, count: usize, work: &mut Work<'_>) -> LayoutResult<()> {
        charge_crossing_entries(count, self.tree.len().ilog2() as usize + 1, work)
    }
}

fn charge_crossing_entries(count: usize, levels: usize, work: &mut Work<'_>) -> LayoutResult<()> {
    work.visit(
        count
            .checked_mul(2 * levels)
            .ok_or(WorkError::ArithmeticOverflow)?,
    )
}

fn crossings(
    order: &Order,
    ports: &Ports<'_>,
    tree: &mut Fenwick,
    work: &mut Work<'_>,
) -> LayoutResult<u64> {
    let mut count = 0;
    for r in 1..order.ranks() {
        work.visit(1)?;
        count += rank_crossings(r, order, ports, tree, work)?;
    }
    Ok(count)
}

fn rank_crossings(
    rank: usize,
    order: &Order,
    ports: &Ports<'_>,
    tree: &mut Fenwick,
    work: &mut Work<'_>,
) -> LayoutResult<u64> {
    let north = &order.ids[order.range(rank - 1)];
    let south = &order.ids[order.range(rank)];
    let (Some(&n), Some(&s)) = (north.last(), south.last()) else {
        return Ok(0);
    };
    let slots = order.place[s as usize].target + ports.target.count[s as usize] as usize;
    let source_slots = order.place[n as usize].source + ports.source.count[n as usize] as usize;
    if slots < 2 || source_slots < 2 {
        return Ok(0);
    }
    let source = &ports.source;
    let target = &ports.target;
    let same_source = |&a: &usize, &b: &usize| source.local[a] == source.local[b];
    let destination = |e: usize| order.place[source.peer[e] as usize];
    let occurrences = order.place[s as usize].packed_target + target.range(s).len();
    if occurrences <= u64::BITS as usize {
        // Give each occurrence its own bit. Queries exclude the complete target contact,
        // and only see completed source contacts. Shared ports can have any multiplicity.
        let mut seen = 0u64;
        let mut count = 0;
        for &v in north {
            let edges = source.at(v);
            work.visit(edges.len() + 1)?;
            for group in edges.chunk_by(same_source) {
                let mut next = seen;
                for &e in group {
                    let base = destination(e).packed_target as u32;
                    let Occurrence { index, port_end } = target.packed[e];
                    let suffix = u64::MAX.checked_shl(base + port_end).unwrap_or(0);
                    count += u64::from((seen & suffix).count_ones());
                    next |= 1 << (base + index);
                }
                seen = next;
            }
        }
        return Ok(count);
    }

    tree.reset(slots, work)?;
    let target_key = |e: usize| destination(e).target + target.local[e] as usize;
    let mut count = 0;
    for &v in north {
        work.visit(1)?;
        let edges = source.at(v);
        if edges.is_empty() {
            continue;
        }
        tree.charge_entries(edges.len(), work)?;
        // Batch queries before insertion: segments sharing the same source port never
        // contribute an inversion amongst themselves, whatever their destination order.
        for group in edges.chunk_by(same_source) {
            for &e in group {
                count += tree.greater(target_key(e));
            }
            for &e in group {
                tree.insert(target_key(e));
            }
        }
    }
    Ok(count)
}

const NO_PREFERENCE: usize = usize::MAX;

fn inversions<const EDITOR: bool>(
    ids: &[u32],
    starts: &[usize],
    preference: &[usize],
    tree: &mut Fenwick,
    work: &mut Work<'_>,
) -> LayoutResult<u64> {
    let ranks = preference_ranks::<EDITOR>(ids, starts, preference, work)?;
    selected_inversions::<EDITOR>(ids, starts, preference, &ranks, tree, work)
}

fn preference_ranks<const EDITOR: bool>(
    ids: &[u32],
    starts: &[usize],
    preference: &[usize],
    work: &mut Work<'_>,
) -> LayoutResult<Vec<usize>> {
    let mut ranks = Vec::new();
    for (rank, bounds) in starts.windows(2).enumerate() {
        let row = &ids[bounds[0]..bounds[1]];
        work.visit(row.len() + 1)?;
        let mut comparable = row.iter().filter(|&&id| {
            preference
                .get(id as usize)
                .is_some_and(|&slot| !EDITOR || slot != NO_PREFERENCE)
        });
        if comparable.nth(1).is_some() {
            work.visit(1)?;
            push(&mut ranks, rank)?;
        }
    }
    Ok(ranks)
}

fn selected_inversions<const EDITOR: bool>(
    ids: &[u32],
    starts: &[usize],
    preference: &[usize],
    ranks: &[usize],
    tree: &mut Fenwick,
    work: &mut Work<'_>,
) -> LayoutResult<u64> {
    let mut total = 0;
    for &rank in ranks {
        let row = &ids[starts[rank]..starts[rank + 1]];
        work.visit(1)?;
        if row.len() <= u64::BITS as usize
            && let Some(count) = distinct_inversions::<EDITOR>(row, preference, work)?
        {
            total += count;
            continue;
        }
        tree.reset(row.len(), work)?;
        tree.charge_entries(row.len(), work)?;
        for &v in row {
            if let Some(&slot) = preference.get(v as usize)
                && (!EDITOR || slot != NO_PREFERENCE)
            {
                total += tree.greater(slot);
                tree.insert(slot);
            }
        }
    }
    Ok(total)
}

fn distinct_inversions<const EDITOR: bool>(
    row: &[u32],
    preference: &[usize],
    work: &mut Work<'_>,
) -> LayoutResult<Option<u64>> {
    work.visit(row.len())?;
    let mut seen = 0u64;
    let mut count = 0;
    for &v in row {
        let Some(&slot) = preference.get(v as usize) else {
            continue;
        };
        if EDITOR && slot == NO_PREFERENCE {
            continue;
        }
        let bit = 1u64 << slot;
        if seen & bit != 0 {
            return Ok(None);
        }
        count += u64::from((seen & (!1u64 << slot)).count_ones());
        seen |= bit;
    }
    Ok(Some(count))
}

struct EditorSeed {
    ids: Vec<u32>,
    preference: Vec<usize>,
    anchored: bool,
}

fn editor_seed(
    stateless: &[u32],
    order: &Order,
    nodes: &[NodeSpec],
    rules: &Rules<'_>,
    work: &mut Work<'_>,
) -> LayoutResult<Option<EditorSeed>> {
    work.charge(nodes.len())?;
    let mut preference = filled(nodes.len(), NO_PREFERENCE)?;
    let anchored = !rules.pins.is_empty() || !rules.lanes.is_empty() || nodes.iter().any(synthetic);
    let mut ids = snapshot(stateless, work)?;
    let mut survivors = reserved(
        order
            .start
            .windows(2)
            .map(|row| row[1] - row[0])
            .max()
            .unwrap_or(0),
    )?;
    let hint = |vertex: usize| nodes.get(vertex).and_then(NodeSpec::editor_order_hint);
    let cross = |vertex: usize| hint(vertex).unwrap().cross_key;
    let adjacent = |&left: &u32, &right: &u32| {
        let (left, right) = (left as usize, right as usize);
        !anchored
            || !nodes.get(left).is_some_and(synthetic)
                && !nodes.get(right).is_some_and(synthetic)
                && rules.pin(left) == rules.pin(right)
                && rules.lane(left) == rules.lane(right)
                && rules
                    .groups
                    .as_ref()
                    .is_none_or(|groups| groups.owner[left] == groups.owner[right])
    };
    let mut comparable = false;
    for rank in 0..order.ranks() {
        let row = order.range(rank);
        work.visit(row.len() + 1)?;
        if row.len() < 2 || rules.fixed(rank) {
            continue;
        }
        let mut offset = 0;
        for run in ids[row].chunk_by_mut(adjacent) {
            let first = offset;
            offset += run.len();
            if run.len() < 2 {
                continue;
            }
            survivors.clear();
            survivors.extend(
                run.iter()
                    .map(|&vertex| vertex as usize)
                    .filter(|&vertex| hint(vertex).is_some()),
            );
            if survivors.len() < 2 {
                continue;
            }
            work.sort(&mut survivors, |&left, &right| {
                numeric_cmp(cross(left), cross(right))
                    .then(nodes[left].seq.cmp(&nodes[right].seq))
                    .then(left.cmp(&right))
            })?;
            let mut slot = first;
            for (index, &vertex) in survivors.iter().enumerate() {
                if index > 0 && cross(survivors[index - 1]) != cross(vertex) {
                    slot += 1;
                }
                preference[vertex] = slot;
            }
            if slot == first {
                continue;
            }
            comparable = true;
            let slots = run.iter_mut().filter(|at| hint(**at as usize).is_some());
            for (at, &vertex) in slots.zip(&survivors) {
                *at = vertex as u32;
            }
        }
    }
    Ok(comparable.then_some(EditorSeed {
        ids,
        preference,
        anchored,
    }))
}

#[derive(Debug, Default)]
struct Sweep {
    mean: Vec<f64>,
    moving: Vec<usize>,
    gap_crossings: Vec<Option<u64>>,
    dirty_gaps: Vec<usize>,
    total_crossings: u64,
    settled: Vec<u8>,
    pair_keys: Vec<[Option<(u32, Ordering)>; 2]>,
}

#[derive(Default)]
struct Rules<'a> {
    pins: &'a [NodeSpec],
    lanes: &'a [usize],
    fixed: [Option<usize>; 2],
    groups: Option<Groups<'a>>,
}

impl Rules<'_> {
    fn pin(&self, v: usize) -> i8 {
        self.pins.get(v).map_or(0, |n| n.solver.pin)
    }

    fn lane(&self, v: usize) -> usize {
        self.lanes.get(v).copied().unwrap_or_default()
    }

    fn fixed(&self, rank: usize) -> bool {
        self.fixed.contains(&Some(rank))
    }

    fn exchangeable(&self, a: u32, b: u32) -> bool {
        let (a, b) = (a as usize, b as usize);
        self.pin(a) == self.pin(b)
            && self.lane(a) == self.lane(b)
            && self
                .groups
                .as_ref()
                .is_none_or(|groups| groups.owner[a] == groups.owner[b])
    }

    fn can_mirror<const LIMITED: bool>(&self) -> bool {
        !LIMITED || self.pins.is_empty() && self.lanes.is_empty() && self.fixed == [None; 2]
    }

    fn initial(
        &mut self,
        order: &mut Order,
        ports: &Ports<'_>,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        for r in 0..order.ranks() {
            let range = order.range(r);
            let row = &mut order.ids[range];
            if row.len() < 2 || self.fixed(r) {
                continue;
            }
            if !self.pins.is_empty() || !self.lanes.is_empty() {
                work.charge_sort(row.len())?;
                row.sort_unstable_by_key(|&v| {
                    let v = v as usize;
                    (self.lane(v), self.pin(v), order.place[v].pos)
                });
                order.reindex(r, ports, work)?;
            }
            if let Some(groups) = &mut self.groups
                && groups.needs_tree(r)
            {
                let range = order.range(r);
                groups.arrange(
                    r,
                    &mut order.ids[range],
                    &order.place,
                    |v| order.place[v].pos as f64,
                    work,
                )?;
                order.reindex(r, ports, work)?;
            }
        }
        Ok(())
    }
}

impl Sweep {
    fn reset_crossings(&mut self, gaps: usize, work: &mut Work<'_>) -> LayoutResult<()> {
        work.charge(gaps.checked_mul(2).ok_or(WorkError::ArithmeticOverflow)?)?;
        clear_reserve(&mut self.gap_crossings, gaps)?;
        clear_reserve(&mut self.dirty_gaps, gaps)?;
        self.gap_crossings.resize(gaps, None);
        self.dirty_gaps.extend(0..gaps);
        self.total_crossings = 0;
        Ok(())
    }

    fn reset_rows(&mut self, ranks: usize, work: &mut Work<'_>) -> LayoutResult<()> {
        work.charge(ranks.checked_mul(2).ok_or(WorkError::ArithmeticOverflow)?)?;
        clear_reserve(&mut self.settled, ranks)?;
        clear_reserve(&mut self.pair_keys, ranks)?;
        self.settled.resize(ranks, 0);
        self.pair_keys.resize(ranks, [None; 2]);
        Ok(())
    }

    fn invalidate_crossings(&mut self, rank: usize) {
        let first = rank.saturating_sub(1);
        for gap in first..(rank + 1).min(self.gap_crossings.len()) {
            if let Some(count) = self.gap_crossings[gap].take() {
                self.total_crossings -= count;
                // Each gap appears at most once until the next score.
                self.dirty_gaps.push(gap);
            }
        }
    }

    fn changed_rank(&mut self, rank: usize) {
        self.invalidate_crossings(rank);
        self.settled[rank] = 0;
        if rank > 0 {
            self.settled[rank - 1] &= 0b1100;
            self.pair_keys[rank - 1][0] = None;
        }
        if rank + 1 < self.settled.len() {
            self.settled[rank + 1] &= 0b0011;
            self.pair_keys[rank + 1][1] = None;
        }
    }

    fn crossings(
        &mut self,
        order: &Order,
        ports: &Ports<'_>,
        tree: &mut Fenwick,
        work: &mut Work<'_>,
    ) -> LayoutResult<u64> {
        self.crossings_up_to(order, ports, tree, u64::MAX, work)
    }

    /// An unfinished score strictly above the incumbent loses regardless of its remaining
    /// gaps. Keep those gaps pending so another sweep can reuse or complete the partial score.
    fn crossings_up_to(
        &mut self,
        order: &Order,
        ports: &Ports<'_>,
        tree: &mut Fenwick,
        incumbent: u64,
        work: &mut Work<'_>,
    ) -> LayoutResult<u64> {
        while self.total_crossings <= incumbent {
            let Some(gap) = self.dirty_gaps.pop() else {
                break;
            };
            work.visit(1)?;
            let exact = rank_crossings(gap + 1, order, ports, tree, work)?;
            self.gap_crossings[gap] = Some(exact);
            self.total_crossings += exact;
        }
        Ok(self.total_crossings)
    }

    fn run<const LIMITED: bool>(
        &mut self,
        order: &mut Order,
        ports: &Ports<'_>,
        (down, right): (bool, bool),
        rules: &mut Rules<'_>,
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        let face = if down { &ports.target } else { &ports.source };
        // A settled row depends only on its current order and the adjacent row
        // it follows. The two tie directions can settle independently.
        let grouped = LIMITED && rules.groups.is_some();
        let bits = (if grouped { 0b11 } else { 1 << u8::from(right) }) << (2 * u8::from(down));
        if self.settled.len() != order.ranks() {
            self.reset_rows(order.ranks(), work)?;
        }
        let mut changed = false;
        for step in 1..order.ranks() {
            let rank = if down { step } else { order.ranks() - 1 - step };
            let row = order.range(rank);
            work.visit(1)?;
            if self.settled[rank] & bits == bits {
                continue;
            }
            if row.len() < 2 || LIMITED && rules.fixed(rank) {
                continue;
            }
            let side = usize::from(down);
            if !grouped && let &[a, b] = &order.ids[row.clone()] {
                let ra = face.range(a);
                let rb = face.range(b);
                if ra.is_empty() || rb.is_empty() {
                    self.settled[rank] |= 0b11 << (2 * side);
                    continue;
                }
                // Both tie directions use the same peer coordinates. A swap in this row
                // reverses the comparison, while a swap in its neighbor invalidates it.
                let primary = if let Some((first, key)) = self.pair_keys[rank][side] {
                    if first == a { key } else { key.reverse() }
                } else {
                    let constraint = if LIMITED {
                        (rules.lane(a as usize), rules.pin(a as usize))
                            .cmp(&(rules.lane(b as usize), rules.pin(b as usize)))
                    } else {
                        Ordering::Equal
                    };
                    let key = if constraint.is_eq() {
                        let a_mean = neighbor_mean(order, face, ra, work)?;
                        let b_mean = neighbor_mean(order, face, rb, work)?;
                        numeric_cmp(a_mean, b_mean)
                    } else {
                        constraint
                    };
                    self.pair_keys[rank][side] = Some((a, key));
                    key
                };
                if primary.is_gt() || primary.is_eq() && right {
                    work.visit(1)?;
                    order.swap(row.start, ports);
                    self.changed_rank(rank);
                    changed = true;
                }
                let stable = if primary.is_eq() { 0b01 } else { 0b11 };
                self.settled[rank] |= stable << (2 * side);
                continue;
            }
            work.visit(row.len())?;
            self.moving.clear();
            for &v in &order.ids[row.clone()] {
                let edges = face.range(v);
                if edges.is_empty() {
                    if LIMITED && rules.groups.is_some() {
                        let across = order.range(if down { rank - 1 } else { rank + 1 }).len();
                        self.mean[v as usize] =
                            order.place[v as usize].pos as f64 * across as f64 / row.len() as f64;
                    }
                    continue;
                }
                self.mean[v as usize] = neighbor_mean(order, face, edges, work)?;
                self.moving.push(v as usize);
            }
            if LIMITED && let Some(groups) = &mut rules.groups {
                if groups.arrange(
                    rank,
                    &mut order.ids[row],
                    &order.place,
                    |v| self.mean[v],
                    work,
                )? {
                    order.reindex(rank, ports, work)?;
                    self.changed_rank(rank);
                    changed = true;
                } else {
                    self.settled[rank] |= bits;
                }
                continue;
            }
            if self.moving.len() < 2 {
                self.settled[rank] |= bits;
                continue;
            }
            let compare = |&a: &usize, &b: &usize| {
                let constraint = if LIMITED {
                    (rules.lane(a), rules.pin(a)).cmp(&(rules.lane(b), rules.pin(b)))
                } else {
                    Ordering::Equal
                };
                constraint
                    .then_with(|| numeric_cmp(self.mean[a], self.mean[b]))
                    .then_with(|| {
                        let old = order.place[a].pos.cmp(&order.place[b].pos);
                        if right { old.reverse() } else { old }
                    })
            };
            if self.moving.len() <= 8 {
                // Narrow ranks often arrive almost sorted from the preceding sweep.
                // The insertion route takes at most 28 metered comparisons and swaps.
                for next in 1..self.moving.len() {
                    for i in (1..=next).rev() {
                        work.visit(1)?;
                        if !compare(&self.moving[i - 1], &self.moving[i]).is_gt() {
                            break;
                        }
                        self.moving.swap(i - 1, i);
                    }
                }
            } else {
                work.sort(&mut self.moving, compare)?;
            }
            let start = row.start;
            let slots = order.ids[row]
                .iter_mut()
                .enumerate()
                .filter(|(_, v)| !face.at(**v).is_empty());
            let (mut first, mut last) = (usize::MAX, 0);
            for ((index, at), &v) in slots.zip(&self.moving) {
                if *at != v as u32 {
                    first = first.min(index);
                    last = index;
                    *at = v as u32;
                }
            }
            if first <= last {
                // The changed span is a permutation of the same vertices, so positions and
                // contact prefix sums outside it remain valid even when faces have many ports.
                order.reindex_span(rank, start + first..start + last + 1, ports, work)?;
                self.changed_rank(rank);
                changed = true;
            } else {
                self.settled[rank] |= bits;
            }
        }
        Ok(changed)
    }
}

fn neighbor_mean(
    order: &Order,
    face: &Face<'_>,
    range: Range<usize>,
    work: &mut Work<'_>,
) -> LayoutResult<f64> {
    let len = range.len();
    work.visit(len)?;
    let peers = &face.buf.sweep_peer[range.clone()];
    let shifts = &face.buf.sweep_shift[range.clone()];
    let edge_weights = &face.buf.sweep_weight[range];
    let mut sum = 0.0;
    let mut weights = 0.0;
    for i in 0..len {
        let x = order.place[peers[i] as usize].pos as f64 + shifts[i];
        let weight = edge_weights[i];
        sum += weight * x;
        weights += weight;
    }
    let mean = sum / weights;
    if mean.is_finite() {
        Ok(mean)
    } else {
        Err(WorkError::ArithmeticOverflow.into())
    }
}

/// Strict inversion counts for both orders of an adjacent pair. Consume each sorted run once;
/// equal keys at a shared neighbor port contribute to neither orientation.
fn between(a: &[usize], b: &[usize]) -> (u64, u64) {
    let (mut before, mut after) = (0, 0);
    let mut j = 0;
    for run in a.chunk_by(|x, y| x == y) {
        let key = run[0];
        while j < b.len() && b[j] < key {
            j += 1;
        }
        before += run.len() as u64 * j as u64;
        while j < b.len() && b[j] == key {
            j += 1;
        }
        after += run.len() as u64 * (b.len() - j) as u64;
    }
    (before, after)
}

/// One flat slice per incidence list. All keys for a vertex depend only on its incident peers on
/// the opposite rank and fixed port offsets. Swaps inside the vertex's own rank leave its keys
/// valid, and a swap on an adjacent rank invalidates only neighbors of the swapped pair.
#[derive(Debug, Default)]
struct NeighborKeys {
    keys: Vec<usize>,
    vertex_gen: Vec<u32>,
    generation: u32,
}

impl NeighborKeys {
    #[cfg(test)]
    fn new(segments: usize, _ranks: usize) -> LayoutResult<Self> {
        let mut result = Self::default();
        result.reset(segments, 0)?;
        Ok(result)
    }

    fn reset(&mut self, segments: usize, vertices: usize) -> LayoutResult<()> {
        clear_reserve(&mut self.keys, segments)?;
        self.keys.resize(segments, 0);
        if self.vertex_gen.len() < vertices {
            self.vertex_gen
                .try_reserve(vertices - self.vertex_gen.len())
                .map_err(|_| LayoutError::AllocationLimit)?;
            self.vertex_gen.resize(vertices, 0);
        }
        match self.generation.checked_add(1) {
            Some(epoch) => self.generation = epoch,
            None => {
                self.vertex_gen.fill(0);
                self.generation = 1;
            }
        }
        Ok(())
    }

    #[cfg(test)]
    fn prepare(
        &mut self,
        rank: usize,
        order: &Order,
        ports: &Ports<'_>,
        incoming: bool,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        if self.vertex_gen.len() < order.place.len() {
            self.vertex_gen
                .try_reserve(order.place.len() - self.vertex_gen.len())
                .map_err(|_| LayoutError::AllocationLimit)?;
            self.vertex_gen.resize(order.place.len(), 0);
        }
        for &v in &order.ids[order.range(rank)] {
            self.ensure_vertex(v, order, ports, incoming, work)?;
        }
        Ok(())
    }

    fn ensure_vertex(
        &mut self,
        v: u32,
        order: &Order,
        ports: &Ports<'_>,
        incoming: bool,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        let slot = v as usize;
        if self.vertex_gen[slot] == self.generation {
            return Ok(());
        }
        let (own, opposite) = if incoming {
            (&ports.target, &ports.source)
        } else {
            (&ports.source, &ports.target)
        };
        let edges = own.at(v);
        work.visit(1 + edges.len())?;
        let keys = &mut self.keys[own.range(v)];
        for (key, &e) in keys.iter_mut().zip(edges) {
            let place = order.place[own.peer[e] as usize];
            let first = if incoming { place.source } else { place.target };
            *key = first + opposite.local[e] as usize;
        }
        if !keys.is_sorted() {
            work.sort(keys, usize::cmp)?;
        }
        self.vertex_gen[slot] = self.generation;
        Ok(())
    }

    #[inline]
    fn invalidate_vertex(&mut self, v: u32) {
        self.vertex_gen[v as usize] = 0;
    }

    #[cfg(test)]
    fn pair(
        &self,
        face: &Face<'_>,
        a: u32,
        b: u32,
        work: &mut Work<'_>,
    ) -> LayoutResult<(u64, u64)> {
        let a = &self.keys[face.range(a)];
        let b = &self.keys[face.range(b)];
        if a.is_empty() || b.is_empty() {
            return Ok((0, 0));
        }
        work.visit(a.len() + b.len())?;
        Ok(between(a, b))
    }

    fn pair_lazy(
        &mut self,
        a: u32,
        b: u32,
        order: &Order,
        ports: &Ports<'_>,
        incoming: bool,
        work: &mut Work<'_>,
    ) -> LayoutResult<(u64, u64)> {
        let face = if incoming {
            &ports.target
        } else {
            &ports.source
        };
        let ra = face.range(a);
        let rb = face.range(b);
        if ra.is_empty() || rb.is_empty() {
            return Ok((0, 0));
        }
        self.ensure_vertex(a, order, ports, incoming, work)?;
        self.ensure_vertex(b, order, ports, incoming, work)?;
        let ka = &self.keys[ra];
        let kb = &self.keys[rb];
        work.visit(ka.len() + kb.len())?;
        Ok(between(ka, kb))
    }
}

fn transpose_with_keys<const LIMITED: bool>(
    order: &mut Order,
    ports: &Ports<'_>,
    mut count: u64,
    rules: &Rules<'_>,
    [up, down]: &mut [NeighborKeys; 2],
    work: &mut Work<'_>,
) -> LayoutResult<u64> {
    let vertices = order.place.len();
    work.charge(ports.source.segments.len())?;
    work.charge(ports.target.segments.len())?;
    up.reset(ports.target.segments.len(), vertices)?;
    down.reset(ports.source.segments.len(), vertices)?;
    for _ in 0..8 {
        let mut changed = false;
        for r in 0..order.ranks() {
            let row = order.range(r);
            work.visit(row.len() + 1)?;
            if row.len() < 2 || LIMITED && rules.fixed(r) {
                continue;
            }
            for i in row.start..row.end - 1 {
                let (a, b) = (order.ids[i], order.ids[i + 1]);
                if LIMITED && !rules.exchangeable(a, b) {
                    continue;
                }
                let (up_old, up_new) = up.pair_lazy(a, b, order, ports, true, work)?;
                let (down_old, down_new) = down.pair_lazy(a, b, order, ports, false, work)?;
                let (old, new) = (up_old + down_old, up_new + down_new);
                if old > new {
                    order.swap(i, ports);
                    count -= old - new;
                    if count == 0 {
                        return Ok(0);
                    }
                    // Only vertices on `r - 1` or `r + 1` incident to `a` or `b` see a changed
                    // peer slot; every other vertex on adjacent ranks retains valid sorted keys.
                    for &e in ports.target.at(a).iter().chain(ports.target.at(b)) {
                        down.invalidate_vertex(ports.target.peer[e]);
                    }
                    for &e in ports.source.at(a).iter().chain(ports.source.at(b)) {
                        up.invalidate_vertex(ports.source.peer[e]);
                    }
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    Ok(count)
}

/// Try one insertion per vertex. Keys depend only on adjacent ranks, so each
/// crossed peer contributes exactly its pair delta, even across a plateau.
fn sift<const EDITOR: bool>(
    order: &mut Order,
    ports: &Ports<'_>,
    mut count: u64,
    rules: &Rules<'_>,
    (nodes, preference): (&[NodeSpec], &[usize]),
    [up, down]: &mut [NeighborKeys; 2],
    work: &mut Work<'_>,
) -> LayoutResult<u64> {
    const WIDTH: usize = 32;
    const REACH: usize = 6;
    let vertices = order.place.len();
    work.charge(ports.source.segments.len())?;
    work.charge(ports.target.segments.len())?;
    up.reset(ports.target.segments.len(), vertices)?;
    down.reset(ports.source.segments.len(), vertices)?;
    // Bound the net displacement too: later insertions can push a peer
    // which has already been sifted in this pass.
    let mut origin = [0_usize; 256];
    for rank in 0..order.ranks() {
        let row = order.range(rank);
        work.visit(row.len() + 1)?;
        if !(2..=WIDTH).contains(&row.len())
            || rules.fixed(rank)
            || order.ids[row.clone()].iter().any(|&id| {
                nodes.get(id as usize).is_some_and(|n| {
                    // Active position anchors require an editor order hint. Keep the
                    // stateless baseline independent of optional projection data.
                    (EDITOR && n.editor_order_hint().is_some()) || n.solver.boundary.is_some()
                })
            })
        {
            continue;
        }
        let mut original = [0; WIDTH];
        original[..row.len()].copy_from_slice(&order.ids[row.clone()]);
        for (slot, &id) in original[..row.len()].iter().enumerate() {
            origin[id as usize] = row.start + slot;
        }
        for &id in &original[..row.len()] {
            let from = row.start + order.place[id as usize].pos;
            let mut best = (count, 0_i32, from);
            for left in [true, false] {
                let mut crossings = count;
                let mut inversions = 0;
                for distance in 1..=REACH {
                    let to = if left {
                        from.wrapping_sub(distance)
                    } else {
                        from + distance
                    };
                    if !row.contains(&to) {
                        break;
                    }
                    work.visit(1)?;
                    let peer = order.ids[to];
                    let pushed_to = if left { to + 1 } else { to - 1 };
                    if origin[id as usize].abs_diff(to) > REACH
                        || origin[peer as usize].abs_diff(pushed_to) > REACH
                        || !rules.exchangeable(id, peer)
                    {
                        break;
                    }
                    let (a, b) = if left { (peer, id) } else { (id, peer) };
                    let (old_up, new_up) = up.pair_lazy(a, b, order, ports, true, work)?;
                    let (old_down, new_down) = down.pair_lazy(a, b, order, ports, false, work)?;
                    crossings = crossings - old_up - old_down + new_up + new_down;
                    if let (Some(&x), Some(&y)) =
                        (preference.get(a as usize), preference.get(b as usize))
                        && x != NO_PREFERENCE
                        && y != NO_PREFERENCE
                    {
                        inversions += i32::from(x < y) - i32::from(x > y);
                    }
                    if crossings < count {
                        best = best.min((crossings, inversions, to));
                    }
                }
            }
            let (next, _, to) = best;
            if next < count {
                work.visit(from.abs_diff(to))?;
                for i in (to..from).rev() {
                    order.swap(i, ports);
                }
                for i in from..to {
                    order.swap(i, ports);
                }
                count = next;
                if count == 0 {
                    return Ok(0);
                }
            }
        }
    }
    Ok(count)
}

#[cfg(test)]
fn transpose<const LIMITED: bool>(
    order: &mut Order,
    ports: &Ports<'_>,
    count: u64,
    rules: &Rules<'_>,
    work: &mut Work<'_>,
) -> LayoutResult<u64> {
    transpose_with_keys::<LIMITED>(order, ports, count, rules, &mut Default::default(), work)
}

fn snapshot(ids: &[u32], work: &mut Work<'_>) -> LayoutResult<Vec<u32>> {
    let mut copy = Vec::new();
    save_order(ids, &mut copy, work)?;
    Ok(copy)
}

fn save_order(ids: &[u32], copy: &mut Vec<u32>, work: &mut Work<'_>) -> LayoutResult<()> {
    work.charge(ids.len())?;
    clear_reserve(copy, ids.len())?;
    copy.extend_from_slice(ids);
    Ok(())
}

type Score = (u64, u64);

fn improved_mirror<const EDITOR: bool>(
    order: &mut Order,
    ports: &Ports<'_>,
    (ids, source_crossings): (&[u32], u64),
    score: Score,
    preference: &[usize],
    tree: &mut Fenwick,
    work: &mut Work<'_>,
) -> LayoutResult<Option<Score>> {
    let invariant_crossings = ports.source.single_contacts && ports.target.single_contacts;
    if invariant_crossings && (source_crossings, 0) >= score {
        return Ok(None);
    }
    if order.ids.len() == ids.len() {
        work.charge(ids.len())?;
        order.ids.copy_from_slice(ids);
    } else {
        order.ids = snapshot(ids, work)?;
    }
    for rank in 0..order.ranks() {
        let row = order.range(rank);
        work.visit(row.len())?;
        order.ids[row].reverse();
        if !invariant_crossings {
            order.reindex(rank, ports, work)?;
        }
    }
    // Reversing both ranks reverses both ends of every comparable pair. With one contact
    // per face, ties remain ties and the exact crossing count survives the mirror.
    let count = if invariant_crossings {
        source_crossings
    } else {
        crossings(order, ports, tree, work)?
    };
    if count <= score.0 {
        let candidate = (
            count,
            inversions::<EDITOR>(&order.ids, &order.start, preference, tree, work)?,
        );
        if candidate < score {
            return Ok(Some(candidate));
        }
    }
    Ok(None)
}

#[derive(Debug, Default)]
struct OrderPrep {
    source_face: FaceBuf,
    target_face: FaceBuf,
    init: InitialScratch,
}

impl OrderPrep {
    fn retained_bytes(&self) -> usize {
        self.source_face.retained_bytes()
            + self.target_face.retained_bytes()
            + self.init.retained_bytes()
    }
}

#[derive(Debug, Default)]
pub(super) struct OrderScratch {
    prep: Option<Box<OrderPrep>>,
    fenwick: Fenwick,
    initial: Vec<u32>,
    best: Vec<u32>,
    initial_gaps: Vec<Option<u64>>,
    sweep: Sweep,
    neighbors: [NeighborKeys; 2],
}

crate::scratch::retention_weights! {
    Occurrence => 8,
    Place => 32,
    Option<(u32, Ordering)> => 8,
}

impl OrderScratch {
    pub(super) fn retained_bytes(&self) -> usize {
        self.prep.as_deref().map_or(0, OrderPrep::retained_bytes)
            + capacity_bytes(&self.fenwick.tree)
            + capacity_bytes(&self.initial)
            + capacity_bytes(&self.best)
            + capacity_bytes(&self.initial_gaps)
            + capacity_bytes(&self.sweep.mean)
            + capacity_bytes(&self.sweep.moving)
            + capacity_bytes(&self.sweep.gap_crossings)
            + capacity_bytes(&self.sweep.dirty_gaps)
            + capacity_bytes(&self.sweep.settled)
            + capacity_bytes(&self.sweep.pair_keys)
            + self
                .neighbors
                .iter()
                .map(|keys| capacity_bytes(&keys.keys) + capacity_bytes(&keys.vertex_gen))
                .sum::<usize>()
    }
}

fn search<const LIMITED: bool, const EDITOR: bool>(
    (g, nodes, options): (&Expanded, &[NodeSpec], &Options),
    order: &mut Order,
    preference: &[usize],
    ports: &Ports<'_>,
    rules: &mut Rules<'_>,
    scratch: &mut OrderScratch,
    work: &mut Work<'_>,
) -> LayoutResult<(Vec<u32>, Score)> {
    let OrderScratch {
        fenwick: tree,
        initial,
        best,
        initial_gaps,
        sweep,
        neighbors,
        ..
    } = scratch;
    let gaps = order.ranks().saturating_sub(1);
    sweep.reset_crossings(gaps, work)?;
    let initial_count = sweep.crossings(order, ports, tree, work)?;
    if !EDITOR && initial_count == 0 {
        return Ok((std::mem::take(&mut order.ids), (0, 0)));
    }

    // Membership is fixed for this search. Rank bands with fewer than two preferences
    // cannot affect the score, even when their virtual vertices move during a sweep.
    let ranks = preference_ranks::<EDITOR>(&order.ids, &order.start, preference, work)?;
    let initial_score = (
        initial_count,
        selected_inversions::<EDITOR>(&order.ids, &order.start, preference, &ranks, tree, work)?,
    );
    if initial_score == (0, 0) {
        return Ok((std::mem::take(&mut order.ids), initial_score));
    }
    save_order(&order.ids, initial, work)?;
    let mut chosen = snapshot(initial, work)?;
    let mut chosen_score = initial_score;
    save_order(initial, best, work)?;
    clear_reserve(&mut sweep.mean, order.ids.len())?;
    sweep.mean.resize(order.ids.len(), 0.);
    clear_reserve(
        &mut sweep.moving,
        g.layers.iter().map(Vec::len).max().unwrap_or(0),
    )?;
    sweep.reset_rows(order.ranks(), work)?;
    let small = order.ids.len() <= options.caps.max_transpose_nodes;
    if small {
        work.charge(gaps)?;
        clear_reserve(initial_gaps, gaps)?;
        initial_gaps.extend_from_slice(&sweep.gap_crossings);
    }
    for attempt in 0..if small { 2 } else { 1 } {
        if attempt != 0 {
            order.restore(initial, ports, work)?;
            work.charge(gaps)?;
            sweep.gap_crossings.copy_from_slice(initial_gaps);
            sweep.dirty_gaps.clear();
            sweep.total_crossings = initial_count;
            sweep.reset_rows(order.ranks(), work)?;
            work.charge(initial.len())?;
            best.copy_from_slice(initial);
        }
        let mut best_score = initial_score;
        let mut count = initial_score.0;
        let mut stale = 0;
        for i in 0..options.caps.max_sweeps {
            let down = (i % 2) == attempt;
            let changed = sweep.run::<LIMITED>(order, ports, (down, i % 4 >= 2), rules, work)?;
            if changed {
                count = sweep.crossings_up_to(order, ports, tree, best_score.0, work)?;
            }
            stale = if count < best_score.0 { 0 } else { stale + 1 };
            // An unchanged order keeps its last count and cannot improve the best score again.
            if changed && count <= best_score.0 {
                let score = (
                    count,
                    selected_inversions::<EDITOR>(
                        &order.ids,
                        &order.start,
                        preference,
                        &ranks,
                        tree,
                        work,
                    )?,
                );
                if score < best_score {
                    best_score = score;
                    work.charge(best.len())?;
                    best.copy_from_slice(&order.ids);
                }
            }
            if count == 0 && (!EDITOR || best_score.1 == 0) || stale == 4 {
                break;
            }
        }
        if small && best_score.0 > 0 {
            order.restore(best, ports, work)?;
            let c =
                transpose_with_keys::<LIMITED>(order, ports, best_score.0, rules, neighbors, work)?;
            if c < best_score.0 {
                best_score = (
                    c,
                    selected_inversions::<EDITOR>(
                        &order.ids,
                        &order.start,
                        preference,
                        &ranks,
                        tree,
                        work,
                    )?,
                );
                work.charge(best.len())?;
                best.copy_from_slice(&order.ids);
            }
        }
        if best_score < chosen_score {
            chosen_score = best_score;
            std::mem::swap(best, &mut chosen);
        }
        if chosen_score == (0, 0) {
            break;
        }
    }
    if small && chosen_score.0 > 0 && chosen.len() <= 256 {
        order.restore(&chosen, ports, work)?;
        let count = sift::<EDITOR>(
            order,
            ports,
            chosen_score.0,
            rules,
            (nodes, preference),
            neighbors,
            work,
        )?;
        if count < chosen_score.0 {
            chosen_score = (
                count,
                selected_inversions::<EDITOR>(
                    &order.ids,
                    &order.start,
                    preference,
                    &ranks,
                    tree,
                    work,
                )?,
            );
            work.charge(chosen.len())?;
            chosen.copy_from_slice(&order.ids);
        }
    }
    if chosen_score != (0, 0)
        && rules.can_mirror::<LIMITED>()
        && let Some(score) = improved_mirror::<EDITOR>(
            order,
            ports,
            (&chosen, chosen_score.0),
            chosen_score,
            preference,
            tree,
            work,
        )?
    {
        return Ok((std::mem::take(&mut order.ids), score));
    }
    Ok((chosen, chosen_score))
}

fn minimize<const LIMITED: bool>(
    g: &Expanded,
    nodes: &[NodeSpec],
    options: &Options,
    rules: &mut Rules<'_>,
    scratch: &mut OrderScratch,
    work: &mut Work<'_>,
) -> LayoutResult<(Vec<u32>, u64)> {
    let mut prep = scratch.prep.take().unwrap_or_default();
    let source_buf = std::mem::take(&mut prep.source_face);
    let target_buf = std::mem::take(&mut prep.target_face);
    let source = match Face::populate(source_buf, g, false, work) {
        Ok(face) => face,
        Err(err) => {
            prep.target_face = target_buf;
            scratch.prep = Some(prep);
            return Err(err);
        }
    };
    let target = match Face::populate(target_buf, g, true, work) {
        Ok(face) => face,
        Err(err) => {
            prep.source_face = source.buf;
            scratch.prep = Some(prep);
            return Err(err);
        }
    };
    let ports = Ports { source, target };
    let result = (|| {
        let (mut order, has_editor_hint) =
            initial_order_with_scratch(g, nodes, &ports, &mut prep.init, work)?;
        let result = (|| {
            if LIMITED {
                rules.initial(&mut order, &ports, work)?;
            }
            let (stateless, (count, _)) = search::<LIMITED, false>(
                (g, nodes, options),
                &mut order,
                &prep.init.preference_slot,
                &ports,
                rules,
                scratch,
                work,
            )?;
            if !has_editor_hint {
                return Ok((stateless, count));
            }
            let Some(seed) = editor_seed(&stateless, &order, nodes, rules, work)? else {
                return Ok((stateless, count));
            };

            let stateless_score = (
                count,
                inversions::<true>(
                    &stateless,
                    &order.start,
                    &seed.preference,
                    &mut scratch.fenwick,
                    work,
                )?,
            );
            if stateless_score == (0, 0) {
                return Ok((stateless, 0));
            }

            order.ids = seed.ids;
            for rank in 0..order.ranks() {
                order.reindex(rank, &ports, work)?;
            }
            if seed.anchored {
                let candidate_count = crossings(&order, &ports, &mut scratch.fenwick, work)?;
                if candidate_count <= count
                    && (
                        candidate_count,
                        inversions::<true>(
                            &order.ids,
                            &order.start,
                            &seed.preference,
                            &mut scratch.fenwick,
                            work,
                        )?,
                    ) < stateless_score
                {
                    work.editor_choice = true;
                    return Ok((std::mem::take(&mut order.ids), candidate_count));
                }
                return Ok((stateless, count));
            }
            if LIMITED {
                rules.initial(&mut order, &ports, work)?;
            }
            let (hinted, hint_score) = search::<LIMITED, true>(
                (g, nodes, options),
                &mut order,
                &seed.preference,
                &ports,
                rules,
                scratch,
                work,
            )?;
            let score = stateless_score.min(hint_score);
            if score.1 > 0
                && rules.can_mirror::<LIMITED>()
                && let Some(mirror) = improved_mirror::<true>(
                    &mut order,
                    &ports,
                    (&stateless, count),
                    score,
                    &seed.preference,
                    &mut scratch.fenwick,
                    work,
                )?
            {
                work.editor_choice = true;
                return Ok((std::mem::take(&mut order.ids), mirror.0));
            }
            if hint_score < stateless_score {
                work.editor_choice = true;
                Ok((hinted, hint_score.0))
            } else {
                Ok((stateless, stateless_score.0))
            }
        })();
        prep.init.start = order.start;
        prep.init.place = order.place;
        result
    })();
    prep.source_face = ports.source.buf;
    prep.target_face = ports.target.buf;
    scratch.prep = Some(prep);
    result
}

pub(super) fn reduce(
    g: &mut Expanded,
    nodes: &[NodeSpec],
    options: &Options,
    work: &mut Work<'_>,
) -> LayoutResult<u64> {
    publish::<false>(g, nodes, options, &mut Rules::default(), work)
}

type Membership<'a> = (&'a [Option<GroupId>], &'a [Option<GroupId>]);

pub(super) fn constrained(
    g: &mut Expanded,
    c: &Component,
    membership: Option<Membership<'_>>,
    options: &Options,
    work: &mut Work<'_>,
) -> LayoutResult<u64> {
    let mut rules = Rules {
        pins: if c.pinned { &c.nodes } else { &[] },
        groups: membership
            .map(|(of, parents)| Groups::new(g, of, parents, work))
            .transpose()?,
        ..Rules::default()
    };
    if c.boundaries && !g.layers.is_empty() {
        for (side, r, kind) in [
            (0, 0, Kind::StartPort),
            (1, g.layers.len() - 1, Kind::EndPort),
        ] {
            let row = &g.layers[r];
            work.charge(row.len())?;
            if row.iter().all(|&v| {
                g.kind[v as usize] == kind && c.nodes[v as usize].effective_cross_key().is_some()
            }) {
                rules.fixed[side] = Some(r);
            }
        }
    }
    publish::<true>(g, &c.nodes, options, &mut rules, work)
}

#[cfg_attr(not(feature = "lanes"), allow(dead_code))]
pub(super) fn constrained_lanes(
    g: &mut Expanded,
    c: &Component,
    lanes: &[usize],
    options: &Options,
    work: &mut Work<'_>,
) -> LayoutResult<u64> {
    let mut rules = Rules {
        pins: if c.pinned { &c.nodes } else { &[] },
        lanes,
        ..Rules::default()
    };
    publish::<true>(g, &c.nodes, options, &mut rules, work)
}

pub(super) fn count_ordered(g: &Expanded, work: &mut Work<'_>) -> LayoutResult<u64> {
    let ports = Ports {
        source: Face::new(g, false, work)?,
        target: Face::new(g, true, work)?,
    };
    let order = Order::from_rows(g, &ports, work)?;
    crossings(&order, &ports, &mut Fenwick::default(), work)
}

fn publish<const LIMITED: bool>(
    g: &mut Expanded,
    nodes: &[NodeSpec],
    options: &Options,
    rules: &mut Rules<'_>,
    work: &mut Work<'_>,
) -> LayoutResult<u64> {
    work.charge(1)?;
    let mut scratch = std::mem::take(&mut g.order_scratch);
    let result = minimize::<LIMITED>(g, nodes, options, rules, &mut scratch, work);
    // Return storage before propagating errors so the outer frame can apply its cap.
    g.order_scratch = scratch;
    let (ids, crossings) = result?;
    work.charge(ids.len())?;
    work.finish()?;
    let mut rest = ids.as_slice();
    for row in &mut g.layers {
        let (new, tail) = rest.split_at(row.len());
        row.copy_from_slice(new);
        rest = tail;
    }
    Ok(crossings)
}

const GROUP_UNSEEN: usize = usize::MAX;
const GROUP_PENDING: usize = usize::MAX - 1;

#[derive(Clone, Copy)]
enum GroupItem {
    Vertex(u32),
    Group(usize),
}

#[derive(Clone, Copy, Default)]
struct GroupMean {
    sum: f64,
    count: usize,
    first: usize,
}

struct Groups<'a> {
    owner: Vec<Option<GroupId>>,
    mixed: Vec<bool>,
    parents: &'a [Option<GroupId>],
    active: Vec<usize>,
    touched: Vec<usize>,
    path: Vec<usize>,
    children: Vec<Vec<GroupItem>>,
    means: Vec<GroupMean>,
    stack: Vec<GroupItem>,
}

impl<'a> Groups<'a> {
    fn new(
        g: &Expanded,
        groups: &[Option<GroupId>],
        parents: &'a [Option<GroupId>],
        work: &mut Work<'_>,
    ) -> LayoutResult<Self> {
        u32::try_from(parents.len()).map_err(|_| WorkError::ArithmeticOverflow)?;
        work.charge(parents.len())?;
        let mut depth = filled(parents.len(), GROUP_UNSEEN)?;
        let mut path = Vec::new();
        for group in 0..parents.len() {
            let (mut current, mut base) = (Some(GroupId(group as u32)), 0);
            while let Some(GroupId(id)) = current {
                work.visit(1)?;
                let id = id as usize;
                let slot = depth
                    .get_mut(id)
                    .ok_or(LayoutError::InvalidInput("missing order group"))?;
                match *slot {
                    GROUP_PENDING => return Err(LayoutError::InvalidInput("cyclic order groups")),
                    GROUP_UNSEEN => {
                        *slot = GROUP_PENDING;
                        push(&mut path, id)?;
                        current = parents[id];
                    }
                    known => {
                        base = known;
                        break;
                    }
                }
            }
            while let Some(id) = path.pop() {
                work.visit(1)?;
                base += 1;
                depth[id] = base;
            }
        }
        work.charge(g.rank.len())?;
        let mut owner = filled(g.rank.len(), None)?;
        for (out, &group) in owner.iter_mut().zip(groups) {
            work.visit(1)?;
            if group.is_some_and(|group| group.0 as usize >= parents.len()) {
                return Err(LayoutError::InvalidInput("missing vertex order group"));
            }
            *out = group;
        }
        for chain in &g.chains {
            work.visit(1)?;
            if chain.len() < 3 {
                continue;
            }
            let (mut left, mut right) = (
                owner[chain[0] as usize],
                owner[*chain.last().unwrap() as usize],
            );
            while let (Some(a), Some(b)) = (left, right) {
                if a == b {
                    break;
                }
                work.visit(1)?;
                let (a, b) = (a.0 as usize, b.0 as usize);
                if depth[a] >= depth[b] {
                    left = parents[a];
                }
                if depth[b] >= depth[a] {
                    right = parents[b];
                }
            }
            let common = left.and(right);
            for &vertex in &chain[1..chain.len() - 1] {
                work.visit(1)?;
                owner[vertex as usize] = common;
            }
        }
        work.charge(g.layers.len())?;
        let mut mixed = reserved(g.layers.len())?;
        for row in &g.layers {
            work.visit(row.len())?;
            mixed.push(row.first().is_some_and(|&first| {
                row[1..]
                    .iter()
                    .any(|&id| owner[id as usize] != owner[first as usize])
            }));
        }
        work.charge(parents.len())?;
        Ok(Self {
            owner,
            mixed,
            parents,
            active: filled(parents.len(), GROUP_UNSEEN)?,
            touched: Vec::new(),
            path,
            children: Vec::new(),
            means: Vec::new(),
            stack: Vec::new(),
        })
    }

    fn needs_tree(&self, rank: usize) -> bool {
        self.mixed[rank]
    }

    fn block(&mut self, mut group: Option<GroupId>, work: &mut Work<'_>) -> LayoutResult<usize> {
        let mut parent = 0;
        while let Some(GroupId(id)) = group {
            work.visit(1)?;
            let id = id as usize;
            if self.active[id] != GROUP_UNSEEN {
                parent = self.active[id];
                break;
            }
            push(&mut self.path, id)?;
            group = self.parents[id];
        }
        while let Some(id) = self.path.pop() {
            work.visit(1)?;
            let block = self.means.len();
            if block == self.children.len() {
                push(&mut self.children, Vec::new())?;
            }
            push(&mut self.means, GroupMean::default())?;
            self.active[id] = block;
            push(&mut self.touched, id)?;
            push(&mut self.children[parent], GroupItem::Group(block))?;
            parent = block;
        }
        Ok(parent)
    }

    fn arrange(
        &mut self,
        rank: usize,
        row: &mut [u32],
        place: &[Place],
        key: impl Fn(usize) -> f64,
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        if row.len() < 2 {
            return Ok(false);
        }
        if !self.needs_tree(rank) {
            let cmp = |&a: &u32, &b: &u32| {
                let (a, b) = (a as usize, b as usize);
                numeric_cmp(key(a), key(b)).then(place[a].pos.cmp(&place[b].pos))
            };
            work.visit(row.len() - 1)?;
            if row.is_sorted_by(|a, b| !cmp(a, b).is_gt()) {
                return Ok(false);
            }
            work.charge_sort(row.len())?;
            row.sort_unstable_by(cmp);
            work.check()?;
            return Ok(true);
        }
        if self.children.is_empty() {
            push(&mut self.children, Vec::new())?;
        }
        push(&mut self.means, GroupMean::default())?;
        for &v in row.iter() {
            work.visit(1)?;
            let block = self.block(self.owner[v as usize], work)?;
            push(&mut self.children[block], GroupItem::Vertex(v))?;
        }
        for block in (0..self.means.len()).rev() {
            let children = &mut self.children[block];
            let summary = |item: GroupItem| match item {
                GroupItem::Group(index) => self.means[index],
                GroupItem::Vertex(id) => GroupMean {
                    sum: key(id as usize),
                    count: 1,
                    first: place[id as usize].pos,
                },
            };
            let mut total = GroupMean::default();
            for &child in children.iter() {
                work.visit(1)?;
                let m = summary(child);
                if total.count == 0 || m.first < total.first {
                    total.first = m.first;
                }
                total.sum += m.sum;
                total.count += m.count;
            }
            if !total.sum.is_finite() {
                return Err(WorkError::ArithmeticOverflow.into());
            }
            let compare = |&a: &GroupItem, &b: &GroupItem| {
                let (a, b) = (summary(a), summary(b));
                numeric_cmp(a.sum / a.count as f64, b.sum / b.count as f64)
                    .then(a.first.cmp(&b.first))
            };
            match children.as_mut_slice() {
                [] | [_] => {}
                [a, b] => {
                    work.visit(1)?;
                    if compare(a, b).is_gt() {
                        std::mem::swap(a, b);
                    }
                }
                children => {
                    work.charge_sort(children.len())?;
                    children.sort_unstable_by(compare);
                    work.check()?;
                }
            }
            self.means[block] = total;
        }
        push(&mut self.stack, GroupItem::Group(0))?;
        let mut at = row.iter_mut();
        let mut changed = false;
        while let Some(item) = self.stack.pop() {
            work.visit(1)?;
            match item {
                GroupItem::Vertex(v) => {
                    let slot = at.next().unwrap();
                    changed |= *slot != v;
                    *slot = v;
                }
                GroupItem::Group(block) => {
                    work.visit(self.children[block].len())?;
                    for child in self.children[block].drain(..).rev() {
                        push(&mut self.stack, child)?;
                    }
                }
            }
        }
        self.means.clear();
        work.visit(self.touched.len())?;
        for group in self.touched.drain(..) {
            self.active[group] = GROUP_UNSEEN;
        }
        Ok(changed)
    }
}

#[cfg(test)]
mod tests;
