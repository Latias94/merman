mod bvh;
mod crossings;

pub use bvh::{BoundsIndex, Bvh, BvhEntry};
#[cfg(any(test, feature = "orthogonal-refinement"))]
pub(crate) use crossings::CrossingLeg;
#[cfg(feature = "compound")]
pub(crate) use crossings::CrossingSegment;
pub(crate) use crossings::{count_crossing_pairs, push_crossing_segment};

use crate::{LayoutError, MarkerMetrics, Point, Rect, Side, Size};
use std::cmp::Ordering;

/// Measure the union of the layout extent and the candidate's individual node paint extents.
pub fn width_with_node_outsets(width: f64, nodes: &[Rect], outsets: &[[f64; 2]]) -> f64 {
    let [left, right] = include_node_outsets([0.0, width], nodes, outsets);
    right - left
}

pub(crate) fn include_node_outsets(
    [mut left, mut right]: [f64; 2],
    nodes: &[Rect],
    outsets: &[[f64; 2]],
) -> [f64; 2] {
    for (rect, &[before, after]) in nodes.iter().zip(outsets) {
        left = left.min(rect.x - before);
        right = right.max(rect.x + rect.width + after);
    }
    [left, right]
}

/// A group marker can face into its frame when the route approaches from inside.
#[cfg(any(feature = "compound", feature = "card-grid"))]
pub(crate) fn group_lead_side(side: Side, port: Point, neighbor: Point) -> Side {
    match side {
        Side::Top if neighbor.y > port.y => Side::Bottom,
        Side::Right if neighbor.x < port.x => Side::Left,
        Side::Bottom if neighbor.y < port.y => Side::Top,
        Side::Left if neighbor.x > port.x => Side::Right,
        _ => side,
    }
}

/// Compares finite ray directions in counterclockwise order using only IEEE arithmetic.
/// The negative horizontal axis closes the interval and a zero ray points right.
pub fn compare_rays(a: Point, b: Point) -> Ordering {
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

    pub(crate) fn checked_rect(rect: Rect) -> Result<Self, LayoutError> {
        if !rect.x.is_finite()
            || !rect.y.is_finite()
            || !rect.width.is_finite()
            || !rect.height.is_finite()
            || rect.width < 0.0
            || rect.height < 0.0
        {
            return Err(LayoutError::InvalidInput("invalid rectangle"));
        }
        let bounds = Self::of(rect);
        if !bounds.finite()
            || (rect.width > 0.0 && bounds.x[0] == bounds.x[1])
            || (rect.height > 0.0 && bounds.y[0] == bounds.y[1])
        {
            return Err(LayoutError::Precision("unrepresentable rectangle extent"));
        }
        Ok(bounds)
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
            if !self.has_area() || !self.overlaps_strictly(seg) {
                return false;
            }
        } else if !self.overlaps(seg) {
            return false;
        }
        if from.x == to.x || from.y == to.y {
            return true;
        }
        if !self.finite() || ![from.x, from.y, to.x, to.y].into_iter().all(f64::is_finite) {
            return true;
        }
        self.straddles_line(from, to, strict)
    }

    /// The segment interval already overlaps both slab intervals. If the line
    /// hits the box, the slabs also overlap one another and thus all three meet.
    /// A corner exactly on the line does not count as entering the open box.
    fn straddles_line(self, from: Point, to: Point, strict: bool) -> bool {
        let [min_y, max_y] = if from.x < to.x {
            self.y
        } else {
            [self.y[1], self.y[0]]
        };
        let [min_x, max_x] = if from.y < to.y {
            [self.x[1], self.x[0]]
        } else {
            self.x
        };
        let min = line_side(from, to, Point { x: min_x, y: min_y });
        if min.is_gt() || (strict && min.is_eq()) {
            return false;
        }
        let max = line_side(from, to, Point { x: max_x, y: max_y });
        max.is_gt() || (!strict && max.is_eq())
    }
}

/// The floating-point determinant is decisive only outside the error bound
/// for the differences, products and subtraction, including subnormal rounding.
fn line_side(from: Point, to: Point, corner: Point) -> Ordering {
    let left = (to.x - from.x) * (corner.y - from.y);
    let right = (to.y - from.y) * (corner.x - from.x);
    let det = left - right;
    let scale = left.abs().max(right.abs()).max(f64::MIN_POSITIVE);
    if det.abs() > scale * (8.0 * f64::EPSILON) {
        det.total_cmp(&0.0)
    } else {
        exact_line_side(from, to, corner)
    }
}

/// Sum the six signed products of the determinant as exact dyadic integers.
/// Each product has at most 106 significand bits and a power of two from -2148
/// to 1942. The fixed accumulator covers that entire range plus carries.
fn exact_line_side(from: Point, to: Point, corner: Point) -> Ordering {
    fn factor(value: f64) -> (bool, u64, i32) {
        let bits = value.to_bits();
        let exp = ((bits >> 52) & 0x7ff) as i32;
        let significand = (bits & ((1 << 52) - 1)) | (u64::from(exp != 0) << 52);
        (bits >> 63 != 0, significand, exp.max(1) - 1075)
    }

    let mut words = [0_i128; 66];
    for (first, second) in [(from, to), (to, corner), (corner, from)] {
        for (subtract, lhs, rhs) in [(false, first.x, second.y), (true, first.y, second.x)] {
            let (neg_lhs, sig_lhs, exp_lhs) = factor(lhs);
            let (neg_rhs, sig_rhs, exp_rhs) = factor(rhs);
            let product = u128::from(sig_lhs) * u128::from(sig_rhs);
            let sign = if subtract ^ neg_lhs ^ neg_rhs { -1 } else { 1 };
            let bit = (exp_lhs + exp_rhs + 2148) as usize;
            let (index, shift) = (bit / 64, bit % 64);
            let shifted = product << shift;
            words[index] += sign * i128::from(shifted as u64);
            words[index + 1] += sign * i128::from((shifted >> 64) as u64);
            if shift > 0 {
                words[index + 2] += sign * i128::from((product >> (128 - shift)) as u64);
            }
        }
    }
    let (mut carry, mut nonzero) = (0, false);
    for word in words {
        let sum = word + carry;
        nonzero |= sum as u64 != 0;
        carry = sum >> 64;
    }
    carry.cmp(&0).then(nonzero.cmp(&false))
}
