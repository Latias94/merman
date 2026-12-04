use super::point;
use crate::geom::Bounds;
use crate::work::{LayoutResult, Work};
use crate::{Axis, Point, RoundedCrossbar, RoutePoint, adjacent_sweep_leg, sweep_controls};

pub(in crate::flat) struct ShaftEnvelope {
    leads: [Bounds; 2],
    sweep: Option<[Cubic; 4]>,
    crossbar: Option<CrossbarEnvelope>,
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
                sweep: None,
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
        let [left, right] = Cubic::new(sweep_controls(from, to, 1.0)).split(0.5);
        let [first_tip, left] = left.split(0.125);
        let [right, last_tip] = right.split(0.875);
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
            sweep: Some([first_tip, left, right, last_tip]),
            crossbar,
        }))
    }

    pub(super) fn may_limit(
        &self,
        wall: Bounds,
        radius: f64,
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        for bounds in self
            .leads
            .into_iter()
            .chain(self.sweep.iter().flatten().map(|cubic| cubic.1))
            .chain(self.crossbar.iter().flat_map(CrossbarEnvelope::bounds))
        {
            work.visit(1)?;
            if separation(bounds, wall) < radius {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(super) fn limit(
        &self,
        wall: Bounds,
        mut radius: f64,
        work: &mut Work<'_>,
    ) -> LayoutResult<f64> {
        work.visit(self.leads.len())?;
        for bounds in self.leads {
            radius = radius.min(separation(bounds, wall));
        }
        for cubic in self.sweep.iter().flatten() {
            radius = cubic.limit(wall, radius, 8, work)?;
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
