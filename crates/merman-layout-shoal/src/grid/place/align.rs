use super::{Block, Hierarchy, Occupied, Placement, Scope, normal, reserve_batch};
use crate::work::{LayoutResult, Work, filled, push};
use crate::{LayoutError, WorkError};
use std::collections::VecDeque;

pub(super) const CONFLICT: LayoutError =
    LayoutError::Unroutable("conflicting Architecture grid alignments");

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
    origins: Vec<i64>,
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
        Ok(Self {
            classes: roots,
            outgoing,
            origins: Vec::new(),
        })
    }

    fn position(&self, item: usize) -> LayoutResult<i64> {
        let (root, offset) = self.classes[item];
        self.origins[root]
            .checked_add(offset)
            .ok_or(WorkError::ArithmeticOverflow.into())
    }

    fn order(&mut self, a: usize, b: usize, span: i64) -> LayoutResult<usize> {
        let (a, a_offset) = self.classes[a];
        let (b, b_offset) = self.classes[b];
        let separation = span
            .checked_add(a_offset)
            .and_then(|s| s.checked_sub(b_offset))
            .ok_or(WorkError::ArithmeticOverflow)?;
        push(&mut self.outgoing[a], (b, separation))?;
        Ok(a)
    }

    fn solve(&mut self, work: &mut Work<'_>) -> LayoutResult<bool> {
        let count = self.classes.len();
        work.charge(count.checked_mul(3).ok_or(WorkError::ArithmeticOverflow)?)?;
        let mut origins = filled(count, 0_i64)?;
        let mut queued = filled(count, true)?;
        let mut lengths = filled(count, 0usize)?;
        let mut initial = reserve_batch(count, work)?;
        initial.extend(0..count);
        let mut queue = VecDeque::from(initial);
        while let Some(a) = queue.pop_front() {
            work.visit(1)?;
            queued[a] = false;
            for &(b, separation) in &self.outgoing[a] {
                work.visit(1)?;
                let next = origins[a]
                    .checked_add(separation)
                    .ok_or(WorkError::ArithmeticOverflow)?;
                if next <= origins[b] {
                    continue;
                }
                // A strictly improving walk of this length contains a positive cycle.
                let length = lengths[a] + 1;
                if length >= count {
                    return Ok(false);
                }
                origins[b] = next;
                lengths[b] = length;
                if !queued[b] {
                    queued[b] = true;
                    queue.push_back(b);
                }
            }
        }
        self.origins = origins;
        Ok(true)
    }

    fn separate(
        &mut self,
        a: usize,
        b: usize,
        span: i64,
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        if self.classes[a].0 == self.classes[b].0 {
            return Ok(false);
        }
        let from = self.order(a, b, span)?;
        if self.solve(work)? {
            return Ok(true);
        }
        self.outgoing[from].pop();
        Ok(false)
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
            )?;
        }
        for axis in &mut axes {
            if !axis.solve(work)? {
                return Err(CONFLICT);
            }
        }

        let mut membership = reserve_batch(count, work)?;
        let mut members = reserve_batch(count, work)?;
        members.resize_with(count, Vec::new);
        let mut offsets = reserve_batch(count, work)?;
        offsets.resize(count, Block::CELL);
        for (local, &item) in scope.items.iter().enumerate() {
            work.visit(1)?;
            let (root, _) = clusters.find(local, work)?;
            membership.push(root);
            offsets[local] = placement.blocks[item];
            if clusters.0[root].size > 1 {
                push(&mut members[root], local)?;
            }
        }
        for cluster in &members {
            // A fork of declarations can leave two unordered items on the same cell.
            // Add a feasible separation between their classes, keeping authored order.
            loop {
                work.visit(1)?;
                let mut occupied = Occupied::default();
                let mut collision = None;
                for &item in cluster {
                    work.visit(1)?;
                    let block = &mut offsets[item];
                    block.at = [axes[0].position(item)?, axes[1].position(item)?];
                    let block = block.checked()?;
                    if let Some(peer) = occupied.hit(block, &offsets, work)? {
                        collision = Some((peer, item));
                        break;
                    }
                    occupied.put(item, block, work)?;
                }
                let Some((a, b)) = collision else { break };
                let mut separated = false;
                for (axis, order) in axes.iter_mut().enumerate() {
                    for (first, next) in [(a, b), (b, a)] {
                        work.visit(1)?;
                        if order.separate(first, next, offsets[first].size[axis], work)? {
                            separated = true;
                            break;
                        }
                    }
                    if separated {
                        break;
                    }
                }
                if !separated {
                    return Err(CONFLICT);
                }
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
pub(super) fn reflow(h: &Hierarchy, work: &mut Work<'_>) -> LayoutResult<Vec<Block>> {
    let items = h.parent.len();
    let count = items
        .checked_add(h.root())
        .ok_or(WorkError::ArithmeticOverflow)?;
    let end = |item| {
        if item < h.node_count {
            (item, 1)
        } else {
            (items + (item - h.node_count), 0)
        }
    };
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
        axes[normal(link.sides[0]).0].order(a, b, 1)?;
    }
    for axis in &mut axes {
        for group in h.node_count..items {
            work.visit(1)?;
            axis.order(group, end(group).0, 1)?;
        }
        for (item, &scope) in h.parent.iter().enumerate() {
            work.visit(1)?;
            if scope != h.root() {
                let group = h.node_count + scope;
                let (last, span) = end(item);
                axis.order(group, item, 0)?;
                axis.order(last, end(group).0, span)?;
            }
        }
        if !axis.solve(work)? {
            return Err(CONFLICT);
        }
    }

    let mut blocks = reserve_batch(items, work)?;
    blocks.resize(items, Block::CELL);
    loop {
        for (item, block) in blocks.iter_mut().enumerate() {
            work.visit(1)?;
            let (last, span) = end(item);
            for (axis, order) in axes.iter().enumerate() {
                let first = order.position(item)?;
                let last = order
                    .position(last)?
                    .checked_add(span)
                    .ok_or(WorkError::ArithmeticOverflow)?;
                block.at[axis] = first;
                block.size[axis] = last
                    .checked_sub(first)
                    .ok_or(WorkError::ArithmeticOverflow)?;
            }
            block.checked()?;
        }
        let mut collision = None;
        for scope in &h.scopes {
            work.visit(1)?;
            let mut occupied = Occupied::default();
            for &item in &scope.items {
                let block = blocks[item];
                if let Some(peer) = occupied.hit(block, &blocks, work)? {
                    collision = Some((peer, item));
                    break;
                }
                occupied.put(item, block, work)?;
            }
            if collision.is_some() {
                break;
            }
        }
        let Some((a, b)) = collision else { break };
        let mut separated = false;
        for order in &mut axes {
            for (first, next) in [(a, b), (b, a)] {
                work.visit(1)?;
                let (last, span) = end(first);
                if order.separate(last, next, span, work)? {
                    separated = true;
                    break;
                }
            }
            if separated {
                break;
            }
        }
        if !separated {
            return Err(CONFLICT);
        }
    }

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
