use super::*;
use crate::{GroupGeometry, Rect, WidthPolicy};
use std::collections::{HashMap, VecDeque};
use std::hash::{BuildHasherDefault, Hasher};

mod align;
use align::Declared;

const SMALL_BLOCK: i64 = 64;
const MAX_COORD: i64 = i32::MAX as i64;

type GridMap<K, V> = HashMap<K, V, BuildHasherDefault<GridHasher>>;

#[derive(Default)]
struct GridHasher(u64);

impl Hasher for GridHasher {
    fn write(&mut self, bytes: &[u8]) {
        let (words, tail) = bytes.as_chunks::<8>();
        for &w in words {
            self.write_u64(u64::from_ne_bytes(w));
        }
        for &b in tail {
            self.write_u64(u64::from(b));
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
        (0..2).all(|a| self.at[a] < other.end(a) && other.at[a] < self.end(a))
    }

    fn checked(self) -> LayoutResult<Self> {
        if (0..2).all(|a| self.at[a] >= -MAX_COORD && self.at[a] <= MAX_COORD - self.size[a]) {
            Ok(self)
        } else {
            Err(WorkError::ArithmeticOverflow.into())
        }
    }

    fn small(self) -> bool {
        self.size[0] * self.size[1] <= SMALL_BLOCK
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
    ) -> LayoutResult<Option<usize>> {
        let scan = if block.small() {
            for cell in block.cells() {
                work.visit(1)?;
                if let Some(&item) = self.cells.get(&cell) {
                    return Ok(Some(item));
                }
            }
            &self.large
        } else {
            &self.items
        };
        for &item in scan {
            work.visit(1)?;
            if block.overlaps(blocks[item]) {
                return Ok(Some(item));
            }
        }
        Ok(None)
    }

    // Each collision jumps past one block in a fixed direction.
    fn stride(
        &mut self,
        start: Block,
        axis: usize,
        sign: i64,
        blocks: &[Block],
        work: &mut Work<'_>,
    ) -> LayoutResult<i64> {
        let key = (start, axis, sign);
        let mut dist = self.strides.get(&key).copied().unwrap_or(0);
        loop {
            work.visit(1)?;
            let mut block = start;
            block.at[axis] += dist * sign;
            let Some(hit) = self.hit(block.checked()?, blocks, work)? else {
                self.strides
                    .try_reserve(1)
                    .map_err(|_| LayoutError::AllocationLimit)?;
                self.strides.insert(key, dist);
                return Ok(dist);
            };
            let hit = blocks[hit];
            dist = if sign > 0 {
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
            if self.fan_faces & bit != 0 || peers[face].contains(&peer) {
                continue;
            }
            if let Some(slot) = peers[face].iter_mut().find(|s| s.is_none()) {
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
            Self::Groups if link.items.iter().any(|&i| i < node_count) => None,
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
    local_id: Vec<usize>,
    occupied: Occupied,
}

impl Placement<'_> {
    fn caption_gaps(
        &self,
        env: &GridEnv<'_>,
        compact: bool,
        work: &mut Work<'_>,
    ) -> LayoutResult<[Vec<CaptionGap>; 2]> {
        let mut gaps = [Vec::new(), Vec::new()];
        for link in self.hierarchy.scopes.iter().flat_map(|s| &s.links) {
            work.visit(1)?;
            let Some(edge) = link.edge else { continue };
            let edge = &env.graph.edges[edge];
            let Some(axis) = link.facing_axis() else {
                continue;
            };
            let axis = usize::from(axis == Axis::Vertical);
            let cross = 1 - axis;
            let [a, b] = link.items;
            let neighbors = if normal(link.sides[0]).1 > 0 {
                [a, b]
            } else {
                [b, a]
            };
            if self.blocks[neighbors[0]].end(axis) > self.blocks[neighbors[1]].at[axis] {
                continue;
            }
            let fan_degree = if compact
                && axis == 0
                && edge.label.is_some()
                && link.ends == link.items
                && a < self.hierarchy.node_count
                && b < self.hierarchy.node_count
            {
                link.items
                    .into_iter()
                    .zip(link.sides)
                    .filter(|&(i, s)| self.incidence[i].fan_faces & (1 << s as usize) != 0)
                    .map(|(i, _)| self.incidence[i].links.len())
                    .max()
                    .unwrap_or_default()
            } else {
                0
            };
            let tracks = if fan_degree > 0 {
                [self.blocks[a].at[cross], self.blocks[b].at[cross]]
            } else {
                [
                    self.blocks[a].at[cross]
                        + anchor(link.ends[0], a, cross, &self.blocks, self.hierarchy, work)?,
                    self.blocks[b].at[cross]
                        + anchor(link.ends[1], b, cross, &self.blocks, self.hierarchy, work)?,
                ]
            };
            let [start, end] = edge.marker_runways();
            // A projected child spends its terminal lead inside its own group.
            let reach = if a == link.ends[0] { start } else { 0.0 }
                + if b == link.ends[1] { end } else { 0.0 };
            let sep = env.metrics.separation;
            let comb = env.options.bus_routing
                && edge.label.is_none()
                && reach > 0.0
                && link.ends == link.items
                && link.items.into_iter().zip(link.sides).any(|(i, side)| {
                    self.incidence[i].links.len() >= crate::ortho::comb::MIN_DEGREE
                        && self.incidence[i].fan_faces & (1 << side as usize) != 0
                });
            let runway = if comb {
                (edge.start_marker.length + sep).max(start)
                    + (edge.end_marker.length + sep).max(end)
                    + sep
            } else {
                reach + 2.0 * sep
            };
            let minimum = match edge.label.filter(|_| tracks[0] == tracks[1]) {
                Some(label) if fan_degree > 0 => {
                    // The aligned branch seats the caption. The remaining branches on each
                    // side of it reuse the same lanes, with one pitch per extra branch.
                    let extra = (fan_degree.saturating_sub(2) / 2).min(2);
                    env.metrics.fan_caption_run(label.width)
                        + extra as f64 * env.options.spacing.min_port_pitch.max(8.0)
                        + edge.start_marker.length
                        + edge.end_marker.length
                        + sep
                }
                Some(label) if !compact || axis == 1 => {
                    size_on(label, axis) + reach + 2.0 * sep.max(env.metrics.label_clearance())
                }
                Some(label)
                    if link.ends == link.items
                        && a < self.hierarchy.node_count
                        && b < self.hierarchy.node_count =>
                {
                    // A caption beside the shaft can use the same depth as its marker leads.
                    let clearance = (env.metrics.label_clearance() * 0.25).min(1.5);
                    runway.max(label.width + 2.0 * clearance)
                }
                _ => runway,
            };
            if !minimum.is_finite() {
                return Err(PRECISION);
            }
            if minimum > env.gap_on(axis)
                || (a >= self.hierarchy.node_count || b >= self.hierarchy.node_count)
                    && minimum > 3.0 * sep
            {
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
            let (median, upper) = (peers[(peers.len() - 1) / 2].0, peers[peers.len() / 2].0);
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
                .all(|&o| o == item || !block.overlaps(self.blocks[o]))
            {
                self.blocks[item] = block.checked()?;
            }
        }
        Ok(())
    }

    fn is_stacked(&self, link: Link, fold: Fold) -> bool {
        fold.axis(link, self.hierarchy.node_count) == Some(Axis::Horizontal)
            && !link.items.into_iter().zip(link.sides).any(|(item, face)| {
                self.junctions.get(item) == Some(&true)
                    && self.incidence[item].fan_faces & (1 << face as usize) != 0
            })
    }

    fn dag_distances(
        &self,
        scope: &Scope,
        fold: Fold,
        work: &mut Work<'_>,
    ) -> LayoutResult<[Vec<Option<i64>>; 2]> {
        let n = scope.items.len();
        let mut out = [Vec::new(), Vec::new()];
        if scope.links.len() < 2 || scope.links.last().is_some_and(|link| link.edge.is_none()) {
            return Ok(out);
        }
        work.charge(n.checked_mul(2).ok_or(WorkError::ArithmeticOverflow)?)?;
        let mut uf = [reserved(n)?, reserved(n)?];
        for slot in &mut uf {
            slot.extend(0..n);
        }
        let find = |parents: &mut [usize], mut x: usize, work: &mut Work<'_>| {
            while parents[x] != x {
                work.visit(1)?;
                parents[x] = parents[parents[x]];
                x = parents[x];
            }
            Ok::<_, LayoutError>(x)
        };
        for link in &scope.links {
            work.visit(1)?;
            let (sa, _) = normal(link.sides[0]);
            if link.edge.is_none()
                && link.sides[0] != link.sides[1]
                && sa == normal(link.sides[1]).0
            {
                let (ra, rb) = (
                    find(&mut uf[sa], self.local_id[link.items[0]], work)?,
                    find(&mut uf[sa], self.local_id[link.items[1]], work)?,
                );
                if ra != rb {
                    uf[sa][rb] = ra;
                }
            }
        }
        for ax in 0..2 {
            work.charge(n.checked_mul(2).ok_or(WorkError::ArithmeticOverflow)?)?;
            let mut indeg = filled(n, 0usize)?;
            let mut adj: Vec<Vec<(usize, i64)>> = reserved(n)?;
            adj.resize_with(n, Vec::new);
            let mut has_edge = false;
            for &link in &scope.links {
                work.visit(1)?;
                let (sa, sign) = normal(link.sides[0]);
                if link.sides[0] == link.sides[1] || sa != normal(link.sides[1]).0 {
                    continue;
                }
                if (if self.is_stacked(link, fold) { 1 } else { sa }) != ax {
                    continue;
                }
                let [u, v] = [self.local_id[link.items[0]], self.local_id[link.items[1]]];
                if link.edge.is_some()
                    && find(&mut uf[1 - ax], u, work)? == find(&mut uf[1 - ax], v, work)?
                {
                    continue;
                }
                let (from, to) = if sign > 0 { (u, v) } else { (v, u) };
                push(
                    &mut adj[from],
                    (to, self.blocks[scope.items[from]].size[ax]),
                )?;
                indeg[to] += 1;
                has_edge = true;
            }
            if !has_edge {
                continue;
            }
            work.charge(n.checked_mul(2).ok_or(WorkError::ArithmeticOverflow)?)?;
            let mut dist = filled(n, None::<i64>)?;
            let mut queue = reserved(n)?;
            for (i, &deg) in indeg.iter().enumerate() {
                work.visit(1)?;
                if deg == 0 {
                    dist[i] = Some(0);
                    queue.push(i);
                }
            }
            let mut head = 0;
            while let Some(&u) = queue.get(head) {
                head += 1;
                work.visit(1)?;
                let du = dist[u].expect("queued node has distance");
                for &(v, w) in &adj[u] {
                    work.visit(1)?;
                    let cand = du.checked_add(w).ok_or(WorkError::ArithmeticOverflow)?;
                    dist[v] = Some(dist[v].map_or(cand, |cur| cur.max(cand)));
                    indeg[v] -= 1;
                    if indeg[v] == 0 {
                        queue.push(v);
                    }
                }
            }
            work.visit(n)?;
            for (i, &deg) in indeg.iter().enumerate() {
                if deg > 0 {
                    dist[i] = None;
                }
            }
            out[ax] = dist;
        }
        Ok(out)
    }

    fn follow(
        &mut self,
        (from, origin): (usize, usize),
        scope: &Scope,
        fold: Fold,
        dag_dist: &[Vec<Option<i64>>; 2],
        declared: &Declared,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        work.visit(1)?;
        let links = &scope.links;
        let link = links[origin];
        let a = usize::from(link.items[0] != from);
        let b = 1 - a;
        let to = link.items[b];
        if self.placed[to] {
            return Ok(());
        }
        let (sa, sb) = (link.sides[a], link.sides[b]);
        let ((source_axis, source_sign), (target_axis, target_sign)) = (normal(sa), normal(sb));
        let stacked = self.is_stacked(link, fold);
        let (axis, sign) = if stacked {
            (1, source_sign)
        } else if sa == sb {
            (1 - source_axis, 1)
        } else {
            (source_axis, source_sign)
        };
        let cross = 1 - axis;
        let here = self.blocks[from];
        let mut there = self.blocks[to];
        let facing = source_axis == target_axis && sa != sb;
        let dag_delta = if facing
            && let (Some(&Some(df)), Some(&Some(dt))) = (
                dag_dist[axis].get(self.local_id[from]),
                dag_dist[axis].get(self.local_id[to]),
            ) {
            let delta = dt.checked_sub(df).ok_or(WorkError::ArithmeticOverflow)?;
            let min_gap = if sign > 0 {
                here.size[axis]
            } else {
                there.size[axis]
            };
            (sign * delta >= min_gap).then_some(delta)
        } else {
            None
        };
        there.at[axis] = if let Some(delta) = dag_delta {
            here.at[axis]
                .checked_add(delta)
                .ok_or(WorkError::ArithmeticOverflow)?
        } else if sign > 0 {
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
        let blocked =
            |this: &mut Self, there: Block, axis: usize, sign: i64, work: &mut Work<'_>| {
                let local = this.local_id[to];
                if let Some(members) = declared.members(local) {
                    let mut distance = 0;
                    loop {
                        work.visit(1)?;
                        let mut at = there.at;
                        at[axis] += distance * sign;
                        let mut hit = None;
                        for &member in members {
                            work.visit(1)?;
                            let block = declared.block_at(member, local, at).checked()?;
                            if let Some(peer) = this.occupied.hit(block, &this.blocks, work)? {
                                hit = Some((block, this.blocks[peer]));
                                break;
                            }
                        }
                        let Some((block, peer)) = hit else {
                            return Ok(distance);
                        };
                        distance += if sign > 0 {
                            peer.end(axis) - block.at[axis]
                        } else {
                            block.end(axis) - peer.at[axis]
                        };
                    }
                } else {
                    this.occupied.stride(there, axis, sign, &this.blocks, work)
                }
            };
        if !stacked && facing && link.edge.is_some() {
            there.at[cross] =
                self.facing_alignment(to, (origin, there.at[cross]), cross, links, work)?;
            let pos = blocked(self, there, cross, 1, work)?;
            there.at[cross] += if pos == 0 {
                0
            } else {
                let neg = blocked(self, there, cross, -1, work)?;
                if pos <= neg { pos } else { -neg }
            };
        } else {
            there.at[axis] += sign * blocked(self, there, axis, sign, work)?;
        }
        self.put_declared(scope, declared, to, there, work)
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
        let (local_side, peer_side) = (from.sides[origin_local], from.sides[1 - origin_local]);
        let mut coords = Vec::new();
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
            let desired = self.blocks[peer].at[cross]
                + anchor(
                    link.ends[remote],
                    peer,
                    cross,
                    &self.blocks,
                    self.hierarchy,
                    work,
                )?
                - anchor(
                    link.ends[local],
                    item,
                    cross,
                    &self.blocks,
                    self.hierarchy,
                    work,
                )?;
            push(&mut coords, desired)?;
        }
        if coords.is_empty() {
            return Ok(preferred);
        }
        push(&mut coords, preferred)?;
        work.charge_sort(coords.len())?;
        coords.sort_unstable();
        Ok(coords[(coords.len() - 1) / 2])
    }

    fn put(&mut self, item: usize, block: Block, work: &mut Work<'_>) -> LayoutResult<()> {
        self.blocks[item] = block.checked()?;
        self.placed[item] = true;
        self.occupied.put(item, block, work)
    }

    fn put_declared(
        &mut self,
        scope: &Scope,
        declared: &Declared,
        item: usize,
        block: Block,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        let local = self.local_id[item];
        let Some(members) = declared.members(local) else {
            return self.put(item, block, work);
        };
        self.put(item, block, work)?;
        for &member in members {
            work.visit(1)?;
            if member != local {
                self.put(
                    scope.items[member],
                    declared.block_at(member, local, block.at),
                    work,
                )?;
            }
        }
        Ok(())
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
        dag_dist: &[Vec<Option<i64>>; 2],
        declared: &Declared,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        self.occupied = Occupied::default();
        self.put_declared(scope, declared, seed, self.blocks[seed], work)?;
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
                        let q = &mut pending[self.priority(link, fold) as usize];
                        q.try_reserve(1).map_err(|_| LayoutError::AllocationLimit)?;
                        q.push_back((item, index));
                    }
                }
                queued += 1;
            }
            let Some((item, link)) = pending.iter_mut().find_map(VecDeque::pop_front) else {
                return Ok(());
            };
            self.follow((item, link), scope, fold, dag_dist, declared, work)?;
        }
    }

    fn index_scope(&mut self, scope: &Scope, work: &mut Work<'_>) -> LayoutResult<()> {
        for (local, &item) in scope.items.iter().enumerate() {
            work.visit(1)?;
            self.local_id[item] = local;
        }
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
        Ok(())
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
        let declared = Declared::new(scope, self, work)?;
        let dag_dist = self.dag_distances(scope, fold, work)?;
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
            self.grow(scope, seed, fold, &dag_dist, &declared, work)?;
            self.center_fans(id, work)?;
            let (mut low, mut high) = ([0; 2], [0; 2]);
            for &item in &self.occupied.items {
                work.visit(1)?;
                let b = self.blocks[item];
                for a in 0..2 {
                    low[a] = low[a].min(b.at[a]);
                    high[a] = high[a].max(b.end(a));
                }
                order.push(item);
            }
            push(
                &mut parts,
                (
                    first,
                    Block {
                        at: low,
                        size: [high[0] - low[0], high[1] - low[1]],
                    },
                ),
            )?;
        }
        let (mut area, mut widest) = (0.0, 1);
        for &(_, part) in &parts {
            work.visit(1)?;
            area += part.size[0] as f64 * part.size[1] as f64;
            widest = widest.max(part.size[0]);
        }
        let target = (area * 1.5).sqrt().ceil() as i64;
        let limit = limit.map_or(target, |req| target.min(req)).max(widest);
        let (mut offset, mut shelf, mut width) = ([0, 0], 0, 0);
        for (index, &(first, part)) in parts.iter().enumerate() {
            work.visit(1)?;
            if offset[0] > 0 && offset[0] + part.size[0] > limit {
                offset = [0, offset[1] + shelf];
                shelf = 0;
            }
            let end = parts.get(index + 1).map_or(order.len(), |&(f, _)| f);
            for &item in &order[first..end] {
                work.visit(1)?;
                let mut b = self.blocks[item];
                for (a, at) in b.at.iter_mut().enumerate() {
                    *at += offset[a] - part.at[a];
                }
                self.blocks[item] = b.checked()?;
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
    leading: f64,
    trailing: f64,
    before: f64,
    after: f64,
    start: f64,
}

impl Track {
    fn size(self) -> f64 {
        self.leading + self.trailing
    }

    fn end(self) -> f64 {
        self.start + self.size()
    }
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
struct TrackGap {
    from: usize,
    minimum: f64,
    insets: [f64; 2],
}

fn size_on(size: Size, axis: usize) -> f64 {
    [size.width, size.height][axis]
}

fn column_limit(width: f64, column_width: f64, gap: f64) -> i64 {
    (((width + gap) / (column_width + gap)).floor() as i64).clamp(1, MAX_COORD)
}

fn track_neighbors(
    scope: &Scope,
    blocks: &[Block],
    axis: usize,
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
        blocks[a].at[axis].cmp(&blocks[b].at[axis]).then(a.cmp(&b))
    })?;
    let mut events = reserved(count.checked_mul(2).ok_or(WorkError::ArithmeticOverflow)?)?;
    for (index, &item) in items.iter().enumerate() {
        work.visit(1)?;
        let b = blocks[item];
        let cross = 1 - axis;
        events.extend([(b.at[cross], true, index), (b.end(cross), false, index)]);
    }
    work.charge_sort(events.len())?;
    events.sort_unstable();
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
            constrain(left, right)?;
        }
    }
    Ok(())
}

struct GridEnv<'a> {
    graph: &'a Graph,
    hierarchy: &'a Hierarchy,
    metrics: Metrics,
    options: &'a Options,
}

impl GridEnv<'_> {
    fn gap_on(&self, axis: usize) -> f64 {
        let requested = if axis == 0 {
            self.options.spacing.rank
        } else {
            self.options.spacing.node
        };
        requested.max(3.0 * self.metrics.separation)
    }

    fn group_width_minimum(&self, group: &GroupSpec, scope: &Scope) -> f64 {
        let header = group.title.map_or(0.0, |title| {
            let inset = self.metrics.title_inset();
            let lane = if scope.has_border_route {
                self.options
                    .spacing
                    .corner_clearance
                    .max(self.metrics.separation)
                    + self.metrics.separation
            } else {
                0.0
            };
            let side = inset.max(lane);
            title.width
                + side
                + if matches!(
                    group.title_position,
                    TitlePosition::TopCenter | TitlePosition::BottomCenter
                ) {
                    side
                } else {
                    inset
                }
        });
        group
            .min_size
            .width
            .max(scope.port_minimum.width)
            .max(header)
            .max(scope.caption.width + 2.0 * self.metrics.separation)
    }

    fn tracks(
        &self,
        axis: usize,
        compact: bool,
        captions: &[CaptionGap],
        blocks: &[Block],
        work: &mut Work<'_>,
    ) -> LayoutResult<Tracks> {
        let count = blocks.len();
        let endpoints = count.checked_mul(2).ok_or(WorkError::ArithmeticOverflow)?;
        work.charge(endpoints)?;
        let mut coords = reserved(endpoints)?;
        for &b in blocks {
            work.visit(1)?;
            let first = b.at[axis];
            let last = b.end(axis) - 1;
            if coords.last() != Some(&first) {
                coords.push(first);
            }
            if last != first {
                coords.push(last);
            }
        }
        work.visit(coords.len())?;
        if !coords.is_sorted() {
            work.charge_sort(coords.len())?;
            coords.sort_unstable();
            work.visit(coords.len())?;
            coords.dedup();
        }
        let mut tracks = filled(coords.len(), Track::default())?;
        let mut covered = reserved(count)?;
        for &b in blocks {
            let mut index = |at| {
                work.visit(coords.len().ilog2() as usize + 1)?;
                Ok::<_, LayoutError>(coords.binary_search(&at).expect("projected grid track"))
            };
            let first = index(b.at[axis])?;
            let last = if b.size[axis] == 1 {
                first
            } else {
                index(b.end(axis) - 1)?
            };
            covered.push([first, last]);
        }
        let node_extents = |node: &crate::NodeSpec| {
            let size = size_on(node.size, axis);
            let leading = if axis == 1 {
                node.anchor_y.unwrap_or(size / 2.0)
            } else {
                size / 2.0
            };
            [leading, size - leading]
        };
        for ([index, _], node) in covered.iter().copied().zip(&self.graph.nodes) {
            work.visit(1)?;
            let [leading, trailing] = node_extents(node);
            tracks[index].leading = tracks[index].leading.max(leading);
            tracks[index].trailing = tracks[index].trailing.max(trailing);
        }
        let gap = self.gap_on(axis);
        let mut base = reserved(tracks.len() + 1)?;
        base.push(0.0);
        for t in &tracks {
            work.visit(1)?;
            base.push(base.last().copied().unwrap_or_default() + t.size() + gap);
        }
        let mut insets = filled(self.graph.groups.len(), [0.0_f64; 2])?;
        let margin =
            self.metrics.margin() + self.hierarchy.scopes[self.hierarchy.root()].loop_reserve;
        let h = self.hierarchy;
        for &id in h.order[1..].iter().rev() {
            work.visit(1)?;
            let (group, scope) = (&self.graph.groups[id], &h.scopes[id]);
            let item = h.node_count + id;
            let [first, last] = covered[item];
            let p = architecture_group_padding(group, scope, self.metrics);
            let pad = if axis == 0 {
                [p.left, p.right]
            } else {
                [p.top, p.bottom]
            };
            let mut cur = [pad[0] + insets[id][0], pad[1] + insets[id][1]];
            if axis == 1 && !scope.caption_edges.is_empty() {
                let content = [base[first], base[last + 1] - gap];
                let frame_height = content[1] - content[0] + cur[0] + cur[1];
                let clearance = self.metrics.label_clearance();
                let mut title_band = [0.0; 2];
                let mut loop_stack = 0.0;
                let mut single_loop_overflow = false;
                let mut loop_count = 0;
                if let Some(title) = group.title {
                    title_band[usize::from(!is_top_title(group.title_position))] =
                        self.metrics.title_inset() + title.height;
                }
                for caption in &scope.caption_edges {
                    work.visit(1)?;
                    if caption.ends[0] == caption.ends[1] {
                        let half = caption.height / 2.0 + clearance;
                        if 2.0 * half > frame_height {
                            single_loop_overflow = true;
                        }
                        loop_count += 1;
                        loop_stack += caption.height + clearance;
                    }
                }
                let stack_loops =
                    single_loop_overflow || loop_stack > frame_height || loop_count > 1;
                for caption in &scope.caption_edges {
                    work.visit(1)?;
                    let half = caption.height / 2.0 + clearance;
                    if caption.ends[0] == caption.ends[1] && stack_loops {
                        // The detached seats for oversized or stacked loop captions share the bottom band.
                        continue;
                    }
                    // A horizontal run can seat its caption inline at the row baseline.
                    // Reserve the part outside the scope's content, clear of its heading.
                    for (end, (side, hint)) in caption.ends.into_iter().zip(caption.ports) {
                        if side.axis() != Axis::Horizontal {
                            continue;
                        }
                        let [row, last] = covered[end];
                        let y = if let Some(node) = self.graph.nodes.get(end) {
                            let baseline = base[row] + tracks[row].leading;
                            if let PortSideHint::FixedOffset { offset, .. } = hint {
                                let [leading, trailing] = node_extents(node);
                                baseline + (trailing - leading) / 2.0 + offset
                            } else {
                                baseline
                            }
                        } else {
                            let [above, below] = insets[end - h.node_count];
                            (base[row] - above).midpoint(base[last + 1] - gap + below)
                        };
                        cur[0] = cur[0].max(content[0] - y + half + title_band[0]);
                        cur[1] = cur[1].max(y - content[1] + half + title_band[1]);
                    }
                }
                if stack_loops && loop_stack > 0.0 {
                    cur[1] += loop_stack + margin;
                }
            }
            let min = if axis == 0 {
                self.group_width_minimum(group, scope)
            } else {
                group.min_size.height.max(scope.port_minimum.height)
            };
            cur[1] += (min - (base[last + 1] - base[first] - gap) - cur[0] - cur[1]).max(0.0);
            if !cur.into_iter().all(f64::is_finite) {
                return Err(PRECISION);
            }
            insets[id] = cur;
            tracks[first].before = tracks[first].before.max(cur[0]);
            tracks[last].after = tracks[last].after.max(cur[1]);
            let parent = h.parent[item];
            if parent != h.root() {
                let [pf, pl] = covered[h.node_count + parent];
                if compact {
                    insets[parent][0] = insets[parent][0].max(cur[0] - (base[first] - base[pf]));
                    insets[parent][1] =
                        insets[parent][1].max(cur[1] - (base[pl + 1] - base[last + 1]));
                } else {
                    if first == pf {
                        insets[parent][0] = insets[parent][0].max(cur[0]);
                    }
                    if last == pl {
                        insets[parent][1] = insets[parent][1].max(cur[1]);
                    }
                }
            }
        }
        let mut incoming = if compact || !captions.is_empty() {
            work.charge(tracks.len())?;
            filled(tracks.len(), Vec::<TrackGap>::new())?
        } else {
            Vec::new()
        };
        let inset = |item: usize, side: usize| {
            item.checked_sub(h.node_count)
                .map_or(0.0, |id| insets[id][side])
        };
        for req in captions {
            work.visit(1)?;
            let [near, far] = req.neighbors;
            let (end, start) = (covered[near][1], covered[far][0]);
            if end < start {
                let insets = [inset(near, 1), inset(far, 0)];
                push(
                    &mut incoming[start],
                    TrackGap {
                        from: end,
                        minimum: req.minimum + insets[0] + insets[1],
                        insets,
                    },
                )?;
            }
        }
        let group_gap = 3.0 * self.metrics.separation;
        if compact {
            let nodes = h.node_count;
            for scope in &h.scopes {
                work.visit(scope.items.len() + 1)?;
                if scope.items.len() < 2 || scope.items.iter().all(|&i| i < nodes) {
                    continue;
                }
                track_neighbors(
                    scope,
                    blocks,
                    axis,
                    |left, right| {
                        if left < nodes && right < nodes {
                            return Ok(());
                        }
                        let insets = [inset(left, 1), inset(right, 0)];
                        push(
                            &mut incoming[covered[right][0]],
                            TrackGap {
                                from: covered[left][1],
                                minimum: gap.max(group_gap + insets[0] + insets[1]),
                                insets,
                            },
                        )
                    },
                    work,
                )?;
            }
        }
        let mut cursor = margin;
        let mut gutters = reserved(tracks.len().saturating_add(1))?;
        gutters.push(margin / 2.0);
        for index in 0..tracks.len() {
            work.visit(1)?;
            let t = tracks[index];
            let previous = index.checked_sub(1).map(|i| tracks[i]);
            let mut start = previous.map_or(margin + t.before, |prev| {
                if compact {
                    cursor.max(margin + t.before)
                } else {
                    let pads = prev.after + t.before;
                    let clear = if pads > 0.0 { group_gap } else { 0.0 };
                    prev.end() + gap.max(pads + clear)
                }
            });
            if let Some(sources) = incoming.get(index) {
                work.visit(sources.len())?;
                for req in sources {
                    start = start.max(tracks[req.from].end() + req.minimum);
                }
                // Caption requests exceed a spacing minimum, and compact group neighbors
                // require group_gap > 0. Their insets can round that clearance away.
                work.visit(sources.len())?;
                for req in sources {
                    if start - req.insets[1] <= tracks[req.from].end() + req.insets[0] {
                        return Err(PRECISION);
                    }
                }
            }
            if let Some(prev) = previous {
                let (end, next) = if compact {
                    (prev.end(), start)
                } else {
                    (prev.end() + prev.after, start - t.before)
                };
                checked_gap(end, next, gap)?;
                gutters.push(end.midpoint(next));
            }
            tracks[index].start = start;
            cursor = tracks[index].end() + gap;
            if !cursor.is_finite() {
                return Err(PRECISION);
            }
        }
        if compact {
            let mut right = margin;
            for t in &tracks {
                work.visit(1)?;
                right = right.max(t.end() + t.after);
            }
            gutters.push(right + margin / 2.0);
        } else if let Some(last) = tracks.last() {
            gutters.push(last.end() + last.after + margin / 2.0);
        }
        let mut ranges = reserved(count)?;
        let mut extent = [f64::INFINITY, 0.0_f64];
        for (item, [first, last]) in covered.into_iter().enumerate() {
            work.visit(1)?;
            let (head, tail) = (tracks[first], tracks[last]);
            let (range, positive_span) = if let Some(node) = self.graph.nodes.get(item) {
                let baseline = head.start + head.leading;
                let [leading, trailing] = node_extents(node);
                (
                    [baseline - leading, baseline + trailing],
                    size_on(node.size, axis) > 0.0,
                )
            } else {
                let [before, after] = insets[item - h.node_count];
                ([head.start - before, tail.end() + after], true)
            };
            if !range.into_iter().all(f64::is_finite) || (positive_span && range[1] <= range[0]) {
                return Err(PRECISION);
            }
            extent = [extent[0].min(range[0]), extent[1].max(range[1])];
            ranges.push(range);
        }
        Ok(Tracks {
            ranges,
            gutters,
            span: extent[1] - extent[0],
        })
    }

    fn measure(
        &self,
        junctions: &[bool],
        fit: Option<FitRequest<'_>>,
        compact: bool,
        work: &mut Work<'_>,
    ) -> LayoutResult<PlacedGrid> {
        let h = self.hierarchy;
        let count = h.parent.len();
        work.charge(count.checked_mul(4).ok_or(WorkError::ArithmeticOverflow)?)?;
        let mut placement = Placement {
            hierarchy: h,
            junctions,
            blocks: filled(count, Block::CELL)?,
            placed: filled(count, false)?,
            incidence: filled(count, Incidence::default())?,
            local_id: filled(count, 0)?,
            occupied: Occupied::default(),
        };
        let mut folded_rows = if compact && !junctions.is_empty() {
            let count = fit.map_or(0, |fit| fit.scopes.len());
            work.charge(count)?;
            filled(count, false)?
        } else {
            Vec::new()
        };
        let mut group_column_widths = if fit.is_some() {
            work.charge(h.root())?;
            filled(h.root(), 0.0_f64)?
        } else {
            Vec::new()
        };
        let gap = self.gap_on(0);
        let mut reflowed = false;
        for &scope in h.order.iter().rev() {
            work.visit(1)?;
            let local = &h.scopes[scope];
            placement.index_scope(local, work)?;
            if reflowed {
                continue;
            }
            let measured_width = if fit.is_some() {
                self.local_column_width(local, &group_column_widths, work)?
            } else {
                0.0
            };
            let limit = fit
                .and_then(|fit| fit.width(scope, h.root()))
                .map(|width| column_limit(width, measured_width, gap));
            let fold = fit
                .and_then(|fit| fit.scopes[scope])
                .map_or(Fold::None, |f| f.fold);
            if let Some(folded) = folded_rows.get_mut(scope) {
                *folded = fold == Fold::Rows;
            }
            match placement.scope(scope, limit, fold, work) {
                Err(align::CONFLICT | align::NO_PACKING) if h.root() != 0 => {
                    let limits = fit
                        .map(|fit| self.reflow_limits(fit, work))
                        .transpose()?
                        .unwrap_or_default();
                    placement.blocks = align::reflow(h, &limits, work)?;
                    work.visit(folded_rows.len())?;
                    folded_rows.fill(false);
                    reflowed = true;
                    continue;
                }
                result => result?,
            }
            if let Some(column_width) = group_column_widths.get_mut(scope) {
                let span = placement.blocks[h.node_count + scope].size[0];
                *column_width = self.group_column_width(scope, span, measured_width);
            }
        }
        let [col_captions, row_captions] = placement.caption_gaps(self, compact, work)?;
        let mut blocks = placement.blocks;
        let mut node_ranks = Vec::new();
        if self.options.capture_node_ranks {
            node_ranks = reserved(self.graph.nodes.len())?;
            let axis = usize::from(self.graph.direction.axis() == Axis::Vertical);
            for b in &blocks[..self.graph.nodes.len()] {
                work.visit(1)?;
                node_ranks.push(b.at[axis] as u32);
            }
        }
        for &id in &h.order {
            let origin = if id == h.root() {
                [0; 2]
            } else {
                blocks[h.node_count + id].at
            };
            for &item in &h.scopes[id].items {
                work.visit(1)?;
                for (at, orig) in blocks[item].at.iter_mut().zip(origin) {
                    *at += orig;
                }
                blocks[item].checked()?;
            }
        }
        for scope in &h.scopes {
            work.visit(1)?;
            for link in scope.links.iter().take_while(|link| link.edge.is_none()) {
                work.visit(1)?;
                let axis = normal(link.sides[0]).0;
                let [a, b] = link.ends.map(|end| blocks[end].at);
                if a[1 - axis] != b[1 - axis] || a[axis] >= b[axis] {
                    return Err(align::CONFLICT);
                }
            }
        }
        let xs = self.tracks(0, compact, &col_captions, &blocks, work)?;
        Ok(PlacedGrid {
            blocks,
            node_ranks,
            xs,
            row_captions,
            folded_rows,
            compact,
        })
    }

    fn local_column_width(
        &self,
        scope: &Scope,
        group_widths: &[f64],
        work: &mut Work<'_>,
    ) -> LayoutResult<f64> {
        let mut widest = 0.0_f64;
        for &item in &scope.items {
            work.visit(1)?;
            widest = widest.max(self.item_column_width(item, group_widths));
        }
        Ok(widest)
    }

    fn item_column_width(&self, item: usize, group_widths: &[f64]) -> f64 {
        self.graph.nodes.get(item).map_or_else(
            || group_widths[item - self.hierarchy.node_count],
            |node| node.size.width,
        )
    }

    fn group_column_width(&self, scope: usize, span: i64, content: f64) -> f64 {
        let span = span as f64;
        let group = &self.graph.groups[scope];
        let local = &self.hierarchy.scopes[scope];
        let pad = architecture_group_padding(group, local, self.metrics);
        let padded = content + pad.left / span + pad.right / span;
        let minimum =
            self.group_width_minimum(group, local) / span - self.gap_on(0) * (1.0 - 1.0 / span);
        padded.max(minimum)
    }

    fn reflow_limits(
        &self,
        fit: FitRequest<'_>,
        work: &mut Work<'_>,
    ) -> LayoutResult<Vec<Option<i64>>> {
        let h = self.hierarchy;
        work.charge(
            h.root()
                .checked_add(h.scopes.len())
                .ok_or(WorkError::ArithmeticOverflow)?,
        )?;
        let mut group_widths = filled(h.root(), 0.0)?;
        let mut limits = filled(h.scopes.len(), None)?;
        let gap = self.gap_on(0);
        for &scope in h.order.iter().rev() {
            work.visit(1)?;
            let local = &h.scopes[scope];
            let width = if scope == h.root() {
                // Root peers can occupy different rows. A wide sibling cannot set
                // the pitch for every column of the aligned child scopes. Measure
                // the actual width after reflowing the peers.
                work.visit(local.items.len())?;
                local
                    .items
                    .iter()
                    .map(|&item| self.item_column_width(item, &group_widths))
                    .reduce(f64::min)
                    .unwrap_or_default()
            } else {
                self.local_column_width(local, &group_widths, work)?
            };
            if let Some(budget) = fit.width(scope, h.root()) {
                limits[scope] = Some(column_limit(budget, width, gap));
            }
            if scope != h.root() {
                // Independent placement can fail before measuring a sibling. Use the
                // corresponding span from the last complete placement in that case.
                let span = fit.basis[h.node_count + scope].size[0];
                group_widths[scope] = self.group_column_width(scope, span, width);
            }
        }
        Ok(limits)
    }

    fn fit_scopes(
        &self,
        xs: &Tracks,
        max_width: f64,
        fold: Fold,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Vec<Option<ScopeFit>>>> {
        if xs.span <= max_width {
            return Ok(None);
        }
        let h = self.hierarchy;
        let count = h.scopes.len();
        work.charge(count.checked_mul(2).ok_or(WorkError::ArithmeticOverflow)?)?;
        let mut available = filled(count, max_width)?;
        let mut fits = filled(count, None)?;
        let mut has_fit = false;
        for &id in &h.order {
            work.visit(1)?;
            let scope = &h.scopes[id];
            let (mut left, mut right) = (f64::INFINITY, f64::NEG_INFINITY);
            for &item in &scope.items {
                work.visit(1)?;
                let [start, end] = xs.ranges[item];
                left = left.min(start);
                right = right.max(end);
                if item >= h.node_count {
                    let child = item - h.node_count;
                    let pad = architecture_group_padding(
                        &self.graph.groups[child],
                        &h.scopes[child],
                        self.metrics,
                    );
                    available[child] = available[id] - pad.left - pad.right;
                }
            }
            if right - left > available[id] {
                work.visit(scope.links.len())?;
                if fold == Fold::Rows
                    || scope
                        .links
                        .iter()
                        .any(|l| fold.axis(*l, h.node_count) == Some(Axis::Horizontal))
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
}

pub(super) struct PlacedGrid {
    blocks: Vec<Block>,
    node_ranks: Vec<u32>,
    xs: Tracks,
    row_captions: Vec<CaptionGap>,
    pub(super) folded_rows: Vec<bool>,
    compact: bool,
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

#[derive(Clone, Copy)]
struct FitRequest<'a> {
    scopes: &'a [Option<ScopeFit>],
    root_width: f64,
    basis: &'a [Block],
}

impl FitRequest<'_> {
    fn width(self, scope: usize, root: usize) -> Option<f64> {
        self.scopes[scope]
            .map(|fit| fit.width)
            .or_else(|| (scope == root).then_some(self.root_width))
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn fit(
    graph: &Graph,
    hierarchy: &Hierarchy,
    junction_ids: &[NodeId],
    metrics: Metrics,
    options: &Options,
    allow_folds: bool,
    painted_width: Option<&dyn Fn(&LayoutGeometry) -> f64>,
    draw: impl Fn(&mut PlacedGrid, &mut Work<'_>) -> LayoutResult<GroupPortLayout>,
    work: &mut Work<'_>,
) -> LayoutResult<GroupPortLayout> {
    let env = GridEnv {
        graph,
        hierarchy,
        metrics,
        options,
    };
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
                compact: false,
            },
            work,
        );
    }
    let mut original = match env.measure(&junctions, None, false, work) {
        Err(align::CONFLICT) => {
            return Err(LayoutError::InvalidInput(
                "conflicting Architecture grid alignments",
            ));
        }
        result => result?,
    };
    let WidthPolicy::FitWidth(crate::FitWidthOptions { max_width, .. }) = options.width_policy
    else {
        return draw(&mut original, work);
    };
    let try_draw = |placed: &mut PlacedGrid,
                    work: &mut Work<'_>|
     -> LayoutResult<Result<GroupPortLayout, LayoutError>> {
        match draw(placed, work) {
            Ok(drawing) => Ok(Ok(drawing)),
            Err(error @ LayoutError::Unroutable(_)) => {
                work.finish()?;
                Ok(Err(error))
            }
            Err(error) => Err(error),
        }
    };
    let measure_width = |drawing: &GroupPortLayout, work: &mut Work<'_>| -> LayoutResult<f64> {
        let geometry = &drawing.geometry;
        let raw = geometry.bounds.width;
        let outsets = &graph.fit_width_node_outsets;
        let width = if outsets.is_empty() {
            raw
        } else {
            work.charge(outsets.len())?;
            crate::geom::width_with_node_outsets(raw, &geometry.nodes, outsets)
        };
        if !width.is_finite() {
            return Err(PRECISION);
        }
        let Some(painted_width) = painted_width else {
            return Ok(width);
        };
        let mut units = geometry
            .nodes
            .len()
            .checked_add(geometry.groups.len())
            .and_then(|n| n.checked_add(geometry.edges.len()))
            .ok_or(WorkError::ArithmeticOverflow)?;
        for edge in &geometry.edges {
            work.visit(1)?;
            units = units
                .checked_add(edge.points.len())
                .ok_or(WorkError::ArithmeticOverflow)?;
        }
        work.charge(units)?;
        let painted = painted_width(geometry);
        work.check()?;
        if !painted.is_finite() || painted < raw {
            return Err(PRECISION);
        }
        Ok(width.max(painted))
    };
    let (mut content_limit, mut best_width) = (max_width, f64::INFINITY);
    let original_result = if original.xs.span <= max_width {
        let result = try_draw(&mut original, work)?;
        if let Ok(drawing) = &result {
            let width = measure_width(drawing, work)?;
            if width <= max_width {
                return Ok(result.expect("checked ok"));
            }
            best_width = width;
            content_limit -= (best_width - original.xs.span).max(0.0);
        }
        Some(result)
    } else {
        None
    };
    let mut best = None;
    let compact_basis = match env.measure(&junctions, None, true, work) {
        Ok(mut compact) => {
            if compact.xs.span < best_width
                && let Ok(drawing) = try_draw(&mut compact, work)?
            {
                let width = measure_width(&drawing, work)?;
                if width <= max_width {
                    return Ok(drawing);
                }
                if width < best_width {
                    best_width = width;
                    content_limit = max_width - (width - compact.xs.span).max(0.0);
                    best = Some(drawing);
                }
            }
            Some(compact)
        }
        Err(LayoutError::Unroutable(_)) => None,
        Err(error) => return Err(error),
    };
    let mut prev_rows_fits: Option<Vec<Option<ScopeFit>>> = None;
    let mut rows_basis: Option<PlacedGrid> = None;
    for (fold, compact) in [(Fold::Groups, false), (Fold::Rows, true)]
        .into_iter()
        .take(if allow_folds { 2 } else { 0 })
    {
        let basis = compact_basis.as_ref().unwrap_or(&original);
        let Some(available) = env.fit_scopes(&basis.xs, content_limit, fold, work)? else {
            continue;
        };
        let fit = FitRequest {
            scopes: &available,
            root_width: content_limit,
            basis: &basis.blocks,
        };
        let mut candidate = match env.measure(&junctions, Some(fit), compact, work) {
            Ok(cand) if cand.xs.span < best_width => cand,
            Ok(cand) => {
                if compact {
                    prev_rows_fits = Some(available);
                    rows_basis = Some(cand);
                }
                continue;
            }
            Err(LayoutError::Unroutable(_)) => continue,
            Err(error) => return Err(error),
        };
        if compact {
            prev_rows_fits = Some(available);
        }
        if let Ok(drawing) = try_draw(&mut candidate, work)? {
            let width = measure_width(&drawing, work)?;
            if width <= max_width {
                return Ok(drawing);
            }
            let limit = max_width - (width - candidate.xs.span).max(0.0);
            content_limit = content_limit.min(limit);
            if width < best_width {
                best_width = width;
                best = Some(drawing);
            }
        }
        if compact {
            rows_basis = Some(candidate);
        }
    }
    // Compact fan caption gaps and tightened content_limit after routed overhang can push
    // a scope past `available[id]` in `rows_basis` even when it fit in `original.xs`.
    // Merge monotonically so already-folded scopes stay folded while newly overflowing
    // caption-bearing scopes fold as well.
    const MAX_FOLD_RETRIES: usize = 3;
    for _ in 0..MAX_FOLD_RETRIES {
        let Some(basis) = rows_basis.take() else {
            break;
        };
        let Some(mut available) = env.fit_scopes(&basis.xs, content_limit, Fold::Rows, work)?
        else {
            break;
        };
        let mut added = prev_rows_fits.is_none();
        if let Some(prev) = &prev_rows_fits {
            for (slot, &old) in available.iter_mut().zip(prev) {
                work.visit(1)?;
                match (*slot, old) {
                    (None, Some(old_fit)) => *slot = Some(old_fit),
                    (Some(new_fit), Some(old_fit)) => {
                        let tighter = old_fit.width.min(new_fit.width);
                        if tighter < old_fit.width {
                            added = true;
                        }
                        *slot = Some(ScopeFit {
                            width: tighter,
                            fold: Fold::Rows,
                        });
                    }
                    (Some(_), None) => added = true,
                    (None, None) => {}
                }
            }
        }
        if !added {
            break;
        }
        let fit = FitRequest {
            scopes: &available,
            root_width: content_limit,
            basis: &basis.blocks,
        };
        let mut candidate = match env.measure(&junctions, Some(fit), true, work) {
            Ok(candidate) => candidate,
            Err(LayoutError::Unroutable(_)) => break,
            Err(error) => return Err(error),
        };
        if candidate.xs.span < best_width
            && let Ok(drawing) = try_draw(&mut candidate, work)?
        {
            let width = measure_width(&drawing, work)?;
            if width <= max_width {
                return Ok(drawing);
            }
            let limit = max_width - (width - candidate.xs.span).max(0.0);
            content_limit = content_limit.min(limit);
            if width < best_width {
                best_width = width;
                best = Some(drawing);
            }
        }
        prev_rows_fits = Some(available);
        rows_basis = Some(candidate);
    }
    match (best, original_result) {
        (Some(drawing), None) if original.xs.span < best_width => {
            match try_draw(&mut original, work)? {
                Ok(orig) if measure_width(&orig, work)? <= best_width => Ok(orig),
                _ => Ok(drawing),
            }
        }
        (Some(drawing), _) => Ok(drawing),
        (None, Some(result)) => result,
        (None, None) => {
            let drawing = draw(&mut original, work)?;
            measure_width(&drawing, work)?;
            Ok(drawing)
        }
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
    let env = GridEnv {
        graph,
        hierarchy,
        metrics,
        options,
    };
    let mut drawing = LayoutOutput {
        geometry: crate::LayoutGeometry {
            direction: graph.direction,
            node_ranks: std::mem::take(&mut placed.node_ranks),
            ..Default::default()
        },
        ..Default::default()
    };
    if placed.blocks.is_empty() {
        return Ok((drawing, Default::default()));
    }
    let ys = env.tracks(
        1,
        placed.compact,
        &placed.row_captions,
        &placed.blocks,
        work,
    )?;
    drawing.nodes = reserved(graph.nodes.len())?;
    drawing.groups = reserved(graph.groups.len())?;
    let margin = metrics.margin() + hierarchy.scopes[hierarchy.root()].loop_reserve;
    for (item, ([x, right], [y, bottom])) in
        placed.xs.ranges.iter().copied().zip(ys.ranges).enumerate()
    {
        work.visit(1)?;
        let rect = checked_rect(Rect {
            x,
            y,
            width: right - x,
            height: bottom - y,
        })?;
        drawing.bounds.width = drawing.bounds.width.max(right);
        drawing.bounds.height = drawing.bounds.height.max(bottom);
        if item < hierarchy.node_count {
            drawing.nodes.push(rect);
        } else {
            let id = item - hierarchy.node_count;
            let group = &graph.groups[id];
            drawing.groups.push(GroupGeometry {
                parent: group.parent,
                effective_padding: architecture_group_padding(
                    group,
                    &hierarchy.scopes[id],
                    metrics,
                ),
                rect,
                title_center: group_title_center(group, rect, metrics.title_inset(), true),
                title_struck: false,
                effective_direction: group.direction.unwrap_or(graph.direction),
            });
        }
    }
    drawing.bounds.width += margin;
    drawing.bounds.height += margin;
    if !validate::measured(drawing.bounds) {
        return Err(PRECISION);
    }
    Ok((
        drawing,
        [std::mem::take(&mut placed.xs.gutters), ys.gutters],
    ))
}
