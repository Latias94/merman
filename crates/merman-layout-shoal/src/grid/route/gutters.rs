//! Connect fixed lead ends through the measured placement grid when visibility is exhausted.

use super::*;
use crate::MIN_MARKER_LEAD;
use crate::geom::BoundsIndex;

pub(super) struct LaneUse {
    bounds: BoundsIndex,
    spacing: f64,
}

impl LaneUse {
    pub(super) fn new(spacing: f64) -> Self {
        Self {
            bounds: BoundsIndex::default(),
            spacing,
        }
    }

    pub(super) fn spacing(&self) -> f64 {
        self.spacing
    }

    pub(super) fn record(
        &mut self,
        points: &[RoutePoint],
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        let mut previous: Option<OrthoSegment> = None;
        for leg in points.windows(2) {
            work.visit(1)?;
            let segment = OrthoSegment::between(leg[0], leg[1]);
            if let (Some(previous), Some(segment)) = (&mut previous, segment)
                && previous.axis == segment.axis
                && previous.fixed == segment.fixed
            {
                previous.min = previous.min.min(segment.min);
                previous.max = previous.max.max(segment.max);
            } else if let Some(segment) = std::mem::replace(&mut previous, segment) {
                self.bounds.insert_with_work(lane_bounds(segment), work)?;
            }
        }
        if let Some(segment) = previous {
            self.bounds.insert_with_work(lane_bounds(segment), work)?;
        }
        Ok(())
    }

    pub(super) fn vacant(&self, path: &[RoutePoint], work: &mut Work<'_>) -> LayoutResult<bool> {
        Ok(self.available_crossings(path, false, work)?.is_some())
    }

    /// Count proper crossings in the same index visit that checks parallel clearance.
    fn available_crossings(
        &self,
        path: &[RoutePoint],
        score: bool,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<usize>> {
        let mut crossings = 0;
        for leg in path.windows(2) {
            work.visit(1)?;
            if let Some(segment) = OrthoSegment::between(leg[0], leg[1])
                && self.occupied(segment, score.then_some(&mut crossings), work)?
            {
                return Ok(None);
            }
        }
        Ok(Some(crossings))
    }

    fn occupied(
        &self,
        segment: OrthoSegment,
        mut crossings: Option<&mut usize>,
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        let mut query = lane_bounds(segment);
        let parallel = match segment.axis {
            Axis::Horizontal => &mut query.y,
            Axis::Vertical => &mut query.x,
        };
        *parallel = [segment.fixed - self.spacing, segment.fixed + self.spacing];
        self.bounds
            .visit_overlaps_with_work(query, work, |occupied, _| {
                let (along, across) = match segment.axis {
                    Axis::Horizontal => (occupied.x, occupied.y),
                    Axis::Vertical => (occupied.y, occupied.x),
                };
                if across[0] == across[1] {
                    let overlap = segment.max.min(along[1]) - segment.min.max(along[0]);
                    let gap = (across[0] - segment.fixed).abs();
                    return Ok(gap == 0.0 && overlap > 0.0 || gap < self.spacing && overlap >= 12.0);
                }
                if let Some(count) = crossings.as_deref_mut()
                    && segment.min < along[0]
                    && along[0] < segment.max
                    && across[0] < segment.fixed
                    && segment.fixed < across[1]
                {
                    *count += 1;
                }
                Ok(false)
            })
    }

    /// Move an occupied run within its current corridor, keeping both terminal leads fixed.
    pub(super) fn separate(
        &self,
        path: &[RoutePoint],
        router: &OrthoRouter,
        span: GutterSpan<'_>,
        shorten_border_leads: [bool; 2],
        bounds: Rect,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Vec<RoutePoint>>> {
        let sides = span.leads.map(|(_, side)| side);
        for (index, leg) in path.windows(2).enumerate() {
            work.visit(1)?;
            let Some(segment) = OrthoSegment::between(leg[0], leg[1]) else {
                continue;
            };
            let end = index + 1;
            let translate = |mut point: RoutePoint, delta| {
                match segment.axis {
                    Axis::Horizontal => point.y += delta,
                    Axis::Vertical => point.x += delta,
                }
                point
            };
            let joins = [
                index.checked_sub(1).map(|prev| (path[prev], leg[0])),
                path.get(end + 1).map(|&next| (leg[1], next)),
            ];
            if segment.max - segment.min < 12.0
                || joins.into_iter().flatten().any(|(a, b)| {
                    OrthoSegment::between(a, b).is_none_or(|join| join.axis == segment.axis)
                })
                || !self.occupied(segment, None, work)?
            {
                continue;
            }
            let mut candidate = reserved(path.len() + 2)?;
            for offset in [
                self.spacing,
                -self.spacing,
                2.0 * self.spacing,
                -2.0 * self.spacing,
            ] {
                let moved = [translate(leg[0], offset), translate(leg[1], offset)];
                let shorten = |slot: usize| {
                    let (axis, sign) = normal(sides[slot]);
                    let at = position(moved[slot]);
                    let contact = span.contacts[slot];
                    let distance = [at.x - contact.x, at.y - contact.y][axis] * sign as f64;
                    shorten_border_leads[slot]
                        && cross(sides[slot], at) == cross(sides[slot], contact)
                        && distance >= MIN_MARKER_LEAD
                        && !leaves(sides[slot], leg[slot], moved[slot])
                };
                let first = index + usize::from(index == 0 && !shorten(0));
                let last = end + usize::from(end + 1 < path.len() || shorten(1));
                candidate.clear();
                work.charge(path.len() + 2)?;
                candidate.extend_from_slice(&path[..first]);
                candidate.extend(moved);
                candidate.extend_from_slice(&path[last..]);
                if simple_candidate(&candidate, span.contacts)
                    && self.vacant(&candidate, work)?
                    && clear(router, &candidate, bounds, sides, work)?
                    && span.clears_runways(&candidate, work)?
                {
                    return Ok(Some(candidate));
                }
            }
        }
        Ok(None)
    }
}

fn lane_bounds(segment: OrthoSegment) -> Bounds {
    let (along, cross) = ([segment.min, segment.max], [segment.fixed; 2]);
    match segment.axis {
        Axis::Horizontal => Bounds { x: along, y: cross },
        Axis::Vertical => Bounds { x: cross, y: along },
    }
}

#[derive(Clone, Copy)]
pub(super) struct GutterSpan<'a> {
    pub(super) leads: [(RoutePoint, Side); 2],
    pub(super) contacts: [Point; 2],
    pub(super) prefer_row_gutter: bool,
    pub(super) runways: Option<(&'a runways::Runways, usize)>,
}

impl GutterSpan<'_> {
    fn clears_runways(self, path: &[RoutePoint], work: &mut Work<'_>) -> LayoutResult<bool> {
        let Some((runways, edge)) = self.runways else {
            return Ok(true);
        };
        // These candidates can change the middle only. Keep the fixed leads and exclude
        // this relation's own runways through the same test used on its original route.
        Ok(!matches!(
            runways.blockage(edge, self.contacts, path, work)?,
            runways::Blockage::Middle(_)
        ))
    }
}

#[derive(Clone, Copy)]
pub(super) struct CardSkip {
    turns: [f64; 2],
    tracks: [f64; 2],
    exterior: [bool; 2],
}

impl CardSkip {
    pub(super) fn between(
        [(a, side), (b, other)]: [(Rect, Side); 2],
        gutters: [&[f64]; 2],
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Self>> {
        let (axis, sign) = normal(side);
        if side != opposite(other) || gutters[axis].len() < 4 {
            return Ok(None);
        }
        let [a, b] = [a, b].map(|rect| {
            let bounds = Bounds::of(rect);
            [bounds.x, bounds.y]
        });
        let forward = sign > 0;
        let [lo, hi] = if forward {
            [a[axis][1], b[axis][0]]
        } else {
            [b[axis][1], a[axis][0]]
        };
        let along = gutters[axis];
        let first = track_index(along, lo, work)?;
        // Two intervening tracks bound at least one skipped cell.
        if along.get(first + 1).is_none_or(|&track| track >= hi) {
            return Ok(None);
        }
        let last = track_index(along, hi, work)? - 1;
        let across = gutters[1 - axis];
        let [[a_lo, a_hi], [b_lo, b_hi]] = [a[1 - axis], b[1 - axis]];
        if a_lo >= b_hi || b_lo >= a_hi {
            return Ok(None);
        }
        // Column gutters from another row band can lie inside these endpoints.
        let before = track_index(across, a_lo.min(b_lo), work)?;
        let after = track_index(across, a_hi.max(b_hi).next_up(), work)?;
        if before == 0 || after == across.len() {
            return Ok(None);
        }
        Ok(Some(Self {
            turns: if forward {
                [along[first], along[last]]
            } else {
                [along[last], along[first]]
            },
            tracks: [across[before - 1], across[after]],
            exterior: [before == 1, after + 1 == across.len()],
        }))
    }

    pub(super) fn perimeter_direction(self) -> Option<f64> {
        match self.exterior {
            [true, false] => Some(-1.0),
            [false, true] => Some(1.0),
            _ => None,
        }
    }

    pub(super) fn route(
        self,
        router: &OrthoRouter,
        span: GutterSpan<'_>,
        bounds: Rect,
        used: &LaneUse,
        pitch: f64,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Vec<RoutePoint>>> {
        let [start, end] = span.leads;
        let sides = [start.1, end.1];
        let (axis, sign) = normal(start.1);
        let [a, b] = [start.0, end.0].map(|p| [p.x, p.y]);
        let across = 1 - axis;
        let midline = a[across].midpoint(b[across]);
        let [min, max] = if sign > 0 {
            self.turns
        } else {
            [self.turns[1], self.turns[0]]
        };
        // Mixed grids can contribute more than one track to an otherwise open cell gap.
        if router
            .channel(
                OrthoSegment {
                    axis: start.1.axis(),
                    fixed: midline,
                    min,
                    max,
                },
                Some(bounds),
                work,
            )?
            .is_some()
        {
            return Ok(None);
        }

        let step = used.spacing.min(pitch);
        let shifts = [0.0, -step, step, -2.0 * step, 2.0 * step];
        let shifts = if step == 0.0 {
            &shifts[..1]
        } else {
            &shifts[..]
        };
        for exterior in [true, false] {
            let mut best: Option<(usize, f64, [RoutePoint; 6])> = None;
            for (side, base) in self.tracks.into_iter().enumerate() {
                if self.exterior[side] != exterior {
                    continue;
                }
                // Try the measured track first, then make room for parallel skips using
                // the same small shifts on the approach turns and the long shaft.
                let outward = if side == 0 { -1.0 } else { 1.0 };
                for &shift in shifts {
                    work.visit(1)?;
                    let track = base + shift;
                    if (track - a[across]) * outward <= 0.0 || (track - b[across]) * outward <= 0.0
                    {
                        continue;
                    }
                    let [from, to] = self.turns.map(|turn| turn + shift);
                    let (mut p, mut q) = (a, b);
                    [p[axis], q[axis]] = if sign > 0 {
                        [from.max(a[axis]), to.min(b[axis])]
                    } else {
                        [from.min(a[axis]), to.max(b[axis])]
                    };
                    let path = gutter_detour([start.0, end.0], [p, q], across, track);
                    if simple_candidate(&path, span.contacts)
                        && clear(router, &path, bounds, sides, work)?
                        && let Some(crossings) = used.available_crossings(&path, true, work)?
                        && span.clears_runways(&path, work)?
                    {
                        let distance = (track - midline).abs();
                        if best
                            .as_ref()
                            .is_none_or(|&(count, reach, _)| (crossings, distance) < (count, reach))
                        {
                            best = Some((crossings, distance, path));
                        }
                        break;
                    }
                }
            }
            if let Some((_, _, path)) = best {
                return Ok(Some(copy_points(&path)?));
            }
        }
        Ok(None)
    }
}

fn gutter_detour(
    [start, end]: [RoutePoint; 2],
    [from, to]: [[f64; 2]; 2],
    axis: usize,
    track: f64,
) -> [RoutePoint; 6] {
    let knot = |coords| super::knot(point(coords), Axis::Horizontal);
    let (mut a, mut b) = (from, to);
    a[axis] = track;
    b[axis] = track;
    [start, knot(from), knot(a), knot(b), knot(to), end]
}

/// Card placement already supplies clear lanes between its rows and columns. Try a straight
/// approach or an elbow matching the endpoint normals before using those measured lanes.
pub(super) fn card_channel(
    router: &OrthoRouter,
    span: GutterSpan<'_>,
    bounds: Rect,
    gutters: [&[f64]; 2],
    used: &LaneUse,
    pitch: f64,
    work: &mut Work<'_>,
) -> LayoutResult<Option<Vec<RoutePoint>>> {
    let [start, end] = span.leads;
    let [a, b] = [start.0, end.0];
    let sides = [start.1, end.1];
    if position(a) == position(b) {
        return Ok(None);
    }
    let vacant = |path: &[RoutePoint], work: &mut Work<'_>| -> LayoutResult<bool> {
        Ok(used.vacant(path, work)?
            && clear(router, path, bounds, sides, work)?
            && span.clears_runways(path, work)?)
    };
    let axis = start.1.axis();
    if a.x == b.x || a.y == b.y {
        let path = [a, b];
        if vacant(&path, work)? {
            return Ok(Some(copy_points(&path)?));
        }
    } else if axis != end.1.axis() {
        let turn = match axis {
            Axis::Horizontal => Point { x: b.x, y: a.y },
            Axis::Vertical => Point { x: a.x, y: b.y },
        };
        let path = [a, knot(turn, axis), b];
        if vacant(&path, work)? {
            return Ok(Some(copy_points(&path)?));
        }
    } else if start.1 == opposite(end.1) {
        let track = match axis {
            Axis::Horizontal => a.x.midpoint(b.x),
            Axis::Vertical => a.y.midpoint(b.y),
        };
        let step = used.spacing.min(pitch);
        for shift in [0.0, -step, step] {
            let path = dogleg(a, b, axis, track + shift);
            if vacant(&path, work)? && simple_candidate(&path, span.contacts) {
                return Ok(Some(copy_points(&path)?));
            }
        }
        let (along, sign) = normal(start.1);
        let across = 1 - along;
        let a_coords = [a.x, a.y];
        let b_coords = [b.x, b.y];
        if (b_coords[along] - a_coords[along]) * sign as f64 > 2.0 * used.spacing
            && (b_coords[across] - a_coords[across]).abs() >= 2.0 * used.spacing
        {
            // When two opposite offsets exchange tracks, shifting a single turn
            // joins one of the approach runs. Cross between the two tracks instead.
            let p = track - used.spacing * sign as f64;
            let q = track + used.spacing * sign as f64;
            let center = a_coords[across].midpoint(b_coords[across]);
            let turn = |along_at, across_at| {
                let mut at = [0.0; 2];
                at[along] = along_at;
                at[across] = across_at;
                knot(point(at), axis)
            };
            let path = [
                a,
                turn(p, a_coords[across]),
                turn(p, center),
                turn(q, center),
                turn(q, b_coords[across]),
                b,
            ];
            if vacant(&path, work)? && simple_candidate(&path, span.contacts) {
                return Ok(Some(copy_points(&path)?));
            }
        }
    }
    let lines = Lines::new(gutters, bounds);
    if span.prefer_row_gutter && axis == Axis::Vertical && start.1 == opposite(end.1) {
        let [upper, lower] = if start.1 == Side::Bottom {
            [a, b]
        } else {
            [b, a]
        };
        if let [Some(row), ..] = lines.outward(position(upper), Side::Bottom, 0.0, work)? {
            // Across a row, the port farther from the common turn needs a deeper bend.
            // Use the geometric upper end so reversing a relation keeps the same nesting.
            let direction = (upper.x - lower.x).signum();
            for offset in [0.0, 0.5, 1.0, 1.5, 2.0, -0.5, -1.0] {
                let path = dogleg(a, b, axis, row + direction * offset * pitch);
                if vacant(&path, work)? && simple_candidate(&path, span.contacts) {
                    return Ok(Some(copy_points(&path)?));
                }
            }
        }
    }
    // A shared gutter can accommodate parallel routes on nearby tracks. Check the shifted
    // geometry against the same walls and record actual shaft intervals, not lane IDs.
    for offset in [0.0, 0.5, -0.5, 1.0, -1.0, 1.5, -1.5, 2.0, -2.0] {
        work.visit(1)?;
        if let Some(path) = trace_gutter(router, span, bounds, &lines, offset * pitch, work)?
            && used.vacant(&path, work)?
        {
            return Ok(Some(path));
        }
        if pitch == 0.0 {
            break;
        }
    }
    Ok(None)
}

struct Lines<'a> {
    axes: [&'a [f64]; 2],
    bounds: [[f64; 2]; 2],
}

fn track_index(lines: &[f64], at: f64, work: &mut Work<'_>) -> LayoutResult<usize> {
    work.visit(lines.len().checked_ilog2().unwrap_or_default() as usize + 1)?;
    Ok(lines.partition_point(|&line| line < at))
}

impl Lines<'_> {
    fn new(axes: [&[f64]; 2], bounds: Rect) -> Lines<'_> {
        let bounds = Bounds::of(bounds);
        Lines {
            axes,
            bounds: [bounds.x, bounds.y],
        }
    }

    fn outward(
        &self,
        at: Point,
        side: Side,
        shift: f64,
        work: &mut Work<'_>,
    ) -> LayoutResult<[Option<f64>; 4]> {
        let (axis, sign) = normal(side);
        let v = [at.x, at.y][axis];
        let list = self.axes[axis];
        let i = track_index(list, v, work)?;
        let candidate = |offset| {
            let slot = if sign > 0 {
                i.checked_add(offset)
            } else {
                i.checked_sub(offset + 1)
            }?;
            list.get(slot).map(|line| line + shift).filter(|line| {
                let [lo, hi] = self.bounds[axis];
                lo <= *line && *line <= hi
            })
        };
        Ok([
            candidate(0),
            candidate(1),
            Some(v),
            Some(self.bounds[axis][usize::from(sign > 0)]),
        ])
    }

    fn across(
        &self,
        axis: usize,
        at: f64,
        shift: f64,
        work: &mut Work<'_>,
    ) -> LayoutResult<[Option<f64>; 4]> {
        let [lo, hi] = self.bounds[axis];
        let list = self.axes[axis];
        let i = track_index(list, at, work)?;
        let get = |k| {
            list.get(k)
                .map(|line| line + shift)
                .filter(|line| lo <= *line && *line <= hi)
        };
        let before = i.checked_sub(1).and_then(get);
        let after = get(i);
        let [a, b] = match (before, after) {
            (Some(a), Some(b)) if b - at < at - a => [Some(b), Some(a)],
            _ => [before, after],
        };
        Ok([a, b, Some(lo), Some(hi)])
    }
}

/// Tries the neighboring free tracks and scope perimeter in deterministic order. The input
/// gutters are sorted drawing coordinates on x and y. Every emitted leg is checked in the
/// same obstacle index used by visibility routing.
pub(super) fn gutter_route(
    router: &OrthoRouter,
    span: GutterSpan<'_>,
    bounds: Rect,
    gutters: [&[f64]; 2],
    work: &mut Work<'_>,
) -> LayoutResult<Option<Vec<RoutePoint>>> {
    trace_gutter(
        router,
        span,
        bounds,
        &Lines::new(gutters, bounds),
        0.0,
        work,
    )
}

fn trace_gutter(
    router: &OrthoRouter,
    span: GutterSpan<'_>,
    bounds: Rect,
    lines: &Lines<'_>,
    shift: f64,
    work: &mut Work<'_>,
) -> LayoutResult<Option<Vec<RoutePoint>>> {
    let [start, end] = span.leads;
    let a = [start.0.x, start.0.y];
    let b = [end.0.x, end.0.y];
    let (axis_a, _) = normal(start.1);
    let (axis_b, _) = normal(end.1);
    let first = lines.outward(position(start.0), start.1, shift, work)?;
    let last = lines.outward(position(end.0), end.1, shift, work)?;
    let cross = 1 - axis_a;
    let across = if axis_a == axis_b {
        lines.across(cross, a[cross].midpoint(b[cross]), shift, work)?
    } else {
        [None; 4]
    };
    let sides = [start.1, end.1];
    let knot = |coords| super::knot(point(coords), Axis::Horizontal);
    let usable = |path: &[RoutePoint], work: &mut Work<'_>| -> LayoutResult<bool> {
        work.visit(path.len())?;
        Ok(simple_candidate(path, span.contacts)
            && clear(router, path, bounds, sides, work)?
            && span.clears_runways(path, work)?)
    };
    for from in first.into_iter().flatten() {
        let mut p = a;
        p[axis_a] = from;
        for to in last.into_iter().flatten() {
            work.visit(1)?;
            let mut q = b;
            q[axis_b] = to;
            if axis_a != axis_b {
                let mut turn = p;
                turn[axis_b] = to;
                let candidate = [start.0, knot(p), knot(turn), knot(q), end.0];
                if usable(&candidate, work)? {
                    return Ok(Some(super::copy_points(&candidate)?));
                }
                continue;
            }
            if from == to {
                // Both approaches already reach the same track. An excursion to a third
                // line would double back along it.
                let candidate = [start.0, knot(p), knot(q), end.0];
                if usable(&candidate, work)? {
                    return Ok(Some(super::copy_points(&candidate)?));
                }
                continue;
            }
            for track in across.into_iter().flatten() {
                let candidate = gutter_detour([start.0, end.0], [p, q], cross, track);
                if usable(&candidate, work)? {
                    return Ok(Some(super::copy_points(&candidate)?));
                }
            }
        }
    }
    Ok(None)
}

/// Candidate spans have at most five legs between their two reserved terminal leads.
pub(super) fn simple_candidate(path: &[RoutePoint], [start, end]: [Point; 2]) -> bool {
    let mut legs: [Option<OrthoSegment>; 7] = [None; 7];
    let mut count = 0;
    let mut from = knot(start, Axis::Horizontal);
    for to in path.iter().copied().chain([knot(end, Axis::Horizontal)]) {
        if position(from) == position(to) {
            continue;
        }
        let Some(leg) = OrthoSegment::between(from, to) else {
            return false;
        };
        let extent = lane_bounds(leg);
        for (i, &previous) in legs[..count].iter().flatten().enumerate() {
            if i + 1 == count {
                // Adjacent legs may share a knot, but cannot travel back over each other.
                if leg.axis == previous.axis
                    && leg.min.max(previous.min) < leg.max.min(previous.max)
                {
                    return false;
                }
            } else if extent.overlaps(lane_bounds(previous)) {
                return false;
            }
        }
        let Some(slot) = legs.get_mut(count) else {
            return false;
        };
        *slot = Some(leg);
        count += 1;
        from = to;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NoopWorkControl;

    #[test]
    fn exchanged_card_tracks_cross_once_without_sharing_a_run() {
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let router = OrthoRouter::new(&[], 4.0, 0, &mut work).unwrap();
        let bounds = Rect {
            width: 40.0,
            height: 20.0,
            ..Rect::default()
        };
        let at = |x, y| knot(Point { x, y }, Axis::Horizontal);
        let span = GutterSpan {
            leads: [(at(4.0, 2.0), Side::Right), (at(36.0, 18.0), Side::Left)],
            contacts: [point([0.0, 2.0]), point([40.0, 18.0])],
            prefer_row_gutter: false,
            runways: None,
        };
        let mut used = LaneUse::new(8.0);
        used.record(
            &[at(4.0, 18.0), at(20.0, 18.0), at(20.0, 2.0), at(36.0, 2.0)],
            &mut work,
        )
        .unwrap();
        let route = card_channel(&router, span, bounds, [&[]; 2], &used, 8.0, &mut work)
            .unwrap()
            .unwrap();
        assert_eq!(
            route,
            [
                at(4.0, 2.0),
                at(12.0, 2.0),
                at(12.0, 10.0),
                at(28.0, 10.0),
                at(28.0, 18.0),
                at(36.0, 18.0),
            ]
        );
    }

    #[test]
    fn separated_track_can_use_an_unmarked_border_lead() {
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let router = OrthoRouter::new(&[], 4.0, 0, &mut work).unwrap();
        let bounds = Rect {
            width: 60.0,
            height: 62.0,
            ..Rect::default()
        };
        let at = |x, y| knot(Point { x, y }, Axis::Vertical);
        let span = GutterSpan {
            leads: [(at(50.0, 26.0), Side::Bottom), (at(10.0, 48.0), Side::Top)],
            contacts: [point([50.0, 12.0]), point([10.0, 62.0])],
            prefer_row_gutter: false,
            runways: None,
        };
        let mut used = LaneUse::new(8.0);
        for y in [29.0, 37.0, 45.0] {
            used.record(&[at(10.0, y), at(50.0, y)], &mut work).unwrap();
        }
        let path = [at(50.0, 26.0), at(50.0, 48.0), at(10.0, 48.0)];
        assert!(
            used.separate(&path, &router, span, [false; 2], bounds, &mut work)
                .unwrap()
                .is_none()
        );
        assert_eq!(
            used.separate(&path, &router, span, [false, true], bounds, &mut work)
                .unwrap()
                .unwrap(),
            [at(50.0, 26.0), at(50.0, 56.0), at(10.0, 56.0)]
        );
    }

    #[test]
    fn facing_leads_on_one_track_use_a_short_z() {
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let router = OrthoRouter::new(&[], 1.0, 0, &mut work).unwrap();
        let bounds = Rect {
            width: 12.0,
            height: 8.0,
            ..Rect::default()
        };
        let a = RoutePoint::new(1.0, 2.0, Axis::Horizontal);
        let b = RoutePoint::new(11.0, 5.0, Axis::Horizontal);
        let span = GutterSpan {
            leads: [(a, Side::Right), (b, Side::Left)],
            contacts: [point([0.0, 2.0]), point([12.0, 5.0])],
            prefer_row_gutter: false,
            runways: None,
        };
        let path = gutter_route(&router, span, bounds, [&[6.0], &[1.0]], &mut work)
            .unwrap()
            .unwrap();
        assert_eq!(
            path.iter().map(|&knot| position(knot)).collect::<Vec<_>>(),
            [
                position(a),
                point([6.0, 2.0]),
                point([6.0, 5.0]),
                position(b)
            ]
        );
    }

    #[test]
    fn gutter_candidate_cannot_cross_its_own_terminal_lead() {
        let path = [
            [10.0, 5.0],
            [0.0, 5.0],
            [0.0, 3.0],
            [15.0, 3.0],
            [15.0, 25.0],
        ]
        .map(|at| knot(point(at), Axis::Horizontal));
        assert!(simple_candidate(
            &path,
            [position(path[0]), position(path[4])]
        ));
        assert!(!simple_candidate(
            &path,
            [point([10.0, 0.0]), point([15.0, 30.0])]
        ));
    }
}
