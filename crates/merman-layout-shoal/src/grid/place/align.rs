use super::{Block, Hierarchy, Occupied, Placement, Scope, normal, reserve_batch};
use crate::work::{LayoutResult, Work, filled, push};
use crate::{LayoutError, WorkError};
use std::collections::VecDeque;

pub(super) const CONFLICT: LayoutError =
    LayoutError::Unroutable("conflicting Architecture grid alignments");
pub(super) const NO_PACKING: LayoutError =
    LayoutError::Unroutable("no Architecture grid alignment packing found");

const MAX_BACKTRACKS: usize = 128;

#[derive(Clone, Copy)]
struct Class {
    parent: usize,
    size: usize,
    offset: i64,
}

struct Classes(Vec<Class>);

impl Classes {
    fn new(count: usize, work: &mut Work<'_>) -> LayoutResult<Self> {
        let mut classes = reserve_batch(count, work)?;
        classes.extend((0..count).map(|parent| Class {
            parent,
            size: 1,
            offset: 0,
        }));
        Ok(Self(classes))
    }

    // Return the representative and the item's signed coordinate relative to it.
    fn find(&self, mut item: usize, work: &mut Work<'_>) -> LayoutResult<(usize, i64)> {
        let mut offset = 0_i64;
        loop {
            work.visit(1)?;
            let class = self.0[item];
            if class.parent == item {
                return Ok((item, offset));
            }
            offset = offset
                .checked_add(class.offset)
                .ok_or(WorkError::ArithmeticOverflow)?;
            item = class.parent;
        }
    }

    fn join(&mut self, a: usize, b: usize, delta: i64, work: &mut Work<'_>) -> LayoutResult<()> {
        let (mut a, a_offset) = self.find(a, work)?;
        let (mut b, b_offset) = self.find(b, work)?;
        let mut offset = delta
            .checked_add(a_offset)
            .and_then(|offset| offset.checked_sub(b_offset))
            .ok_or(WorkError::ArithmeticOverflow)?;
        if a == b {
            return if offset == 0 { Ok(()) } else { Err(CONFLICT) };
        }
        if self.0[a].size < self.0[b].size {
            std::mem::swap(&mut a, &mut b);
            offset = offset.checked_neg().ok_or(WorkError::ArithmeticOverflow)?;
        }
        self.0[a].size = self.0[a]
            .size
            .checked_add(self.0[b].size)
            .ok_or(WorkError::ArithmeticOverflow)?;
        self.0[b].parent = a;
        self.0[b].offset = offset;
        Ok(())
    }
}

struct TrackOrder {
    classes: Vec<(usize, i64)>,
    outgoing: Vec<Vec<(usize, i64)>>,
    positions: Vec<Position>,
    queue: VecDeque<usize>,
    pass: usize,
}

#[derive(Clone, Copy, Default)]
struct Position {
    origin: i64,
    queued: bool,
    pass: usize,
    length: usize,
}

impl TrackOrder {
    fn new(classes: Classes, work: &mut Work<'_>) -> LayoutResult<Self> {
        let count = classes.0.len();
        let mut outgoing = reserve_batch(count, work)?;
        outgoing.resize_with(count, Vec::new);
        let mut roots = reserve_batch(count, work)?;
        for item in 0..count {
            roots.push(classes.find(item, work)?);
        }
        work.charge(count.checked_mul(2).ok_or(WorkError::ArithmeticOverflow)?)?;
        let positions = filled(count, Position::default())?;
        let mut queue = VecDeque::new();
        queue
            .try_reserve_exact(count)
            .map_err(|_| LayoutError::AllocationLimit)?;
        Ok(Self {
            classes: roots,
            outgoing,
            positions,
            queue,
            pass: 0,
        })
    }

    fn position(&self, item: usize) -> LayoutResult<i64> {
        let (root, offset) = self.classes[item];
        self.positions[root]
            .origin
            .checked_add(offset)
            .ok_or(WorkError::ArithmeticOverflow.into())
    }

    fn order(&mut self, a: usize, b: usize, span: i64, work: &mut Work<'_>) -> LayoutResult<usize> {
        work.visit(1)?;
        let (a, a_offset) = self.classes[a];
        let (b, b_offset) = self.classes[b];
        let separation = span
            .checked_add(a_offset)
            .and_then(|s| s.checked_sub(b_offset))
            .ok_or(WorkError::ArithmeticOverflow)?;
        push(&mut self.outgoing[a], (b, separation))?;
        Ok(a)
    }

    fn schedule(&mut self, root: usize) {
        if !self.positions[root].queued {
            self.positions[root].queued = true;
            self.queue.push_back(root);
        }
    }

    fn reset(&mut self, work: &mut Work<'_>) -> LayoutResult<()> {
        let count = self.positions.len();
        work.charge(count.saturating_mul(2))?;
        self.positions.fill(Position::default());
        self.queue.clear();
        let mut indegree = filled(count, 0usize)?;
        for edges in &self.outgoing {
            work.visit(edges.len() + 1)?;
            for &(b, _) in edges {
                indegree[b] = indegree[b]
                    .checked_add(1)
                    .ok_or(WorkError::ArithmeticOverflow)?;
            }
        }
        for (node, &deg) in indegree.iter().enumerate() {
            work.visit(1)?;
            if deg == 0 {
                self.queue.push_back(node);
            }
        }
        let mut visited = 0usize;
        while let Some(a) = self.queue.pop_front() {
            work.visit(1)?;
            visited += 1;
            let origin = self.positions[a].origin;
            for &(b, separation) in &self.outgoing[a] {
                work.visit(1)?;
                let next = origin
                    .checked_add(separation)
                    .ok_or(WorkError::ArithmeticOverflow)?;
                if next > self.positions[b].origin {
                    self.positions[b].origin = next;
                }
                indegree[b] -= 1;
                if indegree[b] == 0 {
                    self.queue.push_back(b);
                }
            }
        }
        if visited == count {
            return Ok(());
        }
        // Remaining nodes belong to or descend from a cycle; run Bellman-Ford/SPFA
        // to accept zero-weight cycles and reject positive cycles deterministically.
        for (node, &deg) in indegree.iter().enumerate() {
            work.visit(1)?;
            if deg > 0 {
                self.positions[node].queued = true;
                self.queue.push_back(node);
            }
        }
        self.solve(work)?.then_some(()).ok_or(CONFLICT)
    }

    fn solve(&mut self, work: &mut Work<'_>) -> LayoutResult<bool> {
        self.pass = self
            .pass
            .checked_add(1)
            .ok_or(WorkError::ArithmeticOverflow)?;
        let count = self.positions.len();
        while let Some(a) = self.queue.pop_front() {
            work.visit(1)?;
            self.positions[a].queued = false;
            for &(b, separation) in &self.outgoing[a] {
                work.visit(1)?;
                let from = self.positions[a];
                let next = from
                    .origin
                    .checked_add(separation)
                    .ok_or(WorkError::ArithmeticOverflow)?;
                let to = &mut self.positions[b];
                if next <= to.origin {
                    continue;
                }
                // A strictly improving walk of this length contains a positive cycle.
                let length = if from.pass == self.pass {
                    from.length + 1
                } else {
                    1
                };
                if length >= count {
                    return Ok(false);
                }
                to.origin = next;
                to.pass = self.pass;
                to.length = length;
                if !to.queued {
                    to.queued = true;
                    self.queue.push_back(b);
                }
            }
        }
        Ok(true)
    }
}

#[derive(Clone, Copy)]
struct Span {
    last: usize,
    tail: [i64; 2],
}

#[derive(Clone, Copy)]
struct AddedOrder {
    axis: usize,
    root: usize,
}

struct Decision {
    items: [usize; 2],
    alternative: usize,
    active: Option<AddedOrder>,
}

struct ColumnLimit {
    start: Option<usize>,
    end: usize,
    columns: i64,
}

struct Packing<'a> {
    axes: &'a mut [TrackOrder; 2],
    spans: &'a [Span],
    blocks: &'a mut [Block],
    widths: &'a [ColumnLimit],
}

impl Packing<'_> {
    fn end(&self, item: usize, axis: usize) -> LayoutResult<i64> {
        let span = self.spans[item];
        self.axes[axis]
            .position(span.last)?
            .checked_add(span.tail[axis])
            .ok_or(WorkError::ArithmeticOverflow.into())
    }

    fn fits(&self, work: &mut Work<'_>) -> LayoutResult<bool> {
        let columns = &self.axes[0];
        for limit in self.widths {
            work.visit(1)?;
            let start = limit
                .start
                .map(|item| columns.position(item))
                .transpose()?
                .unwrap_or(0);
            let span = columns
                .position(limit.end)?
                .checked_sub(start)
                .ok_or(WorkError::ArithmeticOverflow)?;
            if span > limit.columns {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn add(
        &mut self,
        axis: usize,
        first: usize,
        next: usize,
        work: &mut Work<'_>,
    ) -> LayoutResult<AddedOrder> {
        let span = self.spans[first];
        let order = &mut self.axes[axis];
        let root = order.order(span.last, next, span.tail[axis], work)?;
        order.schedule(root);
        Ok(AddedOrder { axis, root })
    }

    fn remove(&mut self, added: AddedOrder) {
        self.axes[added.axis].outgoing[added.root].pop();
    }

    fn rewind(
        &mut self,
        added: impl Iterator<Item = AddedOrder>,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        let mut reset = [false; 2];
        for order in added {
            work.visit(1)?;
            self.remove(order);
            reset[order.axis] = true;
        }
        for (axis, reset) in self.axes.iter_mut().zip(reset) {
            if reset {
                axis.reset(work)?;
            }
        }
        Ok(())
    }

    fn batch<'items>(
        &mut self,
        scopes: impl Iterator<Item = &'items [usize]> + Clone,
        added: &mut Vec<AddedOrder>,
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        let mut peers = Vec::new();
        for axis in 0..2 {
            for items in scopes.clone() {
                work.visit(1)?;
                if items.len() < 2 {
                    continue;
                }
                peers.clear();
                work.charge(items.len())?;
                peers
                    .try_reserve(items.len())
                    .map_err(|_| LayoutError::AllocationLimit)?;
                for (index, &item) in items.iter().enumerate() {
                    let cross = self.axes[1 - axis].classes[item];
                    peers.push((cross, self.axes[axis].position(item)?, index, item));
                }
                work.charge_sort(peers.len())?;
                peers.sort_unstable();
                work.visit(peers.len())?;
                for track in peers.chunk_by(|first, next| first.0 == next.0) {
                    let mut overlaps = false;
                    for pair in track.windows(2) {
                        work.visit(1)?;
                        if self.end(pair[0].3, axis)? > pair[1].1 {
                            overlaps = true;
                            break;
                        }
                    }
                    if overlaps {
                        for pair in track.windows(2) {
                            let order = self.add(axis, pair[0].3, pair[1].3, work)?;
                            push(added, order)?;
                        }
                    }
                }
            }
            if !self.axes[axis].solve(work)? || (axis == 0 && !self.fits(work)?) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn batch_aligned<'items>(
        &mut self,
        scopes: impl Iterator<Item = &'items [usize]> + Clone,
        added: &mut Vec<AddedOrder>,
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        let axis = usize::from(!self.widths.is_empty());
        let mut peers = Vec::new();
        for items in scopes {
            work.visit(1)?;
            if items.len() < 2 {
                continue;
            }
            peers.clear();
            work.charge(items.len())?;
            peers
                .try_reserve(items.len())
                .map_err(|_| LayoutError::AllocationLimit)?;
            for (index, &item) in items.iter().enumerate() {
                peers.push((
                    self.axes[1 - axis].position(item)?,
                    self.axes[axis].position(item)?,
                    index,
                    item,
                ));
            }
            work.charge_sort(peers.len())?;
            peers.sort_unstable();
            work.visit(peers.len())?;
            for track in peers.chunk_by(|first, next| first.0 == next.0) {
                let mut overlaps = false;
                for pair in track.windows(2) {
                    work.visit(1)?;
                    if self.end(pair[0].3, axis)? > pair[1].1 {
                        overlaps = true;
                        break;
                    }
                }
                if overlaps {
                    for pair in track.windows(2) {
                        let order = self.add(axis, pair[0].3, pair[1].3, work)?;
                        push(added, order)?;
                    }
                }
            }
        }
        self.axes[axis].solve(work)
    }

    fn collision<'items>(
        &mut self,
        scopes: impl Iterator<Item = &'items [usize]>,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<[usize; 2]>> {
        for items in scopes {
            work.visit(1)?;
            let mut occupied = Occupied::default();
            for &item in items {
                work.visit(1)?;
                let mut block = Block::CELL;
                for axis in 0..2 {
                    block.at[axis] = self.axes[axis].position(item)?;
                    block.size[axis] = self
                        .end(item, axis)?
                        .checked_sub(block.at[axis])
                        .ok_or(WorkError::ArithmeticOverflow)?;
                }
                let block = block.checked()?;
                self.blocks[item] = block;
                if let Some(peer) = occupied.hit(block, self.blocks, work)? {
                    return Ok(Some([peer, item]));
                }
                if items.len() > 1 {
                    occupied.put(item, block, work)?;
                }
            }
        }
        Ok(None)
    }

    fn search<'items>(
        &mut self,
        scopes: impl Iterator<Item = &'items [usize]> + Clone,
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        let mut decisions: Vec<Decision> = Vec::new();
        let mut backtracks = 0;
        let preferred_axis = usize::from(!self.widths.is_empty());
        'packing: loop {
            let Some(items) = self.collision(scopes.clone(), work)? else {
                return Ok(true);
            };
            push(
                &mut decisions,
                Decision {
                    items,
                    alternative: 0,
                    active: None,
                },
            )?;
            while backtracks < MAX_BACKTRACKS {
                let Some(decision) = decisions.last_mut() else {
                    return Ok(false);
                };
                if let Some(order) = decision.active.take() {
                    self.rewind(std::iter::once(order), work)?;
                    backtracks += 1;
                    if backtracks == MAX_BACKTRACKS {
                        break;
                    }
                }
                if decision.alternative == 4 {
                    decisions.pop();
                    continue;
                }
                let axis = preferred_axis ^ (decision.alternative / 2);
                let first = decision.alternative % 2;
                decision.alternative += 1;
                let order =
                    self.add(axis, decision.items[first], decision.items[1 - first], work)?;
                if self.axes[axis].solve(work)? && (axis != 0 || self.fits(work)?) {
                    decision.active = Some(order);
                    continue 'packing;
                }
                self.rewind(std::iter::once(order), work)?;
                backtracks += 1;
            }
            break;
        }
        self.rewind(
            decisions
                .into_iter()
                .rev()
                .filter_map(|decision| decision.active),
            work,
        )?;
        Ok(false)
    }

    fn arrange<'items>(
        &mut self,
        scopes: impl Iterator<Item = &'items [usize]> + Clone,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        if !self.fits(work)? {
            return Err(NO_PACKING);
        }
        let mut hard_batches = Vec::new();
        if self.batch(scopes.clone(), &mut hard_batches, work)? {
            let mut soft_batches = Vec::new();
            if self.batch_aligned(scopes.clone(), &mut soft_batches, work)?
                && self.search(scopes.clone(), work)?
            {
                return Ok(());
            }
            if !soft_batches.is_empty() {
                self.rewind(soft_batches.into_iter().rev(), work)?;
                if self.search(scopes.clone(), work)? {
                    return Ok(());
                }
            }
        }
        if !hard_batches.is_empty() {
            self.rewind(hard_batches.into_iter().rev(), work)?;
            let mut soft_batches = Vec::new();
            if self.batch_aligned(scopes.clone(), &mut soft_batches, work)?
                && self.search(scopes.clone(), work)?
            {
                return Ok(());
            }
            if !soft_batches.is_empty() {
                self.rewind(soft_batches.into_iter().rev(), work)?;
            }
            if self.search(scopes, work)? {
                return Ok(());
            }
        }
        Err(NO_PACKING)
    }
}

#[derive(Default)]
pub(super) struct Declared {
    membership: Vec<usize>,
    members: Vec<Vec<usize>>,
    offsets: Vec<Block>,
}

impl Declared {
    pub(super) fn new(
        scope: &Scope,
        placement: &Placement<'_>,
        work: &mut Work<'_>,
    ) -> LayoutResult<Self> {
        if scope.links.first().is_none_or(|link| link.edge.is_some()) {
            return Ok(Self::default());
        }
        let count = scope.items.len();
        let mut axes = [Classes::new(count, work)?, Classes::new(count, work)?];
        let mut clusters = Classes::new(count, work)?;
        let links = scope.links.iter().take_while(|link| link.edge.is_none());
        for link in links.clone() {
            work.visit(1)?;
            let [first, next] = link.items;
            let [a, b] = [placement.local_id[first], placement.local_id[next]];
            let cross = 1 - normal(link.sides[0]).0;
            let anchor = |end, item, work: &mut Work<'_>| {
                super::anchor(
                    end,
                    item,
                    cross,
                    &placement.blocks,
                    placement.hierarchy,
                    work,
                )
            };
            let delta = anchor(link.ends[0], first, work)? - anchor(link.ends[1], next, work)?;
            axes[cross].join(a, b, delta, work)?;
            clusters.join(a, b, 0, work)?;
        }
        let [columns, rows] = axes;
        let mut axes = [
            TrackOrder::new(columns, work)?,
            TrackOrder::new(rows, work)?,
        ];
        for link in links {
            work.visit(1)?;
            let [first, next] = link.items;
            let axis = normal(link.sides[0]).0;
            axes[axis].order(
                placement.local_id[first],
                placement.local_id[next],
                placement.blocks[first].size[axis],
                work,
            )?;
        }
        for axis in &mut axes {
            axis.reset(work)?;
        }

        let mut membership = reserve_batch(count, work)?;
        let mut members = reserve_batch(count, work)?;
        members.resize_with(count, Vec::new);
        let mut spans = reserve_batch(count, work)?;
        let mut offsets = reserve_batch(count, work)?;
        offsets.resize(count, Block::CELL);
        for (local, &item) in scope.items.iter().enumerate() {
            work.visit(1)?;
            let (root, _) = clusters.find(local, work)?;
            membership.push(root);
            spans.push(Span {
                last: local,
                tail: placement.blocks[item].size,
            });
            if clusters.0[root].size > 1 {
                push(&mut members[root], local)?;
            }
        }
        let mut packing = Packing {
            axes: &mut axes,
            spans: &spans,
            blocks: &mut offsets,
            widths: &[],
        };
        for cluster in &members {
            work.visit(1)?;
            if !cluster.is_empty() {
                packing.arrange(std::iter::once(cluster.as_slice()), work)?;
            }
        }
        Ok(Self {
            membership,
            members,
            offsets,
        })
    }

    pub(super) fn members(&self, local: usize) -> Option<&[usize]> {
        let members = &self.members[*self.membership.get(local)?];
        (!members.is_empty()).then_some(members)
    }

    pub(super) fn block_at(&self, member: usize, reference: usize, at: [i64; 2]) -> Block {
        let mut block = self.offsets[member];
        for (axis, origin) in at.into_iter().enumerate() {
            block.at[axis] += origin - self.offsets[reference].at[axis];
        }
        block
    }
}

/// Reflow child tracks when a cross-scope declaration cannot be satisfied by translating
/// the independently packed groups. Each group encloses the tracks of its immediate items.
pub(super) fn reflow(
    h: &Hierarchy,
    max_columns: &[Option<i64>],
    work: &mut Work<'_>,
) -> LayoutResult<Vec<Block>> {
    let items = h.parent.len();
    let group_ends = items
        .checked_add(h.root())
        .ok_or(WorkError::ArithmeticOverflow)?;
    let limit_root = max_columns.get(h.root()).is_some_and(Option::is_some);
    let count = group_ends
        .checked_add(usize::from(limit_root))
        .ok_or(WorkError::ArithmeticOverflow)?;
    let mut spans = reserve_batch(items, work)?;
    spans.extend((0..items).map(|item| {
        if item < h.node_count {
            Span {
                last: item,
                tail: [1; 2],
            }
        } else {
            Span {
                last: items + (item - h.node_count),
                tail: [0; 2],
            }
        }
    }));
    let declarations = || {
        h.scopes
            .iter()
            .flat_map(|scope| scope.links.iter().take_while(|link| link.edge.is_none()))
    };
    let mut classes = [Classes::new(count, work)?, Classes::new(count, work)?];
    work.visit(h.scopes.len())?;
    for link in declarations() {
        work.visit(1)?;
        let [a, b] = link.ends;
        let cross = 1 - normal(link.sides[0]).0;
        classes[cross].join(a, b, 0, work)?;
    }
    let [columns, rows] = classes;
    let mut axes = [
        TrackOrder::new(columns, work)?,
        TrackOrder::new(rows, work)?,
    ];
    work.visit(h.scopes.len())?;
    for link in declarations() {
        work.visit(1)?;
        let [a, b] = link.ends;
        axes[normal(link.sides[0]).0].order(a, b, 1, work)?;
    }
    for (index, axis) in axes.iter_mut().enumerate() {
        for (group, span) in spans.iter().enumerate().skip(h.node_count) {
            axis.order(group, span.last, 1, work)?;
        }
        for (item, (&scope, span)) in h.parent.iter().zip(&spans).enumerate() {
            work.visit(1)?;
            if scope != h.root() {
                let group = h.node_count + scope;
                axis.order(group, item, 0, work)?;
                axis.order(span.last, spans[group].last, span.tail[index], work)?;
            } else if index == 0 && limit_root {
                axis.order(span.last, group_ends, span.tail[0], work)?;
            }
        }
        axis.reset(work)?;
    }

    let mut widths = reserve_batch(max_columns.len(), work)?;
    for (scope, &limit) in max_columns.iter().enumerate() {
        work.visit(1)?;
        if let Some(columns) = limit {
            let start = (scope != h.root()).then_some(h.node_count + scope);
            let end = start.map_or(group_ends, |item| spans[item].last);
            widths.push(ColumnLimit {
                start,
                end,
                columns,
            });
        }
    }
    let mut blocks = reserve_batch(items, work)?;
    blocks.resize(items, Block::CELL);
    Packing {
        axes: &mut axes,
        spans: &spans,
        blocks: &mut blocks,
        widths: &widths,
    }
    .arrange(h.scopes.iter().map(|scope| scope.items.as_slice()), work)?;

    // A child's scope still needs its absolute position until its items are localized.
    for &scope in h.order[1..].iter().rev() {
        work.visit(1)?;
        let origin = blocks[h.node_count + scope].at;
        for &item in &h.scopes[scope].items {
            work.visit(1)?;
            for (at, start) in blocks[item].at.iter_mut().zip(origin) {
                *at -= start;
            }
        }
    }
    Ok(blocks)
}
