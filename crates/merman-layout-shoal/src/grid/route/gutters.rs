//! Connect fixed lead ends through the measured placement grid when visibility is exhausted.

use super::*;
use crate::MIN_MARKER_LEAD;

/// Move an occupied run within its current corridor, keeping both terminal leads fixed.
pub(super) fn separate(
    occupancy: &ScopeOccupancy,
    path: &[RoutePoint],
    router: &OrthoRouter,
    span: GutterSpan,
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
        if seg.max - seg.min < PARALLEL_RUN
            || joins
                .into_iter()
                .flatten()
                .any(|(a, b)| OrthoSegment::between(a, b).is_none_or(|j| j.axis == seg.axis))
            || occupancy
                .probe(span.edge, TrackCheck::Segment(seg), None, work)?
                .is_clear()
        {
            continue;
        }
        let capacity = path
            .len()
            .checked_add(2)
            .ok_or(WorkError::ArithmeticOverflow)?;
        let mut candidate = Vec::new();
        for offset in [
            occupancy.spacing(),
            -occupancy.spacing(),
            2.0 * occupancy.spacing(),
            -2.0 * occupancy.spacing(),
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
            work.charge(capacity)?;
            candidate
                .try_reserve_exact(capacity)
                .map_err(|_| LayoutError::AllocationLimit)?;
            candidate.extend_from_slice(&path[..first]);
            candidate.extend(moved);
            candidate.extend_from_slice(&path[last..]);
            if span.is_clear(
                router,
                occupancy,
                &candidate,
                TrackCheck::segments(&candidate),
                work,
            )? {
                return Ok(Some(candidate));
            }
        }
    }
    Ok(None)
}

pub(super) fn slide_runway(
    path: &[RoutePoint],
    runway: Bounds,
    separation: f64,
    work: &mut Work<'_>,
    mut accept: impl FnMut(&[RoutePoint], &mut Work<'_>) -> LayoutResult<bool>,
) -> LayoutResult<Option<Vec<RoutePoint>>> {
    work.charge(path.len())?;
    let mut pts = reserved::<RoutePoint>(path.len())?;
    for &p in path {
        if let [.., a, b] = pts.as_mut_slice()
            && let (Some(ab), Some(bp)) =
                (OrthoSegment::between(*a, *b), OrthoSegment::between(*b, p))
            && ab.axis == bp.axis
            && ab.min.max(bp.min) == ab.max.min(bp.max)
        {
            *b = p;
        } else {
            add_point(&mut pts, p);
        }
    }
    if pts.len() > 6 {
        return Ok(None);
    }
    work.visit(pts.len().saturating_sub(1))?;
    let Some(leg) = pts
        .windows(2)
        .position(|l| runway.intersects_segment(position(l[0]), position(l[1]), false))
    else {
        return Ok(None);
    };
    if leg == 0 || leg + 2 >= pts.len() {
        return Ok(None);
    }
    let Some(seg) = OrthoSegment::between(pts[leg], pts[leg + 1]) else {
        return Ok(None);
    };
    let vertical = seg.axis == Axis::Vertical;
    let [lo, hi] = if vertical { runway.x } else { runway.y };
    let [mut near, mut far] = [lo - separation, hi + separation];
    if (seg.fixed - near).abs() > (seg.fixed - far).abs() {
        std::mem::swap(&mut near, &mut far);
    }
    for track in [near, far] {
        for p in &mut pts[leg..=leg + 1] {
            if vertical {
                p.x = track;
            } else {
                p.y = track;
            }
        }
        if accept(&pts, work)? {
            return Ok(Some(pts));
        }
    }
    Ok(None)
}

pub(super) fn has_tight_return(
    path: &[RoutePoint],
    min_width: f64,
    work: &mut Work<'_>,
) -> LayoutResult<bool> {
    let mut last = [None::<(Axis, bool, f64, f64)>; 2];
    for pair in path.windows(2) {
        work.visit(1)?;
        if position(pair[0]) == position(pair[1]) {
            continue;
        }
        let (axis, from, to) = if pair[0].x == pair[1].x {
            (Axis::Vertical, pair[0].y, pair[1].y)
        } else if pair[0].y == pair[1].y {
            (Axis::Horizontal, pair[0].x, pair[1].x)
        } else {
            last = [None; 2];
            continue;
        };
        let positive = from < to;
        if let Some((prev, dir, _, end)) = &mut last[1]
            && *prev == axis
            && *dir == positive
        {
            *end = to;
            continue;
        }
        if let [Some((outer, dir, _, _)), Some((turn, _, lo, hi))] = last
            && outer == axis
            && turn != axis
            && positive != dir
            && (hi - lo).abs() <= min_width
        {
            return Ok(true);
        }
        last = [last[1], Some((axis, positive, from, to))];
    }
    Ok(false)
}

#[derive(Clone, Copy)]
pub(super) struct GutterSpan {
    pub(super) leads: [(RoutePoint, Side); 2],
    pub(super) contacts: [Point; 2],
    pub(super) bounds: Rect,
    pub(super) prefer_outward_gutter: bool,
    pub(super) edge: Option<usize>,
    pub(super) guard_runways: bool,
    pub(super) min_return_width: f64,
}

impl GutterSpan {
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

    pub(super) fn clearance(
        self,
        occupancy: &ScopeOccupancy,
        path: &[RoutePoint],
        tracks: TrackCheck<'_>,
        work: &mut Work<'_>,
    ) -> LayoutResult<Clearance> {
        occupancy.probe(
            self.edge,
            tracks,
            self.guard_runways.then_some(RunwayCheck {
                contacts: self.contacts,
                path,
                shared_loop: None,
            }),
            work,
        )
    }

    pub(super) fn is_clear(
        self,
        router: &OrthoRouter,
        occupancy: &ScopeOccupancy,
        path: &[RoutePoint],
        tracks: TrackCheck<'_>,
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        Ok(simple_candidate(path, self.contacts, work)?
            && clear(router, path, self.bounds, self.sides(), work)?
            && self.clearance(occupancy, path, tracks, work)?.is_clear())
    }

    fn candidate_tracks<'a>(
        self,
        path: &'a [RoutePoint],
        full: &'a mut [RoutePoint; 8],
    ) -> TrackCheck<'a> {
        if self.min_return_width == 0.0 {
            return TrackCheck::segments(path);
        }
        let end = path.len() + 1;
        full[0] = knot(self.contacts[0], self.leads[0].1.axis());
        full[1..end].copy_from_slice(path);
        full[end] = knot(self.contacts[1], self.leads[1].1.axis());
        TrackCheck::Full(&full[..=end])
    }

    fn vacancy(
        self,
        occupancy: &ScopeOccupancy,
        path: &[RoutePoint],
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        let mut full = [path[0]; 8];
        let tracks = self.candidate_tracks(path, &mut full);
        if let TrackCheck::Full(full) = tracks
            && has_tight_return(full, self.min_return_width, work)?
        {
            return Ok(false);
        }
        Ok(self.clearance(occupancy, path, tracks, work)?.is_clear())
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
        span: GutterSpan,
        used: &ScopeOccupancy,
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
        let step = used.spacing().min(pitch);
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
                    if simple_candidate(&path, span.contacts, work)?
                        && clear(router, &path, span.bounds, span.sides(), work)?
                        && let Some(crossings) = span
                            .clearance(
                                used,
                                &path,
                                TrackCheck::Segments {
                                    path: &path,
                                    score: true,
                                },
                                work,
                            )?
                            .crossings()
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
                return Ok(Some(copy_points(&path, work)?));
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
    span: GutterSpan,
    gutters: [&[f64]; 2],
    used: &ScopeOccupancy,
    pitch: f64,
    shorten_border_leads: [bool; 2],
    work: &mut Work<'_>,
) -> LayoutResult<Option<Vec<RoutePoint>>> {
    let [start, end] = span.leads;
    let [a, b] = [start.0, end.0];
    if position(a) == position(b) {
        return Ok(None);
    }
    let vacant =
        |path: &[RoutePoint], work: &mut Work<'_>| -> LayoutResult<bool> {
            Ok(span.vacancy(used, path, work)?
                && clear(router, path, span.bounds, span.sides(), work)?)
        };
    let axis = start.1.axis();
    if a.x == b.x || a.y == b.y {
        if vacant(&[a, b], work)? {
            return Ok(Some(copy_points(&[a, b], work)?));
        }
    } else if axis != end.1.axis() {
        let turn = if axis == Axis::Horizontal {
            Point { x: b.x, y: a.y }
        } else {
            Point { x: a.x, y: b.y }
        };
        let path = [a, knot(turn, axis), b];
        if vacant(&path, work)? {
            return Ok(Some(copy_points(&path, work)?));
        }
    } else if start.1 == opposite(end.1) {
        let track = if axis == Axis::Horizontal {
            a.x.midpoint(b.x)
        } else {
            a.y.midpoint(b.y)
        };
        let step = used.spacing().min(pitch);
        for shift in [0.0, -step, step] {
            let path = dogleg(a, b, axis, track + shift);
            if vacant(&path, work)? && simple_candidate(&path, span.contacts, work)? {
                return Ok(Some(copy_points(&path, work)?));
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
                    if vacant(&path, work)? && simple_candidate(&path, span.contacts, work)? {
                        return Ok(Some(copy_points(&path, work)?));
                    }
                }
            }
        }
        let (along, sign) = normal(start.1);
        let across = 1 - along;
        let [ac, bc] = [[a.x, a.y], [b.x, b.y]];
        if (bc[along] - ac[along]) * sign as f64 > 2.0 * used.spacing()
            && (bc[across] - ac[across]).abs() >= 2.0 * used.spacing()
        {
            let (p, q) = (
                track - used.spacing() * sign as f64,
                track + used.spacing() * sign as f64,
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
            if vacant(&path, work)? && simple_candidate(&path, span.contacts, work)? {
                return Ok(Some(copy_points(&path, work)?));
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
                if vacant(&path, work)? && simple_candidate(&path, span.contacts, work)? {
                    return Ok(Some(copy_points(&path, work)?));
                }
            }
        }
    }
    let offsets = if span.min_return_width > 0.0 {
        [0.0, 1.0, -1.0, 2.0, -2.0, 0.5, -0.5, 1.5, -1.5]
    } else {
        [0.0, 0.5, -0.5, 1.0, -1.0, 1.5, -1.5, 2.0, -2.0]
    };
    for offset in offsets {
        work.visit(1)?;
        let path = trace_gutter(
            router,
            used,
            span,
            &lines,
            (offset * pitch, false),
            span.min_return_width > 0.0,
            work,
        )?;
        if let Some(path) = path
            && (span.min_return_width > 0.0
                || used
                    .probe(span.edge, TrackCheck::segments(&path), None, work)?
                    .is_clear())
        {
            return Ok(Some(path));
        }
        if pitch == 0.0 {
            break;
        }
    }
    Ok(None)
}

pub(super) fn spaced_dogleg(
    router: &OrthoRouter,
    span: GutterSpan,
    used: &ScopeOccupancy,
    routes: usize,
    work: &mut Work<'_>,
) -> LayoutResult<Option<Vec<RoutePoint>>> {
    let [(start, side), (end, other)] = span.leads;
    if side != opposite(other) {
        return Ok(None);
    }
    let (along, sign) = normal(side);
    let a = [start.x, start.y];
    let b = [end.x, end.y];
    if (b[along] - a[along]) * sign as f64 <= 0.0 || a[1 - along] == b[1 - along] {
        return Ok(None);
    }
    let (min, max) = (a[along].min(b[along]), a[along].max(b[along]));
    let middle = min.midpoint(max);
    let spacing = used.spacing();
    let [from, to] = span.contacts.map(|point| knot(point, side.axis()));
    for offset in 0..=routes {
        work.visit(1)?;
        let shift = spacing * offset as f64;
        if shift > max - middle {
            break;
        }
        for track in [middle - shift, middle + shift] {
            if !(min..=max).contains(&track) {
                continue;
            }
            let path = dogleg(start, end, side.axis(), track);
            let full = [from, path[0], path[1], path[2], path[3], to];
            if span.is_clear(router, used, &path, TrackCheck::Full(&full), work)? {
                return Ok(Some(with_contacts(&path, [from, to], work)?));
            }
            if shift == 0.0 {
                break;
            }
        }
    }
    Ok(None)
}

pub(super) fn spaced_gutter(
    router: &OrthoRouter,
    span: GutterSpan,
    gutters: [&[f64]; 2],
    used: &ScopeOccupancy,
    routes: usize,
    work: &mut Work<'_>,
) -> LayoutResult<Option<Vec<RoutePoint>>> {
    let spacing = used.spacing();
    if spacing <= 0.0 || routes == 0 {
        return Ok(None);
    }
    let lines = Lines::new(gutters, span.bounds);
    let max_shift = span.bounds.width.max(span.bounds.height);
    let contacts = [
        knot(span.contacts[0], span.leads[0].1.axis()),
        knot(span.contacts[1], span.leads[1].1.axis()),
    ];
    for step in 1..=routes {
        let shift = spacing * step as f64;
        if shift > max_shift {
            break;
        }
        for signed in [shift, -shift] {
            work.visit(1)?;
            let Some(middle) =
                trace_gutter(router, used, span, &lines, (signed, true), true, work)?
            else {
                continue;
            };
            let full = with_contacts(&middle, contacts, work)?;
            if !has_tight_return(&full, span.min_return_width, work)?
                && used
                    .probe(span.edge, TrackCheck::Full(&full), None, work)?
                    .is_clear()
            {
                return Ok(Some(full));
            }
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
    occupancy: &ScopeOccupancy,
    span: GutterSpan,
    gutters: [&[f64]; 2],
    work: &mut Work<'_>,
) -> LayoutResult<Option<Vec<RoutePoint>>> {
    trace_gutter(
        router,
        occupancy,
        span,
        &Lines::new(gutters, span.bounds),
        (0.0, false),
        false,
        work,
    )
}

fn distinct_tracks(tracks: [Option<f64>; 4]) -> impl Iterator<Item = f64> {
    tracks
        .into_iter()
        .enumerate()
        .filter_map(move |(slot, track)| {
            track.filter(|track| !tracks[..slot].contains(&Some(*track)))
        })
}

fn trace_gutter(
    router: &OrthoRouter,
    occupancy: &ScopeOccupancy,
    span: GutterSpan,
    lines: &Lines<'_>,
    (shift, shifted_only): (f64, bool),
    separate_tracks: bool,
    work: &mut Work<'_>,
) -> LayoutResult<Option<Vec<RoutePoint>>> {
    let [start, end] = span.leads;
    let ([a, b], [axis_a, axis_b]) = (
        [[start.0.x, start.0.y], [end.0.x, end.0.y]],
        [normal(start.1).0, normal(end.1).0],
    );
    let mut first = lines.outward(position(start.0), start.1, shift, work)?;
    let mut last = lines.outward(position(end.0), end.1, shift, work)?;
    let cross = 1 - axis_a;
    let mut across = if axis_a == axis_b {
        lines.across(cross, a[cross].midpoint(b[cross]), shift, work)?
    } else {
        [None; 4]
    };
    if shifted_only {
        first[3] = None;
        last[3] = None;
        across[2] = None;
        across[3] = None;
    }
    let k = |coords| knot(point(coords), Axis::Horizontal);
    let mut fallback = None;
    let mut usable = |path: &[RoutePoint], work: &mut Work<'_>| -> LayoutResult<bool> {
        let mut full = [path[0]; 8];
        let tracks = if separate_tracks {
            span.candidate_tracks(path, &mut full)
        } else {
            TrackCheck::None
        };
        if let TrackCheck::Full(full) = tracks
            && has_tight_return(full, span.min_return_width, work)?
        {
            return Ok(false);
        }
        if !span.is_clear(router, occupancy, path, tracks, work)? {
            return Ok(false);
        }
        if span.min_return_width > 0.0 && has_tight_return(path, span.min_return_width, work)? {
            if fallback.is_none() {
                let mut points = [path[0]; 6];
                points[..path.len()].copy_from_slice(path);
                fallback = Some((points, path.len()));
            }
            return Ok(false);
        }
        Ok(true)
    };
    for from in distinct_tracks(first) {
        let mut p = a;
        p[axis_a] = from;
        for to in distinct_tracks(last) {
            work.visit(1)?;
            let mut q = b;
            q[axis_b] = to;
            if axis_a != axis_b {
                let mut turn = p;
                turn[axis_b] = to;
                let cand = [start.0, k(p), k(turn), k(q), end.0];
                if usable(&cand, work)? {
                    return Ok(Some(copy_points(&cand, work)?));
                }
            } else if from == to {
                let cand = [start.0, k(p), k(q), end.0];
                if usable(&cand, work)? {
                    return Ok(Some(copy_points(&cand, work)?));
                }
            } else {
                for track in distinct_tracks(across) {
                    let cand = gutter_detour([start.0, end.0], [p, q], cross, track);
                    if usable(&cand, work)? {
                        return Ok(Some(copy_points(&cand, work)?));
                    }
                }
            }
        }
    }
    fallback
        .map(|(points, len)| copy_points(&points[..len], work))
        .transpose()
}

/// Candidate spans have at most five legs between their two reserved terminal leads.
pub(super) fn simple_candidate(
    path: &[RoutePoint],
    [start, end]: [Point; 2],
    work: &mut Work<'_>,
) -> LayoutResult<bool> {
    work.visit(path.len())?;
    let mut legs: [Option<OrthoSegment>; 7] = [None; 7];
    let mut count = 0;
    let mut from = knot(start, Axis::Horizontal);
    for to in path.iter().copied().chain([knot(end, Axis::Horizontal)]) {
        if position(from) == position(to) {
            continue;
        }
        let Some(leg) = OrthoSegment::between(from, to) else {
            return Ok(false);
        };
        let extent = lane_bounds(leg);
        for (i, &prev) in legs[..count].iter().flatten().enumerate() {
            if i + 1 == count {
                if leg.axis == prev.axis && leg.min.max(prev.min) < leg.max.min(prev.max) {
                    return Ok(false);
                }
            } else if extent.overlaps(lane_bounds(prev)) {
                return Ok(false);
            }
        }
        let Some(slot) = legs.get_mut(count) else {
            return Ok(false);
        };
        *slot = Some(leg);
        count += 1;
        from = to;
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NoopWorkControl;

    #[test]
    fn sliding_a_three_leg_run_coalesces_split_collinear_knots() {
        let runway = Bounds {
            x: [25.0, 35.0],
            y: [45.0, 55.0],
        };
        let path = [
            knot(point([10.0, 0.0]), Axis::Horizontal),
            knot(point([30.0, 0.0]), Axis::Horizontal),
            knot(point([30.0, 40.0]), Axis::Vertical),
            knot(point([30.0, 100.0]), Axis::Vertical),
            knot(point([50.0, 100.0]), Axis::Horizontal),
        ];
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let slid = slide_runway(&path, runway, 6.0, &mut work, |path, _| {
            Ok(!path
                .windows(2)
                .any(|pair| runway.intersects_segment(position(pair[0]), position(pair[1]), false)))
        })
        .unwrap()
        .unwrap();
        assert_eq!(slid.len(), 4);
        assert_eq!(slid[1].x, 19.0);
        assert_eq!(slid[2].x, 19.0);
    }

    #[test]
    fn runway_slide_skips_unmovable_outer_legs() {
        let runway = Bounds {
            x: [15.0, 25.0],
            y: [-5.0, 5.0],
        };
        let path = [
            knot(point([10.0, 0.0]), Axis::Horizontal),
            knot(point([40.0, 0.0]), Axis::Horizontal),
            knot(point([40.0, 40.0]), Axis::Vertical),
            knot(point([70.0, 40.0]), Axis::Horizontal),
        ];
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        assert!(
            slide_runway(&path, runway, 6.0, &mut work, |_, _| Ok(true))
                .unwrap()
                .is_none()
        );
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
            edge: None,
            guard_runways: false,
            min_return_width: 0.0,
        };
        let mut used = ScopeOccupancy::new(8.0, false);
        let points = [at(4.0, 18.0), at(20.0, 18.0), at(20.0, 2.0), at(36.0, 2.0)];
        let mut claim = used.transaction();
        claim.stage_route(RouteClaim::Stitched(&points), TrackClaim::Full);
        claim.commit(&mut work).unwrap();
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
            edge: None,
            guard_runways: false,
            min_return_width: 0.0,
        };
        let mut used = ScopeOccupancy::new(8.0, false);
        for y in [29.0, 37.0, 45.0] {
            let points = [at(10.0, y), at(50.0, y)];
            let mut claim = used.transaction();
            claim.stage_route(RouteClaim::Stitched(&points), TrackClaim::Full);
            claim.commit(&mut work).unwrap();
        }
        let path = [at(50.0, 26.0), at(50.0, 48.0), at(10.0, 48.0)];
        assert!(
            separate(&used, &path, &router, span, [false; 2], &mut work)
                .unwrap()
                .is_none()
        );
        assert_eq!(
            separate(&used, &path, &router, span, [false, true], &mut work)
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
            edge: None,
            guard_runways: false,
            min_return_width: 0.0,
        };
        let path = gutter_route(
            &router,
            &ScopeOccupancy::new(0.0, false),
            span,
            [&[6.0], &[1.0]],
            &mut work,
        )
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
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let path = [
            [10.0, 5.0],
            [0.0, 5.0],
            [0.0, 3.0],
            [15.0, 3.0],
            [15.0, 25.0],
        ]
        .map(|at| knot(point(at), Axis::Horizontal));
        assert!(
            simple_candidate(&path, [position(path[0]), position(path[4])], &mut work).unwrap()
        );
        assert!(
            !simple_candidate(&path, [point([10.0, 0.0]), point([15.0, 30.0])], &mut work).unwrap()
        );
    }
}
