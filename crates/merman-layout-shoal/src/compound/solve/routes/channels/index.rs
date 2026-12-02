use super::*;

/// A parent's current shaft and corner bounds, with fixed slots for the guarded jogs
/// that can replace existing routes. Refit touches each affected branch once per batch.
pub(super) struct LegIndex {
    nodes: Vec<Node>,
    leaves: Vec<usize>,
    ends: Vec<usize>,
    previous_bounds: Vec<(usize, Option<Bounds>)>,
}

struct Node {
    bounds: Option<Bounds>,
    end: usize,
    parent: Option<usize>,
    dirty: bool,
}

struct Entry {
    bounds: Bounds,
    slot: usize,
    active: bool,
}

// At most six knots survive jog_knots, including the two endpoints.
const JOG_SHAFTS: usize = 5;

impl LegIndex {
    pub(super) fn new(
        legs: &[EdgeGeometry],
        transitions: &[Transition],
        work: &mut Work<'_>,
    ) -> LayoutResult<Self> {
        work.charge(legs.len())?;
        let mut ends = filled(legs.len(), 0)?;
        for t in transitions {
            work.visit(1)?;
            ends[t.wire] = JOG_SHAFTS;
        }
        let mut slots = 0usize;
        for (leg, end) in legs.iter().zip(&mut ends) {
            work.visit(1)?;
            slots = slots
                .checked_add(leg.points.len().saturating_sub(1).max(*end))
                .ok_or(WorkError::ArithmeticOverflow)?;
            *end = slots;
        }
        work.charge(slots)?;
        let mut entries = reserved(slots)?;
        for (leg, &end) in legs.iter().zip(&ends) {
            work.visit(1)?;
            let points = &leg.points;
            let used = points.len().saturating_sub(1);
            for i in 0..end - entries.len() {
                work.visit(1)?;
                // Empty slots start near the old route for partitioning, and do not
                // contribute to any query bounds until they acquire a shaft.
                entries.push(Entry {
                    bounds: shaft_hull(points, i.min(used - 1)),
                    slot: entries.len(),
                    active: i < used,
                });
            }
        }

        let capacity = slots
            .checked_add(slots.saturating_sub(1))
            .ok_or(WorkError::ArithmeticOverflow)?;
        let mut index = Self {
            nodes: reserved(capacity)?,
            leaves: filled(slots, 0)?,
            ends,
            previous_bounds: Vec::new(),
        };
        if slots != 0 {
            index.build(&mut entries, None, work)?;
        }
        Ok(index)
    }

    fn build(
        &mut self,
        entries: &mut [Entry],
        parent: Option<usize>,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        work.visit(1)?;
        let at = self.nodes.len();
        self.nodes.push(Node {
            bounds: None,
            end: at + 1,
            parent,
            dirty: false,
        });
        if let [entry] = entries {
            self.leaves[entry.slot] = at;
            self.nodes[at].bounds = entry.active.then_some(entry.bounds);
            return Ok(());
        }

        let axis = split_axis(entries, work)?;
        let half = entries.len() / 2;
        work.visit(entries.len())?;
        entries.select_nth_unstable_by(half, |a, b| {
            center(a.bounds, axis)
                .total_cmp(&center(b.bounds, axis))
                .then(a.slot.cmp(&b.slot))
        });
        if entries.len() >= 512 {
            work.check()?;
        }
        let (left, right) = entries.split_at_mut(half);
        self.build(left, Some(at), work)?;
        self.build(right, Some(at), work)?;
        self.nodes[at].end = self.nodes.len();
        self.nodes[at].bounds = self.branch_bounds(at);
        Ok(())
    }

    fn branch_bounds(&self, at: usize) -> Option<Bounds> {
        let left = &self.nodes[at + 1];
        let right = &self.nodes[left.end];
        match (left.bounds, right.bounds) {
            (Some(a), Some(b)) => Some(a.union(b)),
            (a, b) => a.or(b),
        }
    }

    pub(super) fn any_overlap(
        &self,
        area: Bounds,
        envelope: Bounds,
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        let mut at = 0;
        while let Some(node) = self.nodes.get(at) {
            work.visit(1)?;
            if !node
                .bounds
                .is_some_and(|b| area.overlaps(b) && envelope.overlaps(b))
            {
                at = node.end;
                continue;
            }
            if node.end == at + 1 {
                return Ok(true);
            }
            at += 1;
        }
        Ok(false)
    }

    pub(super) fn mask_bundle(
        &mut self,
        wires: impl IntoIterator<Item = usize>,
        work: &mut Work<'_>,
    ) -> LayoutResult<BundleUpdate<'_>> {
        debug_assert!(self.previous_bounds.is_empty());
        let mut update = BundleUpdate { index: self };
        for wire in wires {
            update.replace(wire, &[], work)?;
        }
        update.refit(0, work)?;
        Ok(update)
    }
}

/// Restore every changed bound on rejection, including when a charge or allocation fails.
pub(super) struct BundleUpdate<'a> {
    index: &'a mut LegIndex,
}

impl BundleUpdate<'_> {
    pub(super) fn index(&self) -> &LegIndex {
        debug_assert!(self.index.nodes.first().is_none_or(|node| !node.dirty));
        self.index
    }

    fn set_bounds(&mut self, at: usize, bounds: Option<Bounds>) -> LayoutResult<bool> {
        let node = &mut self.index.nodes[at];
        if node.bounds == bounds {
            return Ok(false);
        }
        push(&mut self.index.previous_bounds, (at, node.bounds))?;
        node.bounds = bounds;
        Ok(true)
    }

    pub(super) fn replace(
        &mut self,
        wire: usize,
        points: &[RoutePoint],
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        let ends = &self.index.ends;
        let start = wire.checked_sub(1).map_or(0, |i| ends[i]);
        let slots = start..ends[wire];
        let used = points.len().saturating_sub(1);
        debug_assert!(used <= slots.len());
        for (i, slot) in slots.enumerate() {
            work.visit(1)?;
            let leaf = self.index.leaves[slot];
            let bounds = (i < used).then(|| shaft_hull(points, i));
            if !self.set_bounds(leaf, bounds)? {
                continue;
            }
            let mut visited = 0;
            let mut parent = self.index.nodes[leaf].parent;
            while let Some(at) = parent {
                visited += 1;
                let branch = &mut self.index.nodes[at];
                if branch.dirty {
                    break;
                }
                branch.dirty = true;
                parent = branch.parent;
            }
            // Finish marking the path before admitting work so rollback can always
            // find every dirty branch from the root.
            work.visit(visited)?;
        }
        Ok(())
    }

    fn refit(&mut self, at: usize, work: &mut Work<'_>) -> LayoutResult<()> {
        if self.index.nodes.get(at).is_none_or(|node| !node.dirty) {
            return Ok(());
        }
        work.visit(1)?;
        let left = at + 1;
        let right = self.index.nodes[left].end;
        self.refit(left, work)?;
        self.refit(right, work)?;
        self.set_bounds(at, self.index.branch_bounds(at))?;
        self.index.nodes[at].dirty = false;
        Ok(())
    }

    pub(super) fn commit(mut self, work: &mut Work<'_>) -> LayoutResult<()> {
        self.refit(0, work)?;
        // Admit pending refit work while the old bounds can still be restored.
        work.charge(0)?;
        self.index.previous_bounds.clear();
        Ok(())
    }
}

impl Drop for BundleUpdate<'_> {
    fn drop(&mut self) {
        fn clear_dirty(nodes: &mut [Node], at: usize) {
            if nodes.get(at).is_some_and(|node| node.dirty) {
                nodes[at].dirty = false;
                let left = at + 1;
                let right = nodes[left].end;
                clear_dirty(nodes, left);
                clear_dirty(nodes, right);
            }
        }
        clear_dirty(&mut self.index.nodes, 0);
        while let Some((at, bounds)) = self.index.previous_bounds.pop() {
            self.index.nodes[at].bounds = bounds;
        }
    }
}

fn shaft_hull(points: &[RoutePoint], i: usize) -> Bounds {
    let (a, b) = (point(points[i]), point(points[i + 1]));
    let mut hull = Bounds::between(a, b);
    if let Some(&next) = points.get(i + 2) {
        let c = point(next);
        if (a.x == b.x && b.y == c.y) || (a.y == b.y && b.x == c.x) {
            hull.include(c);
        }
    }
    hull
}

fn center(bounds: Bounds, axis: usize) -> f64 {
    let [lo, hi] = if axis == 0 { bounds.x } else { bounds.y };
    lo.midpoint(hi)
}

fn split_axis(entries: &[Entry], work: &mut Work<'_>) -> LayoutResult<usize> {
    let mut extent = entries[0].bounds;
    let mut x = [center(extent, 0); 2];
    let mut y = [center(extent, 1); 2];
    for entry in &entries[1..] {
        work.visit(1)?;
        extent = extent.union(entry.bounds);
        let cx = center(entry.bounds, 0);
        let cy = center(entry.bounds, 1);
        x = [x[0].min(cx), x[1].max(cx)];
        y = [y[0].min(cy), y[1].max(cy)];
    }
    // Long parallel shafts can share an entire axis. Compare the relative spread
    // of their centers so their length does not hide separation across the rails.
    let spread = |centers: [f64; 2], extent: [f64; 2]| {
        let width = |[lo, hi]: [f64; 2]| hi * 0.5 - lo * 0.5;
        let width_of_extent = width(extent);
        if width_of_extent > 0.0 {
            width(centers) / width_of_extent
        } else {
            0.0
        }
    };
    Ok(usize::from(spread(y, extent.y) > spread(x, extent.x)))
}
