use crate::model::RoutePoint;
use crate::ortho::visibility::Node;
use crate::ortho::{OrthoSegment, at, axis_id};
use crate::work::{LayoutError, LayoutResult, Work, WorkError, push};

const CROSS_COST: f64 = 80.0;
const OVERLAP_COST: f64 = 4.0;

struct Line {
    fixed: f64,
    first: [f64; 2],
    rest: Vec<[f64; 2]>,
}

impl Line {
    fn spans(&self) -> impl Iterator<Item = [f64; 2]> + '_ {
        std::iter::once(self.first).chain(self.rest.iter().copied())
    }

    fn add_overlap(
        &self,
        leg: OrthoSegment,
        mut cost: f64,
        work: &mut Work<'_>,
    ) -> LayoutResult<f64> {
        for [a, b] in self.spans() {
            work.visit(1)?;
            let overlap = b.min(leg.max) - a.max(leg.min);
            // A visibility event can split the overlap across consecutive legs.
            cost += overlap.max(0.0) * OVERLAP_COST;
        }
        Ok(cost)
    }
}

fn add_crossings(
    leg: OrthoSegment,
    mut cost: f64,
    crossing: &[Line],
    work: &mut Work<'_>,
) -> LayoutResult<f64> {
    for line in crossing {
        work.visit(1)?;
        for [a, b] in line.spans() {
            work.visit(1)?;
            if a < leg.fixed && leg.fixed < b {
                cost += CROSS_COST;
            }
        }
    }
    Ok(cost)
}

fn find(lines: &[Line], fixed: f64) -> Result<usize, usize> {
    lines.binary_search_by(|line| line.fixed.total_cmp(&fixed))
}

#[derive(Default)]
pub(super) struct TrailLookup {
    positions: Vec<LinePosition>,
    prices: Vec<LegPrice>,
    generation: usize,
}

#[derive(Clone, Copy, Default)]
struct LegPrice {
    generation: usize,
    cost: f64,
    overlaps: bool,
}

#[derive(Clone, Copy)]
struct LinePosition {
    before: usize,
    after: usize,
    nearby: [usize; 2],
}

impl TrailLookup {
    pub(super) fn prepare(
        &mut self,
        trails: &Trails,
        runs: &[OrthoSegment],
        states: usize,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        self.positions.clear();
        if trails.is_empty() {
            return Ok(());
        }
        self.generation = self
            .generation
            .checked_add(1)
            .ok_or(WorkError::ArithmeticOverflow)?;
        let added = states.saturating_sub(self.prices.len());
        if added > 0 {
            work.charge(added)?;
            self.prices
                .try_reserve(added)
                .map_err(|_| LayoutError::AllocationLimit)?;
            self.prices.resize(states, LegPrice::default());
        }
        self.positions
            .try_reserve(runs.len())
            .map_err(|_| LayoutError::AllocationLimit)?;
        let horizontal = runs.partition_point(|run| axis_id(run.axis) == 0);
        // Both sets of ordinates are ordered. Each cursor advances over a track
        // line at most once, even when multiple grid runs share that ordinate.
        for (runs, lines) in [&runs[..horizontal], &runs[horizontal..]]
            .into_iter()
            .zip(&trails.lines)
        {
            let mut before = 0;
            let mut first = 0;
            let mut end = 0;
            for run in runs {
                work.visit(1)?;
                let fixed = run.fixed;
                while lines
                    .get(before)
                    .is_some_and(|line| line.fixed.total_cmp(&fixed).is_lt())
                {
                    work.visit(1)?;
                    before += 1;
                }
                let after = before
                    + usize::from(
                        lines
                            .get(before)
                            .is_some_and(|line| line.fixed.total_cmp(&fixed).is_eq()),
                    );
                let nearby = if trails.spacing > 0.0 {
                    // Match both the rounded search interval and the exact spacing
                    // comparison. Their boundary can differ by one float step.
                    while lines.get(first).is_some_and(|line| {
                        line.fixed < fixed - trails.spacing
                            || (line.fixed < fixed && fixed - line.fixed >= trails.spacing)
                    }) {
                        work.visit(1)?;
                        first += 1;
                    }
                    end = end.max(after);
                    while lines.get(end).is_some_and(|line| {
                        line.fixed <= fixed + trails.spacing
                            && (line.fixed <= fixed || line.fixed - fixed < trails.spacing)
                    }) {
                        work.visit(1)?;
                        end += 1;
                    }
                    [first, end]
                } else {
                    [before, after]
                };
                self.positions.push(LinePosition {
                    before,
                    after,
                    nearby,
                });
            }
        }
        Ok(())
    }

    pub(super) fn cost(
        &mut self,
        trails: &Trails,
        leg: OrthoSegment,
        (key, [from, to]): (usize, [&Node; 2]),
        (include_start, separate): (bool, bool),
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<f64>> {
        if trails.is_empty() {
            return Ok(Some(0.0));
        }
        let axis = axis_id(leg.axis);
        let [first, end] = self.positions[from.runs[axis]].nearby;
        let forward = super::project(leg.axis, from.at).0 == leg.min;
        let (a, b) = if forward { (from, to) } else { (to, from) };
        let low = self.positions[a.runs[1 - axis]];
        let high = self.positions[b.runs[1 - axis]];
        let parallel = &trails.lines[axis][first..end];
        let crossing = &trails.lines[1 - axis];
        let interior = &crossing[low.after..high.before];
        let mut cost = 0.0;
        if !parallel.is_empty() || !interior.is_empty() {
            work.visit(1)?;
            let price = &mut self.prices[key];
            if price.generation != self.generation {
                for line in parallel {
                    cost = line.add_overlap(leg, cost, work)?;
                    if separate && cost > 0.0 {
                        break;
                    }
                }
                let overlaps = cost > 0.0;
                if !separate || !overlaps {
                    cost = add_crossings(leg, cost, interior, work)?;
                }
                *price = LegPrice {
                    generation: self.generation,
                    cost,
                    overlaps,
                };
            }
            if separate && price.overlaps {
                return Ok(None);
            }
            cost = price.cost;
        }
        if include_start {
            // All crossing increments are identical. Count the continuing leg's
            // start contact after the cached interior crossings.
            let start = if forward { low } else { high };
            cost = add_crossings(leg, cost, &crossing[start.before..start.after], work)?;
        }
        Ok(Some(cost))
    }
}

#[derive(Default)]
pub(in crate::ortho) struct Trails {
    lines: [Vec<Line>; 2],
    pending: Vec<OrthoSegment>,
    pub(in crate::ortho) spacing: f64,
}

impl Trails {
    pub(in crate::ortho) fn record(
        &mut self,
        points: &[RoutePoint],
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        work.check()?;
        self.pending.clear();
        let mut continuous = false;
        for pair in points.windows(2) {
            work.visit(1)?;
            if at(pair[0]) == at(pair[1]) {
                continue;
            }
            let Some(leg) = OrthoSegment::between(pair[0], pair[1]) else {
                continuous = false;
                continue;
            };
            if continuous
                && let Some(last) = self.pending.last_mut()
                && leg.axis == last.axis
                && leg.fixed == last.fixed
            {
                last.min = last.min.min(leg.min);
                last.max = last.max.max(leg.max);
            } else {
                push(&mut self.pending, leg)?;
            }
            continuous = true;
        }
        let mut inserted = 0;
        let result = (|| {
            for leg in &self.pending {
                let lines = &mut self.lines[axis_id(leg.axis)];
                work.visit(lines.len().checked_ilog2().unwrap_or(0) as usize + 1)?;
                let span = [leg.min, leg.max];
                match find(lines, leg.fixed) {
                    Ok(row) => push(&mut lines[row].rest, span)?,
                    Err(row) => {
                        // A failed transaction can shift the same suffix back in reverse order.
                        let shifts = (lines.len() - row)
                            .checked_mul(2)
                            .ok_or(WorkError::ArithmeticOverflow)?;
                        work.visit(shifts)?;
                        lines
                            .try_reserve(1)
                            .map_err(|_| LayoutError::AllocationLimit)?;
                        lines.insert(
                            row,
                            Line {
                                fixed: leg.fixed,
                                first: span,
                                rest: Vec::new(),
                            },
                        );
                    }
                }
                inserted += 1;
            }
            work.finish()
        })();
        if result.is_err() {
            for leg in self.pending[..inserted].iter().rev() {
                let lines = &mut self.lines[axis_id(leg.axis)];
                let row = find(lines, leg.fixed).expect("staged trail exists");
                if lines[row].rest.pop().is_none() {
                    lines.remove(row);
                }
            }
        }
        result
    }

    pub(super) fn cost(
        &self,
        leg: OrthoSegment,
        include_start: Option<f64>,
        work: &mut Work<'_>,
    ) -> LayoutResult<f64> {
        let axis = axis_id(leg.axis);
        let occupied = self.parallel_candidates(leg, work)?;
        let crossing = &self.lines[1 - axis];
        work.visit(crossing.len().checked_ilog2().unwrap_or(0) as usize + 1)?;
        let include_min = include_start == Some(leg.min);
        let include_max = include_start == Some(leg.max);
        let first = crossing.partition_point(|line| {
            let order = line.fixed.total_cmp(&leg.min);
            order.is_lt() || (order.is_eq() && !include_min)
        });
        let crossing = &crossing[first..];
        let end = crossing.partition_point(|line| {
            let order = line.fixed.total_cmp(&leg.max);
            order.is_lt() || (order.is_eq() && include_max)
        });
        work.visit(crossing.len().checked_ilog2().unwrap_or(0) as usize + 1)?;
        let parallel_cost = self.parallel_cost(leg, occupied, work)?;
        add_crossings(leg, parallel_cost, &crossing[..end], work)
    }

    pub(in crate::ortho) fn overlaps_route(
        &self,
        path: &[RoutePoint],
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        if self.is_empty() {
            return Ok(false);
        }
        for pair in path.windows(2) {
            work.visit(1)?;
            let Some(leg) = OrthoSegment::between(pair[0], pair[1]) else {
                continue;
            };
            if self.parallel_cost(leg, self.parallel_candidates(leg, work)?, work)? > 0.0 {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn parallel_candidates(&self, leg: OrthoSegment, work: &mut Work<'_>) -> LayoutResult<&[Line]> {
        let lines = &self.lines[axis_id(leg.axis)];
        work.visit(lines.len().checked_ilog2().unwrap_or(0) as usize + 1)?;
        Ok(if self.spacing > 0.0 {
            let first = lines.partition_point(|line| line.fixed < leg.fixed - self.spacing);
            &lines[first..]
        } else {
            find(lines, leg.fixed).map_or(&[][..], |row| &lines[row..row + 1])
        })
    }

    fn parallel_cost(
        &self,
        leg: OrthoSegment,
        parallel: &[Line],
        work: &mut Work<'_>,
    ) -> LayoutResult<f64> {
        let mut cost = 0.0;
        for line in parallel {
            work.visit(usize::from(self.spacing > 0.0))?;
            if line.fixed > leg.fixed + self.spacing {
                break;
            }
            if line.fixed != leg.fixed && (line.fixed - leg.fixed).abs() >= self.spacing {
                continue;
            }
            cost = line.add_overlap(leg, cost, work)?;
        }
        Ok(cost)
    }

    pub(in crate::ortho) fn is_empty(&self) -> bool {
        self.lines.iter().all(Vec::is_empty)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Axis;
    use crate::work::{NoopWorkControl, WorkControl};

    fn point(x: f64, y: f64) -> RoutePoint {
        RoutePoint::new(x, y, Axis::Horizontal)
    }

    #[test]
    fn signed_zero_has_one_trail_ordinate() {
        let segment = OrthoSegment::from_points(
            crate::Point { x: -0.0, y: -0.0 },
            crate::Point { x: 4.0, y: 0.0 },
        )
        .unwrap();
        assert_eq!(segment.fixed.to_bits(), 0);
        assert_eq!(segment.min.to_bits(), 0);
    }

    #[test]
    fn parallel_clearance_cost_survives_visibility_subdivision() {
        let mut trails = Trails {
            spacing: 32.0,
            ..Trails::default()
        };
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        trails
            .record(&[point(0.0, 0.0), point(60.0, 0.0)], &mut work)
            .unwrap();
        let mut cost = |a, b| {
            let leg = OrthoSegment::between(point(a, 1.0), point(b, 1.0)).unwrap();
            trails.cost(leg, None, &mut work).unwrap()
        };
        assert_eq!(cost(0.0, 60.0), 60.0 * OVERLAP_COST);
        assert_eq!(
            cost(0.0, 28.0) + cost(28.0, 32.0) + cost(32.0, 60.0),
            cost(0.0, 60.0)
        );
    }

    #[test]
    fn trail_cost_keeps_overlap_and_open_crossing_endpoints() {
        let mut trails = Trails::default();
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        for points in [
            &[
                point(-3.5, 0.0),
                point(2.0, 0.0),
                point(1.0, -0.0),
                point(1.0, 0.0),
                point(5.25, 0.0),
            ][..],
            &[point(-8.0, 0.0), point(-3.5, 0.0)],
            &[point(1.125, 0.0), point(2.375, 0.0)],
            &[point(5.25, -1.0), point(5.25, 1.0)],
            &[point(0.0, -1.0), point(0.0, 1.0)],
            &[point(-3.5, -1.0), point(-3.5, 1.0)],
            &[point(2.0, 0.0), point(2.0, 1.0)],
        ] {
            trails.record(points, &mut work).unwrap();
        }
        let mut cost = |min, max, include| {
            let leg = OrthoSegment::between(point(min, 0.0), point(max, 0.0)).unwrap();
            trails.cost(leg, include, &mut work).unwrap()
        };
        assert_eq!(cost(-3.5, 5.25, None), 120.0);
        assert_eq!(cost(-3.5, 5.25, Some(-3.5)), 200.0);
        assert_eq!(cost(-3.5, 5.25, Some(5.25)), 200.0);
        assert_eq!(cost(-3.5, 0.0, None) + cost(0.0, 5.25, Some(-0.0)), 120.0);
        assert_eq!(cost(0.0, 5.25, None) + cost(-3.5, 0.0, Some(0.0)), 120.0);
    }

    #[derive(Default)]
    struct Meter {
        units: usize,
        checks: usize,
        stop_at: Option<usize>,
    }

    impl WorkControl for Meter {
        fn check(&mut self) -> Result<(), WorkError> {
            if self.stop_at == Some(self.checks) {
                return Err(WorkError::Interrupted);
            }
            self.checks += 1;
            Ok(())
        }

        fn charge(&mut self, units: usize) -> Result<(), WorkError> {
            self.units += units;
            Ok(())
        }
    }

    #[test]
    fn shifted_rows_are_metered_and_restored_on_interruption() {
        const ROWS: i32 = 640;
        let seed = || {
            let mut trails = Trails::default();
            let mut control = NoopWorkControl;
            let mut work = Work::new(&mut control);
            for row in 0..ROWS {
                let y = f64::from(row);
                trails
                    .record(&[point(0.0, y), point(10.0, y)], &mut work)
                    .unwrap();
            }
            trails
        };
        let units = |y| {
            let mut meter = Meter::default();
            seed()
                .record(&[point(0.0, y), point(10.0, y)], &mut Work::new(&mut meter))
                .unwrap();
            meter.units
        };
        assert_eq!(units(-1.0) - units(f64::from(ROWS)), 2 * ROWS as usize);

        let mut trails = seed();
        let points = [
            point(0.0, 10.0),
            point(8.0, 10.0),
            point(8.0, -1.0),
            point(0.0, -1.0),
        ];
        let mut meter = Meter::default();
        seed().record(&points, &mut Work::new(&mut meter)).unwrap();
        let mut meter = Meter {
            stop_at: Some(meter.checks - 1),
            ..Default::default()
        };
        assert_eq!(
            trails.record(&points, &mut Work::new(&mut meter)),
            Err(LayoutError::Work(WorkError::Interrupted)),
        );
        assert!(trails.lines[1].is_empty());
        assert_eq!(trails.lines[0].len(), ROWS as usize);
        for (index, row) in (0..ROWS).zip(&trails.lines[0]) {
            assert_eq!(row.fixed, f64::from(index));
            assert!(row.spans().eq([[0.0, 10.0]]));
        }
        trails
            .record(&points, &mut Work::new(&mut NoopWorkControl))
            .unwrap();
        assert_eq!(trails.lines[0][0].fixed, -1.0);
        assert!(trails.lines[0][11].spans().eq([[0.0, 10.0], [0.0, 8.0]]));
        assert!(trails.lines[1][0].spans().eq([[-1.0, 10.0]]));
    }
}
