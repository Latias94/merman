use super::{
    AsciiGraph, GraphDirection, GraphGroupKind, GraphGroupTopology, GridCoord, RawBounds,
    group_member_indices, layout_work_allocation_failed, member_grid_bounds, node_bounds,
    raw_bounds_intersects,
};
use crate::error::Result;
use crate::graph::layout::charge_sort_work;
use crate::resource::ResourceContext;

struct GroupEnvelope {
    index: usize,
    members: Vec<usize>,
    bounds: RawBounds,
}

pub(super) fn separate_external_nodes_from_groups(
    graph: &AsciiGraph,
    placements: &mut [GridCoord],
    topology: &GraphGroupTopology<'_>,
    resources: &mut ResourceContext,
) -> Result<()> {
    if graph.groups.is_empty() || placements.is_empty() {
        return Ok(());
    }

    let mut groups = Vec::new();
    for (index, group) in graph.groups.iter().enumerate() {
        resources.charge_layout_work(1)?;
        if group.kind != GraphGroupKind::Container {
            continue;
        }
        let members = group_member_indices(topology, index, resources)?;
        if let Some(bounds) = separator_bounds(&members, placements, resources)? {
            if members.len() == placements.len() {
                continue;
            }
            groups
                .try_reserve(1)
                .map_err(|_| layout_work_allocation_failed())?;
            groups.push(GroupEnvelope {
                index,
                members,
                bounds,
            });
        }
    }
    if groups.is_empty() || !has_external_collisions(&groups, placements, resources)? {
        return Ok(());
    }

    let max_passes = resources.checked_work_mul(graph.groups.len(), placements.len())?;
    let transpose = graph.direction.canonical() == GraphDirection::TopDown;
    let mut nodes = NodeRangeIndex::new(placements, transpose, resources)?;
    let mut candidates = Vec::new();
    for _ in 0..max_passes {
        let mut changed = false;
        for group in &groups {
            resources.checkpoint()?;
            let Some(bounds) = separator_bounds(&group.members, placements, resources)? else {
                continue;
            };
            let group_bounds = orient_bounds(bounds, transpose);
            candidates.clear();
            nodes.visit_overlaps(group_bounds, resources, |index, _| {
                if group.members.binary_search(&index).is_err() {
                    candidates
                        .try_reserve(1)
                        .map_err(|_| layout_work_allocation_failed())?;
                    candidates.push(index);
                }
                Ok(())
            })?;
            if candidates.is_empty() {
                continue;
            }
            charge_sort_work(candidates.len(), resources)?;
            candidates.sort_unstable();
            let ancestors =
                topology.groups_containing_endpoint(&graph.groups[group.index].id, resources)?;
            for &index in &candidates {
                resources.checkpoint()?;
                if !raw_bounds_intersects(bounds, node_bounds(placements[index], resources)?) {
                    continue;
                }
                let mut candidate = topology.direct_node_group_index(&graph.nodes[index].id);
                let mut external_group = None;
                for _ in 0..graph.groups.len() {
                    resources.checkpoint()?;
                    resources.charge_layout_work(1)?;
                    let Some(ancestor) = candidate else { break };
                    if ancestor == group.index || ancestors.contains(&ancestor) {
                        break;
                    }
                    external_group = Some(ancestor);
                    candidate = topology.parent_group_index(ancestor);
                }
                let block = external_group
                    .map(|group| group_member_indices(topology, group, resources))
                    .transpose()?;
                let block = block.as_deref().unwrap_or(std::slice::from_ref(&index));
                let delta =
                    external_block_shift(block, group_bounds, placements, &nodes, resources)?;
                if delta == 0 {
                    continue;
                }
                changed = true;
                // Shifted nodes clear the fixed group bounds, so the remaining candidates can
                // only become stale. Their original index order is still the scan order.
                for &member in block {
                    resources.checkpoint()?;
                    let coord = &mut placements[member];
                    let cross = if transpose {
                        &mut coord.x
                    } else {
                        &mut coord.y
                    };
                    let next = resources.checked_grid_add(*cross, delta)?;
                    nodes.move_cross(member, *cross, next, resources)?;
                    *cross = next;
                }
            }
        }
        if !changed {
            break;
        }
    }
    Ok(())
}

fn separator_bounds(
    members: &[usize],
    placements: &[GridCoord],
    resources: &ResourceContext,
) -> Result<Option<RawBounds>> {
    resources.charge_layout_work(members.len())?;
    let Some(bounds) = member_grid_bounds(members, placements, resources)? else {
        return Ok(None);
    };
    // Axis projection needs a separator band outside both member envelopes.
    Ok(Some(RawBounds {
        x: bounds.x.saturating_sub(1),
        y: bounds.y.saturating_sub(1),
        right: bounds
            .right
            .checked_add(1)
            .ok_or_else(|| resources.grid_overflow())?,
        bottom: bounds
            .bottom
            .checked_add(1)
            .ok_or_else(|| resources.grid_overflow())?,
    }))
}

/// Count the points in each rectangle with two prefix queries on an x sweep. Every group
/// member is inside its own rectangle, so any excess proves an external collision.
fn has_external_collisions(
    groups: &[GroupEnvelope],
    placements: &[GridCoord],
    resources: &ResourceContext,
) -> Result<bool> {
    resources.charge_layout_work(placements.len())?;
    let mut points = Vec::new();
    let mut cross = Vec::new();
    points
        .try_reserve_exact(placements.len())
        .map_err(|_| layout_work_allocation_failed())?;
    cross
        .try_reserve_exact(placements.len())
        .map_err(|_| layout_work_allocation_failed())?;
    for &placement in placements {
        resources.checkpoint()?;
        let bounds = node_bounds(placement, resources)?;
        points.push((bounds.x, bounds.y));
        cross.push(bounds.y);
    }
    charge_sort_work(points.len(), resources)?;
    points.sort_unstable();
    resources.checkpoint()?;
    charge_sort_work(cross.len(), resources)?;
    cross.sort_unstable();
    cross.dedup();

    let mut events = Vec::new();
    let event_count = resources.checked_work_mul(groups.len(), 2)?;
    events
        .try_reserve_exact(event_count)
        .map_err(|_| layout_work_allocation_failed())?;
    for (slot, group) in groups.iter().enumerate() {
        resources.checkpoint()?;
        events.push((group.bounds.x.saturating_sub(3), slot, false));
        events.push((group.bounds.right, slot, true));
    }
    charge_sort_work(events.len(), resources)?;
    events.sort_unstable();
    let mut starts = zero_slots(groups.len())?;
    let mut counts = zero_slots(resources.checked_work_add(cross.len(), 1)?)?;
    let mut points = points.into_iter().peekable();
    for (x, slot, end) in events {
        resources.checkpoint()?;
        charge_sort_work(2, resources)?;
        let bounds = groups[slot].bounds;
        while let Some((_, y)) = points.next_if(|&(point_x, _)| point_x <= x) {
            resources.checkpoint()?;
            let mut rank = cross.partition_point(|&value| value < y) + 1;
            while rank < counts.len() {
                resources.charge_layout_work(1)?;
                counts[rank] += 1;
                rank += rank & rank.wrapping_neg();
            }
        }
        let low = cross.partition_point(|&y| y < bounds.y.saturating_sub(2));
        let high = cross.partition_point(|&y| y <= bounds.bottom);
        let count =
            prefix_count(&counts, high, resources)? - prefix_count(&counts, low, resources)?;
        if end {
            if count - starts[slot] > groups[slot].members.len() {
                return Ok(true);
            }
        } else {
            starts[slot] = count;
        }
    }
    Ok(false)
}

fn zero_slots(len: usize) -> Result<Vec<usize>> {
    let mut slots = Vec::new();
    slots
        .try_reserve_exact(len)
        .map_err(|_| layout_work_allocation_failed())?;
    slots.resize(len, 0);
    Ok(slots)
}

fn prefix_count(counts: &[usize], mut rank: usize, resources: &ResourceContext) -> Result<usize> {
    let mut total = 0;
    while rank != 0 {
        resources.charge_layout_work(1)?;
        total += counts[rank];
        rank &= rank - 1;
    }
    Ok(total)
}

fn orient_bounds(bounds: RawBounds, transpose: bool) -> RawBounds {
    if transpose {
        RawBounds {
            x: bounds.y,
            right: bounds.bottom,
            y: bounds.x,
            bottom: bounds.right,
        }
    } else {
        bounds
    }
}

/// Range tree over the immutable root axis. Only cross coordinates change after insertion.
struct NodeRangeIndex {
    transpose: bool,
    roots: Vec<isize>,
    leaves: Vec<usize>,
    leaf_base: usize,
    /// Each node's arena entries run from its root-axis leaf to the range-tree root.
    entry_stride: usize,
    bucket_roots: Vec<u32>,
    arena: CrossArena,
}

const NONE: u32 = u32::MAX;
/// Even an AVL tree with all representable arena entries has height below 64.
const AVL_STACK_SIZE: usize = 64;

#[derive(Clone, Copy)]
struct AvlNode {
    key: (isize, usize),
    left: u32,
    right: u32,
    height: u8,
}

impl AvlNode {
    fn new(key: (isize, usize)) -> Self {
        Self {
            key,
            left: NONE,
            right: NONE,
            height: 1,
        }
    }

    fn child(&self, right: bool) -> u32 {
        if right { self.right } else { self.left }
    }
}

/// Each bucket has its own tree, and moving a key preserves its arena entry ID.
struct CrossArena {
    nodes: Vec<AvlNode>,
}

impl CrossArena {
    fn build_balanced(&mut self, sorted: &[u32], resources: &ResourceContext) -> Result<u32> {
        if sorted.is_empty() {
            return Ok(NONE);
        }
        let mut pending = [&[][..]; AVL_STACK_SIZE];
        pending[0] = sorted;
        let mut depth = 1;
        while depth != 0 {
            resources.checkpoint()?;
            depth -= 1;
            let subtree = pending[depth];
            let middle = subtree.len() / 2;
            let (left, rest) = subtree.split_at(middle);
            let right = &rest[1..];
            let node = &mut self.nodes[rest[0] as usize];
            node.left = left.get(left.len() / 2).copied().unwrap_or(NONE);
            node.right = right.get(right.len() / 2).copied().unwrap_or(NONE);
            node.height = (subtree.len().ilog2() + 1) as u8;
            for child in [right, left] {
                if !child.is_empty() {
                    pending[depth] = child;
                    depth += 1;
                }
            }
        }
        Ok(sorted[sorted.len() / 2])
    }

    fn height(&self, entry: u32) -> u8 {
        if entry == NONE {
            0
        } else {
            self.nodes[entry as usize].height
        }
    }

    fn set_child(&mut self, entry: u32, right: bool, child: u32) {
        let node = &mut self.nodes[entry as usize];
        if right {
            node.right = child;
        } else {
            node.left = child;
        }
    }

    fn refresh_height(&mut self, entry: u32) {
        let node = self.nodes[entry as usize];
        self.nodes[entry as usize].height = 1 + self.height(node.left).max(self.height(node.right));
    }

    fn rotate(&mut self, entry: u32, pivot_is_right: bool) -> u32 {
        let pivot = self.nodes[entry as usize].child(pivot_is_right);
        let inner = self.nodes[pivot as usize].child(!pivot_is_right);
        self.set_child(entry, pivot_is_right, inner);
        self.set_child(pivot, !pivot_is_right, entry);
        self.refresh_height(entry);
        self.refresh_height(pivot);
        pivot
    }

    fn rebalance(&mut self, entry: u32) -> u32 {
        let node = self.nodes[entry as usize];
        let left_height = self.height(node.left);
        let right_height = self.height(node.right);
        if left_height.abs_diff(right_height) <= 1 {
            self.nodes[entry as usize].height = 1 + left_height.max(right_height);
            return entry;
        }

        let heavy_right = right_height > left_height;
        let child = node.child(heavy_right);
        let heavy = self.nodes[child as usize];
        if self.height(heavy.child(!heavy_right)) > self.height(heavy.child(heavy_right)) {
            let child_root = self.rotate(child, !heavy_right);
            self.set_child(entry, heavy_right, child_root);
        }
        self.rotate(entry, heavy_right)
    }

    fn rebalance_path(&mut self, path: &[(u32, bool)], mut subtree: u32) -> u32 {
        for &(parent, right) in path.iter().rev() {
            self.set_child(parent, right, subtree);
            subtree = self.rebalance(parent);
        }
        subtree
    }

    fn insert(&mut self, mut root: u32, entry: u32) -> u32 {
        let key = self.nodes[entry as usize].key;
        let mut path = [(NONE, false); AVL_STACK_SIZE];
        let mut depth = 0;
        while root != NONE {
            let node = self.nodes[root as usize];
            let right = key > node.key;
            path[depth] = (root, right);
            depth += 1;
            root = node.child(right);
        }
        self.rebalance_path(&path[..depth], entry)
    }

    fn remove(&mut self, mut root: u32, entry: u32) -> u32 {
        let node = self.nodes[entry as usize];
        let mut path = [(NONE, false); AVL_STACK_SIZE];
        let mut depth = 0;
        while root != entry {
            let parent = self.nodes[root as usize];
            let right = node.key > parent.key;
            path[depth] = (root, right);
            depth += 1;
            root = parent.child(right);
        }

        let replacement = if node.left == NONE {
            node.right
        } else if node.right == NONE {
            node.left
        } else {
            let mut successor = node.right;
            let mut end = depth;
            while self.nodes[successor as usize].left != NONE {
                path[end] = (successor, false);
                end += 1;
                successor = self.nodes[successor as usize].left;
            }
            let successor_right = self.nodes[successor as usize].right;
            let right = self.rebalance_path(&path[depth..end], successor_right);
            self.set_child(successor, false, node.left);
            self.set_child(successor, true, right);
            self.rebalance(successor)
        };
        self.rebalance_path(&path[..depth], replacement)
    }

    fn visit_range(
        &self,
        mut root: u32,
        low: (isize, usize),
        high: (isize, usize),
        resources: &ResourceContext,
        visit: &mut impl FnMut(usize, isize) -> Result<()>,
    ) -> Result<()> {
        let mut path = [NONE; AVL_STACK_SIZE];
        let mut depth = 0;
        loop {
            while root != NONE {
                resources.charge_layout_work(1)?;
                let node = self.nodes[root as usize];
                if node.key >= low {
                    path[depth] = root;
                    depth += 1;
                    root = node.left;
                } else {
                    root = node.right;
                }
            }
            if depth == 0 {
                return Ok(());
            }
            depth -= 1;
            let node = self.nodes[path[depth] as usize];
            let (cross, index) = node.key;
            if node.key > high {
                return Ok(());
            }
            visit(index, cross)?;
            root = node.right;
        }
    }
}

impl NodeRangeIndex {
    fn new(placements: &[GridCoord], transpose: bool, resources: &ResourceContext) -> Result<Self> {
        let mut roots = Vec::new();
        let mut leaves = Vec::new();
        roots
            .try_reserve_exact(placements.len())
            .map_err(|_| layout_work_allocation_failed())?;
        leaves
            .try_reserve_exact(placements.len())
            .map_err(|_| layout_work_allocation_failed())?;
        for &placement in placements {
            resources.checkpoint()?;
            roots.push(orient_bounds(node_bounds(placement, resources)?, transpose).x);
        }
        charge_sort_work(roots.len(), resources)?;
        roots.sort_unstable();
        roots.dedup();
        let leaf_base = roots
            .len()
            .checked_next_power_of_two()
            .ok_or_else(|| resources.work_overflow())?;
        let slots = resources.checked_work_mul(leaf_base, 2)?;
        let entry_stride = leaf_base.trailing_zeros() as usize + 1;
        let entry_count = resources.checked_work_mul(placements.len(), entry_stride)?;
        if entry_count > NONE as usize {
            return Err(resources.work_overflow());
        }
        resources.charge_layout_work(slots)?;
        resources.charge_layout_work_product(entry_count, 5)?;
        let mut bucket_roots = Vec::new();
        bucket_roots
            .try_reserve_exact(slots)
            .map_err(|_| layout_work_allocation_failed())?;
        bucket_roots.resize(slots, NONE);
        let mut bucket_offsets = zero_slots(resources.checked_work_add(slots, 1)?)?;
        let mut arena = CrossArena { nodes: Vec::new() };
        arena
            .nodes
            .try_reserve_exact(entry_count)
            .map_err(|_| layout_work_allocation_failed())?;
        let mut order = Vec::new();
        order
            .try_reserve_exact(placements.len())
            .map_err(|_| layout_work_allocation_failed())?;
        for (index, &placement) in placements.iter().enumerate() {
            resources.checkpoint()?;
            let bounds = orient_bounds(node_bounds(placement, resources)?, transpose);
            let leaf = leaf_base + roots.partition_point(|&root| root < bounds.x);
            leaves.push(leaf);
            bucket_offsets[leaf] += 1;
            arena.nodes.extend(std::iter::repeat_n(
                AvlNode::new((bounds.y, index)),
                entry_stride,
            ));
            order.push(index);
        }
        for slot in (1..leaf_base).rev() {
            resources.checkpoint()?;
            bucket_offsets[slot] = bucket_offsets[slot * 2] + bucket_offsets[slot * 2 + 1];
        }
        let mut end = 0;
        for offset in &mut bucket_offsets[..slots] {
            resources.checkpoint()?;
            end += *offset;
            *offset = end;
        }
        debug_assert_eq!(end, entry_count);
        bucket_offsets[slots] = end;
        charge_sort_work(order.len(), resources)?;
        order.sort_unstable_by_key(|&index| arena.nodes[index * entry_stride].key);
        resources.checkpoint()?;
        let mut sorted_entries = Vec::new();
        sorted_entries
            .try_reserve_exact(entry_count)
            .map_err(|_| layout_work_allocation_failed())?;
        sorted_entries.resize(entry_count, NONE);
        for index in order.into_iter().rev() {
            resources.checkpoint()?;
            let mut slot = leaves[index];
            for entry in index * entry_stride..(index + 1) * entry_stride {
                bucket_offsets[slot] -= 1;
                sorted_entries[bucket_offsets[slot]] = entry as u32;
                slot /= 2;
            }
        }
        for (slot, offsets) in bucket_offsets.windows(2).enumerate() {
            resources.checkpoint()?;
            bucket_roots[slot] =
                arena.build_balanced(&sorted_entries[offsets[0]..offsets[1]], resources)?;
        }
        Ok(Self {
            transpose,
            roots,
            leaves,
            leaf_base,
            entry_stride,
            bucket_roots,
            arena,
        })
    }

    /// Precharge both AVL paths in every bucket so a budget or cancellation error leaves
    /// the index consistent. Removing an entry cannot increase a bucket's height.
    fn move_cross(
        &mut self,
        index: usize,
        old: usize,
        new: usize,
        resources: &ResourceContext,
    ) -> Result<()> {
        let old = isize::try_from(old).map_err(|_| resources.grid_overflow())?;
        let new = isize::try_from(new).map_err(|_| resources.grid_overflow())?;
        let mut slot = self.leaves[index];
        while slot != 0 {
            resources
                .charge_layout_work(2 * usize::from(self.arena.height(self.bucket_roots[slot])))?;
            slot /= 2;
        }
        slot = self.leaves[index];
        for entry in index * self.entry_stride..(index + 1) * self.entry_stride {
            debug_assert_eq!(self.arena.nodes[entry].key, (old, index));
            let root = self.arena.remove(self.bucket_roots[slot], entry as u32);
            self.arena.nodes[entry] = AvlNode::new((new, index));
            self.bucket_roots[slot] = self.arena.insert(root, entry as u32);
            slot /= 2;
        }
        Ok(())
    }

    fn visit_overlaps(
        &self,
        bounds: RawBounds,
        resources: &ResourceContext,
        mut visit: impl FnMut(usize, isize) -> Result<()>,
    ) -> Result<()> {
        let mut left = self.leaf_base
            + self
                .roots
                .partition_point(|&root| root < bounds.x.saturating_sub(2));
        let mut right = self.leaf_base + self.roots.partition_point(|&root| root <= bounds.right);
        let low = (bounds.y.saturating_sub(2), 0);
        let high = (bounds.bottom, usize::MAX);
        let mut visit_slot = |slot: usize| -> Result<()> {
            self.arena
                .visit_range(self.bucket_roots[slot], low, high, resources, &mut visit)
        };
        while left < right {
            resources.charge_layout_work(1)?;
            if left % 2 == 1 {
                visit_slot(left)?;
                left += 1;
            }
            if right % 2 == 1 {
                right -= 1;
                visit_slot(right)?;
            }
            left /= 2;
            right /= 2;
        }
        Ok(())
    }
}

fn external_block_shift(
    block: &[usize],
    group_bounds: RawBounds,
    placements: &[GridCoord],
    nodes: &NodeRangeIndex,
    resources: &ResourceContext,
) -> Result<usize> {
    resources.charge_layout_work(block.len())?;
    let Some(bounds) = member_grid_bounds(block, placements, resources)? else {
        return Ok(0);
    };
    let mut bounds = orient_bounds(bounds, nodes.transpose);
    let mut delta = 0usize;
    loop {
        resources.checkpoint()?;
        resources.charge_layout_work(1)?;
        let mut through =
            raw_bounds_intersects(bounds, group_bounds).then_some(group_bounds.bottom);
        nodes.visit_overlaps(bounds, resources, |index, cross| {
            if block.binary_search(&index).is_err() {
                let bottom = cross
                    .checked_add(2)
                    .ok_or_else(|| resources.grid_overflow())?;
                through = Some(through.map_or(bottom, |end| end.max(bottom)));
            }
            Ok(())
        })?;
        let Some(through) = through else {
            return Ok(delta);
        };
        // Every legacy +4 position through this edge is blocked by an obstacle already
        // overlapping the current envelope. Land on the first lattice point past it.
        let distance = through.abs_diff(bounds.y);
        let jump = resources.checked_grid_mul(distance / 4 + 1, 4)?;
        let jump_signed = isize::try_from(jump).map_err(|_| resources.grid_overflow())?;
        bounds.y = bounds
            .y
            .checked_add(jump_signed)
            .ok_or_else(|| resources.grid_overflow())?;
        bounds.bottom = bounds
            .bottom
            .checked_add(jump_signed)
            .ok_or_else(|| resources.grid_overflow())?;
        delta = resources.checked_grid_add(delta, jump)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::model::GraphGroupStyle;
    use crate::resource::{AsciiResourceLimitId, AsciiResourcePolicy};
    use merman_model::resources::ResourceProfile;

    #[test]
    fn large_sibling_block_moves_within_interactive_work_budget() {
        const SIBLING_SIZE: usize = 2_000;
        const WORK_CEILING: usize = 600_000;
        let mut graph = AsciiGraph::new(GraphDirection::LeftRight);
        graph.add_node("fixed", "Fixed");
        graph.add_group_with_style(
            "fixed_group",
            "Fixed group",
            None,
            vec!["fixed".into()],
            GraphGroupStyle::default(),
        );
        let mut placements = vec![GridCoord { x: 0, y: 0 }];
        let mut siblings = Vec::new();
        for index in 0..SIBLING_SIZE {
            let id = format!("sibling{index}");
            graph.add_node(&id, &id);
            siblings.push(id);
            placements.push(GridCoord { x: 4 * index, y: 3 });
        }
        graph.add_group_with_style(
            "siblings",
            "Siblings",
            None,
            siblings,
            GraphGroupStyle::default(),
        );

        let policy = AsciiResourcePolicy::for_profile(ResourceProfile::Interactive);
        let mut resources = ResourceContext::new(policy);
        let topology = GraphGroupTopology::try_new(&graph, &mut resources).unwrap();
        let before = resources.layout_work_used();
        separate_external_nodes_from_groups(&graph, &mut placements, &topology, &mut resources)
            .unwrap();
        assert_eq!(placements[0], GridCoord { x: 0, y: 0 });
        for (index, &placement) in placements[1..].iter().enumerate() {
            assert_eq!(placement, GridCoord { x: 4 * index, y: 7 });
        }
        let work = resources.layout_work_used() - before;
        assert!(
            work <= WORK_CEILING,
            "external separation used {work} work units"
        );
        eprintln!("External separation used {work} work units");
    }

    #[test]
    fn wrapping_group_skips_the_collision_index_with_an_exact_budget() {
        let mut graph = AsciiGraph::new(GraphDirection::TopDown);
        graph.add_node("a", "A");
        graph.add_node("b", "B");
        graph.add_group_with_style(
            "group",
            "Group",
            None,
            vec!["a".into(), "b".into()],
            GraphGroupStyle::default(),
        );
        let mut resources = ResourceContext::new(AsciiResourcePolicy::unbounded());
        let topology = GraphGroupTopology::try_new(&graph, &mut resources).unwrap();
        let original = [GridCoord { x: 4, y: 4 }, GridCoord { x: 8, y: 8 }];
        let mut admission = ResourceContext::new(AsciiResourcePolicy::unbounded());
        admission.charge_layout_work(1).unwrap();
        let members = group_member_indices(&topology, 0, &mut admission).unwrap();
        separator_bounds(&members, &original, &admission).unwrap();
        let budget = admission.layout_work_used();
        let policy = AsciiResourcePolicy::unbounded()
            .with_limit(AsciiResourceLimitId::MaxLayoutWorkUnits, budget)
            .unwrap();
        let mut limited = ResourceContext::new(policy);
        let mut placements = original;
        separate_external_nodes_from_groups(&graph, &mut placements, &topology, &mut limited)
            .unwrap();
        assert_eq!(placements, original);
        assert_eq!(limited.layout_work_used(), budget);
    }

    #[test]
    fn range_index_moves_one_node_across_cross_ties_without_growing_the_arena() {
        let resources = ResourceContext::new(AsciiResourcePolicy::unbounded());
        let placements = [(0, 0), (4, 4), (4, 4), (8, 4)].map(|(x, y)| GridCoord { x, y });
        let mut index = NodeRangeIndex::new(&placements, false, &resources).unwrap();
        let arena_capacity = index.arena.nodes.capacity();
        let arena_len = index.arena.nodes.len();
        let root_capacity = index.bucket_roots.capacity();
        let bounds = RawBounds {
            x: 2,
            y: 4,
            right: 6,
            bottom: 4,
        };
        let query = |index: &NodeRangeIndex| {
            let mut found = Vec::new();
            index
                .visit_overlaps(bounds, &resources, |node, cross| {
                    found.push((node, cross));
                    Ok(())
                })
                .unwrap();
            found
        };
        assert_eq!(query(&index), [(1, 4), (2, 4)]);
        let tight_policy = AsciiResourcePolicy::unbounded()
            .with_limit(AsciiResourceLimitId::MaxLayoutWorkUnits, 4)
            .unwrap();
        let tight_resources = ResourceContext::new(tight_policy);
        assert!(matches!(index.move_cross(1, 4, 8, &tight_resources),
            Err(crate::AsciiError::ResourceLimitExceeded(details))
            if details.limit == AsciiResourceLimitId::MaxLayoutWorkUnits));
        assert_eq!(query(&index), [(1, 4), (2, 4)]);
        index.move_cross(1, 4, 8, &resources).unwrap();
        assert_eq!(query(&index), [(2, 4)]);
        index.move_cross(1, 8, 2, &resources).unwrap();
        assert_eq!(query(&index), [(1, 2), (2, 4)]);
        assert_eq!(index.arena.nodes.capacity(), arena_capacity);
        assert_eq!(index.arena.nodes.len(), arena_len);
        assert_eq!(index.bucket_roots.capacity(), root_capacity);
    }

    #[test]
    fn range_index_stays_balanced_and_ordered_after_repeated_moves() {
        const NODE_COUNT: usize = 127;
        let resources = ResourceContext::new(AsciiResourcePolicy::unbounded());
        let mut placements: Vec<_> = (0..NODE_COUNT)
            .map(|index| GridCoord {
                x: 4 * (index % 3),
                y: index % 11,
            })
            .collect();
        let mut index = NodeRangeIndex::new(&placements, false, &resources).unwrap();

        for step in 0..4 * NODE_COUNT {
            let member = step * 31 % NODE_COUNT;
            let new_cross = step * 13 % 43;
            index
                .move_cross(member, placements[member].y, new_cross, &resources)
                .unwrap();
            placements[member].y = new_cross;

            for node in &index.arena.nodes {
                let left = index.arena.height(node.left);
                let right = index.arena.height(node.right);
                assert!(left.abs_diff(right) <= 1);
                assert_eq!(node.height, 1 + left.max(right));
            }
            let low = (5, 7);
            let high = (29, 51);
            let mut expected: Vec<_> = placements
                .iter()
                .enumerate()
                .map(|(member, coord)| (coord.y as isize, member))
                .filter(|key| (low..=high).contains(key))
                .collect();
            expected.sort_unstable();
            let mut actual = Vec::new();
            index
                .arena
                .visit_range(
                    index.bucket_roots[1],
                    low,
                    high,
                    &resources,
                    &mut |member, cross| {
                        actual.push((cross, member));
                        Ok(())
                    },
                )
                .unwrap();
            assert_eq!(actual, expected);
        }
    }
}
