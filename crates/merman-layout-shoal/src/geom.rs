mod bvh;

pub use bvh::{BoundsIndex, Bvh, BvhEntry};

use crate::work::{LayoutResult, Work, filled};
use crate::{MarkerMetrics, Point, Rect, Side, Size, WorkError};

/// Measure the union of the layout extent and the candidate's individual node paint extents.
pub fn width_with_node_outsets(width: f64, nodes: &[Rect], outsets: &[[f64; 2]]) -> f64 {
    let mut left = 0.0_f64;
    let mut right = width;
    for (rect, &[before, after]) in nodes.iter().zip(outsets) {
        left = left.min(rect.x - before);
        right = right.max(rect.x + rect.width + after);
    }
    right - left
}

/// Deterministic open-addressed set for canonical `(a, b)` edge pairs with `a < b`.
pub(crate) struct PairSet {
    slots: Vec<u64>,
    len: usize,
}

impl PairSet {
    pub(crate) fn new() -> Self {
        Self {
            slots: Vec::new(),
            len: 0,
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.len
    }

    #[inline]
    fn encode((a, b): (u32, u32)) -> u64 {
        debug_assert!(a < b);
        (u64::from(a) << 32) | u64::from(b)
    }

    #[inline]
    fn hash(mut key: u64) -> usize {
        key ^= key >> 30;
        key = key.wrapping_mul(0xbf58_476d_1ce4_e5b9);
        key ^= key >> 27;
        key = key.wrapping_mul(0x94d0_49bb_1331_11eb);
        (key ^ (key >> 31)) as usize
    }

    #[inline]
    fn find_slot(slots: &[u64], key: u64, work: &mut Work<'_>) -> LayoutResult<usize> {
        let mask = slots.len() - 1;
        let mut index = Self::hash(key) & mask;
        let mut probes = 0;
        loop {
            let slot = slots[index];
            probes += 1;
            if slot == 0 || slot == key {
                work.visit(probes)?;
                return Ok(index);
            }
            if probes == 8 {
                work.visit(probes)?;
                probes = 0;
            }
            index = (index + 1) & mask;
        }
    }

    pub(crate) fn insert(&mut self, pair: (u32, u32), work: &mut Work<'_>) -> LayoutResult<bool> {
        let key = Self::encode(pair);
        let cap = self.slots.len();
        if cap != 0 {
            let index = Self::find_slot(&self.slots, key, work)?;
            if self.slots[index] == key {
                return Ok(false);
            }
            // 68.75% of power-of-two capacity.
            if self.len < (cap >> 1) + (cap >> 3) + (cap >> 4) {
                self.slots[index] = key;
                self.len += 1;
                return Ok(true);
            }
        }
        let new_cap = if cap == 0 {
            64
        } else {
            cap.checked_mul(2).ok_or(WorkError::ArithmeticOverflow)?
        };
        work.charge(new_cap)?;
        let mut next = filled(new_cap, 0_u64)?;
        for &old in &self.slots {
            work.visit(1)?;
            if old != 0 {
                let idx = Self::find_slot(&next, old, work)?;
                next[idx] = old;
            }
        }
        self.slots = next;
        let index = Self::find_slot(&self.slots, key, work)?;
        self.slots[index] = key;
        self.len += 1;
        Ok(true)
    }

    #[cfg(test)]
    pub(crate) fn contains(&self, pair: (u32, u32), work: &mut Work<'_>) -> LayoutResult<bool> {
        if self.slots.is_empty() {
            return Ok(false);
        }
        let key = Self::encode(pair);
        Ok(self.slots[Self::find_slot(&self.slots, key, work)?] == key)
    }

    #[cfg(test)]
    pub(crate) fn to_btree_set(&self) -> std::collections::BTreeSet<(u32, u32)> {
        self.slots
            .iter()
            .copied()
            .filter(|&k| k != 0)
            .map(|k| ((k >> 32) as u32, k as u32))
            .collect()
    }
}

/// Compares finite ray directions in counterclockwise order using only IEEE arithmetic.
/// The negative horizontal axis closes the interval and a zero ray points right.
pub fn compare_rays(a: Point, b: Point) -> std::cmp::Ordering {
    use std::cmp::Ordering;

    let normalize = |ray: Point| {
        let scale = ray.x.abs().max(ray.y.abs());
        if scale == 0.0 {
            Point { x: 1.0, y: 0.0 }
        } else {
            Point {
                x: ray.x / scale,
                y: ray.y / scale,
            }
        }
    };
    let after_zero = |ray: Point| ray.y > 0.0 || (ray.y == 0.0 && ray.x < 0.0);
    after_zero(a).cmp(&after_zero(b)).then_with(|| {
        let [a, b] = [a, b].map(normalize);
        let cross = a.x * b.y - a.y * b.x;
        if cross > 0.0 {
            Ordering::Less
        } else if cross < 0.0 {
            Ordering::Greater
        } else {
            Ordering::Equal
        }
    })
}

/// Axis-aligned bounds stored as pairs of endpoints in drawing coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bounds {
    pub x: [f64; 2],
    pub y: [f64; 2],
}

impl Bounds {
    pub(crate) fn of(rect: Rect) -> Self {
        Self {
            x: [rect.x, rect.x + rect.width],
            y: [rect.y, rect.y + rect.height],
        }
    }

    pub(crate) fn centered(at: Point, size: Size) -> Self {
        Self::from_half_extents(at, size.width * 0.5, size.height * 0.5)
    }

    pub(crate) fn from_half_extents(at: Point, w: f64, h: f64) -> Self {
        Self {
            x: [at.x - w, at.x + w],
            y: [at.y - h, at.y + h],
        }
    }

    pub(crate) fn between(a: Point, b: Point) -> Self {
        Self {
            x: [a.x, b.x],
            y: [a.y, b.y],
        }
        .ordered()
    }

    pub(crate) fn ordered(self) -> Self {
        let order = |[a, b]: [f64; 2]| [a.min(b), a.max(b)];
        Self {
            x: order(self.x),
            y: order(self.y),
        }
    }

    pub(crate) fn marker(at: Point, side: Side, marker: MarkerMetrics) -> Self {
        let Point { x, y } = at;
        let half = marker.width * 0.5;
        let length = marker.length;
        let (x, y) = match side {
            Side::Top => ([x - half, x + half], [y - length, y]),
            Side::Bottom => ([x - half, x + half], [y, y + length]),
            Side::Left => ([x - length, x], [y - half, y + half]),
            Side::Right => ([x, x + length], [y - half, y + half]),
        };
        Self { x, y }
    }

    pub(crate) fn marker_footprint(at: Point, side: Side, marker: MarkerMetrics) -> Option<Self> {
        (marker.length > 0.0 && marker.width > 0.0).then(|| Self::marker(at, side, marker))
    }

    pub(crate) fn finite(self) -> bool {
        self.x.into_iter().chain(self.y).all(f64::is_finite)
    }

    pub(crate) fn has_area(self) -> bool {
        self.x[0] < self.x[1] && self.y[0] < self.y[1]
    }

    pub(crate) fn union(self, other: Self) -> Self {
        Self {
            x: [self.x[0].min(other.x[0]), self.x[1].max(other.x[1])],
            y: [self.y[0].min(other.y[0]), self.y[1].max(other.y[1])],
        }
    }

    pub(crate) fn include(&mut self, point: Point) {
        *self = self.union(Self {
            x: [point.x; 2],
            y: [point.y; 2],
        });
    }

    /// Intersection of closed bounds, including contact at the boundary.
    pub(crate) fn overlaps(self, other: Self) -> bool {
        self.x[0] <= other.x[1]
            && other.x[0] <= self.x[1]
            && self.y[0] <= other.y[1]
            && other.y[0] <= self.y[1]
    }

    /// Strict endpoint comparisons on both axes. A degenerate bound inside another can overlap it.
    pub(crate) fn overlaps_strictly(self, other: Self) -> bool {
        self.x[0] < other.x[1]
            && other.x[0] < self.x[1]
            && self.y[0] < other.y[1]
            && other.y[0] < self.y[1]
    }

    pub(crate) fn encloses(self, other: Self) -> bool {
        self.x[0] <= other.x[0]
            && other.x[1] <= self.x[1]
            && self.y[0] <= other.y[0]
            && other.y[1] <= self.y[1]
    }

    /// Tests whether the segment `from..=to` intersects these bounds.
    /// When `strict` is true, requires a positive-length interior overlap (open box).
    /// When `strict` is false, boundary contact and degenerate points count as intersections.
    pub(crate) fn intersects_segment(self, from: Point, to: Point, strict: bool) -> bool {
        let seg = Self::between(from, to);
        if strict {
            if !self.overlaps_strictly(seg) {
                return false;
            }
        } else if !self.overlaps(seg) {
            return false;
        }
        if from.x == to.x || from.y == to.y {
            return true;
        }
        let slab = |range: [f64; 2], a: f64, b: f64| {
            let [t0, t1] = range.map(|limit| (limit - a) / (b - a));
            [t0.min(t1), t0.max(t1)]
        };
        let [x0, x1] = slab(self.x, from.x, to.x);
        let [y0, y1] = slab(self.y, from.y, to.y);
        let lo = x0.max(y0).max(0.0);
        let hi = x1.min(y1).min(1.0);
        if strict { lo < hi } else { lo <= hi }
    }
}
