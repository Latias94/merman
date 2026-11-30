use super::*;
use crate::{GroupGeometry, Rect, TitlePosition, WidthPolicy};
use std::collections::{HashMap, VecDeque};
use std::hash::{BuildHasherDefault, Hasher};

const SMALL_BLOCK: i64 = 64;
const MAX_COORD: i64 = i32::MAX as i64;

type GridMap<K, V> = HashMap<K, V, BuildHasherDefault<GridHasher>>;

#[derive(Default)]
struct GridHasher(u64);

impl Hasher for GridHasher {
    fn write(&mut self, bytes: &[u8]) {
        let (words, tail) = bytes.as_chunks::<8>();
        for &word in words {
            self.write_u64(u64::from_ne_bytes(word));
        }
        for &byte in tail {
            self.write_u64(u64::from(byte));
        }
    }

    fn write_u64(&mut self, value: u64) {
        self.0 = self
            .0
            .wrapping_add(value)
            .wrapping_mul(0xf135_7aea_2e62_a9c5);
    }

    fn write_usize(&mut self, value: usize) {
        self.write_u64(value as u64);
    }

    fn finish(&self) -> u64 {
        // As in FxHash, move high bits into the bucket index after mixing integer keys.
        self.0.rotate_left(26)
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct Block {
    at: [i64; 2],
    size: [i64; 2],
}

impl Block {
    const CELL: Self = Self {
        at: [0; 2],
        size: [1; 2],
    };

    fn end(self, axis: usize) -> i64 {
        self.at[axis] + self.size[axis]
    }

    fn overlaps(self, other: Self) -> bool {
        (0..2).all(|axis| self.at[axis] < other.end(axis) && other.at[axis] < self.end(axis))
    }

    fn checked(self) -> LayoutResult<Self> {
        if (0..2).all(|axis| self.at[axis] >= -MAX_COORD && self.end(axis) <= MAX_COORD) {
            Ok(self)
        } else {
            Err(WorkError::ArithmeticOverflow.into())
        }
    }

    fn small(self) -> bool {
        self.size.into_iter().product::<i64>() <= SMALL_BLOCK
    }

    fn cells(self) -> impl Iterator<Item = [i64; 2]> {
        (self.at[1]..self.end(1)).flat_map(move |y| (self.at[0]..self.end(0)).map(move |x| [x, y]))
    }
}

#[derive(Default)]
struct Occupied {
    // Vectors retain insertion order for collision scans; the maps are only lookup indexes.
    items: Vec<usize>,
    cells: GridMap<[i64; 2], usize>,
    large: Vec<usize>,
    strides: GridMap<(Block, usize, i64), i64>,
}

impl Occupied {
    fn put(&mut self, item: usize, block: Block, work: &mut Work<'_>) -> LayoutResult<()> {
        work.visit(1)?;
        push(&mut self.items, item)?;
        if block.small() {
            let area = (block.size[0] * block.size[1]) as usize;
            work.visit(area)?;
            self.cells
                .try_reserve(area)
                .map_err(|_| LayoutError::AllocationLimit)?;
            for cell in block.cells() {
                self.cells.insert(cell, item);
            }
        } else {
            push(&mut self.large, item)?;
        }
        Ok(())
    }

    fn hit(
        &self,
        block: Block,
        blocks: &[Block],
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Block>> {
        let scan = if block.small() {
            for cell in block.cells() {
                work.visit(1)?;
                if let Some(&item) = self.cells.get(&cell) {
                    return Ok(Some(blocks[item]));
                }
            }
            &self.large
        } else {
            &self.items
        };
        for &item in scan {
            work.visit(1)?;
            if block.overlaps(blocks[item]) {
                return Ok(Some(blocks[item]));
            }
        }
        Ok(None)
    }

    // Each collision jumps past one block in a fixed direction. Repeated fan-out starts can
    // resume the previous search because a component only adds occupancy while it grows.
    fn stride(
        &mut self,
        start: Block,
        axis: usize,
        sign: i64,
        blocks: &[Block],
        work: &mut Work<'_>,
    ) -> LayoutResult<i64> {
        let key = (start, axis, sign);
        let mut distance = self.strides.get(&key).copied().unwrap_or(0);
        loop {
            work.visit(1)?;
            let mut block = start;
            block.at[axis] += distance * sign;
            let Some(hit) = self.hit(block.checked()?, blocks, work)? else {
                self.strides
                    .try_reserve(1)
                    .map_err(|_| LayoutError::AllocationLimit)?;
                self.strides.insert(key, distance);
                return Ok(distance);
            };
            distance = if sign > 0 {
                hit.end(axis) - start.at[axis]
            } else {
                start.end(axis) - hit.at[axis]
            };
        }
    }
}

fn anchor(
    mut end: usize,
    item: usize,
    axis: usize,
    blocks: &[Block],
    hierarchy: &Hierarchy,
    work: &mut Work<'_>,
) -> LayoutResult<i64> {
    let mut at = (blocks[end].size[axis] - 1) / 2;
    while end != item {
        work.visit(1)?;
        at += blocks[end].at[axis];
        end = hierarchy.node_count + hierarchy.parent[end];
    }
    Ok(at)
}

impl Link {
    fn facing_axis(self) -> Option<Axis> {
        let [a, b] = self.sides;
        (self.edge.is_some() && a != b && a.axis() == b.axis()).then_some(a.axis())
    }
}

#[derive(Clone, Default)]
struct Incidence {
    links: Vec<usize>,
    fan_faces: u8,
}

impl Incidence {
    fn find_fans(&mut self, item: usize, links: &[Link], work: &mut Work<'_>) -> LayoutResult<()> {
        if self.links.len() < 3 {
            return Ok(());
        }
        let mut peers = [[None; 2]; 4];
        for &index in &self.links {
            work.visit(1)?;
            let link = links[index];
            if link.edge.is_none() {
                continue;
            }
            let end = usize::from(link.items[0] != item);
            let face = link.sides[end] as usize;
            let bit = 1 << face;
            let peer = Some(link.items[1 - end]);
            // A fan needs three distinct peers on the same face. Parallel edges and
            // isolated competing pairs retain their authored traversal order.
            if self.fan_faces & bit != 0 || peers[face].contains(&peer) {
                continue;
            }
            if let Some(slot) = peers[face].iter_mut().find(|slot| slot.is_none()) {
                *slot = peer;
            } else {
                self.fan_faces |= bit;
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum Priority {
    Declared,
    Spine,
    Fan,
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Fold {
    #[default]
    None,
    Groups,
    Rows,
}

impl Fold {
    fn axis(self, link: Link, node_count: usize) -> Option<Axis> {
        match self {
            Self::None => None,
            Self::Groups if link.items.iter().any(|&item| item < node_count) => None,
            _ => link.facing_axis(),
        }
    }
}

struct Placement<'a> {
    hierarchy: &'a Hierarchy,
    junctions: &'a [bool],
    blocks: Vec<Block>,
    placed: Vec<bool>,
    incidence: Vec<Incidence>,
    occupied: Occupied,
}

impl Placement<'_> {
    fn caption_gaps(
        &self,
        graph: &Graph,
        metrics: Metrics,
        options: &Options,
        compact: bool,
        work: &mut Work<'_>,
    ) -> LayoutResult<[Vec<CaptionGap>; 2]> {
        let mut gaps = [Vec::new(), Vec::new()];
        for link in self.hierarchy.scopes.iter().flat_map(|scope| &scope.links) {
            work.visit(1)?;
            let Some(edge) = link.edge else { continue };
            let edge = &graph.edges[edge];
            let Some(label) = edge.label else { continue };
            let Some(axis) = link.facing_axis() else {
                continue;
            };
            let axis = usize::from(axis == Axis::Vertical);
            let [a, b] = link.items;
            let cross = 1 - axis;
            let neighbors = if normal(link.sides[0]).1 > 0 {
                [a, b]
            } else {
                [b, a]
            };
            let [near, far] = neighbors;
            if self.blocks[near].end(axis) > self.blocks[far].at[axis] {
                continue;
            }
            let tracks = if compact {
                if axis != 0
                    || link.ends != link.items
                    || a >= self.hierarchy.node_count
                    || b >= self.hierarchy.node_count
                    || !link.items.into_iter().zip(link.sides).any(|(item, side)| {
                        self.incidence[item].fan_faces & (1 << side as usize) != 0
                    })
                {
                    continue;
                }
                [self.blocks[a].at[cross], self.blocks[b].at[cross]]
            } else {
                [
                    self.blocks[a].at[cross]
                        + anchor(link.ends[0], a, cross, &self.blocks, self.hierarchy, work)?,
                    self.blocks[b].at[cross]
                        + anchor(link.ends[1], b, cross, &self.blocks, self.hierarchy, work)?,
                ]
            };
            if tracks[0] != tracks[1] {
                continue;
            }
            let minimum = if compact {
                // Reserve the straight fan caption before the offset spokes' turns.
                metrics.fan_caption_run(label.width)
                    + 2.0 * options.spacing.min_port_pitch.max(8.0)
                    + metrics.marker
                    + metrics.separation
            } else {
                let pitch = metrics.separation.max(metrics.label_clearance());
                let [start, end] = edge.marker_runways();
                size_on(label, axis) + start + end + 2.0 * pitch
            };
            if !minimum.is_finite() {
                return Err(PRECISION);
            }
            let track_axis = if compact {
                TrackAxis::CompactColumns(&[])
            } else if axis == 0 {
                TrackAxis::Columns(&[])
            } else {
                TrackAxis::Rows(&[])
            };
            if minimum > gap_on(metrics, options, track_axis) {
                push(&mut gaps[axis], CaptionGap { neighbors, minimum })?;
            }
        }
        Ok(gaps)
    }

    fn center_fans(&mut self, scope: usize, work: &mut Work<'_>) -> LayoutResult<()> {
        let mut peers = Vec::new();
        for &item in &self.occupied.items {
            work.visit(1)?;
            let incident = &self.incidence[item].links;
            if item >= self.hierarchy.node_count || incident.len() < 3 {
                continue;
            }
            let links = &self.hierarchy.scopes[scope].links;
            let face = |link: Link| link.sides[usize::from(link.items[0] != item)];
            let side = face(links[incident[0]]);
            let (axis, sign) = normal(side);
            let cross = 1 - axis;
            let mut block = self.blocks[item];
            peers.clear();
            for &index in incident {
                work.visit(1)?;
                let link = links[index];
                let peer = link.items[usize::from(link.items[0] == item)];
                let other = self.blocks[peer];
                let facing = if sign > 0 {
                    block.end(axis) <= other.at[axis]
                } else {
                    other.end(axis) <= block.at[axis]
                };
                if link.edge.is_none()
                    || face(link) != side
                    || link.sides[0] == link.sides[1]
                    || normal(link.sides[0]).0 != normal(link.sides[1]).0
                    || !facing
                {
                    peers.clear();
                    break;
                }
                push(
                    &mut peers,
                    (other.at[cross] + (other.size[cross] - 1) / 2, peer),
                )?;
            }
            work.charge_sort(peers.len())?;
            peers.sort_unstable();
            work.visit(peers.len())?;
            peers.dedup();
            if peers.len() < 3 {
                continue;
            }
            // The median minimizes total sideways travel while all declared faces stay fixed.
            let median = peers[(peers.len() - 1) / 2].0;
            let upper = peers[peers.len() / 2].0;
            let center = block.at[cross] + (block.size[cross] - 1) / 2;
            block.at[cross] += center.clamp(median, upper) - center;
            if block == self.blocks[item] {
                continue;
            }
            work.visit(self.occupied.items.len())?;
            if self
                .occupied
                .items
                .iter()
                .all(|&other| other == item || !block.overlaps(self.blocks[other]))
            {
                self.blocks[item] = block.checked()?;
            }
        }
        Ok(())
    }

    fn follow(
        &mut self,
        from: usize,
        origin: usize,
        links: &[Link],
        fold: Fold,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        work.visit(1)?;
        let link = links[origin];
        let a = usize::from(link.items[0] != from);
        let b = 1 - a;
        let to = link.items[b];
        if self.placed[to] {
            return Ok(());
        }
        let (sa, sb) = (link.sides[a], link.sides[b]);
        let (source_axis, source_sign) = normal(sa);
        let (target_axis, target_sign) = normal(sb);
        let junction_fan = link.items.into_iter().zip(link.sides).any(|(item, face)| {
            self.junctions.get(item) == Some(&true)
                && self.incidence[item].fan_faces & (1 << face as usize) != 0
        });
        let stacked =
            fold.axis(link, self.hierarchy.node_count) == Some(Axis::Horizontal) && !junction_fan;
        let (axis, sign) = if stacked {
            // The left-to-right group order becomes top-to-bottom on the placement grid.
            (1, source_sign)
        } else if sa == sb {
            (1 - source_axis, 1)
        } else {
            (source_axis, source_sign)
        };
        let cross = 1 - axis;
        let here = self.blocks[from];
        let mut there = self.blocks[to];
        there.at[axis] = if sign > 0 {
            here.end(axis)
        } else {
            here.at[axis] - there.size[axis]
        };
        there.at[cross] = here.at[cross];
        if !stacked {
            there.at[cross] +=
                anchor(
                    link.ends[a],
                    from,
                    cross,
                    &self.blocks,
                    self.hierarchy,
                    work,
                )? - anchor(link.ends[b], to, cross, &self.blocks, self.hierarchy, work)?;
            if source_axis != target_axis {
                there.at[cross] -= target_sign;
            }
        }
        if !stacked && source_axis == target_axis && sa != sb && link.edge.is_some() {
            there.at[cross] =
                self.facing_alignment(to, (origin, there.at[cross]), cross, links, work)?;
            let positive = self.occupied.stride(there, cross, 1, &self.blocks, work)?;
            let offset = if positive == 0 {
                0
            } else {
                let negative = self.occupied.stride(there, cross, -1, &self.blocks, work)?;
                if positive <= negative {
                    positive
                } else {
                    -negative
                }
            };
            there.at[cross] += offset;
        } else {
            there.at[axis] += sign
                * self
                    .occupied
                    .stride(there, axis, sign, &self.blocks, work)?;
        }
        self.put(to, there, work)
    }

    fn facing_alignment(
        &self,
        item: usize,
        (origin, preferred): (usize, i64),
        cross: usize,
        links: &[Link],
        work: &mut Work<'_>,
    ) -> LayoutResult<i64> {
        let incident = &self.incidence[item].links;
        if incident.len() < 2 {
            return Ok(preferred);
        }
        let from = links[origin];
        let origin_local = usize::from(from.items[0] != item);
        let local_side = from.sides[origin_local];
        let peer_side = from.sides[1 - origin_local];
        let mut coordinates = Vec::new();
        for &index in incident {
            work.visit(1)?;
            if index == origin {
                continue;
            }
            let link = links[index];
            let local = usize::from(link.items[0] != item);
            let remote = 1 - local;
            let peer = link.items[remote];
            if link.edge.is_none()
                || !self.placed[peer]
                || link.sides[local] != local_side
                || link.sides[remote] != peer_side
            {
                continue;
            }
            let anchor_on = |end, owner, work: &mut Work<'_>| {
                anchor(
                    link.ends[end],
                    owner,
                    cross,
                    &self.blocks,
                    self.hierarchy,
                    work,
                )
            };
            let desired = self.blocks[peer].at[cross] + anchor_on(remote, peer, work)?
                - anchor_on(local, item, work)?;
            push(&mut coordinates, desired)?;
        }
        if coordinates.is_empty() {
            return Ok(preferred);
        }
        push(&mut coordinates, preferred)?;
        // Use the lower median so even fan-ins land on a real grid track.
        work.charge_sort(coordinates.len())?;
        coordinates.sort_unstable();
        Ok(coordinates[(coordinates.len() - 1) / 2])
    }

    fn put(&mut self, item: usize, block: Block, work: &mut Work<'_>) -> LayoutResult<()> {
        self.blocks[item] = block.checked()?;
        self.placed[item] = true;
        self.occupied.put(item, block, work)
    }

    fn priority(&self, link: Link, fold: Fold) -> Priority {
        if link.edge.is_none() {
            return Priority::Declared;
        }
        match fold.axis(link, self.hierarchy.node_count) {
            Some(Axis::Vertical) => return Priority::Spine,
            Some(Axis::Horizontal) => return Priority::Fan,
            None => {}
        }
        // A branch on a different face does not make the through chain a fan.
        if link.items.into_iter().zip(link.sides).any(|(item, side)| {
            self.junctions.get(item) == Some(&true)
                || self.incidence[item].fan_faces & (1 << side as usize) != 0
        }) {
            Priority::Fan
        } else {
            Priority::Spine
        }
    }

    fn grow(
        &mut self,
        scope: &Scope,
        seed: usize,
        fold: Fold,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        self.occupied = Occupied::default();
        self.put(seed, self.blocks[seed], work)?;
        let mut queued = 0;
        let mut pending: [VecDeque<_>; 3] = Default::default();
        loop {
            while let Some(&item) = self.occupied.items.get(queued) {
                work.visit(1)?;
                for &index in &self.incidence[item].links {
                    work.visit(1)?;
                    let link = scope.links[index];
                    let to = link.items[usize::from(link.items[0] == item)];
                    if !self.placed[to] {
                        let queue = &mut pending[self.priority(link, fold) as usize];
                        queue
                            .try_reserve(1)
                            .map_err(|_| LayoutError::AllocationLimit)?;
                        queue.push_back((item, index));
                    }
                }
                queued += 1;
            }
            // After any new item, exhaust the higher priorities before taking another fan link.
            let Some((item, link)) = pending.iter_mut().find_map(VecDeque::pop_front) else {
                return Ok(());
            };
            self.follow(item, link, &scope.links, fold, work)?;
        }
    }

    fn scope(
        &mut self,
        id: usize,
        limit: Option<i64>,
        fold: Fold,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        let scope = &self.hierarchy.scopes[id];
        let mut parts = Vec::new();
        let mut order = reserved(scope.items.len())?;
        for (index, link) in scope.links.iter().enumerate() {
            work.visit(1)?;
            for item in link.items {
                push(&mut self.incidence[item].links, index)?;
            }
        }
        for &item in &scope.items {
            work.visit(1)?;
            self.incidence[item].find_fans(item, &scope.links, work)?;
        }
        for &seed in &scope.items {
            work.visit(1)?;
            if self.placed[seed] {
                continue;
            }
            let first = order.len();
            if self.incidence[seed].links.is_empty() {
                order.push(seed);
                push(&mut parts, (first, self.blocks[seed]))?;
                continue;
            }
            self.grow(scope, seed, fold, work)?;
            self.center_fans(id, work)?;
            let mut low = [0; 2];
            let mut high = [0; 2];
            for &item in &self.occupied.items {
                work.visit(1)?;
                let block = self.blocks[item];
                for axis in 0..2 {
                    low[axis] = low[axis].min(block.at[axis]);
                    high[axis] = high[axis].max(block.end(axis));
                }
                order.push(item);
            }
            let extent = Block {
                at: low,
                size: [high[0] - low[0], high[1] - low[1]],
            };
            push(&mut parts, (first, extent))?;
        }
        let mut area = 0.0;
        let mut widest = 1;
        for &(_, part) in &parts {
            work.visit(1)?;
            area += part.size[0] as f64 * part.size[1] as f64;
            widest = widest.max(part.size[0]);
        }
        let target = (area * 1.5).sqrt().ceil() as i64;
        let limit = limit
            .map_or(target, |requested| target.min(requested))
            .max(widest);
        let mut offset = [0, 0];
        let mut shelf = 0;
        let mut width = 0;
        for (index, &(first, part)) in parts.iter().enumerate() {
            work.visit(1)?;
            if offset[0] > 0 && offset[0] + part.size[0] > limit {
                offset[0] = 0;
                offset[1] += shelf;
                shelf = 0;
            }
            let end = parts
                .get(index + 1)
                .map_or(order.len(), |&(first, _)| first);
            for &item in &order[first..end] {
                work.visit(1)?;
                let mut block = self.blocks[item];
                for (axis, at) in block.at.iter_mut().enumerate() {
                    *at += offset[axis] - part.at[axis];
                }
                self.blocks[item] = block.checked()?;
            }
            offset[0] += part.size[0];
            width = width.max(offset[0]);
            shelf = shelf.max(part.size[1]);
        }
        if id != self.hierarchy.root() {
            self.blocks[self.hierarchy.node_count + id] = Block {
                at: [0; 2],
                size: [width.max(1), (offset[1] + shelf).max(1)],
            }
            .checked()?;
        }
        self.occupied = Occupied::default();
        Ok(())
    }
}

#[derive(Clone, Copy, Default)]
struct Track {
    size: f64,
    before: f64,
    after: f64,
    start: f64,
}

#[derive(Default)]
struct Tracks {
    ranges: Vec<[f64; 2]>,
    gutters: Vec<f64>,
    span: f64,
}

struct CaptionGap {
    neighbors: [usize; 2],
    minimum: f64,
}

#[derive(Clone, Copy)]
enum TrackAxis<'a> {
    Columns(&'a [CaptionGap]),
    CompactColumns(&'a [CaptionGap]),
    Rows(&'a [CaptionGap]),
}

impl<'a> TrackAxis<'a> {
    fn captions(self) -> &'a [CaptionGap] {
        match self {
            Self::Columns(captions) | Self::CompactColumns(captions) | Self::Rows(captions) => {
                captions
            }
        }
    }
}

fn size_on(size: Size, axis: usize) -> f64 {
    [size.width, size.height][axis]
}

fn gap_on(metrics: Metrics, options: &Options, axis: TrackAxis<'_>) -> f64 {
    let requested = match axis {
        TrackAxis::CompactColumns(_) => 0.0,
        TrackAxis::Columns(_) => options.spacing.rank,
        TrackAxis::Rows(_) => options.spacing.node,
    };
    requested.max(metrics.margin() + metrics.separation)
}

fn column_neighbors(
    scope: &Scope,
    blocks: &[Block],
    mut constrain: impl FnMut(usize, usize) -> LayoutResult<()>,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    let count = scope.items.len();
    let leaves = count
        .checked_next_power_of_two()
        .ok_or(WorkError::ArithmeticOverflow)?;
    let capacity = leaves.checked_mul(2).ok_or(WorkError::ArithmeticOverflow)?;
    work.charge(capacity)?;
    let mut items = reserved(count)?;
    items.extend_from_slice(&scope.items);
    work.sort(&mut items, |&a, &b| {
        blocks[a].at[0].cmp(&blocks[b].at[0]).then(a.cmp(&b))
    })?;
    let mut events = reserved(2 * count)?;
    for (index, &item) in items.iter().enumerate() {
        work.visit(1)?;
        let block = blocks[item];
        events.extend([(block.at[1], true, index), (block.end(1), false, index)]);
    }
    work.charge_sort(events.len())?;
    events.sort_unstable();

    // Sweep rows with a tree over the fixed column order. Each subtree stores its first
    // and last active items, so the nearest neighbors are found along the update path.
    let mut active = filled(capacity, [None; 2])?;
    for (_, starts, index) in events {
        let item = items[index];
        let mut node = leaves + index;
        active[node] = [starts.then_some(item); 2];
        let mut neighbors = [None; 2];
        while node > 1 {
            work.visit(1)?;
            let side = node % 2;
            neighbors[1 - side] = neighbors[1 - side].or(active[node ^ 1][side]);
            let [left, right] = [active[node & !1], active[node | 1]];
            node /= 2;
            active[node] = [left[0].or(right[0]), right[1].or(left[1])];
        }
        if starts {
            if let Some(left) = neighbors[0] {
                constrain(left, item)?;
            }
            if let Some(right) = neighbors[1] {
                constrain(item, right)?;
            }
        } else if let [Some(left), Some(right)] = neighbors {
            // Ends sort before starts at the same row. Both neighbors occupied the
            // previous row, and may now be adjacent on the next one.
            constrain(left, right)?;
        }
    }
    Ok(())
}

// A group needs its border insets in the gap to a sibling spanning the same rows.
// Borrowing space across disjoint rows keeps a stacked group's title from widening
// a column gap inside another group.
fn compact_columns(
    hierarchy: &Hierarchy,
    blocks: &[Block],
    covered: &[[usize; 2]],
    insets: &[[f64; 2]],
    tracks: &mut [Track],
    (margin, gap, incoming): (f64, f64, &mut [Vec<(usize, f64)>]),
    work: &mut Work<'_>,
) -> LayoutResult<Vec<f64>> {
    let nodes = hierarchy.node_count;
    let pad =
        |index: usize, side: usize| index.checked_sub(nodes).map_or(0.0, |id| insets[id][side]);
    for scope in &hierarchy.scopes {
        work.visit(scope.items.len() + 1)?;
        if scope.items.len() < 2 || scope.items.iter().all(|&item| item < nodes) {
            continue;
        }
        column_neighbors(
            scope,
            blocks,
            |left, right| {
                if left < nodes && right < nodes {
                    return Ok(());
                }
                // At a shared row, intervening items already enforce separation transitively.
                debug_assert!(covered[left][1] < covered[right][0]);
                push(
                    &mut incoming[covered[right][0]],
                    (covered[left][1], gap + pad(left, 1) + pad(right, 0)),
                )
            },
            work,
        )?;
    }
    let mut cursor = margin;
    let mut gutters = reserved(tracks.len() + 1)?;
    gutters.push(margin / 2.0);
    for (index, sources) in incoming.iter().enumerate() {
        work.visit(sources.len() + 1)?;
        let mut start = cursor.max(margin + tracks[index].before);
        for &(source, clearance) in sources {
            let left = tracks[source];
            start = start.max(left.start + left.size + clearance);
        }
        if index != 0 {
            let left = tracks[index - 1];
            gutters.push((left.start + left.size).midpoint(start));
        }
        tracks[index].start = start;
        cursor = start + tracks[index].size + gap;
        if !cursor.is_finite() {
            return Err(PRECISION);
        }
    }
    let mut right = margin;
    for track in tracks.iter() {
        work.visit(1)?;
        right = right.max(track.start + track.size + track.after);
    }
    gutters.push(right + margin / 2.0);
    Ok(gutters)
}

fn tracks(
    track_axis: TrackAxis<'_>,
    graph: &Graph,
    hierarchy: &Hierarchy,
    blocks: &[Block],
    metrics: Metrics,
    options: &Options,
    work: &mut Work<'_>,
) -> LayoutResult<Tracks> {
    let axis = usize::from(matches!(track_axis, TrackAxis::Rows(_)));
    let count = blocks.len();
    let endpoints = count.checked_mul(2).ok_or(WorkError::ArithmeticOverflow)?;
    work.charge(endpoints)?;
    let mut coordinates = reserved(endpoints)?;
    for &block in blocks {
        work.visit(1)?;
        coordinates.extend([block.at[axis], block.end(axis) - 1]);
    }
    work.charge_sort(coordinates.len())?;
    coordinates.sort_unstable();
    work.charge(coordinates.len())?;
    coordinates.dedup();
    let mut tracks = filled(coordinates.len(), Track::default())?;
    let mut covered = reserved(count)?;
    for &block in blocks {
        work.visit(2 * (coordinates.len().ilog2() as usize + 1))?;
        covered.push([
            coordinates
                .binary_search(&block.at[axis])
                .expect("projected first grid track"),
            coordinates
                .binary_search(&(block.end(axis) - 1))
                .expect("projected last grid track"),
        ]);
    }
    for ([index, _], node) in covered.iter().copied().zip(&graph.nodes) {
        work.visit(1)?;
        tracks[index].size = tracks[index].size.max(size_on(node.size, axis));
    }
    let gap = gap_on(metrics, options, track_axis);
    let mut base = reserved(tracks.len() + 1)?;
    base.push(0.0);
    for track in &tracks {
        work.visit(1)?;
        base.push(base.last().copied().unwrap_or_default() + track.size + gap);
    }
    // Each track uses the largest inset at that coordinate. Compact columns can borrow
    // space from another row, so children on different tracks can also extend past a
    // parent's content edge.
    let mut insets = filled(graph.groups.len(), [0.0_f64; 2])?;
    let compact = matches!(track_axis, TrackAxis::CompactColumns(_));
    for &id in hierarchy.order[1..].iter().rev() {
        work.visit(1)?;
        let group = &graph.groups[id];
        let scope = &hierarchy.scopes[id];
        let item = hierarchy.node_count + id;
        let [first, last] = covered[item];
        let title = group.title.unwrap_or_default();
        let top = is_top(group.title_position);
        let mut pad = match axis {
            0 => [group.padding.left, group.padding.right],
            _ => [group.padding.top, group.padding.bottom],
        }
        .map(|p| p.max(metrics.margin()));
        if group.title.is_some() && axis == 1 {
            let side = usize::from(!top);
            pad[side] = pad[side].max(title.height + metrics.margin() * 2.0);
        }
        if axis == 1 {
            pad[1] += scope.caption.height;
        }
        let mut current = [pad[0] + insets[id][0], pad[1] + insets[id][1]];
        let header = if axis == 0 && group.title.is_some() {
            let sides = if compact { 2.0 } else { 4.0 };
            title.width + metrics.margin() * sides
        } else {
            0.0
        };
        let minimum = size_on(group.min_size, axis)
            .max(size_on(scope.port_minimum, axis))
            .max(header)
            .max(if axis == 0 {
                scope.caption.width + metrics.margin() * 2.0
            } else {
                0.0
            });
        let content = base[last + 1] - base[first] - gap;
        current[1] += (minimum - content - current[0] - current[1]).max(0.0);
        if !current.into_iter().all(f64::is_finite) {
            return Err(PRECISION);
        }
        insets[id] = current;
        tracks[first].before = tracks[first].before.max(current[0]);
        tracks[last].after = tracks[last].after.max(current[1]);
        let parent = hierarchy.parent[item];
        if parent != hierarchy.root() {
            let [parent_first, parent_last] = covered[hierarchy.node_count + parent];
            if compact {
                // These unexpanded distances are lower bounds on the distance between
                // final tracks. Propagate only the part that can protrude past the parent.
                let left = current[0] - (base[first] - base[parent_first]);
                let right = current[1] - (base[parent_last + 1] - base[last + 1]);
                insets[parent][0] = insets[parent][0].max(left);
                insets[parent][1] = insets[parent][1].max(right);
            } else if first == parent_first {
                insets[parent][0] = insets[parent][0].max(current[0]);
            }
            if !compact && last == parent_last {
                insets[parent][1] = insets[parent][1].max(current[1]);
            }
        }
    }
    let margin = metrics.margin();
    let captions = track_axis.captions();
    let mut incoming = if compact || !captions.is_empty() {
        work.charge(tracks.len())?;
        filled(tracks.len(), Vec::<(usize, f64)>::new())?
    } else {
        Vec::new()
    };
    let inset = |item: usize, side: usize| {
        item.checked_sub(hierarchy.node_count)
            .map_or(0.0, |id| insets[id][side])
    };
    for request in captions {
        work.visit(1)?;
        let [near, far] = request.neighbors;
        let (end, start) = (covered[near][1], covered[far][0]);
        if end < start {
            let minimum = request.minimum + inset(near, 1) + inset(far, 0);
            push(&mut incoming[start], (end, minimum))?;
        }
    }
    let gutters = if compact {
        compact_columns(
            hierarchy,
            blocks,
            &covered,
            &insets,
            &mut tracks,
            (margin, gap, &mut incoming),
            work,
        )?
    } else {
        let mut cursor = margin;
        let mut gutters = reserved(tracks.len().saturating_add(1))?;
        gutters.push(cursor / 2.0);
        for index in 0..tracks.len() {
            work.visit(1)?;
            let mut start = cursor + tracks[index].before;
            if let Some(sources) = incoming.get(index) {
                work.visit(sources.len())?;
                for &(source, clearance) in sources {
                    start = start.max(tracks[source].start + tracks[source].size + clearance);
                }
            }
            let track = &mut tracks[index];
            track.start = start;
            let end = track.start + track.size + track.after;
            gutters.push(end + gap / 2.0);
            cursor = end + gap;
            if !cursor.is_finite() {
                return Err(PRECISION);
            }
        }
        if let Some(last) = gutters.last_mut() {
            *last = cursor - gap + margin / 2.0;
        }
        gutters
    };
    let mut ranges = reserved(count)?;
    let mut extent = [f64::INFINITY, 0.0_f64];
    for (item, [first, last]) in covered.into_iter().enumerate() {
        work.visit(1)?;
        let head = tracks[first];
        let tail = tracks[last];
        let range = if let Some(node) = graph.nodes.get(item) {
            let center = head.start + head.size / 2.0;
            let half = size_on(node.size, axis) / 2.0;
            [center - half, center + half]
        } else {
            let [before, after] = insets[item - hierarchy.node_count];
            [head.start - before, tail.start + tail.size + after]
        };
        extent[0] = extent[0].min(range[0]);
        extent[1] = extent[1].max(range[1]);
        ranges.push(range);
    }
    Ok(Tracks {
        ranges,
        gutters,
        span: extent[1] - extent[0],
    })
}

pub(super) fn is_top(title: TitlePosition) -> bool {
    matches!(
        title,
        TitlePosition::TopAuto
            | TitlePosition::TopLeft
            | TitlePosition::TopCenter
            | TitlePosition::TopRight
    )
}

pub(super) struct PlacedGrid {
    blocks: Vec<Block>,
    node_ranks: Vec<u32>,
    xs: Tracks,
    row_captions: Vec<CaptionGap>,
    pub(super) folded_rows: Vec<bool>,
}

impl PlacedGrid {
    pub(super) fn faces_follow_folded_rows(&self, left: usize, point: usize, right: usize) -> bool {
        let [[lx, ly], [px, py], [rx, ry]] = [left, point, right].map(|id| self.blocks[id].at);
        lx == px && px == rx && ly < py && py < ry
    }
}

#[derive(Clone, Copy)]
struct ScopeFit {
    width: f64,
    fold: Fold,
}

fn measure_placement(
    graph: &Graph,
    hierarchy: &Hierarchy,
    junctions: &[bool],
    metrics: Metrics,
    options: &Options,
    (fits, compact): (&[Option<ScopeFit>], bool),
    work: &mut Work<'_>,
) -> LayoutResult<PlacedGrid> {
    let count = hierarchy.parent.len();
    work.charge(count.checked_mul(3).ok_or(WorkError::ArithmeticOverflow)?)?;
    let mut placement = Placement {
        hierarchy,
        junctions,
        blocks: filled(count, Block::CELL)?,
        placed: filled(count, false)?,
        incidence: filled(count, Incidence::default())?,
        occupied: Occupied::default(),
    };
    let mut folded_rows = if compact && !junctions.is_empty() {
        work.charge(fits.len())?;
        filled(fits.len(), false)?
    } else {
        Vec::new()
    };
    let fit_limit = if let WidthPolicy::FitWidth { max_width, .. } = options.width_policy {
        let mut max_node = 0.0_f64;
        for node in &graph.nodes {
            work.visit(1)?;
            max_node = max_node.max(node.size.width);
        }
        let gap = gap_on(
            metrics,
            options,
            if compact {
                TrackAxis::CompactColumns(&[])
            } else {
                TrackAxis::Columns(&[])
            },
        );
        Some((max_width, max_node, gap))
    } else {
        None
    };
    for &scope in hierarchy.order.iter().rev() {
        work.visit(1)?;
        let fit = fits.get(scope).copied().flatten();
        let limit = fit_limit.and_then(|(root_width, max_node, gap)| {
            let width = fit
                .map(|fit| fit.width)
                .or_else(|| (scope == hierarchy.root()).then_some(root_width))?;
            Some(((width + gap) / (max_node + gap)).floor() as i64)
        });
        let fold = fit.map_or(Fold::None, |fit| fit.fold);
        if let Some(folded) = folded_rows.get_mut(scope) {
            *folded = fold == Fold::Rows;
        }
        placement.scope(scope, limit, fold, work)?;
    }
    let [column_captions, row_captions] =
        if compact || matches!(options.width_policy, WidthPolicy::Natural) {
            placement.caption_gaps(graph, metrics, options, compact, work)?
        } else {
            [Vec::new(), Vec::new()]
        };
    let mut blocks = placement.blocks;
    let mut node_ranks = Vec::new();
    if options.capture_node_ranks {
        node_ranks = reserved(graph.nodes.len())?;
        let axis = usize::from(graph.direction.axis() == Axis::Vertical);
        for block in &blocks[..graph.nodes.len()] {
            work.visit(1)?;
            node_ranks.push(block.at[axis] as u32);
        }
    }
    for &id in &hierarchy.order {
        let origin = if id == hierarchy.root() {
            [0; 2]
        } else {
            blocks[hierarchy.node_count + id].at
        };
        for &item in &hierarchy.scopes[id].items {
            work.visit(1)?;
            for (at, origin) in blocks[item].at.iter_mut().zip(origin) {
                *at += origin;
            }
            blocks[item].checked()?;
        }
    }
    let xs = tracks(
        if compact {
            TrackAxis::CompactColumns(&column_captions)
        } else {
            TrackAxis::Columns(&column_captions)
        },
        graph,
        hierarchy,
        &blocks,
        metrics,
        options,
        work,
    )?;
    Ok(PlacedGrid {
        blocks,
        node_ranks,
        xs,
        row_captions,
        folded_rows,
    })
}

fn fit_scopes(
    graph: &Graph,
    hierarchy: &Hierarchy,
    xs: &Tracks,
    metrics: Metrics,
    max_width: f64,
    fold: Fold,
    work: &mut Work<'_>,
) -> LayoutResult<Option<Vec<Option<ScopeFit>>>> {
    if xs.span <= max_width {
        return Ok(None);
    }
    let count = hierarchy.scopes.len();
    work.charge(count.checked_mul(2).ok_or(WorkError::ArithmeticOverflow)?)?;
    let margin = metrics.margin();
    let mut available = filled(count, max_width)?;
    let mut fits = filled(count, None)?;
    let mut has_fit = false;
    for &id in &hierarchy.order {
        work.visit(1)?;
        let scope = &hierarchy.scopes[id];
        let mut left = f64::INFINITY;
        let mut right = f64::NEG_INFINITY;
        for &item in &scope.items {
            work.visit(1)?;
            let [start, end] = xs.ranges[item];
            left = left.min(start);
            right = right.max(end);
            if item >= hierarchy.node_count {
                let child = item - hierarchy.node_count;
                let pad = graph.groups[child].padding;
                // The child must fit inside the horizontal insets of its enclosing groups.
                available[child] = available[id] - pad.left.max(margin) - pad.right.max(margin);
            }
        }
        if right - left > available[id] {
            work.visit(scope.links.len())?;
            if fold == Fold::Rows
                || scope
                    .links
                    .iter()
                    .any(|link| fold.axis(*link, hierarchy.node_count) == Some(Axis::Horizontal))
            {
                fits[id] = Some(ScopeFit {
                    width: available[id],
                    fold,
                });
                has_fit = true;
            }
        }
    }
    Ok(has_fit.then_some(fits))
}

pub(super) fn fit(
    graph: &Graph,
    hierarchy: &Hierarchy,
    junction_ids: &[NodeId],
    metrics: Metrics,
    options: &Options,
    draw: impl Fn(&mut PlacedGrid, &mut Work<'_>) -> LayoutResult<GroupPortLayout>,
    work: &mut Work<'_>,
) -> LayoutResult<GroupPortLayout> {
    let mut junctions = Vec::new();
    if !junction_ids.is_empty() {
        work.charge(hierarchy.node_count)?;
        junctions = filled(hierarchy.node_count, false)?;
        for &id in junction_ids {
            work.visit(1)?;
            *junctions.get_mut(id.0 as usize).ok_or(BAD_ENDPOINT)? = true;
        }
    }
    if hierarchy.parent.is_empty() {
        return draw(
            &mut PlacedGrid {
                blocks: Vec::new(),
                node_ranks: Vec::new(),
                xs: Tracks::default(),
                row_captions: Vec::new(),
                folded_rows: Vec::new(),
            },
            work,
        );
    }
    let mut original = measure_placement(
        graph,
        hierarchy,
        &junctions,
        metrics,
        options,
        (&[], false),
        work,
    )?;
    let WidthPolicy::FitWidth { max_width, .. } = options.width_policy else {
        return draw(&mut original, work);
    };
    let mut content_limit = max_width;
    let mut best_width = f64::INFINITY;
    // Placement spans are lower bounds. Normalization removes unused routing margin,
    // while routes and captions can extend outside the node and group span.
    let original_result = if original.xs.span <= max_width {
        let result = draw(&mut original, work);
        match &result {
            Ok(drawing) if drawing.geometry.bounds.width <= max_width => return result,
            Ok(drawing) => {
                best_width = drawing.geometry.bounds.width;
                content_limit -= (best_width - original.xs.span).max(0.0);
            }
            Err(LayoutError::InvalidInput(_)) => work.finish()?,
            Err(error) => return Err(*error),
        }
        Some(result)
    } else {
        None
    };
    let mut best = None;
    for (fold, compact) in [(Fold::Groups, false), (Fold::Rows, true)] {
        let available = fit_scopes(
            graph,
            hierarchy,
            &original.xs,
            metrics,
            content_limit,
            fold,
            work,
        )?;
        if available.is_none() && fold == Fold::Groups {
            continue;
        }
        let mut candidate = match measure_placement(
            graph,
            hierarchy,
            &junctions,
            metrics,
            options,
            (available.as_deref().unwrap_or_default(), compact),
            work,
        ) {
            Ok(candidate) if candidate.xs.span < best_width => candidate,
            Ok(_) | Err(LayoutError::InvalidInput(_)) => continue,
            Err(error) => return Err(error),
        };
        match draw(&mut candidate, work) {
            Ok(drawing) if drawing.geometry.bounds.width <= max_width => return Ok(drawing),
            Ok(drawing) if drawing.geometry.bounds.width < best_width => {
                best_width = drawing.geometry.bounds.width;
                content_limit = max_width - (best_width - candidate.xs.span).max(0.0);
                best = Some(drawing);
            }
            // Folding can shrink a face that supported a fixed offset in the original grid.
            Err(LayoutError::InvalidInput(_)) => work.finish()?,
            Ok(_) => {}
            Err(error) => return Err(error),
        }
    }
    match (best, original_result) {
        (Some(drawing), None) if original.xs.span < drawing.geometry.bounds.width => {
            match draw(&mut original, work) {
                Ok(original) if original.geometry.bounds.width <= drawing.geometry.bounds.width => {
                    Ok(original)
                }
                Ok(_) => Ok(drawing),
                Err(LayoutError::InvalidInput(_)) => {
                    work.finish()?;
                    Ok(drawing)
                }
                Err(error) => Err(error),
            }
        }
        (Some(drawing), _) => Ok(drawing),
        (None, Some(result)) => result,
        (None, None) => draw(&mut original, work),
    }
}

pub(super) fn materialize(
    placed: &mut PlacedGrid,
    graph: &Graph,
    hierarchy: &Hierarchy,
    metrics: Metrics,
    options: &Options,
    work: &mut Work<'_>,
) -> LayoutResult<(LayoutOutput, [Vec<f64>; 2])> {
    let PlacedGrid {
        blocks,
        node_ranks,
        xs,
        row_captions,
        ..
    } = placed;
    let mut drawing = LayoutOutput {
        direction: graph.direction,
        node_ranks: std::mem::take(node_ranks),
        ..Default::default()
    };
    if blocks.is_empty() {
        return Ok((drawing, Default::default()));
    }
    let ys = tracks(
        TrackAxis::Rows(row_captions),
        graph,
        hierarchy,
        blocks,
        metrics,
        options,
        work,
    )?;
    drawing.nodes = reserved(graph.nodes.len())?;
    drawing.groups = reserved(graph.groups.len())?;
    for (item, ([x, right], [y, bottom])) in xs.ranges.iter().copied().zip(ys.ranges).enumerate() {
        work.visit(1)?;
        let rect = Rect {
            x,
            y,
            width: right - x,
            height: bottom - y,
        };
        if ![x, y, right, bottom, rect.width, rect.height]
            .into_iter()
            .all(f64::is_finite)
        {
            return Err(PRECISION);
        }
        drawing.bounds.width = drawing.bounds.width.max(right);
        drawing.bounds.height = drawing.bounds.height.max(bottom);
        if item < hierarchy.node_count {
            drawing.nodes.push(rect);
            continue;
        }
        let id = item - hierarchy.node_count;
        let group = &graph.groups[id];
        let parent = group.parent;
        drawing.groups.push(GroupGeometry {
            parent,
            rect,
            title_center: group.title.map(|title| {
                let margin = metrics.margin();
                let x = match group.title_position {
                    TitlePosition::TopAuto | TitlePosition::TopLeft | TitlePosition::BottomLeft => {
                        x + margin + title.width / 2.0
                    }
                    TitlePosition::TopRight | TitlePosition::BottomRight => {
                        right - margin - title.width / 2.0
                    }
                    _ => rect.center().x,
                };
                let y = if is_top(group.title_position) {
                    y + margin + title.height / 2.0
                } else {
                    bottom - margin - title.height / 2.0
                };
                Point { x, y }
            }),
            title_struck: false,
            effective_direction: group.direction.unwrap_or(graph.direction),
        });
    }
    drawing.bounds.width += metrics.margin();
    drawing.bounds.height += metrics.margin() + hierarchy.scopes[hierarchy.root()].caption.height;
    if !validate::measured(drawing.bounds) {
        return Err(PRECISION);
    }
    Ok((drawing, [std::mem::take(&mut xs.gutters), ys.gutters]))
}
