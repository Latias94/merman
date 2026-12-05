use super::point;
use crate::geom::Bounds;
use crate::work::{LayoutResult, Work};
use crate::{Axis, Point, RoundedCrossbar, RoutePoint, adjacent_sweep_leg, sweep_controls};

pub(in crate::flat) struct ShaftEnvelope {
    leads: [Bounds; 2],
    sweep_curve: Option<MonotoneSweep>,
    crossbar: Option<CrossbarEnvelope>,
}

/// End-clustered parameter knots for monotone vertical cubic sweeps:
/// concentrates resolution near departure/landing tips where sibling markers sit.
const SWEEP_KNOTS: [f64; 11] = [
    0.0, 0.015, 0.04, 0.10, 0.25, 0.50, 0.75, 0.90, 0.96, 0.985, 1.0,
];

/// Vertical-axis monotone cubic `sweep_controls(from, to, 1.0)`:
/// `y(t)` is strictly increasing on `[0, 1]` and `x(t)` is monotone on `[0, 1]`.
/// Because both coordinates are monotone, each segment `[t_i, t_{i+1}]` lies strictly
/// inside the box spanned by `(xs[i], ys[i])` and `(xs[i+1], ys[i+1])`.
#[derive(Clone, Copy)]
struct MonotoneSweep {
    controls: [Point; 4],
    xs: [f64; 11],
    ys: [f64; 11],
    bounds: Bounds,
}

impl MonotoneSweep {
    fn new(controls: [Point; 4]) -> Self {
        let [p0, p1, _p2, p3] = controls;
        let dx = p3.x - p0.x;
        let dy = p3.y - p0.y;
        let f = if dy > 0.0 { (p1.y - p0.y) / dy } else { 0.0 };
        let mut xs = [0.0; 11];
        let mut ys = [0.0; 11];
        for (i, &t) in SWEEP_KNOTS.iter().enumerate() {
            let u = 1.0 - t;
            let sx = t * t * (3.0 - 2.0 * t);
            let sy = t * (3.0 * f * u * u + t * (3.0 * (1.0 - f) * u + t));
            xs[i] = p0.x + dx * sx;
            ys[i] = p0.y + dy * sy;
        }
        Self {
            controls,
            xs,
            ys,
            bounds: Bounds::between(p0, p3),
        }
    }

    /// Conservatively tests whether any point on the monotone sweep can lie within
    /// `radius` (after the 0.99 separation factor) of `wall`.
    /// Returns `false` only when every `t in [0, 1]` is mathematically proved to have
    /// `separation(point(t), wall) >= radius`.
    #[inline]
    fn may_limit(&self, wall: Bounds, radius: f64) -> bool {
        if separation(self.bounds, wall) >= radius {
            return false;
        }
        if !radius.is_finite() {
            return true;
        }
        let pad = radius / 0.99 + 1e-9;
        let y_lo = wall.y[0] - pad;
        let y_hi = wall.y[1] + pad;
        if self.ys[10] <= y_lo || self.ys[0] >= y_hi {
            return false;
        }
        // Smallest i such that ys[i + 1] > y_lo (so ys[i] <= y_lo or i == 0).
        let mut lo = 0;
        while lo < 10 && self.ys[lo + 1] <= y_lo {
            lo += 1;
        }
        // Largest hi (1..=10) such that ys[hi - 1] < y_hi (so ys[hi] >= y_hi or hi == 10).
        let mut hi = 10;
        while hi > lo + 1 && self.ys[hi - 1] >= y_hi {
            hi -= 1;
        }
        // Because x(t) is monotone on [0, 1], x([t_lo, t_hi]) is bounded by [xs[lo], xs[hi]].
        let (x_min, x_max) = if self.xs[lo] <= self.xs[hi] {
            (self.xs[lo], self.xs[hi])
        } else {
            (self.xs[hi], self.xs[lo])
        };
        let x_gap = (x_min - wall.x[1]).max(wall.x[0] - x_max).max(0.0) * 0.99;
        x_gap < radius
    }

    fn limit(&self, wall: Bounds, mut radius: f64, work: &mut Work<'_>) -> LayoutResult<f64> {
        if !self.may_limit(wall, radius) {
            return Ok(radius);
        }
        let [left, right] = Cubic::new(self.controls).split(0.5);
        let [first_tip, left] = left.split(0.125);
        let [right, last_tip] = right.split(0.875);
        for cubic in [first_tip, left, right, last_tip] {
            radius = cubic.limit(wall, radius, 8, work)?;
        }
        Ok(radius)
    }
}

struct CrossbarEnvelope {
    raw: [Bounds; 3],
    turns: [Cubic; 2],
}

#[derive(Clone, Copy)]
struct Cubic([Point; 4], Bounds);

impl Cubic {
    fn new(points: [Point; 4]) -> Self {
        let [first, .., last] = points;
        let mut bounds = Bounds::between(first, last);
        bounds.include(points[1]);
        bounds.include(points[2]);
        Self(points, bounds)
    }

    fn split(self, t: f64) -> [Self; 2] {
        let lerp = |a: Point, b: Point| Point {
            x: a.x + (b.x - a.x) * t,
            y: a.y + (b.y - a.y) * t,
        };
        let [a, b, c, d] = self.0;
        let (ab, bc, cd) = (lerp(a, b), lerp(b, c), lerp(c, d));
        let (left, right) = (lerp(ab, bc), lerp(bc, cd));
        let mid = lerp(left, right);
        [
            Self::new([a, ab, left, mid]),
            Self::new([mid, right, cd, d]),
        ]
    }

    fn limit(
        self,
        wall: Bounds,
        radius: f64,
        depth: usize,
        work: &mut Work<'_>,
    ) -> LayoutResult<f64> {
        work.visit(1)?;
        let bound = separation(self.1, wall);
        if bound >= radius {
            return Ok(radius);
        }
        if depth == 0 || wall.overlaps(Bounds::between(self.0[0], self.0[0])) {
            return Ok(bound);
        }
        let [left, right] = self.split(0.5);
        let radius = left.limit(wall, radius, depth - 1, work)?;
        right.limit(wall, radius, depth - 1, work)
    }
}

pub(super) fn separation(a: Bounds, b: Bounds) -> f64 {
    let gap = |[a0, a1]: [f64; 2], [b0, b1]: [f64; 2]| (a0 - b1).max(b0 - a1);
    gap(a.x, b.x).max(gap(a.y, b.y)).max(0.0) * 0.99
}

impl CrossbarEnvelope {
    fn bounds(&self) -> impl Iterator<Item = Bounds> {
        self.raw.into_iter().chain(self.turns.map(|turn| turn.1))
    }

    fn limit(&self, wall: Bounds, mut radius: f64, work: &mut Work<'_>) -> LayoutResult<f64> {
        work.visit(self.raw.len())?;
        for bounds in self.raw {
            radius = radius.min(separation(bounds, wall));
        }
        for turn in self.turns {
            radius = turn.limit(wall, radius, 8, work)?;
        }
        Ok(radius)
    }
}

impl ShaftEnvelope {
    pub(in crate::flat) fn new(
        points: &[RoutePoint],
        runways: [f64; 2],
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Self>> {
        work.visit(points.len())?;
        let [first, .., last] = points else {
            return Ok(None);
        };
        if first.axis != Axis::Vertical || first.y >= last.y {
            return Ok(None);
        }
        let Some(leg) = adjacent_sweep_leg(points) else {
            return Ok(None);
        };
        let contact_line = Bounds::between(point(*first), point(*last));
        let Some([a, b]) = leg else {
            return Ok(Some(Self {
                leads: [contact_line; 2],
                sweep_curve: None,
                crossbar: None,
            }));
        };
        let mut from = point(a);
        from.y = from.y.max(first.y + runways[0]);
        let to = RoutePoint {
            y: b.y.min(last.y - runways[1]),
            ..b
        };
        let run = to.y - from.y;
        let span = (to.x - from.x).abs();
        if !(run > 0.0 && run.is_finite() && span.is_finite()) {
            return Ok(None);
        }
        let controls = sweep_controls(from, to, 1.0);
        let sweep_curve = MonotoneSweep::new(controls);
        let crossbar = RoundedCrossbar::new(from, to, 0.5).map(|crossbar| {
            let [first, last] = crossbar.apices;
            CrossbarEnvelope {
                raw: [
                    Bounds::between(from, first),
                    Bounds::between(first, last),
                    Bounds::between(last, point(to)),
                ],
                turns: crossbar.corners(1.0).map(Cubic::new),
            }
        });
        Ok(Some(Self {
            leads: [
                Bounds::between(point(*first), from),
                Bounds::between(point(to), point(*last)),
            ],
            sweep_curve: Some(sweep_curve),
            crossbar,
        }))
    }

    pub(in crate::flat) fn may_limit(
        &self,
        wall: Bounds,
        radius: f64,
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        work.visit(1)?;
        for bounds in self.leads {
            if separation(bounds, wall) < radius {
                return Ok(true);
            }
        }
        if let Some(curve) = &self.sweep_curve
            && curve.may_limit(wall, radius)
        {
            return Ok(true);
        }
        if let Some(crossbar) = &self.crossbar {
            for bounds in crossbar.bounds() {
                work.visit(1)?;
                if separation(bounds, wall) < radius {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    pub(in crate::flat) fn limit(
        &self,
        wall: Bounds,
        mut radius: f64,
        work: &mut Work<'_>,
    ) -> LayoutResult<f64> {
        work.visit(self.leads.len())?;
        for bounds in self.leads {
            radius = radius.min(separation(bounds, wall));
        }
        if let Some(curve) = &self.sweep_curve {
            radius = curve.limit(wall, radius, work)?;
        }
        if let Some(crossbar) = &self.crossbar {
            radius = crossbar.limit(wall, radius, work)?;
        }
        Ok(radius)
    }

    pub(in crate::flat) fn limit_crossbar_at_ranks(
        &self,
        [upper, lower]: [f64; 2],
        neighbor_gap: f64,
        mut radius: f64,
        work: &mut Work<'_>,
    ) -> LayoutResult<f64> {
        let Some(crossbar) = &self.crossbar else {
            return Ok(radius);
        };
        let [first, middle, last] = crossbar.raw;
        let [from, to] = if first.x[0] <= last.x[0] {
            middle.x
        } else {
            [middle.x[1], middle.x[0]]
        };
        let (before, after) = if from < to {
            (
                [from + neighbor_gap, f64::INFINITY],
                [f64::NEG_INFINITY, to - neighbor_gap],
            )
        } else {
            (
                [f64::NEG_INFINITY, from - neighbor_gap],
                [to + neighbor_gap, f64::INFINITY],
            )
        };
        radius = crossbar.limit(
            Bounds {
                x: before,
                y: [f64::NEG_INFINITY, upper],
            },
            radius,
            work,
        )?;
        crossbar.limit(
            Bounds {
                x: after,
                y: [lower, f64::INFINITY],
            },
            radius,
            work,
        )
    }
}
