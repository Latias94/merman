use super::*;

/// A parent's current shaft and corner bounds, with fixed slots for the guarded jogs
/// that can replace existing routes. Refitting a slot updates its whole path to the root.
pub(super) struct LegIndex {
    nodes: Vec<Node>,
    leaves: Vec<usize>,
    ends: Vec<usize>,
}

struct Node {
    bounds: Option<Bounds>,
    end: usize,
    parent: Option<usize>,
    wire: Option<usize>,
}

struct Entry {
    bounds: Bounds,
    slot: usize,
    wire: usize,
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
        for (wire, (leg, &end)) in legs.iter().zip(&ends).enumerate() {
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
                    wire,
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
            wire: None,
        });
        if let [entry] = entries {
            self.leaves[entry.slot] = at;
            self.nodes[at].bounds = entry.active.then_some(entry.bounds);
            self.nodes[at].wire = Some(entry.wire);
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
        work: &mut Work<'_>,
        mut hit: impl FnMut(usize, Bounds, &mut Work<'_>) -> LayoutResult<bool>,
    ) -> LayoutResult<bool> {
        let mut at = 0;
        while let Some(node) = self.nodes.get(at) {
            work.visit(1)?;
            let Some(bounds) = node.bounds.filter(|b| area.overlaps(*b)) else {
                at = node.end;
                continue;
            };
            if let Some(wire) = node.wire
                && hit(wire, bounds, work)?
            {
                return Ok(true);
            }
            at += 1;
        }
        Ok(false)
    }

    pub(super) fn replace(
        &mut self,
        wire: usize,
        points: &[RoutePoint],
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        let start = wire.checked_sub(1).map_or(0, |i| self.ends[i]);
        let slots = &self.leaves[start..self.ends[wire]];
        let used = points.len().saturating_sub(1);
        debug_assert!(used <= slots.len());
        for (i, &leaf) in slots.iter().enumerate() {
            work.visit(1)?;
            let bounds = (i < used).then(|| shaft_hull(points, i));
            if self.nodes[leaf].bounds == bounds {
                continue;
            }
            self.nodes[leaf].bounds = bounds;
            let mut parent = self.nodes[leaf].parent;
            while let Some(at) = parent {
                work.visit(1)?;
                let bounds = self.branch_bounds(at);
                if self.nodes[at].bounds == bounds {
                    break;
                }
                self.nodes[at].bounds = bounds;
                parent = self.nodes[at].parent;
            }
        }
        Ok(())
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
