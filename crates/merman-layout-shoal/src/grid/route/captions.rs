use super::*;
use crate::geom::{BoundsIndex, Bvh, BvhEntry};
use std::ops::ControlFlow::{Break, Continue};

const MERGE_DISTANCE: f64 = 0.5;
const LINES_PER_SIDE: usize = 12;
const BUCKETS_PER_SIDE: usize = 2 * LINES_PER_SIDE;

fn visit_bvh<T>(
    bvh: &Bvh<T>,
    query: Bounds,
    work: &mut Work<'_>,
    mut f: impl FnMut(&T, &mut Work<'_>) -> LayoutResult<bool>,
) -> LayoutResult<bool> {
    Ok(bvh
        .visit(|entry| -> LayoutResult<_> {
            work.visit(1)?;
            Ok(match entry {
                BvhEntry::Node(b) => Continue(query.overlaps(b)),
                BvhEntry::Item(item) => {
                    if f(item, work)? {
                        Break(())
                    } else {
                        Continue(true)
                    }
                }
            })
        })?
        .is_break())
}

#[derive(Clone, Copy, Default)]
struct AdjCandidate {
    cross: f64,
    offset: f64,
    bucket: f64,
}

#[derive(Default)]
struct SideCandidates {
    nearest: [AdjCandidate; BUCKETS_PER_SIDE],
    len: usize,
}

impl SideCandidates {
    fn insert(&mut self, c: AdjCandidate, work: &mut Work<'_>) -> LayoutResult<()> {
        if self.len == BUCKETS_PER_SIDE && c.bucket > self.nearest[self.len - 1].bucket {
            return Ok(());
        }
        work.visit(self.len.checked_ilog2().map_or(0, |n| n as usize + 1))?;
        let at = self.nearest[..self.len].partition_point(|e| e.bucket < c.bucket);
        if at < self.len && self.nearest[at].bucket == c.bucket {
            if (c.offset, c.cross) < (self.nearest[at].offset, self.nearest[at].cross) {
                self.nearest[at] = c;
            }
        } else {
            let end = self.len.min(BUCKETS_PER_SIDE - 1);
            work.visit(end - at + 1)?;
            self.nearest.copy_within(at..end, at + 1);
            self.nearest[at] = c;
            self.len = (self.len + 1).min(BUCKETS_PER_SIDE);
        }
        Ok(())
    }

    fn merge(&mut self, work: &mut Work<'_>) -> LayoutResult<()> {
        let mut len = 0;
        for i in 0..self.len {
            work.visit(1)?;
            let c = self.nearest[i];
            if len == 0 || c.offset - self.nearest[len - 1].offset >= MERGE_DISTANCE {
                self.nearest[len] = c;
                len += 1;
                if len == LINES_PER_SIDE {
                    break;
                }
            }
        }
        self.len = len;
        Ok(())
    }
}

/// Keep only nearby boundary lines, irrespective of the order in which an index found them.
struct AdjacentLines {
    anchor: f64,
    range: [f64; 2],
    sides: [SideCandidates; 2],
}

impl AdjacentLines {
    fn new(anchor: f64, range: [f64; 2]) -> Self {
        Self {
            anchor,
            range,
            sides: Default::default(),
        }
    }

    fn insert(&mut self, cross: f64, work: &mut Work<'_>) -> LayoutResult<()> {
        work.visit(1)?;
        if !(self.range[0]..=self.range[1]).contains(&cross) {
            return Ok(());
        }
        let offset = (cross - self.anchor).abs();
        let bucket = (offset / MERGE_DISTANCE).floor();
        if bucket.is_finite() {
            let c = AdjCandidate {
                cross,
                offset,
                bucket,
            };
            self.sides[usize::from(cross > self.anchor)].insert(c, work)?;
        }
        Ok(())
    }

    fn collect(mut self, seats: &mut Vec<f64>, work: &mut Work<'_>) -> LayoutResult<()> {
        for side in &mut self.sides {
            side.merge(work)?;
        }
        let [left, right] = &self.sides;
        let (mut li, mut ri) = (0, 0);
        while li < left.len || ri < right.len {
            work.visit(1)?;
            let cross = if li == left.len
                || (ri < right.len && left.nearest[li].offset > right.nearest[ri].offset)
            {
                ri += 1;
                right.nearest[ri - 1].cross
            } else {
                li += 1;
                left.nearest[li - 1].cross
            };
            push(seats, cross)?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum Shaft {
    Ortho(Bounds),
    Diagonal([Point; 2]),
}

impl Shaft {
    fn new(a: Point, b: Point, bounds: Bounds) -> Self {
        if a.x == b.x || a.y == b.y {
            Self::Ortho(bounds)
        } else {
            Self::Diagonal([a, b])
        }
    }

    fn bounds(self) -> Bounds {
        match self {
            Self::Ortho(b) => b,
            Self::Diagonal([a, b]) => Bounds::between(a, b),
        }
    }

    fn ink_span(self, line: SeatLine) -> Option<[f64; 2]> {
        match self {
            Self::Ortho(b) => line.ink_span(b),
            Self::Diagonal(pts) => {
                let d = DiagProj::new(pts, line.axis);
                let h = line.half[1 - line.axis];
                let band = [line.cross - h, line.cross + h];
                (band[0] < d.cross[1] && band[1] > d.cross[0])
                    .then(|| d.in_band(band).map(|a| line.expand_ink_span(a)))
                    .flatten()
            }
        }
    }

    fn foreign_span(self, line: SeatLine, reach: f64) -> Option<[f64; 2]> {
        match self {
            Self::Ortho(b) => line.foreign_span(b, reach),
            Self::Diagonal(pts) => DiagProj::new(pts, line.axis).tube_at(line.cross, reach),
        }
    }

    fn adjacent_span(self, line: SeatLine, area: Bounds) -> Option<[f64; 2]> {
        let [along, cross] = line.axes(area);
        match self {
            Self::Ortho(b) => area.overlaps(b).then(|| line.axes(b)[1]),
            Self::Diagonal(pts) => {
                let span = DiagProj::new(pts, 1 - line.axis).in_band(along)?;
                (span[0] <= cross[1] && cross[0] <= span[1]).then_some(span)
            }
        }
    }
}

/// Diagonal projected onto a candidate line's axes, ordered by its cross coordinate.
struct DiagProj {
    along: [f64; 2],
    cross: [f64; 2],
}

impl DiagProj {
    fn new(points: [Point; 2], axis: usize) -> Self {
        let [a, b] = points.map(|p| [p.x, p.y]);
        let (lo, hi) = if a[1 - axis] <= b[1 - axis] {
            (a, b)
        } else {
            (b, a)
        };
        Self {
            along: [lo[axis], hi[axis]],
            cross: [lo[1 - axis], hi[1 - axis]],
        }
    }

    fn at(&self, cross: f64) -> f64 {
        let ([a, b], [lo, hi]) = (self.along, self.cross);
        if cross <= lo {
            a
        } else if cross >= hi {
            b
        } else {
            let val = (b - a).mul_add((cross - lo) / (hi - lo), a);
            let (min_a, max_a) = (a.min(b), a.max(b));
            if min_a <= max_a {
                val.clamp(min_a, max_a)
            } else {
                val
            }
        }
    }

    fn in_band(&self, [lo, hi]: [f64; 2]) -> Option<[f64; 2]> {
        if lo > self.cross[1] || hi < self.cross[0] {
            return None;
        }
        let (a, b) = (self.at(lo), self.at(hi));
        Some([a.min(b), a.max(b)])
    }

    fn tube_at(&self, cross: f64, reach: f64) -> Option<[f64; 2]> {
        if reach == 0.0 {
            return self.in_band([cross; 2]);
        }
        let ([a, b], [lo, hi]) = (self.along, self.cross);
        if (lo - cross).max(cross - hi) > reach {
            return None;
        }
        let (dx, dy) = (b - a, hi - lo);
        let len = dx.hypot(dy);
        let (sa, sc) = (reach * (dy / len), reach * (-dx / len));
        let mut span = [f64::INFINITY, f64::NEG_INFINITY];
        for (end, at) in [(lo, a), (hi, b)] {
            let r = (cross - end).abs() / reach;
            if r <= 1.0 {
                let rad = reach * ((1.0 - r) * (1.0 + r)).sqrt();
                span = [span[0].min(at - rad), span[1].max(at + rad)];
            }
        }
        for dir in [-1.0, 1.0] {
            let at = sc.mul_add(-dir, cross);
            if at >= lo && at <= hi {
                let along = sa.mul_add(dir, self.at(at));
                span = [span[0].min(along), span[1].max(along)];
            }
        }
        (span[0] <= span[1]).then_some(span)
    }
}

#[derive(Clone, Copy)]
struct SolidObstacle {
    bounds: Bounds,
    is_frame: bool,
}

#[derive(Clone, Copy)]
struct RouteObstacle {
    shaft: Shaft,
    edge: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SeatMode {
    Beside,
    Inline,
    AcrossFrame,
    TightInline,
    AlongObstacles,
    Detached,
}

impl SeatMode {
    fn pad(self, clearance: f64) -> f64 {
        match self {
            Self::Beside => clearance,
            Self::Inline | Self::AcrossFrame => (clearance * 0.5).min(4.0),
            Self::TightInline | Self::AlongObstacles | Self::Detached => {
                (clearance * 0.25).min(1.5)
            }
        }
    }
}

struct Scene {
    solids: Bvh<SolidObstacle>,
    routes: Bvh<RouteObstacle>,
    labels: BoundsIndex,
    clearance: f64,
    card_grid: bool,
}

#[derive(Clone, Copy)]
struct Run {
    axis: usize,
    cross: f64,
    from: f64,
    to: f64,
}

impl Run {
    fn length(self) -> f64 {
        (self.to - self.from).abs()
    }
    fn at(self, d: f64) -> f64 {
        self.from + (self.to - self.from).signum() * d
    }
}

#[derive(Clone, Copy)]
struct CandidateRun {
    run: Run,
    ordinal: usize,
    start: f64,
    span: [f64; 2],
    preferred: f64,
    lower_cost: f64,
}

impl CandidateRun {
    fn arc(self, along: f64) -> f64 {
        self.start + (along - self.run.from).abs()
    }
    fn lower_cost(self, span: [f64; 2], target: f64) -> f64 {
        if !span[0].is_finite() || !span[1].is_finite() || span[0] > span[1] {
            return f64::INFINITY;
        }
        let [left, right] = span.map(|at| self.arc(at));
        let nearest = self.arc(self.run.from.clamp(span[0], span[1]));
        let farthest = left.max(right);
        if !nearest.is_finite() || !farthest.is_finite() || nearest > farthest {
            return f64::INFINITY;
        }
        (target - target.clamp(nearest, farthest)).abs()
    }
}

#[derive(Default)]
struct SearchScratch {
    runs: Vec<Run>,
    ordered: Vec<CandidateRun>,
    blocked: Vec<[f64; 2]>,
    seats: Vec<f64>,
}

impl SearchScratch {
    fn prepare(
        &mut self,
        points: &[RoutePoint],
        markers: [f64; 2],
        fraction: f64,
        work: &mut Work<'_>,
    ) -> LayoutResult<f64> {
        self.runs.clear();
        for leg in points.windows(2) {
            work.visit(1)?;
            let [a, b] = [leg[0], leg[1]];
            if a.x == b.x && a.y == b.y {
                continue;
            }
            let run = if a.y == b.y {
                Run {
                    axis: 0,
                    cross: a.y,
                    from: a.x,
                    to: b.x,
                }
            } else if a.x == b.x {
                Run {
                    axis: 1,
                    cross: a.x,
                    from: a.y,
                    to: b.y,
                }
            } else {
                return Err(LayoutError::InvalidInput(
                    "non-orthogonal grid caption route",
                ));
            };
            if let Some(prev) = self.runs.last_mut()
                && prev.axis == run.axis
                && prev.cross == run.cross
                && prev.to == run.from
                && (prev.from < prev.to) == (run.from < run.to)
            {
                prev.to = run.to;
            } else {
                push(&mut self.runs, run)?;
            }
        }
        work.visit(self.runs.len())?;
        let length: f64 = self.runs.iter().map(|r| r.length()).sum();
        if !length.is_finite() {
            return Err(PRECISION);
        }
        let first = markers[0].min(length);
        let last = (length - markers[1]).max(first);
        let target = (last - first).mul_add(fraction, first);
        let mut seen = 0.0;
        self.ordered.clear();
        for (ordinal, &run) in self.runs.iter().enumerate() {
            work.visit(1)?;
            let start = seen;
            seen += run.length();
            let (lo, hi) = (first.max(start), last.min(seen));
            if lo <= hi {
                let [a, b] = [run.at(lo - start), run.at(hi - start)];
                let span = [a.min(b), a.max(b)];
                let mut cand = CandidateRun {
                    run,
                    ordinal,
                    start,
                    span,
                    preferred: run.at(target.clamp(lo, hi) - start),
                    lower_cost: 0.0,
                };
                cand.lower_cost = cand.lower_cost(span, target);
                push(&mut self.ordered, cand)?;
            }
        }
        work.charge_sort(self.ordered.len())?;
        self.ordered.sort_unstable_by(|a, b| {
            a.lower_cost
                .total_cmp(&b.lower_cost)
                .then(a.ordinal.cmp(&b.ordinal))
        });
        Ok(target)
    }
}

/// Candidate centers move along a straight run, at a fixed offset from its shaft.
#[derive(Clone, Copy)]
struct SeatLine {
    axis: usize,
    span: [f64; 2],
    cross: f64,
    anchor_cross: f64,
    half: [f64; 2],
}

impl SeatLine {
    fn bounds(self, along: [f64; 2], cross: [f64; 2]) -> Bounds {
        if self.axis == 0 {
            Bounds { x: along, y: cross }
        } else {
            Bounds { x: cross, y: along }
        }
    }

    fn axes(self, r: Bounds) -> [[f64; 2]; 2] {
        if self.axis == 0 {
            [r.x, r.y]
        } else {
            [r.y, r.x]
        }
    }

    fn expand_ink_span(self, along: [f64; 2]) -> [f64; 2] {
        let h = self.half[self.axis];
        [(along[0] - h).next_up(), (along[1] + h).next_down()]
    }

    fn ink_span(self, r: Bounds) -> Option<[f64; 2]> {
        let [along, cross] = self.axes(r);
        let m = self.half[1 - self.axis];
        (cross[0] < self.cross + m && self.cross - m < cross[1])
            .then(|| self.expand_ink_span(along))
    }

    fn tether_span(self, r: Bounds) -> Option<[f64; 2]> {
        let [along, cross] = self.axes(r);
        (self.cross != self.anchor_cross
            && cross[1] > self.cross.min(self.anchor_cross)
            && cross[0] < self.cross.max(self.anchor_cross))
        .then_some(along)
    }

    fn foreign_span(self, r: Bounds, reach: f64) -> Option<[f64; 2]> {
        let [along, cross] = self.axes(r);
        let gap = (cross[0] - self.cross).max(self.cross - cross[1]).max(0.0);
        if gap > reach {
            return None;
        }
        let rad = if reach == 0.0 {
            0.0
        } else {
            reach * (1.0 - (gap / reach).powi(2)).sqrt()
        };
        Some([along[0] - rad, along[1] + rad])
    }
}

#[derive(Clone, Copy)]
struct SeatRequest {
    edge: usize,
    target: f64,
    size: Size,
}

impl Scene {
    fn add_caption(&mut self, ink: Bounds, work: &mut Work<'_>) -> LayoutResult<()> {
        self.labels.insert_with_work(ink, work)
    }

    fn closest_seat(
        &self,
        line: SeatLine,
        preferred: f64,
        mode: SeatMode,
        edge: usize,
        blocked: &mut Vec<[f64; 2]>,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<f64>> {
        blocked.clear();
        let [lo, hi] = line.span;
        if !lo.is_finite() || !hi.is_finite() || lo > hi {
            return Ok(None);
        }
        let desired = preferred.clamp(lo, hi);
        let mut desired_blocked = false;
        let mut block = |span: Option<[f64; 2]>| -> LayoutResult<bool> {
            if let Some([a, b]) = span
                && a <= b
                && b >= lo
                && a <= hi
            {
                if a <= lo && b >= hi {
                    return Ok(true);
                }
                desired_blocked |= a <= desired && desired <= b;
                push(blocked, [a, b])?;
            }
            Ok(false)
        };
        let (ha, hc) = (line.half[line.axis], line.half[1 - line.axis]);
        let ink = line.bounds([lo - ha, hi + ha], [line.cross - hc, line.cross + hc]);
        if !ink.finite()
            || self
                .labels
                .visit_overlaps_with_work(ink, work, |b, _| block(line.ink_span(b)))?
        {
            return Ok(None);
        }
        let tethered = mode != SeatMode::Detached;
        let solids_box = if tethered {
            ink.union(line.bounds(
                [lo, hi],
                [
                    line.anchor_cross.min(line.cross),
                    line.anchor_cross.max(line.cross),
                ],
            ))
        } else {
            ink
        };
        if visit_bvh(&self.solids, solids_box, work, |obs, _| {
            Ok(
                (!obs.is_frame || matches!(mode, SeatMode::Beside | SeatMode::Inline))
                    && (block(line.ink_span(obs.bounds))?
                        || (tethered && block(line.tether_span(obs.bounds))?)),
            )
        })? {
            return Ok(None);
        }
        let reach = (line.cross - line.anchor_cross).abs() + self.clearance.min(2.0);
        if !reach.is_finite() {
            return Ok(None);
        }
        let routes_box = ink.union(line.bounds(
            [lo - reach, hi + reach],
            [line.cross - reach, line.cross + reach],
        ));
        if visit_bvh(&self.routes, routes_box, work, |obs, _| {
            let foreign = obs.edge != edge;
            Ok(
                ((foreign || mode == SeatMode::Beside) && block(obs.shaft.ink_span(line))?)
                    || (foreign && block(obs.shaft.foreign_span(line, reach))?),
            )
        })? {
            return Ok(None);
        }
        if !desired_blocked {
            return Ok(Some(desired));
        }
        work.charge_sort(blocked.len())?;
        blocked.sort_unstable_by(|a, b| a[0].total_cmp(&b[0]).then_with(|| a[1].total_cmp(&b[1])));
        let mut best = None::<(f64, f64)>;
        let mut consider = |start, end| {
            if start <= end {
                let seat = preferred.clamp(start, end);
                let dist = (seat - preferred).abs();
                if best.is_none_or(|(old, _)| dist < old) {
                    best = Some((dist, seat));
                }
            }
        };
        let mut start = lo;
        for &[a, b] in blocked.iter() {
            work.visit(1)?;
            if b >= start {
                consider(start, a.next_down().min(hi));
                start = start.max(b.next_up());
                if start > hi {
                    break;
                }
            }
        }
        consider(start, hi);
        Ok(best.map(|(_, seat)| seat))
    }

    fn adjacent_range(&self, line: SeatLine, room: [f64; 2]) -> [f64; 2] {
        let h = line.half[1 - line.axis];
        let reach = 2.0 * h + self.clearance;
        [
            (line.cross - reach).max(room[0] + h),
            (line.cross + reach).min(room[1] - h),
        ]
    }

    fn adjacent_lines(
        &self,
        line: SeatLine,
        [low, high]: [f64; 2],
        edge: usize,
        seats: &mut Vec<f64>,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        if low > high || !low.is_finite() || !high.is_finite() {
            return Ok(());
        }
        let h = line.half[1 - line.axis];
        let along = [
            line.span[0] - line.half[line.axis],
            line.span[1] + line.half[line.axis],
        ];
        let area = line.bounds(along, [low - h, high + h]);
        let mut adjacent = AdjacentLines::new(line.cross, [low, high]);
        adjacent.insert(low, work)?;
        adjacent.insert(high, work)?;
        let mut border = |cross: [f64; 2], work: &mut Work<'_>| -> LayoutResult<()> {
            adjacent.insert((cross[0] - h).next_down(), work)?;
            adjacent.insert((cross[1] + h).next_up(), work)
        };
        visit_bvh(&self.solids, area, work, |obs, work| {
            if !obs.is_frame && area.overlaps(obs.bounds) {
                border(line.axes(obs.bounds)[1], work)?;
            }
            Ok(false)
        })?;
        if self.card_grid {
            visit_bvh(&self.routes, area, work, |obs, work| {
                if obs.edge != edge
                    && let Some(cross) = obs.shaft.adjacent_span(line, area)
                {
                    border(cross, work)?;
                }
                Ok(false)
            })?;
        }
        self.labels
            .visit_overlaps_with_work(area, work, |b, work| {
                border(line.axes(b)[1], work)?;
                Ok(false)
            })?;
        adjacent.collect(seats, work)
    }

    #[allow(clippy::too_many_arguments)]
    fn near_route(
        &self,
        points: &[RoutePoint],
        edge: usize,
        fraction: f64,
        markers: [f64; 2],
        size: Size,
        scope: Option<Bounds>,
        scratch: &mut SearchScratch,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Point>> {
        let clearance = 2.0 * self.clearance;
        if !(size.width + clearance).is_finite() || !(size.height + clearance).is_finite() {
            return Ok(None);
        }
        let req = SeatRequest {
            edge,
            target: scratch.prepare(points, markers, fraction, work)?,
            size,
        };
        let axis = if self.card_grid {
            [f64::NEG_INFINITY, f64::INFINITY]
        } else {
            [0.0, f64::INFINITY]
        };
        let root = Bounds { x: axis, y: axis };
        let room = scope.unwrap_or(root);
        let local = [
            SeatMode::Beside,
            SeatMode::Inline,
            SeatMode::AcrossFrame,
            SeatMode::TightInline,
            SeatMode::AlongObstacles,
        ];
        let relaxed = if self.card_grid && scope.is_some() {
            &local[..]
        } else {
            &[]
        };
        for (room, previous, modes) in [
            (room, None, &local[..]),
            (root, scope, relaxed),
            (
                if self.card_grid { root } else { room },
                None,
                &[SeatMode::Detached][..],
            ),
        ] {
            for &mode in modes {
                if (mode != SeatMode::TightInline || self.card_grid)
                    && let Some(seat) =
                        self.search_mode(req, mode, room, previous, scratch, work)?
                {
                    return Ok(Some(seat));
                }
            }
        }
        Ok(None)
    }

    fn search_mode(
        &self,
        req: SeatRequest,
        mode: SeatMode,
        room: Bounds,
        previous: Option<Bounds>,
        scratch: &mut SearchScratch,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Point>> {
        let pad = mode.pad(self.clearance);
        let half = [req.size.width / 2.0 + pad, req.size.height / 2.0 + pad];
        if !half.into_iter().all(f64::is_finite) {
            return Ok(None);
        }
        let mut best = None::<(f64, usize, Point)>;
        for &cand in &scratch.ordered {
            work.visit(1)?;
            if best.is_some_and(|(cost, _, _)| cand.lower_cost > cost) {
                break;
            }
            let (run, axis) = (cand.run, cand.run.axis);
            let across = half[1 - axis];
            let (along_room, cross_room) = if axis == 0 {
                (room.x, room.y)
            } else {
                (room.y, room.x)
            };
            let span = [
                cand.span[0].max(along_room[0] + half[axis]),
                cand.span[1].min(along_room[1] - half[axis]),
            ];
            if !span[0].is_finite() || !span[1].is_finite() || span[0] > span[1] {
                continue;
            }
            let along_cost = cand.lower_cost(span, req.target);
            let can_win = |cost, best: Option<(f64, usize, Point)>| {
                best.is_none_or(|(old, ord, _)| (cost, cand.ordinal) < (old, ord))
            };
            if !can_win(along_cost, best) {
                continue;
            }
            let line = SeatLine {
                axis,
                span,
                cross: run.cross,
                anchor_cross: run.cross,
                half,
            };
            let previous_cross = previous.and_then(|r| {
                let [a, c] = line.axes(r);
                (span[0] >= a[0] + half[axis] && span[1] <= a[1] - half[axis]).then_some(c)
            });
            let seats: &[f64] = match mode {
                SeatMode::Beside => &[
                    (run.cross - across).next_down(),
                    (run.cross + across).next_up(),
                ],
                SeatMode::AlongObstacles => {
                    let range = self.adjacent_range(line, cross_room);
                    if previous_cross.is_some_and(|r| self.adjacent_range(line, r) == range) {
                        continue;
                    }
                    scratch.seats.clear();
                    self.adjacent_lines(line, range, req.edge, &mut scratch.seats, work)?;
                    &scratch.seats
                }
                SeatMode::Detached => &[
                    run.cross - 120.0,
                    run.cross + 120.0,
                    run.cross - 180.0,
                    run.cross + 180.0,
                    run.cross - 240.0,
                    run.cross + 240.0,
                ],
                _ => &[run.cross],
            };
            for &cross in seats {
                work.visit(1)?;
                let offset = (cross - run.cross).abs();
                if !can_win(along_cost + offset, best) {
                    if mode == SeatMode::AlongObstacles {
                        break;
                    }
                    continue;
                }
                if cross < cross_room[0] + across
                    || cross > cross_room[1] - across
                    || (mode != SeatMode::AlongObstacles
                        && previous_cross
                            .is_some_and(|r| cross >= r[0] + across && cross <= r[1] - across))
                {
                    continue;
                }
                if let Some(at) = self.closest_seat(
                    SeatLine { cross, ..line },
                    cand.preferred,
                    mode,
                    req.edge,
                    &mut scratch.blocked,
                    work,
                )? {
                    let dist = (cand.arc(at) - req.target).abs() + offset;
                    if can_win(dist, best) {
                        let mut coords = [cross; 2];
                        coords[axis] = at;
                        best = Some((dist, cand.ordinal, point(coords)));
                    }
                }
            }
        }
        Ok(best.map(|(_, _, seat)| seat))
    }
}

pub(super) fn place(
    context: &Routing<'_>,
    plan: &Plan,
    routes: &mut [EdgeGeometry],
    junction_wires: &[JunctionWires],
    card_grid: bool,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    let root = context.hierarchy.root();
    let solid_cap = context
        .drawing
        .nodes
        .len()
        .saturating_add(context.drawing.groups.len().saturating_mul(5))
        .saturating_add(plan.sites.len());
    work.charge(solid_cap)?;
    let mut solids = reserved(solid_cap)?;
    for &r in &context.drawing.nodes {
        work.visit(1)?;
        solids.push(SolidObstacle {
            bounds: Bounds::of(r),
            is_frame: false,
        });
    }
    for (group, geom) in context.drawing.groups.iter().enumerate() {
        work.visit(1)?;
        if let Some(title) = context.title(group) {
            push(
                &mut solids,
                SolidObstacle {
                    bounds: Bounds::of(title),
                    is_frame: false,
                },
            )?;
        }
        let Bounds { x, y } = Bounds::of(geom.rect);
        for bounds in [
            Bounds { x, y: [y[0]; 2] },
            Bounds { x, y: [y[1]; 2] },
            Bounds { x: [x[0]; 2], y },
            Bounds { x: [x[1]; 2], y },
        ] {
            push(
                &mut solids,
                SolidObstacle {
                    bounds,
                    is_frame: true,
                },
            )?;
        }
    }
    for site in &plan.sites {
        work.visit(1)?;
        let side = if site.inner {
            opposite(site.side)
        } else {
            site.side
        };
        if let Some(bounds) = Bounds::marker_footprint(site.at, side, site.marker) {
            push(
                &mut solids,
                SolidObstacle {
                    bounds,
                    is_frame: false,
                },
            )?;
        }
    }
    work.charge(routes.len().saturating_mul(2))?;
    let mut route_obstacles = reserved(routes.len().saturating_mul(2))?;
    let mut lengths = filled(routes.len(), 0.0)?;
    for (edge, route) in routes.iter().enumerate() {
        work.visit(1)?;
        let mut prev = None;
        for leg in route.points.windows(2) {
            work.visit(1)?;
            let (a, b) = (position(leg[0]), position(leg[1]));
            let bounds = Bounds::between(a, b);
            lengths[edge] += (bounds.x[1] - bounds.x[0]) + (bounds.y[1] - bounds.y[0]);
            let shaft = Shaft::new(a, b, bounds);
            if let (Some(Shaft::Ortho(run)), Shaft::Ortho(b)) = (&mut prev, shaft)
                && ((run.x == b.x && run.x[0] == run.x[1])
                    || (run.y == b.y && run.y[0] == run.y[1]))
            {
                *run = run.union(b);
            } else if let Some(shaft) = prev.replace(shaft) {
                push(&mut route_obstacles, RouteObstacle { shaft, edge })?;
            }
        }
        if let Some(shaft) = prev {
            push(&mut route_obstacles, RouteObstacle { shaft, edge })?;
        }
    }
    for wires in junction_wires {
        let edge = wires.edge.0 as usize;
        for leg in wires.points.iter().flat_map(|pts| pts.windows(2)) {
            work.visit(1)?;
            let (a, b) = (position(leg[0]), position(leg[1]));
            push(
                &mut route_obstacles,
                RouteObstacle {
                    shaft: Shaft::new(a, b, Bounds::between(a, b)),
                    edge,
                },
            )?;
        }
    }
    let mut scene = Scene {
        solids: Bvh::build_with_work(solids, |o| o.bounds, work)?,
        routes: Bvh::build_with_work(route_obstacles, |o| o.shaft.bounds(), work)?,
        labels: BoundsIndex::default(),
        clearance: context.metrics.label_clearance,
        card_grid,
    };
    let mut bottom = [scene.solids.root_bounds(), scene.routes.root_bounds()]
        .into_iter()
        .flatten()
        .fold(context.drawing.bounds.height, |acc, b| acc.max(b.y[1]));
    let mut scratch = SearchScratch::default();
    let mut labelled = Vec::new();
    for &scope in context.hierarchy.order.iter().rev() {
        work.visit(1)?;
        let bounds = Bounds::of(context.bounds(scope));
        let constraint = (scope != root).then_some(bounds);
        labelled.clear();
        for part in &plan.scopes[scope] {
            work.visit(1)?;
            if part.labels.iter().any(Option::is_some) {
                push(&mut labelled, part)?;
            }
        }
        work.charge_sort(labelled.len())?;
        labelled.sort_unstable_by(|a, b| {
            lengths[a.edge]
                .total_cmp(&lengths[b.edge])
                .then(a.edge.cmp(&b.edge))
        });
        for &part in &labelled {
            work.visit(1)?;
            let edge = part.edge;
            let spec = &context.graph.edges[edge];
            let route = &mut routes[edge];
            let markers = [spec.start_marker.length, spec.end_marker.length];
            for ((size, fraction), center) in part.labels.into_iter().zip([0.5, 0.15, 0.85]).zip([
                &mut route.label_center,
                &mut route.start_label_center,
                &mut route.end_label_center,
            ]) {
                let Some(size) = size else { continue };
                let mut seat = scene.near_route(
                    &route.points,
                    edge,
                    fraction,
                    markers,
                    size,
                    constraint,
                    &mut scratch,
                    work,
                )?;
                if seat.is_none() && card_grid {
                    continue;
                }
                let half = [
                    size.width / 2.0 + scene.clearance,
                    size.height / 2.0 + scene.clearance,
                ];
                let y = bounds.y[1] - context.metrics.margin() - size.height / 2.0;
                let [lo, hi] = [bounds.x[0] + half[0], bounds.x[1] - half[0]];
                let preferred_x = route
                    .points
                    .first()
                    .zip(route.points.last())
                    .map_or(bounds.x[0].midpoint(bounds.x[1]), |(a, b)| {
                        a.x.midpoint(b.x)
                    });
                if seat.is_none() && lo <= hi {
                    let line = SeatLine {
                        axis: 0,
                        span: [lo, hi],
                        cross: y,
                        anchor_cross: y,
                        half,
                    };
                    seat = scene
                        .closest_seat(
                            line,
                            preferred_x,
                            SeatMode::Detached,
                            edge,
                            &mut scratch.blocked,
                            work,
                        )?
                        .map(|x| Point { x, y });
                    if seat.is_none() && scope != root && spec.source == spec.target {
                        // Another loop caption can occupy the bottom row of the shared band.
                        let x = preferred_x.clamp(lo, hi);
                        let line = SeatLine {
                            axis: 1,
                            span: [bounds.y[0] + half[1], y],
                            cross: x,
                            anchor_cross: x,
                            half,
                        };
                        seat = scene
                            .closest_seat(
                                line,
                                y,
                                SeatMode::Detached,
                                edge,
                                &mut scratch.blocked,
                                work,
                            )?
                            .map(|y| Point { x, y });
                    }
                }
                let at = seat.unwrap_or(Point {
                    x: preferred_x.max(half[0]),
                    y: bottom + scene.clearance + size.height / 2.0,
                });
                let ink = Bounds::centered(at, size);
                if !ink.finite() {
                    return Err(PRECISION);
                }
                bottom = bottom.max(ink.y[1]);
                *center = Some(at);
                scene.add_caption(ink, work)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{KnotKind, NoopWorkControl};

    #[test]
    fn nonfinite_offsets_do_not_enter_adjacent_lines() {
        let mut noop = NoopWorkControl;
        let mut work = Work::new(&mut noop);
        let mut lines = AdjacentLines::new(0.0, [f64::NEG_INFINITY, f64::INFINITY]);
        for at in [f64::NAN, -2.0, f64::INFINITY, f64::MAX, 3.0] {
            lines.insert(at, &mut work).unwrap();
        }
        let mut seats = Vec::new();
        lines.collect(&mut seats, &mut work).unwrap();
        assert_eq!(seats, [-2.0, 3.0]);
    }

    #[test]
    fn lines_are_bounded_merged_and_independent_of_obstacle_order() {
        let collect = |input: &mut dyn Iterator<Item = f64>| {
            let mut noop = NoopWorkControl;
            let mut work = Work::new(&mut noop);
            let mut lines = AdjacentLines::new(0.0, [-100.0, 100.0]);
            for at in input {
                lines.insert(at, &mut work).unwrap();
            }
            let mut found = Vec::new();
            lines.collect(&mut found, &mut work).unwrap();
            found
        };
        let input = (-300..=300).map(|i| i as f64 * 0.13);
        let found = collect(&mut input.clone());
        assert_eq!(found, collect(&mut input.rev()));
        assert_eq!(found.len(), 2 * LINES_PER_SIDE);
        assert_eq!(found[0], 0.0);
        assert!(found.windows(2).all(|v| v[0].abs() <= v[1].abs()));
        for positive in [false, true] {
            let mut last = f64::NEG_INFINITY;
            for at in found.iter().copied().filter(|at| (*at > 0.0) == positive) {
                assert!(at.abs() - last >= MERGE_DISTANCE);
                last = at.abs();
            }
        }
    }

    #[test]
    fn diagonal_projects_ink_affinity_and_candidate_boundaries_in_both_axes() {
        let a = Point { x: 0.0, y: 100.0 };
        let b = Point { x: 100.0, y: 0.0 };
        for points in [[a, b], [b, a]] {
            for axis in [0, 1] {
                let shaft = Shaft::Diagonal(points);
                let line = SeatLine {
                    axis,
                    span: [0.0, 100.0],
                    cross: 40.0,
                    anchor_cross: 40.0,
                    half: [5.0; 2],
                };
                assert_eq!(
                    shaft.ink_span(line),
                    Some([50.0_f64.next_up(), 70.0_f64.next_down()])
                );
                let [lo, hi] = shaft.foreign_span(line, 10.0).unwrap();
                let radius = 10.0 * std::f64::consts::SQRT_2;
                assert!((lo - (60.0 - radius)).abs() < 1e-12);
                assert!((hi - (60.0 + radius)).abs() < 1e-12);
                let area = line.bounds([30.0, 40.0], [20.0, 80.0]);
                assert_eq!(shaft.adjacent_span(line, area), Some([60.0, 70.0]));
                assert_eq!(
                    shaft.adjacent_span(line, line.bounds([30.0, 40.0], [20.0, 50.0])),
                    None
                );
                let beside_end = SeatLine {
                    cross: -6.0,
                    ..line
                };
                assert_eq!(shaft.foreign_span(beside_end, 6.0), Some([100.0; 2]));
            }
        }
    }

    #[test]
    fn diagonal_does_not_block_a_caption_in_the_empty_corner_of_its_envelope() {
        let mut noop = NoopWorkControl;
        let mut work = Work::new(&mut noop);
        let routes = vec![RouteObstacle {
            shaft: Shaft::Diagonal([Point { x: 0.0, y: 0.0 }, Point { x: 400.0, y: 400.0 }]),
            edge: 1,
        }];
        let scene = Scene {
            solids: Bvh::build_with_work(Vec::new(), |obs: &SolidObstacle| obs.bounds, &mut work)
                .unwrap(),
            routes: Bvh::build_with_work(routes, |obs| obs.shaft.bounds(), &mut work).unwrap(),
            labels: Default::default(),
            clearance: 8.0,
            card_grid: true,
        };
        let route = [
            knot(Point { x: 100.0, y: 300.0 }, Axis::Horizontal),
            knot(Point { x: 200.0, y: 300.0 }, Axis::Horizontal),
        ];
        let seat = scene
            .near_route(
                &route,
                0,
                0.5,
                [0.0, 0.0],
                Size {
                    width: 30.0,
                    height: 20.0,
                },
                None,
                &mut SearchScratch::default(),
                &mut work,
            )
            .unwrap()
            .unwrap();
        assert_eq!(
            seat,
            Point {
                x: 150.0,
                y: 282.0_f64.next_down()
            }
        );
    }

    #[test]
    fn card_caption_can_leave_its_scope_before_detaching_from_the_route() {
        let mut noop = NoopWorkControl;
        let mut work = Work::new(&mut noop);
        let scene = Scene {
            solids: Bvh::build_with_work(
                vec![SolidObstacle {
                    bounds: Bounds {
                        x: [0.0, 600.0],
                        y: [200.0, 325.0],
                    },
                    is_frame: false,
                }],
                |obs| obs.bounds,
                &mut work,
            )
            .unwrap(),
            routes: Bvh::build_with_work(
                Vec::new(),
                |obs: &RouteObstacle| obs.shaft.bounds(),
                &mut work,
            )
            .unwrap(),
            labels: Default::default(),
            clearance: 8.0,
            card_grid: true,
        };
        let route = [
            knot(Point { x: 100.0, y: 200.0 }, Axis::Horizontal),
            knot(Point { x: 400.0, y: 200.0 }, Axis::Horizontal),
        ];
        let seat = scene
            .near_route(
                &route,
                0,
                0.5,
                [0.0, 0.0],
                Size {
                    width: 160.0,
                    height: 50.0,
                },
                Some(Bounds {
                    x: [0.0, 600.0],
                    y: [200.0, 500.0],
                }),
                &mut SearchScratch::default(),
                &mut work,
            )
            .unwrap()
            .unwrap();
        assert_eq!(
            seat,
            Point {
                x: 250.0,
                y: 167.0_f64.next_down()
            }
        );
    }

    #[test]
    fn parallel_route_captions_do_not_jump_across_foreign_wires() {
        let mut noop = NoopWorkControl;
        let mut work = Work::new(&mut noop);
        let solids = vec![SolidObstacle {
            bounds: Bounds {
                x: [310.0, 390.0],
                y: [100.0, 155.0],
            },
            is_frame: false,
        }];
        let routes = vec![
            RouteObstacle {
                shaft: Shaft::Ortho(Bounds {
                    x: [200.0, 500.0],
                    y: [160.4, 160.4],
                }),
                edge: 0,
            },
            RouteObstacle {
                shaft: Shaft::Ortho(Bounds {
                    x: [200.0, 500.0],
                    y: [167.4, 167.4],
                }),
                edge: 1,
            },
        ];
        let mut scene = Scene {
            solids: Bvh::build_with_work(solids, |obs| obs.bounds, &mut work).unwrap(),
            routes: Bvh::build_with_work(routes, |obs| obs.shaft.bounds(), &mut work).unwrap(),
            labels: BoundsIndex::default(),
            clearance: 8.0,
            card_grid: true,
        };
        let route0 = [
            RoutePoint {
                x: 200.0,
                y: 160.4,
                axis: Axis::Horizontal,
                kind: KnotKind::Free,
            },
            RoutePoint {
                x: 500.0,
                y: 160.4,
                axis: Axis::Horizontal,
                kind: KnotKind::Free,
            },
        ];
        let route1 = [
            RoutePoint {
                x: 200.0,
                y: 167.4,
                axis: Axis::Horizontal,
                kind: KnotKind::Free,
            },
            RoutePoint {
                x: 500.0,
                y: 167.4,
                axis: Axis::Horizontal,
                kind: KnotKind::Free,
            },
        ];
        let size = Size {
            width: 80.0,
            height: 20.0,
        };
        let mut scratch = SearchScratch::default();
        let seat0 = scene
            .near_route(
                &route0,
                0,
                0.5,
                [0.0, 0.0],
                size,
                None,
                &mut scratch,
                &mut work,
            )
            .unwrap()
            .expect("edge 0 should seat on its own side");
        assert!(
            seat0.y < 160.4,
            "edge 0 caption jumped across edge 1 (y=167.4) to y={}",
            seat0.y
        );
        scene
            .add_caption(Bounds::centered(seat0, size), &mut work)
            .unwrap();

        let seat1 = scene
            .near_route(
                &route1,
                1,
                0.5,
                [0.0, 0.0],
                size,
                None,
                &mut scratch,
                &mut work,
            )
            .unwrap()
            .expect("edge 1 should seat on its own side");
        assert!(
            seat1.y > 167.4,
            "edge 1 caption jumped across edge 0 (y=160.4) to y={}",
            seat1.y
        );
    }

    #[test]
    fn trapped_center_wire_cannot_use_a_foreign_shaft_for_its_caption() {
        let mut noop = NoopWorkControl;
        let mut work = Work::new(&mut noop);
        let routes = vec![
            RouteObstacle {
                shaft: Shaft::Ortho(Bounds {
                    x: [100.0, 400.0],
                    y: [160.0, 160.0],
                }),
                edge: 0,
            },
            RouteObstacle {
                shaft: Shaft::Ortho(Bounds {
                    x: [100.0, 400.0],
                    y: [167.0, 167.0],
                }),
                edge: 1,
            },
            RouteObstacle {
                shaft: Shaft::Ortho(Bounds {
                    x: [100.0, 400.0],
                    y: [174.0, 174.0],
                }),
                edge: 2,
            },
        ];
        let scene = Scene {
            solids: Bvh::build_with_work(Vec::new(), |obs: &SolidObstacle| obs.bounds, &mut work)
                .unwrap(),
            routes: Bvh::build_with_work(routes, |obs| obs.shaft.bounds(), &mut work).unwrap(),
            labels: BoundsIndex::default(),
            clearance: 8.0,
            card_grid: true,
        };
        let center_route = [
            RoutePoint {
                x: 100.0,
                y: 167.0,
                axis: Axis::Horizontal,
                kind: KnotKind::Free,
            },
            RoutePoint {
                x: 400.0,
                y: 167.0,
                axis: Axis::Horizontal,
                kind: KnotKind::Free,
            },
        ];
        let size = Size {
            width: 90.0,
            height: 24.0,
        };
        let mut scratch = SearchScratch::default();
        let seat = scene
            .near_route(
                &center_route,
                1,
                0.5,
                [0.0, 0.0],
                size,
                None,
                &mut scratch,
                &mut work,
            )
            .unwrap();
        assert!(seat.is_none(), "seat {seat:?} would cross a foreign shaft");
    }

    #[test]
    fn non_finite_caption_dimensions_do_not_panic() {
        let mut noop = NoopWorkControl;
        let mut work = Work::new(&mut noop);
        let scene = Scene {
            solids: Bvh::build_with_work(Vec::new(), |obs: &SolidObstacle| obs.bounds, &mut work)
                .unwrap(),
            routes: Bvh::build_with_work(
                Vec::new(),
                |obs: &RouteObstacle| obs.shaft.bounds(),
                &mut work,
            )
            .unwrap(),
            labels: BoundsIndex::default(),
            clearance: f64::MAX,
            card_grid: true,
        };
        let route = [
            RoutePoint {
                x: 10.0,
                y: 20.0,
                axis: Axis::Horizontal,
                kind: KnotKind::Free,
            },
            RoutePoint {
                x: 200.0,
                y: 20.0,
                axis: Axis::Horizontal,
                kind: KnotKind::Free,
            },
        ];
        let mut scratch = SearchScratch::default();
        let seat = scene
            .near_route(
                &route,
                0,
                0.5,
                [0.0, 0.0],
                Size {
                    width: 1e308,
                    height: 20.0,
                },
                None,
                &mut scratch,
                &mut work,
            )
            .unwrap();
        assert!(seat.is_none());
    }

    #[test]
    fn congested_caption_uses_extended_local_rescue_within_local_radius() {
        let mut noop = NoopWorkControl;
        let mut work = Work::new(&mut noop);
        let solids = vec![
            SolidObstacle {
                bounds: Bounds {
                    x: [0.0, 600.0],
                    y: [0.0, 195.0],
                },
                is_frame: false,
            },
            SolidObstacle {
                bounds: Bounds {
                    x: [0.0, 600.0],
                    y: [205.0, 325.0],
                },
                is_frame: false,
            },
        ];
        let routes = vec![RouteObstacle {
            shaft: Shaft::Ortho(Bounds {
                x: [100.0, 400.0],
                y: [200.0, 200.0],
            }),
            edge: 0,
        }];
        let scene = Scene {
            solids: Bvh::build_with_work(solids, |obs| obs.bounds, &mut work).unwrap(),
            routes: Bvh::build_with_work(routes, |obs| obs.shaft.bounds(), &mut work).unwrap(),
            labels: BoundsIndex::default(),
            clearance: 8.0,
            card_grid: true,
        };
        let route = [
            RoutePoint {
                x: 100.0,
                y: 200.0,
                axis: Axis::Horizontal,
                kind: KnotKind::Free,
            },
            RoutePoint {
                x: 400.0,
                y: 200.0,
                axis: Axis::Horizontal,
                kind: KnotKind::Free,
            },
        ];
        let mut scratch = SearchScratch::default();
        let seat = scene
            .near_route(
                &route,
                0,
                0.5,
                [0.0, 0.0],
                Size {
                    width: 160.0,
                    height: 50.0,
                },
                None,
                &mut scratch,
                &mut work,
            )
            .unwrap()
            .expect("extended local rescue should find the open pocket at y ~ 360");
        assert!(
            seat.y >= 350.0 && seat.y <= 400.0,
            "expected extended local seat near y=360, got {seat:?}"
        );
    }

    #[test]
    fn tight_scope_clipping_candidate_span_empty_does_not_panic() {
        let mut noop = NoopWorkControl;
        let mut work = Work::new(&mut noop);
        let scene = Scene {
            solids: Bvh::build_with_work(Vec::new(), |obs: &SolidObstacle| obs.bounds, &mut work)
                .unwrap(),
            routes: Bvh::build_with_work(
                Vec::new(),
                |obs: &RouteObstacle| obs.shaft.bounds(),
                &mut work,
            )
            .unwrap(),
            labels: BoundsIndex::default(),
            clearance: 8.0,
            card_grid: true,
        };
        let route = [
            knot(Point { x: 100.0, y: 120.0 }, Axis::Horizontal),
            knot(Point { x: 140.0, y: 120.0 }, Axis::Horizontal),
        ];
        // Container width is 80px while caption width + padding requires >120px along the run,
        // clipping cand.span into an empty interval (span[0] > span[1]).
        let tight_scope = Some(Bounds {
            x: [80.0, 160.0],
            y: [80.0, 160.0],
        });
        let mut scratch = SearchScratch::default();
        let seat = scene
            .near_route(
                &route,
                0,
                0.5,
                [0.0, 0.0],
                Size {
                    width: 140.0,
                    height: 24.0,
                },
                tight_scope,
                &mut scratch,
                &mut work,
            )
            .unwrap();
        // Relaxed root pass (card_grid = true) seats the caption without panicking.
        assert!(seat.is_some());

        // Also check non-card_grid (Architecture) where the tight scope stays enforced.
        let arch_scene = Scene {
            card_grid: false,
            ..scene
        };
        let arch_seat = arch_scene
            .near_route(
                &route,
                0,
                0.5,
                [0.0, 0.0],
                Size {
                    width: 140.0,
                    height: 24.0,
                },
                tight_scope,
                &mut scratch,
                &mut work,
            )
            .unwrap();
        assert!(arch_seat.is_none());

        // Defensive guard inside CandidateRun::lower_cost itself.
        let cand = CandidateRun {
            run: Run {
                axis: 0,
                cross: 120.0,
                from: 100.0,
                to: 140.0,
            },
            ordinal: 0,
            start: 0.0,
            span: [100.0, 140.0],
            preferred: 120.0,
            lower_cost: 0.0,
        };
        assert_eq!(cand.lower_cost([150.0, 90.0], 20.0), f64::INFINITY);
        assert_eq!(cand.lower_cost([f64::NAN, 140.0], 20.0), f64::INFINITY);
    }
}
