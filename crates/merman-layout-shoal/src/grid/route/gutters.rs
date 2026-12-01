//! Connect fixed lead ends through the measured placement grid when visibility is exhausted.

use super::*;
use crate::MIN_MARKER_LEAD;
use crate::geom::BoundsIndex;

pub(super) struct LaneUse {
    bounds: BoundsIndex,
    spacing: f64,
    roundoff: f64,
}

impl LaneUse {
    pub(super) fn new(spacing: f64) -> Self {
        Self {
            bounds: BoundsIndex::default(),
            spacing,
            roundoff: 0.0,
        }
    }

    pub(super) fn allowing_grid_roundoff(mut self, enabled: bool) -> Self {
        if enabled {
            self.roundoff = SNAP_EPS;
        }
        self
    }

    pub(super) fn spacing(&self) -> f64 {
        self.spacing
    }

    pub(super) fn record(
        &mut self,
        points: &[RoutePoint],
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        OrthoSegment::visit_merged(points, work, |seg, work| {
            self.bounds.insert_with_work(lane_bounds(seg), work)
        })
    }

    pub(super) fn vacant(&self, path: &[RoutePoint], work: &mut Work<'_>) -> LayoutResult<bool> {
        Ok(self.available_crossings(path, false, work)?.is_some())
    }

    /// Include terminal leads and coalesce straight runs through border stitches.
    pub(super) fn vacant_full_path(
        &self,
        path: &[RoutePoint],
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        Ok(self.first_conflict(path, work)?.is_none())
    }

    pub(super) fn first_conflict(
        &self,
        path: &[RoutePoint],
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<OrthoSegment>> {
        let mut conflict = None;
        OrthoSegment::visit_merged(path, work, |leg, work| {
            if conflict.is_none() {
                conflict = self.conflicting_span(leg, None, work)?;
            }
            Ok(())
        })?;
        Ok(conflict)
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
            if let Some(seg) = OrthoSegment::between(leg[0], leg[1])
                && self.occupied(seg, score.then_some(&mut crossings), work)?
            {
                return Ok(None);
            }
        }
        Ok(Some(crossings))
    }

    fn occupied(
        &self,
        seg: OrthoSegment,
        crossings: Option<&mut usize>,
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        Ok(self.conflicting_span(seg, crossings, work)?.is_some())
    }

    fn conflicting_span(
        &self,
        seg: OrthoSegment,
        mut crossings: Option<&mut usize>,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<OrthoSegment>> {
        let mut query = lane_bounds(seg);
        let parallel = match seg.axis {
            Axis::Horizontal => &mut query.y,
            Axis::Vertical => &mut query.x,
        };
        *parallel = [seg.fixed - self.spacing, seg.fixed + self.spacing];
        let mut conflict = None;
        self.bounds
            .visit_overlaps_with_work(query, work, |occ, _| {
                let (along, across) = match seg.axis {
                    Axis::Horizontal => (occ.x, occ.y),
                    Axis::Vertical => (occ.y, occ.x),
                };
                if across[0] == across[1] {
                    let (min, max) = (seg.min.max(along[0]), seg.max.min(along[1]));
                    let overlap = max - min;
                    let gap = (across[0] - seg.fixed).abs();
                    if gap == 0.0 && overlap > 0.0
                        || gap + self.roundoff < self.spacing && overlap >= 12.0
                    {
                        conflict = Some(OrthoSegment { min, max, ..seg });
                        return Ok(true);
                    }
                    return Ok(false);
                }
                if let Some(count) = crossings.as_deref_mut()
                    && seg.min < along[0]
                    && along[0] < seg.max
                    && across[0] < seg.fixed
                    && seg.fixed < across[1]
                {
                    *count += 1;
                }
                Ok(false)
            })?;
        Ok(conflict)
    }

    /// Move an occupied run within its current corridor, keeping both terminal leads fixed.
    pub(super) fn separate(
        &self,
        path: &[RoutePoint],
        router: &OrthoRouter,
        span: GutterSpan<'_>,
        shorten_border_leads: [bool; 2],
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Vec<RoutePoint>>> {
        let sides = span.sides();
        for (index, leg) in path.windows(2).enumerate() {
            work.visit(1)?;
            let Some(seg) = OrthoSegment::between(leg[0], leg[1]) else {
                continue;
            };
            let end = index + 1;
            let joins = [
                index.checked_sub(1).map(|prev| (path[prev], leg[0])),
                path.get(end + 1).map(|&next| (leg[1], next)),
            ];
            if seg.max - seg.min < 12.0
                || joins
                    .into_iter()
                    .flatten()
                    .any(|(a, b)| OrthoSegment::between(a, b).is_none_or(|j| j.axis == seg.axis))
                || !self.occupied(seg, None, work)?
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
                let moved = [leg[0], leg[1]].map(|mut p| {
                    if seg.axis == Axis::Horizontal {
                        p.y += offset;
                    } else {
                        p.x += offset;
                    }
                    p
                });
                let shorten = |slot: usize, lead: RoutePoint| {
                    let (axis, sign) = normal(sides[slot]);
                    let (at, contact) = (position(moved[slot]), span.contacts[slot]);
                    let dist = [at.x - contact.x, at.y - contact.y][axis] * sign as f64;
                    shorten_border_leads[slot]
                        && cross(sides[slot], at) == cross(sides[slot], contact)
                        && dist >= MIN_MARKER_LEAD
                        && !leaves(sides[slot], lead, moved[slot])
                };
                let first = if index == 0 {
                    usize::from(!shorten(0, leg[0]))
                } else if index == 1 && shorten(0, path[0]) {
                    0
                } else {
                    index
                };
                let last = if end + 1 == path.len() {
                    end + usize::from(shorten(1, leg[1]))
                } else if end + 2 == path.len() && shorten(1, path[end + 1]) {
                    path.len()
                } else {
                    end + 1
                };
                candidate.clear();
                work.charge(path.len() + 2)?;
                candidate.extend_from_slice(&path[..first]);
                candidate.extend(moved);
                candidate.extend_from_slice(&path[last..]);
                if self.vacant(&candidate, work)? && span.is_clear(router, &candidate, work)? {
                    return Ok(Some(candidate));
                }
            }
        }
        Ok(None)
    }
}

fn lane_bounds(seg: OrthoSegment) -> Bounds {
    let (along, cross) = ([seg.min, seg.max], [seg.fixed; 2]);
    match seg.axis {
        Axis::Horizontal => Bounds { x: along, y: cross },
        Axis::Vertical => Bounds { x: cross, y: along },
    }
}

fn has_tight_return(path: &[RoutePoint], min_width: f64) -> bool {
    let mut last = [None::<OrthoSegment>; 2];
    for pair in path.windows(2) {
        let Some(leg) = OrthoSegment::between(pair[0], pair[1]) else {
            continue;
        };
        if let [Some(outer), Some(turn)] = last
            && outer.axis == leg.axis
            && turn.axis != leg.axis
            && turn.max - turn.min <= min_width
            && outer.min.max(leg.min) < outer.max.min(leg.max)
        {
            return true;
        }
        last = [last[1], Some(leg)];
    }
    false
}

#[derive(Clone, Copy)]
pub(super) struct GutterSpan<'a> {
    pub(super) leads: [(RoutePoint, Side); 2],
    pub(super) contacts: [Point; 2],
    pub(super) bounds: Rect,
    pub(super) prefer_outward_gutter: bool,
    pub(super) runways: Option<(&'a runways::Runways, usize)>,
    pub(super) min_return_width: f64,
}

impl GutterSpan<'_> {
    pub(super) fn request(self) -> OrthoRequest {
        let [(start, start_side), (end, end_side)] = self.leads;
        OrthoRequest {
            start,
            end,
            start_side: Some(start_side),
            end_side: Some(end_side),
            bounds: Some(self.bounds),
        }
    }

    pub(super) fn sides(self) -> [Side; 2] {
        [self.leads[0].1, self.leads[1].1]
    }

    pub(super) fn clears_runways(
        self,
        path: &[RoutePoint],
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        let Some((runways, edge)) = self.runways else {
            return Ok(true);
        };
        Ok(!matches!(
            runways.blockage(edge, self.contacts, path, work)?,
            runways::Blockage::Middle(_)
        ))
    }

    pub(super) fn is_clear(
        self,
        router: &OrthoRouter,
        path: &[RoutePoint],
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        Ok(simple_candidate(path, self.contacts)
            && clear(router, path, self.bounds, self.sides(), work)?
            && self.clears_runways(path, work)?)
    }
}

#[derive(Clone, Copy)]
pub(super) struct CardSkip {
    turns: [f64; 2],
    tracks: [f64; 2],
    exterior: [bool; 2],
    preferred_side: usize,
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
        let [a, b] = [a, b].map(|r| {
            let b = Bounds::of(r);
            [b.x, b.y]
        });
        let forward = sign > 0;
        let [lo, hi] = if forward {
            [a[axis][1], b[axis][0]]
        } else {
            [b[axis][1], a[axis][0]]
        };
        let along = gutters[axis];
        let first = track_index(along, lo, work)?;
        if along.get(first + 1).is_none_or(|&t| t >= hi) {
            return Ok(None);
        }
        let last = track_index(along, hi, work)? - 1;
        let across = gutters[1 - axis];
        let [[a_lo, a_hi], [b_lo, b_hi]] = [a[1 - axis], b[1 - axis]];
        if a_lo >= b_hi || b_lo >= a_hi {
            return Ok(None);
        }
        let before = track_index(across, a_lo.min(b_lo), work)?;
        let after = track_index(across, a_hi.max(b_hi).next_up(), work)?;
        if before == 0 || after == across.len() {
            return Ok(None);
        }
        let tracks = [across[before - 1], across[after]];
        let center = a_lo.midpoint(a_hi).midpoint(b_lo.midpoint(b_hi));
        Ok(Some(Self {
            turns: if forward {
                [along[first], along[last]]
            } else {
                [along[last], along[first]]
            },
            tracks,
            exterior: [before == 1, after + 1 == across.len()],
            preferred_side: usize::from(tracks[1] - center < center - tracks[0]),
        }))
    }

    pub(super) fn perimeter_direction(self, face_load: [usize; 2]) -> Option<f64> {
        match self.exterior {
            [true, true] => {
                let side = if face_load[0] == face_load[1] {
                    self.preferred_side
                } else {
                    usize::from(face_load[1] < face_load[0])
                };
                Some(if side == 0 { -1.0 } else { 1.0 })
            }
            _ => self.classic_perimeter_direction(),
        }
    }

    pub(super) fn classic_perimeter_direction(self) -> Option<f64> {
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
        used: &LaneUse,
        pitch: f64,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Vec<RoutePoint>>> {
        let [start, end] = span.leads;
        let (axis, sign) = normal(start.1);
        let [a, b] = [start.0, end.0].map(|p| [p.x, p.y]);
        let across = 1 - axis;
        let midline = a[across].midpoint(b[across]);
        let [min, max] = if sign > 0 {
            self.turns
        } else {
            [self.turns[1], self.turns[0]]
        };
        let mid_seg = OrthoSegment {
            axis: start.1.axis(),
            fixed: midline,
            min,
            max,
        };
        if router.channel(mid_seg, Some(span.bounds), work)?.is_some() {
            return Ok(None);
        }
        let step = used.spacing.min(pitch);
        let all_shifts = [0.0, -step, step, -2.0 * step, 2.0 * step];
        let shifts = if step == 0.0 {
            &all_shifts[..1]
        } else {
            &all_shifts[..]
        };
        for exterior in [true, false] {
            let mut best: Option<(usize, f64, [RoutePoint; 6])> = None;
            for (side, base) in self.tracks.into_iter().enumerate() {
                if self.exterior[side] != exterior {
                    continue;
                }
                let outward = if side == 0 { -1.0 } else { 1.0 };
                for &shift in shifts {
                    work.visit(1)?;
                    let track = base + shift;
                    if (track - a[across]) * outward <= 0.0 || (track - b[across]) * outward <= 0.0
                    {
                        continue;
                    }
                    let [from, to] = self.turns.map(|t| t + shift);
                    let (mut p, mut q) = (a, b);
                    [p[axis], q[axis]] = if sign > 0 {
                        [from.max(a[axis]), to.min(b[axis])]
                    } else {
                        [from.min(a[axis]), to.max(b[axis])]
                    };
                    let path = gutter_detour([start.0, end.0], [p, q], across, track);
                    if simple_candidate(&path, span.contacts)
                        && clear(router, &path, span.bounds, span.sides(), work)?
                        && let Some(crossings) = used.available_crossings(&path, true, work)?
                        && span.clears_runways(&path, work)?
                    {
                        let dist = (track - midline).abs();
                        if best
                            .as_ref()
                            .is_none_or(|&(c, d, _)| (crossings, dist) < (c, d))
                        {
                            best = Some((crossings, dist, path));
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
    let k = |coords| knot(point(coords), Axis::Horizontal);
    let (mut a, mut b) = (from, to);
    (a[axis], b[axis]) = (track, track);
    [start, k(from), k(a), k(b), k(to), end]
}

/// Card placement already supplies clear lanes between its rows and columns. Try a straight
/// approach or an elbow matching the endpoint normals before using those measured lanes.
pub(super) fn card_channel(
    router: &OrthoRouter,
    span: GutterSpan<'_>,
    gutters: [&[f64]; 2],
    used: &LaneUse,
    pitch: f64,
    shorten_border_leads: [bool; 2],
    work: &mut Work<'_>,
) -> LayoutResult<Option<Vec<RoutePoint>>> {
    let [start, end] = span.leads;
    let [a, b] = [start.0, end.0];
    if position(a) == position(b) {
        return Ok(None);
    }
    let vacant = |path: &[RoutePoint], work: &mut Work<'_>| -> LayoutResult<bool> {
        Ok(used.vacant(path, work)?
            && clear(router, path, span.bounds, span.sides(), work)?
            && span.clears_runways(path, work)?)
    };
    let axis = start.1.axis();
    if a.x == b.x || a.y == b.y {
        if vacant(&[a, b], work)? {
            return Ok(Some(copy_points(&[a, b])?));
        }
    } else if axis != end.1.axis() {
        let turn = if axis == Axis::Horizontal {
            Point { x: b.x, y: a.y }
        } else {
            Point { x: a.x, y: b.y }
        };
        let path = [a, knot(turn, axis), b];
        if vacant(&path, work)? {
            return Ok(Some(copy_points(&path)?));
        }
    } else if start.1 == opposite(end.1) {
        let track = if axis == Axis::Horizontal {
            a.x.midpoint(b.x)
        } else {
            a.y.midpoint(b.y)
        };
        let step = used.spacing.min(pitch);
        for shift in [0.0, -step, step] {
            let path = dogleg(a, b, axis, track + shift);
            if vacant(&path, work)? && simple_candidate(&path, span.contacts) {
                return Ok(Some(copy_points(&path)?));
            }
        }
        if step > 0.0 && shorten_border_leads.iter().any(|&s| s) {
            for shift in [-step, step, -2.0 * step, 2.0 * step] {
                let val = track + shift;
                let mut leads = [a, b];
                let mut ok = true;
                for slot in 0..2 {
                    let side = span.leads[slot].1;
                    let (along_idx, sign) = normal(side);
                    let lead_at = [leads[slot].x, leads[slot].y][along_idx];
                    let dir = sign as f64;
                    if (val - lead_at) * dir < 0.0 {
                        let contact = [span.contacts[slot].x, span.contacts[slot].y][along_idx];
                        let dist = (val - contact) * dir;
                        if shorten_border_leads[slot] && dist >= MIN_MARKER_LEAD {
                            if along_idx == 0 {
                                leads[slot].x = val;
                            } else {
                                leads[slot].y = val;
                            }
                        } else {
                            ok = false;
                            break;
                        }
                    }
                }
                if ok {
                    let path = dogleg(leads[0], leads[1], axis, val);
                    if vacant(&path, work)? && simple_candidate(&path, span.contacts) {
                        return Ok(Some(copy_points(&path)?));
                    }
                }
            }
        }
        let (along, sign) = normal(start.1);
        let across = 1 - along;
        let [ac, bc] = [[a.x, a.y], [b.x, b.y]];
        if (bc[along] - ac[along]) * sign as f64 > 2.0 * used.spacing
            && (bc[across] - ac[across]).abs() >= 2.0 * used.spacing
        {
            let (p, q) = (
                track - used.spacing * sign as f64,
                track + used.spacing * sign as f64,
            );
            let mid = ac[across].midpoint(bc[across]);
            let turn = |u, v| {
                let mut at = [0.0; 2];
                (at[along], at[across]) = (u, v);
                knot(point(at), axis)
            };
            let path = [
                a,
                turn(p, ac[across]),
                turn(p, mid),
                turn(q, mid),
                turn(q, bc[across]),
                b,
            ];
            if vacant(&path, work)? && simple_candidate(&path, span.contacts) {
                return Ok(Some(copy_points(&path)?));
            }
        }
    }
    let lines = Lines::new(gutters, span.bounds);
    if span.prefer_outward_gutter && start.1 == opposite(end.1) {
        let (along_idx, start_sign) = normal(start.1);
        let pos_side = if along_idx == 0 {
            Side::Right
        } else {
            Side::Bottom
        };
        let [near, far] = if start_sign > 0 { [a, b] } else { [b, a] };
        if let [Some(track), ..] = lines.outward(position(near), pos_side, 0.0, work)? {
            let dir = (cross(pos_side, position(near)) - cross(pos_side, position(far))).signum();
            for offset in [0.0, 0.5, 1.0, 1.5, 2.0, -0.5, -1.0] {
                let path = dogleg(a, b, axis, track + dir * offset * pitch);
                if vacant(&path, work)? && simple_candidate(&path, span.contacts) {
                    return Ok(Some(copy_points(&path)?));
                }
            }
        }
    }
    for offset in [0.0, 0.5, -0.5, 1.0, -1.0, 1.5, -1.5, 2.0, -2.0] {
        work.visit(1)?;
        if let Some(path) = trace_gutter(router, span, &lines, offset * pitch, work)?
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

/// Give branches sharing a fan face the gutter in order of transverse distance, while
/// retaining their original slots among unrelated routes in the scope.
pub(super) fn fan_order(
    parts: &[Part],
    sites: &[Site],
    work: &mut Work<'_>,
) -> LayoutResult<Vec<usize>> {
    let mut fans = Vec::new();
    for (index, part) in parts.iter().enumerate() {
        work.visit(1)?;
        let a = sites[part.from.site];
        let b = sites[part.to.site];
        if a.side != opposite(b.side) || a.lane.degree == b.lane.degree {
            continue;
        }
        let [hub, branch] = if a.lane.degree > b.lane.degree {
            [a, b]
        } else {
            [b, a]
        };
        if hub.lane.degree >= 3 && !hub.inner && !branch.inner {
            let distance = (cross(hub.side, hub.at) - cross(hub.side, branch.at)).abs();
            push(&mut fans, ((hub.owner, hub.side as u8), index, distance))?;
        }
    }
    if fans.len() < 2 {
        return Ok(Vec::new());
    }
    work.charge_sort(fans.len())?;
    fans.sort_unstable_by_key(|&(key, index, _)| (key, index));
    let mut order = reserved(parts.len())?;
    work.charge(parts.len())?;
    order.extend(0..parts.len());
    let mut slots = Vec::new();
    let mut start = 0;
    while start < fans.len() {
        let key = fans[start].0;
        let mut end = start;
        slots.clear();
        while let Some(&(face, index, _)) = fans.get(end) {
            work.visit(1)?;
            if face != key {
                break;
            }
            push(&mut slots, index)?;
            end += 1;
        }
        work.charge_sort(end - start)?;
        fans[start..end].sort_unstable_by(|a, b| a.2.total_cmp(&b.2).then(a.1.cmp(&b.1)));
        work.visit(slots.len())?;
        for (&slot, &(_, index, _)) in slots.iter().zip(&fans[start..end]) {
            order[slot] = index;
        }
        start = end;
    }
    Ok(order)
}

impl Lines<'_> {
    fn new(axes: [&[f64]; 2], bounds: Rect) -> Lines<'_> {
        let b = Bounds::of(bounds);
        Lines {
            axes,
            bounds: [b.x, b.y],
        }
    }

    fn get(&self, axis: usize, slot: usize, shift: f64) -> Option<f64> {
        let [lo, hi] = self.bounds[axis];
        self.axes[axis]
            .get(slot)
            .map(|l| l + shift)
            .filter(|&l| lo <= l && l <= hi)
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
        let i = track_index(self.axes[axis], v, work)?;
        let cand = |off| {
            let slot = if sign > 0 {
                i.checked_add(off)
            } else {
                i.checked_sub(off + 1)
            }?;
            self.get(axis, slot, shift)
        };
        Ok([
            cand(0),
            cand(1),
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
        let i = track_index(self.axes[axis], at, work)?;
        let (before, after) = (
            i.checked_sub(1).and_then(|k| self.get(axis, k, shift)),
            self.get(axis, i, shift),
        );
        let [a, b] = match (before, after) {
            (Some(a), Some(b)) if b - at < at - a => [Some(b), Some(a)],
            _ => [before, after],
        };
        Ok([a, b, Some(lo), Some(hi)])
    }
}

/// Tries the neighboring free tracks and scope perimeter in deterministic order.
pub(super) fn gutter_route(
    router: &OrthoRouter,
    span: GutterSpan<'_>,
    gutters: [&[f64]; 2],
    work: &mut Work<'_>,
) -> LayoutResult<Option<Vec<RoutePoint>>> {
    trace_gutter(router, span, &Lines::new(gutters, span.bounds), 0.0, work)
}

fn trace_gutter(
    router: &OrthoRouter,
    span: GutterSpan<'_>,
    lines: &Lines<'_>,
    shift: f64,
    work: &mut Work<'_>,
) -> LayoutResult<Option<Vec<RoutePoint>>> {
    let [start, end] = span.leads;
    let ([a, b], [axis_a, axis_b]) = (
        [[start.0.x, start.0.y], [end.0.x, end.0.y]],
        [normal(start.1).0, normal(end.1).0],
    );
    let first = lines.outward(position(start.0), start.1, shift, work)?;
    let last = lines.outward(position(end.0), end.1, shift, work)?;
    let cross = 1 - axis_a;
    let across = if axis_a == axis_b {
        lines.across(cross, a[cross].midpoint(b[cross]), shift, work)?
    } else {
        [None; 4]
    };
    let k = |coords| knot(point(coords), Axis::Horizontal);
    let mut fallback = None;
    let mut usable = |path: &[RoutePoint], work: &mut Work<'_>| -> LayoutResult<bool> {
        work.visit(path.len())?;
        if !span.is_clear(router, path, work)? {
            return Ok(false);
        }
        if span.min_return_width > 0.0 && has_tight_return(path, span.min_return_width) {
            if fallback.is_none() {
                let mut points = [path[0]; 6];
                points[..path.len()].copy_from_slice(path);
                fallback = Some((points, path.len()));
            }
            return Ok(false);
        }
        Ok(true)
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
                let cand = [start.0, k(p), k(turn), k(q), end.0];
                if usable(&cand, work)? {
                    return Ok(Some(copy_points(&cand)?));
                }
            } else if from == to {
                let cand = [start.0, k(p), k(q), end.0];
                if usable(&cand, work)? {
                    return Ok(Some(copy_points(&cand)?));
                }
            } else {
                for track in across.into_iter().flatten() {
                    let cand = gutter_detour([start.0, end.0], [p, q], cross, track);
                    if usable(&cand, work)? {
                        return Ok(Some(copy_points(&cand)?));
                    }
                }
            }
        }
    }
    fallback
        .map(|(points, len)| copy_points(&points[..len]))
        .transpose()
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
        for (i, &prev) in legs[..count].iter().flatten().enumerate() {
            if i + 1 == count {
                if leg.axis == prev.axis && leg.min.max(prev.min) < leg.max.min(prev.max) {
                    return false;
                }
            } else if extent.overlaps(lane_bounds(prev)) {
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
    fn stitched_parallel_run_is_checked_as_one_interval() {
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let mut used = LaneUse::new(8.0);
        let at = |x, y| knot(Point { x, y }, Axis::Horizontal);
        used.record(&[at(0.0, 0.0), at(20.0, 0.0)], &mut work)
            .unwrap();
        let stitched = [at(0.0, 6.0), at(10.0, 6.0), at(20.0, 6.0)];
        assert!(used.vacant(&stitched[..2], &mut work).unwrap());
        assert!(used.vacant(&stitched[1..], &mut work).unwrap());
        assert!(!used.vacant_full_path(&stitched, &mut work).unwrap());
    }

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
            bounds,
            prefer_outward_gutter: false,
            runways: None,
            min_return_width: 0.0,
        };
        let mut used = LaneUse::new(8.0);
        used.record(
            &[at(4.0, 18.0), at(20.0, 18.0), at(20.0, 2.0), at(36.0, 2.0)],
            &mut work,
        )
        .unwrap();
        let route = card_channel(&router, span, [&[]; 2], &used, 8.0, [false; 2], &mut work)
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
                at(36.0, 18.0)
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
            bounds,
            prefer_outward_gutter: false,
            runways: None,
            min_return_width: 0.0,
        };
        let mut used = LaneUse::new(8.0);
        for y in [29.0, 37.0, 45.0] {
            used.record(&[at(10.0, y), at(50.0, y)], &mut work).unwrap();
        }
        let path = [at(50.0, 26.0), at(50.0, 48.0), at(10.0, 48.0)];
        assert!(
            used.separate(&path, &router, span, [false; 2], &mut work)
                .unwrap()
                .is_none()
        );
        assert_eq!(
            used.separate(&path, &router, span, [false, true], &mut work)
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
            bounds,
            prefer_outward_gutter: false,
            runways: None,
            min_return_width: 0.0,
        };
        let path = gutter_route(&router, span, [&[6.0], &[1.0]], &mut work)
            .unwrap()
            .unwrap();
        assert_eq!(
            path.iter().map(|&k| position(k)).collect::<Vec<_>>(),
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
