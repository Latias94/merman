mod rows;

use std::cmp::Ordering;
use std::ops::Bound::{Excluded, Included};

use crate::model::RoutePoint;
use crate::ortho::visibility::Node;
use crate::ortho::{OrthoSegment, axis_id, sort, zero};
use crate::work::{LayoutError, LayoutResult, Work, WorkError};
use rows::{Lines, Link};

const CROSS_COST: f64 = 80.0;
const OVERLAP_COST: f64 = 4.0;

#[derive(Clone, Copy)]
struct Ordinate(f64);

impl Ordinate {
    fn new(value: f64) -> Self {
        Self(zero(value))
    }
}

impl Ord for Ordinate {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0.total_cmp(&other.0)
    }
}

impl PartialOrd for Ordinate {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Ordinate {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for Ordinate {}

fn push<T>(items: &mut Vec<T>, item: T) -> LayoutResult<()> {
    #[cfg(not(test))]
    let additional = 1;
    #[cfg(test)]
    let additional = tests::reserve_additional(items.len() == items.capacity());
    items
        .try_reserve(additional)
        .map_err(|_| LayoutError::AllocationLimit)?;
    items.push(item);
    Ok(())
}

struct Line {
    first: [f64; 2],
    rest: Vec<[f64; 2]>,
}

impl Line {
    fn new(leg: OrthoSegment) -> Self {
        Self {
            first: [leg.min, leg.max],
            rest: Vec::new(),
        }
    }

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
            cost += (b.min(leg.max) - a.max(leg.min)).max(0.0) * OVERLAP_COST;
        }
        Ok(cost)
    }
}

fn add_crossings<'a>(
    leg: OrthoSegment,
    mut cost: f64,
    crossing: impl IntoIterator<Item = &'a Line>,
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

fn lookup_work(lines: &Lines) -> usize {
    if lines.is_empty() {
        0
    } else {
        lines.len().ilog2() as usize + 1
    }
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
    before: Link,
    after: Link,
    nearby: [Link; 2],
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
        let horizontal = runs.partition_point(|r| axis_id(r.axis) == 0);
        for (runs, lines) in [&runs[..horizontal], &runs[horizontal..]]
            .into_iter()
            .zip(&trails.lines)
        {
            if lines.is_empty() {
                for _ in runs {
                    work.visit(1)?;
                    self.positions.push(LinePosition {
                        before: None,
                        after: None,
                        nearby: [None, None],
                    });
                }
                continue;
            }
            let log = lookup_work(lines);
            if lines.len() <= runs.len().saturating_mul(log) {
                work.visit(log)?;
                let head = lines.first_link();
                let (mut before, mut first, mut end) = (head, head, head);
                for run in runs {
                    work.visit(1)?;
                    let fixed = run.fixed;
                    let fixed_ord = Ordinate::new(fixed);
                    while let Some(id) = before {
                        let (row_fixed, _, next) = lines.entry(id);
                        if !row_fixed.cmp(&fixed_ord).is_lt() {
                            break;
                        }
                        work.visit(1)?;
                        before = next;
                    }
                    let after = match before {
                        Some(id) if lines.entry(id).0 == fixed_ord => lines.entry(id).2,
                        other => other,
                    };
                    let nearby = if trails.spacing > 0.0 {
                        while let Some(id) = first {
                            let (row_fixed, _, next) = lines.entry(id);
                            let l = row_fixed.0;
                            if !(l < fixed - trails.spacing
                                || (l < fixed && fixed - l >= trails.spacing))
                            {
                                break;
                            }
                            work.visit(1)?;
                            first = next;
                        }
                        while let Some(id) = end {
                            let (row_fixed, _, next) = lines.entry(id);
                            let l = row_fixed.0;
                            if !(l <= fixed + trails.spacing
                                && (l <= fixed || l - fixed < trails.spacing))
                            {
                                break;
                            }
                            work.visit(1)?;
                            end = next;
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
            } else {
                for run in runs {
                    work.visit(log)?;
                    let fixed = run.fixed;
                    let fixed_ord = Ordinate::new(fixed);
                    let before = lines.lower_bound_by(|l| l >= fixed_ord);
                    let after = match before {
                        Some(id) if lines.entry(id).0 == fixed_ord => lines.entry(id).2,
                        other => other,
                    };
                    let nearby = if trails.spacing > 0.0 {
                        work.visit(2 * log)?;
                        let first = lines.lower_bound_by(|l| {
                            let l = l.0;
                            !(l < fixed - trails.spacing
                                || (l < fixed && fixed - l >= trails.spacing))
                        });
                        let end = lines.lower_bound_by(|l| {
                            let l = l.0;
                            !(l <= fixed + trails.spacing
                                && (l <= fixed || l - fixed < trails.spacing))
                        });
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
        let (low, high) = (
            self.positions[a.runs[1 - axis]],
            self.positions[b.runs[1 - axis]],
        );
        let parallel_empty = first == end;
        let interior_empty = low.after == high.before;
        let parallel_lines = &trails.lines[axis];
        let crossing = &trails.lines[1 - axis];
        let mut cost = 0.0;
        if !parallel_empty || !interior_empty {
            work.visit(1)?;
            let price = &mut self.prices[key];
            if price.generation != self.generation {
                for line in parallel_lines.range_between(first, end) {
                    cost = line.add_overlap(leg, cost, work)?;
                    if separate && cost > 0.0 {
                        break;
                    }
                }
                let overlaps = cost > 0.0;
                if !separate || !overlaps {
                    cost = add_crossings(
                        leg,
                        cost,
                        crossing.range_between(low.after, high.before),
                        work,
                    )?;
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
            let start = if forward { low } else { high };
            cost = add_crossings(
                leg,
                cost,
                crossing.range_between(start.before, start.after),
                work,
            )?;
        }
        Ok(Some(cost))
    }
}

#[derive(Default)]
pub(in crate::ortho) struct Trails {
    lines: [Lines; 2],
    pending: Vec<OrthoSegment>,
    pub(in crate::ortho) spacing: f64,
}

impl Trails {
    pub(in crate::ortho) fn seed(
        &mut self,
        tracks: &[&[RoutePoint]],
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        debug_assert!(self.is_empty());
        if tracks.is_empty() {
            return Ok(());
        }
        let mut legs = Vec::new();
        for track in tracks {
            work.visit(1)?;
            OrthoSegment::visit_merged(track, work, |leg, _| push(&mut legs, leg))?;
        }
        sort(
            &mut legs,
            |left, right| {
                axis_id(left.axis)
                    .cmp(&axis_id(right.axis))
                    .then_with(|| left.fixed.total_cmp(&right.fixed))
                    .then_with(|| left.min.total_cmp(&right.min))
                    .then_with(|| left.max.total_cmp(&right.max))
            },
            work,
        )?;
        let mut lines = [Lines::default(), Lines::default()];
        let mut legs = legs.into_iter().peekable();
        while let Some(first) = legs.next() {
            let rows = &mut lines[axis_id(first.axis)];
            work.visit(1)?;
            let mut line = Line::new(first);
            while let Some(leg) =
                legs.next_if(|leg| leg.axis == first.axis && leg.fixed == first.fixed)
            {
                work.visit(1)?;
                push(&mut line.rest, [leg.min, leg.max])?;
            }
            rows.push_sorted(Ordinate::new(first.fixed), line)?;
        }
        for rows in &mut lines {
            work.charge(rows.len())?;
            rows.finish_sorted();
        }
        work.finish()?;
        self.lines = lines;
        Ok(())
    }

    pub(in crate::ortho) fn record(
        &mut self,
        points: &[RoutePoint],
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        work.check()?;
        self.pending.clear();
        let pending = &mut self.pending;
        OrthoSegment::visit_merged(points, work, |leg, _| push(pending, leg))?;
        let mut inserted = 0;
        let result = (|| {
            for &leg in &self.pending {
                let lines = &mut self.lines[axis_id(leg.axis)];
                work.visit(lookup_work(lines).max(1))?;
                lines.insert(leg)?;
                inserted += 1;
            }
            work.finish()
        })();
        if result.is_err() {
            for leg in self.pending[..inserted].iter().rev() {
                let lines = &mut self.lines[axis_id(leg.axis)];
                lines.undo_insert(Ordinate::new(leg.fixed));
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
        Ok(self.price(leg, include_start, false, work)?.unwrap_or(0.0))
    }

    fn price(
        &self,
        leg: OrthoSegment,
        include_start: Option<f64>,
        separate: bool,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<f64>> {
        let parallel = self.parallel_cost(leg, separate, work)?;
        if separate && parallel > 0.0 {
            return Ok(None);
        }
        let crossing = &self.lines[1 - axis_id(leg.axis)];
        if crossing.is_empty() {
            return Ok(Some(parallel));
        }
        work.visit(lookup_work(crossing))?;
        let bound = |value| {
            let key = Ordinate::new(value);
            if include_start == Some(value) {
                Included(key)
            } else {
                Excluded(key)
            }
        };
        let candidates = crossing.range((bound(leg.min), bound(leg.max)));
        Ok(Some(add_crossings(
            leg,
            parallel,
            candidates.map(|(_, line)| line),
            work,
        )?))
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
            if let Some(leg) = OrthoSegment::between(pair[0], pair[1])
                && self.blocks(leg, work)?
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(super) fn blocks(&self, leg: OrthoSegment, work: &mut Work<'_>) -> LayoutResult<bool> {
        Ok(self.parallel_cost(leg, true, work)? > 0.0)
    }

    fn parallel_cost(
        &self,
        leg: OrthoSegment,
        stop_at_overlap: bool,
        work: &mut Work<'_>,
    ) -> LayoutResult<f64> {
        let lines = &self.lines[axis_id(leg.axis)];
        if lines.is_empty() {
            return Ok(0.0);
        }
        work.visit(lookup_work(lines))?;
        if self.spacing <= 0.0 {
            return match lines.get(Ordinate::new(leg.fixed)) {
                Some(line) => line.add_overlap(leg, 0.0, work),
                None => Ok(0.0),
            };
        }
        let nearby = (
            Included(Ordinate::new(leg.fixed - self.spacing)),
            Included(Ordinate::new(leg.fixed + self.spacing)),
        );
        let mut cost = 0.0;
        for (fixed, line) in lines.range(nearby) {
            work.visit(1)?;
            if (fixed.0 - leg.fixed).abs() < self.spacing {
                cost = line.add_overlap(leg, cost, work)?;
                if stop_at_overlap && cost > 0.0 {
                    break;
                }
            }
        }
        Ok(cost)
    }

    pub(in crate::ortho) fn is_empty(&self) -> bool {
        self.lines.iter().all(Lines::is_empty)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Axis;
    use crate::work::{NoopWorkControl, WorkControl};
    use std::cell::Cell;
    use std::ops::Bound::Unbounded;

    thread_local! {
        static RESERVATIONS_UNTIL_FAILURE: Cell<Option<usize>> = const { Cell::new(None) };
    }

    pub(super) fn reserve_additional(needs_growth: bool) -> usize {
        if needs_growth {
            RESERVATIONS_UNTIL_FAILURE.with(|remaining| match remaining.get() {
                Some(0) => usize::MAX,
                Some(count) => {
                    remaining.set(Some(count - 1));
                    1
                }
                None => 1,
            })
        } else {
            1
        }
    }

    fn with_failed_reservation(
        after: usize,
        operation: impl FnOnce() -> LayoutResult<()>,
    ) -> LayoutResult<()> {
        RESERVATIONS_UNTIL_FAILURE.with(|remaining| {
            let prior = remaining.replace(Some(after));
            let result = operation();
            remaining.set(prior);
            result
        })
    }

    fn point(x: f64, y: f64) -> RoutePoint {
        RoutePoint::new(x, y, Axis::Horizontal)
    }

    type Snapshot = [Vec<(f64, Vec<[f64; 2]>)>; 2];

    fn snapshot(trails: &Trails) -> Snapshot {
        trails.lines.each_ref().map(|lines| {
            lines
                .range((Unbounded, Unbounded))
                .map(|(fixed, line)| (fixed.0, line.spans().collect()))
                .collect()
        })
    }

    #[test]
    fn seed_publishes_nothing_on_allocation_failure() {
        let paths = [
            [point(0.0, 0.0), point(10.0, 0.0)],
            [point(4.0, -10.0), point(4.0, 0.0)],
            [point(0.0, 5.0), point(10.0, 5.0)],
            [point(4.0, 0.0), point(4.0, 10.0)],
        ];
        let tracks = paths.each_ref().map(|path| path.as_slice());
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let mut expected = Trails::default();
        expected.seed(&tracks, &mut work).unwrap();
        for fail_at in 0..32 {
            let mut trails = Trails::default();
            let result = with_failed_reservation(fail_at, || trails.seed(&tracks, &mut work));
            if result.is_ok() {
                assert!(fail_at >= 4);
                assert_eq!(snapshot(&trails), snapshot(&expected));
                return;
            }
            assert_eq!(result, Err(LayoutError::AllocationLimit));
            assert!(trails.is_empty(), "allocation {fail_at}");
            assert_eq!(snapshot(&trails), [Vec::new(), Vec::new()]);
            trails.seed(&tracks, &mut work).unwrap();
            assert_eq!(snapshot(&trails), snapshot(&expected));
        }
        panic!("seed did not reach a successful reservation sequence");
    }

    #[test]
    fn record_restores_rows_and_spans_on_allocation_failure() {
        let paths = [
            [point(0.0, 0.0), point(10.0, 0.0)],
            [point(0.0, 4.0), point(10.0, 4.0)],
        ];
        let tracks = paths.each_ref().map(|path| path.as_slice());
        let route = [
            point(0.0, 0.0),
            point(8.0, 0.0),
            point(8.0, 10.0),
            point(12.0, 10.0),
            point(12.0, 4.0),
            point(0.0, 4.0),
        ];
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let mut expected = Trails::default();
        expected.seed(&tracks, &mut work).unwrap();
        let before = snapshot(&expected);
        expected.record(&route, &mut work).unwrap();
        for fail_at in 0..32 {
            let mut trails = Trails::default();
            trails.seed(&tracks, &mut work).unwrap();
            let result = with_failed_reservation(fail_at, || trails.record(&route, &mut work));
            if result.is_ok() {
                assert!(fail_at >= 4);
                assert_eq!(snapshot(&trails), snapshot(&expected));
                return;
            }
            assert_eq!(result, Err(LayoutError::AllocationLimit));
            assert_eq!(snapshot(&trails), before, "allocation {fail_at}");
            assert_eq!(trails.lines[0].len(), 2);
            assert!(trails.lines[1].is_empty());
            trails.record(&route, &mut work).unwrap();
            assert_eq!(snapshot(&trails), snapshot(&expected));
        }
        panic!("record did not reach a successful reservation sequence");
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
        units: u64,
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
        fn charge(&mut self, units: u64) -> Result<(), WorkError> {
            self.units += units;
            Ok(())
        }
    }

    #[test]
    fn row_insertion_work_is_position_independent_and_rolls_back_on_interruption() {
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
        assert_eq!(units(-1.0), units(f64::from(ROWS)));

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
        for (index, (fixed, row)) in (0..ROWS).zip(trails.lines[0].range((Unbounded, Unbounded))) {
            assert_eq!(fixed.0, f64::from(index));
            assert!(row.spans().eq([[0.0, 10.0]]));
        }
        trails
            .record(&points, &mut Work::new(&mut NoopWorkControl))
            .unwrap();
        let (first, _) = trails.lines[0]
            .range((Unbounded, Unbounded))
            .next()
            .unwrap();
        assert_eq!(first.0, -1.0);
        assert!(
            trails.lines[0]
                .get(Ordinate::new(10.0))
                .unwrap()
                .spans()
                .eq([[0.0, 10.0], [0.0, 8.0]])
        );
        assert!(
            trails.lines[1]
                .get(Ordinate::new(8.0))
                .unwrap()
                .spans()
                .eq([[-1.0, 10.0]])
        );
    }
}
