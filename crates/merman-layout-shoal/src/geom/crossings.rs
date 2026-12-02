use super::{Bounds, Bvh, BvhEntry, compare_rays};
use crate::work::{LayoutResult, Work, filled, push, reserved};
use crate::{Point, WorkError};
use std::ops::{ControlFlow, Range};

#[derive(Clone, Copy)]
pub(crate) struct CrossingLeg {
    pub(crate) start: Point,
    pub(crate) end: Point,
    pub(crate) next: Option<Point>,
}

impl CrossingLeg {
    fn bounds(self) -> Bounds {
        Bounds::between(self.start, self.end)
    }

    fn key(self) -> ([[u64; 2]; 2], Option<[u64; 2]>) {
        let (a, b) = (point_key(self.start), point_key(self.end));
        match self.next {
            Some(next) => ([a, b], Some(point_key(next))),
            None => ([a.min(b), a.max(b)], None),
        }
    }

    pub(crate) fn crossing(self, other: Self) -> Option<Point> {
        self.intersection(other, false)
    }

    fn painted_crossing(self, other: Self) -> Option<Point> {
        self.intersection(other, true)
    }

    fn intersection(self, other: Self, sampled: bool) -> Option<Point> {
        let (p, q) = (self, other);
        if !p.bounds().overlaps(q.bounds()) {
            return None;
        }
        // Coordinate comparisons are exact for axial segments, even at subnormal scales.
        if p.start.y == p.end.y && q.start.x == q.end.x {
            let at = Point {
                x: q.start.x,
                y: p.start.y,
            };
            if strictly_between(at.x, p.start.x, p.end.x)
                && strictly_between(at.y, q.start.y, q.end.y)
            {
                return Some(at);
            }
        } else if p.start.x == p.end.x && q.start.y == q.end.y {
            return q.intersection(p, sampled);
        }
        if p.end == q.end {
            // Count an intersection at a common interior knot only if the four rays alternate.
            // In particular, a shared endpoint or a shared ray is not a crossing.
            let (pn, qn) = (p.next?, q.next?);
            let ray = |to| delta(p.end, to);
            let (mut a, mut b) = (ray(p.start), ray(pn));
            if compare_rays(a, b).is_gt() {
                std::mem::swap(&mut a, &mut b);
            }
            let (c, d) = (ray(q.start), ray(qn));
            if [c, d]
                .into_iter()
                .any(|r| compare_rays(r, a).is_eq() || compare_rays(r, b).is_eq())
            {
                return None;
            }
            let inside = |r| compare_rays(a, r).is_lt() && compare_rays(r, b).is_lt();
            return (inside(c) != inside(d)).then_some(p.end);
        }
        let [q0, q1] = sides(p, [q.start, q.end], sampled);
        let [p0, p1] = sides(q, [p.start, p.end], sampled);
        if opposite(q0, q1) && opposite(p0, p1) {
            let t = fraction(p0.abs(), p1.abs());
            return Some(Point {
                x: interpolate(p.start.x, p.end.x, t),
                y: interpolate(p.start.y, p.end.y, t),
            });
        }
        if q1 == 0.0 && opposite(p0, p1) && strictly_inside(q.end, p) {
            let [before, after] = sides(p, [q.start, q.next?], sampled);
            return opposite(before, after).then_some(q.end);
        }
        if p1 == 0.0 && opposite(q0, q1) && strictly_inside(p.end, q) {
            let [before, after] = sides(q, [p.start, p.next?], sampled);
            return opposite(before, after).then_some(p.end);
        }
        None
    }
}

fn strictly_between(at: f64, a: f64, b: f64) -> bool {
    a.min(b) < at && at < a.max(b)
}

fn strictly_inside(at: Point, leg: CrossingLeg) -> bool {
    // Use the longer axis so that a nearly axial diagonal can still be split at a knot.
    if (leg.end.x - leg.start.x).abs() >= (leg.end.y - leg.start.y).abs() {
        strictly_between(at.x, leg.start.x, leg.end.x)
    } else {
        strictly_between(at.y, leg.start.y, leg.end.y)
    }
}

fn opposite(a: f64, b: f64) -> bool {
    (a < 0.0 && b > 0.0) || (b < 0.0 && a > 0.0)
}

fn delta(a: Point, b: Point) -> Point {
    let diff = Point {
        x: b.x - a.x,
        y: b.y - a.y,
    };
    if diff.x.is_finite() && diff.y.is_finite() {
        diff
    } else {
        Point {
            x: b.x * 0.5 - a.x * 0.5,
            y: b.y * 0.5 - a.y * 0.5,
        }
    }
}

// Signed distances share a scale across both probes, so they can also locate the intersection.
fn sides(leg: CrossingLeg, probes: [Point; 2], sampled: bool) -> [f64; 2] {
    let (a, b) = (leg.start, leg.end);
    if a.y == b.y || a.x == b.x {
        let across = |p: Point| if a.y == b.y { p.y } else { p.x };
        let origin = across(a);
        let positions = probes.map(across);
        let raw = positions.map(|p| p - origin);
        return if raw.iter().all(|r| r.is_finite()) {
            raw
        } else {
            positions.map(|p| p * 0.5 - origin * 0.5)
        };
    }
    let d = delta(a, b);
    let [v, w] = probes.map(|p| delta(a, p));
    let determinant = |d: Point, v: Point| {
        let (x, y) = (d.x * v.y, d.y * v.x);
        let cross = x - y;
        // Interpolated compound knots carry roundoff from curve sampling.
        if sampled
            && x.is_finite()
            && y.is_finite()
            && cross.abs() <= 16.0 * f64::EPSILON * x.abs().max(y.abs())
        {
            0.0
        } else {
            cross
        }
    };
    let raw = [determinant(d, v), determinant(d, w)];
    if raw
        .iter()
        .all(|r| r.is_finite() && r.abs() >= f64::MIN_POSITIVE)
    {
        return raw;
    }
    let s = d.x.abs().max(d.y.abs());
    let t = v.x.abs().max(v.y.abs()).max(w.x.abs()).max(w.y.abs());
    if t == 0.0 {
        return [0.0; 2];
    }
    let d = Point {
        x: d.x / s,
        y: d.y / s,
    };
    let scaled = [v, w].map(|u| {
        determinant(
            d,
            Point {
                x: u.x / t,
                y: u.y / t,
            },
        )
    });
    // Preserve an exact zero detected in the original arithmetic at ordinary scales.
    if raw
        .iter()
        .any(|r| r.abs() >= f64::MIN_POSITIVE && r.is_finite())
        && raw.iter().all(|r| r.is_finite())
    {
        raw
    } else {
        scaled
    }
}

fn fraction(a: f64, b: f64) -> f64 {
    if a + b < f64::INFINITY {
        a / (a + b)
    } else if a > b {
        1.0 / (1.0 + b / a)
    } else if a < b {
        let ratio = a / b;
        ratio / (1.0 + ratio)
    } else {
        0.5
    }
}

fn interpolate(a: f64, b: f64, t: f64) -> f64 {
    if (b - a).is_finite() {
        a + (b - a) * t
    } else {
        (1.0 - t) * a + t * b
    }
}

#[derive(Clone, Copy)]
pub(crate) struct CrossingSegment {
    leg: CrossingLeg,
    owner: u32,
}

impl CrossingSegment {
    fn through_at(self, contact: Point) -> bool {
        self.leg.end == contact
            && self.leg.next.is_some_and(|next| {
                compare_rays(delta(contact, self.leg.start), delta(contact, next)).is_ne()
            })
    }
}

/// Traces one occurrence at a time, so a knot can carry its outgoing ray without copying routes.
pub(crate) fn push_crossing_segment(
    segments: &mut Vec<CrossingSegment>,
    owner: u32,
    start: Point,
    end: Point,
) -> LayoutResult<()> {
    if ![start.x, start.y, end.x, end.y]
        .into_iter()
        .all(f64::is_finite)
    {
        return Err(WorkError::ArithmeticOverflow.into());
    }
    if start == end {
        return Ok(());
    }
    let leg = CrossingLeg {
        start,
        end,
        next: None,
    };
    if let Some(prev) = segments
        .last_mut()
        .filter(|p| p.owner == owner && p.leg.end == start)
    {
        let whole = CrossingLeg {
            start: prev.leg.start,
            ..leg
        };
        if strictly_inside(start, whole) && sides(whole, [start, start], false)[0] == 0.0 {
            prev.leg.end = end;
            return Ok(());
        }
        prev.leg.next = Some(end);
    }
    push(segments, CrossingSegment { leg, owner })
}

fn point_key(p: Point) -> [u64; 2] {
    [p.x, p.y].map(|v| if v == 0.0 { 0 } else { v.to_bits() })
}

struct Span {
    leg: CrossingLeg,
    members: Range<usize>,
}

struct Fan {
    contact: Point,
    departure: Departure,
    envelope: TraceBounds,
    spans: Bvh<Span>,
}

/// A fan envelope tracks which outer boundaries may contain a crossing. Many routes
/// can enter a fan from its open boundary without crossing another spoke there.
#[derive(Clone, Copy)]
struct TraceBounds {
    bounds: Bounds,
    closed: [[bool; 2]; 2],
}

impl TraceBounds {
    fn of(leg: CrossingLeg) -> Self {
        let closed = |a: f64, b: f64| {
            if a == b {
                [true; 2]
            } else if a < b {
                [false, leg.next.is_some()]
            } else {
                [leg.next.is_some(), false]
            }
        };
        Self {
            bounds: leg.bounds(),
            closed: [
                closed(leg.start.x, leg.end.x),
                closed(leg.start.y, leg.end.y),
            ],
        }
    }

    fn union(self, other: Self) -> Self {
        let bounds = self.bounds.union(other.bounds);
        let closed = |i: usize, extrema: [f64; 2], a: [f64; 2], b: [f64; 2]| {
            [0, 1].map(|j| {
                (extrema[j] == a[j] && self.closed[i][j])
                    || (extrema[j] == b[j] && other.closed[i][j])
            })
        };
        Self {
            bounds,
            closed: [
                closed(0, bounds.x, self.bounds.x, other.bounds.x),
                closed(1, bounds.y, self.bounds.y, other.bounds.y),
            ],
        }
    }

    fn contains(self, point: Point) -> bool {
        let contains = |p: f64, [lo, hi]: [f64; 2], [low_closed, high_closed]: [bool; 2]| {
            (lo < p || low_closed && lo == p) && (p < hi || high_closed && p == hi)
        };
        contains(point.x, self.bounds.x, self.closed[0])
            && contains(point.y, self.bounds.y, self.closed[1])
    }
}

#[derive(Clone, Copy, Default)]
enum Departure {
    #[default]
    None,
    Common(Point),
    Mixed,
}

impl Departure {
    fn add(self, ray: Point) -> Self {
        match self {
            Self::None => Self::Common(ray),
            Self::Common(current) if compare_rays(current, ray).is_eq() => self,
            _ => Self::Mixed,
        }
    }

    fn may_cross(self, source: CrossingSegment, contact: Point) -> bool {
        source.through_at(contact)
            && match self {
                Self::None => false,
                Self::Common(ray) => {
                    compare_rays(delta(contact, source.leg.next.unwrap()), ray).is_ne()
                }
                Self::Mixed => true,
            }
    }
}

const NO_FAN: usize = usize::MAX;
const MIN_FAN_INDEX_SIZE: usize = 128;

#[derive(Clone, Copy)]
struct FanAssignment {
    id: usize,
    degree: usize,
}

/// Index high-degree contact fans together so their incident edges can skip the whole fan.
fn fans(
    segments: &[CrossingSegment],
    work: &mut Work<'_>,
) -> LayoutResult<(Vec<FanAssignment>, Vec<Point>)> {
    let count = segments
        .len()
        .checked_mul(2)
        .ok_or(WorkError::ArithmeticOverflow)?;
    work.charge(count)?;
    let mut ends = reserved(count)?;
    for (i, s) in segments.iter().enumerate() {
        ends.push((point_key(s.leg.start), i));
        ends.push((point_key(s.leg.end), i));
    }
    work.charge_sort(count)?;
    ends.sort_unstable();
    work.charge(
        count
            .checked_add(segments.len())
            .ok_or(WorkError::ArithmeticOverflow)?,
    )?;
    let mut of = filled(
        segments.len(),
        FanAssignment {
            id: NO_FAN,
            degree: 0,
        },
    )?;
    let mut contacts = reserved(count / 32)?;
    for group in ends.chunk_by(|a, b| a.0 == b.0) {
        if group.len() < 32 {
            continue;
        }
        let (key, _) = group[0];
        let [x, y] = key.map(f64::from_bits);
        let fan = contacts.len();
        contacts.push(Point { x, y });
        for &(_, i) in group {
            work.visit(1)?;
            if of[i].degree < group.len() {
                of[i] = FanAssignment {
                    id: fan,
                    degree: group.len(),
                };
            }
        }
    }
    Ok((of, contacts))
}

struct CrossingIndex<'a> {
    segments: &'a [CrossingSegment],
    order: Vec<usize>,
    spans: Bvh<Span>,
    fans: Bvh<Fan>,
}

impl<'a> CrossingIndex<'a> {
    fn new(segments: &'a [CrossingSegment], work: &mut Work<'_>) -> LayoutResult<Self> {
        if segments.len() < MIN_FAN_INDEX_SIZE {
            // Small scenes do not need the two sorts for spoke and trunk compression.
            work.charge(segments.len())?;
            let mut spans = reserved(segments.len())?;
            spans.extend(segments.iter().enumerate().map(|(i, s)| Span {
                leg: s.leg,
                members: i..i + 1,
            }));
            return Ok(Self {
                segments,
                order: Vec::new(),
                spans: Bvh::build_with_work(spans, |s| s.leg.bounds(), work)?,
                fans: Bvh::build_with_work(Vec::new(), |f: &Fan| f.envelope.bounds, work)?,
            });
        }
        let (fans, contacts) = fans(segments, work)?;
        let fan_of = |i: usize| fans[i].id;
        work.charge(segments.len())?;
        let mut order = reserved(segments.len())?;
        order.extend(0..segments.len());
        work.sort(&mut order, |&a, &b| {
            fan_of(a)
                .cmp(&fan_of(b))
                .then_with(|| segments[a].leg.key().cmp(&segments[b].leg.key()))
                .then(segments[a].owner.cmp(&segments[b].owner))
                .then(a.cmp(&b))
        })?;
        work.charge(
            order
                .len()
                .checked_mul(2)
                .ok_or(WorkError::ArithmeticOverflow)?,
        )?;
        let mut indexed_fans = Vec::new();
        let mut ungrouped = Vec::new();
        let mut cursor = 0;
        for cohort in order.chunk_by(|&a, &b| fan_of(a) == fan_of(b)) {
            let contact = contacts.get(fan_of(cohort[0])).copied();
            let mut spans = Vec::new();
            let mut departure = Departure::None;
            let mut envelope: Option<TraceBounds> = None;
            for group in cohort.chunk_by(|&a, &b| segments[a].leg.key() == segments[b].leg.key()) {
                work.visit(1)?;
                let leg = segments[group[0]].leg;
                let members = cursor..cursor + group.len();
                cursor = members.end;
                let span = Span { leg, members };
                if let Some(contact) = contact {
                    let bounds = TraceBounds::of(leg);
                    envelope = Some(envelope.map_or(bounds, |previous| previous.union(bounds)));
                    if segments[group[0]].through_at(contact) {
                        departure = departure.add(delta(contact, leg.next.unwrap()));
                    }
                    push(&mut spans, span)?;
                } else {
                    push(&mut ungrouped, span)?;
                }
            }
            if let (Some(contact), Some(envelope)) = (contact, envelope) {
                push(
                    &mut indexed_fans,
                    Fan {
                        contact,
                        departure,
                        envelope,
                        spans: Bvh::build_with_work(spans, |span| span.leg.bounds(), work)?,
                    },
                )?;
            }
        }
        let spans = Bvh::build_with_work(ungrouped, |span| span.leg.bounds(), work)?;
        let fans = Bvh::build_with_work(indexed_fans, |fan| fan.envelope.bounds, work)?;
        Ok(Self {
            segments,
            order,
            spans,
            fans,
        })
    }

    fn visit(
        &self,
        source: CrossingSegment,
        cross: fn(CrossingLeg, CrossingLeg) -> Option<Point>,
        work: &mut Work<'_>,
        mut hit: impl FnMut(u32, Point, &mut Work<'_>) -> LayoutResult<ControlFlow<()>>,
    ) -> LayoutResult<ControlFlow<()>> {
        let bounds = source.leg.bounds();
        let end = source.leg.end;
        let axis = |[lo, hi]: [f64; 2], [min, max]: [f64; 2]| {
            if lo == hi {
                min <= lo && lo <= max && min != max
            } else {
                lo < max && min < hi
            }
        };
        let intersects_open = |node: Bounds| axis(bounds.x, node.x) && axis(bounds.y, node.y);
        let intersects = |node: Bounds| {
            // The start knot belongs to the preceding leg. Only the open span and a
            // continuing end knot can cross, even when this subtree touches the leg.
            intersects_open(node)
                || source.leg.next.is_some()
                    && (node.x[0]..=node.x[1]).contains(&end.x)
                    && (node.y[0]..=node.y[1]).contains(&end.y)
        };
        let owner = |i: usize| self.segments[i].owner;
        let mut visit_span = |span: &Span, work: &mut Work<'_>| -> LayoutResult<ControlFlow<()>> {
            if !intersects(span.leg.bounds()) {
                return Ok(ControlFlow::Continue(()));
            }
            if span.members.len() == 1 {
                let i = span.members.start;
                let peer = owner(self.order.get(i).copied().unwrap_or(i));
                return if peer > source.owner
                    && let Some(at) = cross(source.leg, span.leg)
                {
                    hit(peer, at, work)
                } else {
                    Ok(ControlFlow::Continue(()))
                };
            }
            let members = &self.order[span.members.clone()];
            if owner(*members.last().unwrap()) <= source.owner {
                return Ok(ControlFlow::Continue(()));
            }
            if let Some(at) = cross(source.leg, span.leg) {
                work.visit(members.len().ilog2() as usize + 1)?;
                let first = members.partition_point(|&i| owner(i) <= source.owner);
                for &i in &members[first..] {
                    work.visit(1)?;
                    if hit(owner(i), at, work)?.is_break() {
                        return Ok(ControlFlow::Break(()));
                    }
                }
            }
            Ok(ControlFlow::Continue(()))
        };
        let mut query_spans = |spans: &Bvh<Span>, work: &mut Work<'_>| {
            spans.visit(|entry| -> LayoutResult<ControlFlow<(), bool>> {
                work.visit(1)?;
                match entry {
                    BvhEntry::Node(node) => Ok(ControlFlow::Continue(intersects(node))),
                    BvhEntry::Item(span) => Ok(visit_span(span, work)?.map_continue(|()| true)),
                }
            })
        };
        if query_spans(&self.spans, work)?.is_break() {
            return Ok(ControlFlow::Break(()));
        }
        self.fans.visit(|entry| {
            work.visit(1)?;
            match entry {
                BvhEntry::Node(node) => Ok(ControlFlow::Continue(intersects(node))),
                BvhEntry::Item(fan) => {
                    let has_contact = source.leg.start == fan.contact
                        || source.leg.end == fan.contact
                            && !fan.departure.may_cross(source, fan.contact);
                    if has_contact
                        || !(intersects_open(fan.envelope.bounds)
                            || source.leg.next.is_some() && fan.envelope.contains(end))
                    {
                        return Ok(ControlFlow::Continue(true));
                    }
                    Ok(query_spans(&fan.spans, work)?.map_continue(|()| true))
                }
            }
        })
    }
}

/// Process every segment of an edge together. The current edge ID is a stamp, so deduplication
/// uses one cell per edge regardless of how many pairs intersect. Stop once the limit is reached.
pub(crate) fn count_crossing_pairs(
    segments: &[CrossingSegment],
    edges: usize,
    limit: u64,
    sampled: bool,
    mut accept: impl FnMut(u32, u32, Point) -> bool,
    work: &mut Work<'_>,
) -> LayoutResult<u64> {
    if limit == 0 || segments.len() < 2 {
        return Ok(0);
    }
    let index = CrossingIndex::new(segments, work)?;
    work.charge(edges)?;
    let mut visited = filled(edges, u32::MAX)?;
    let mut count = 0;
    let cross = if sampled {
        CrossingLeg::painted_crossing
    } else {
        CrossingLeg::crossing
    };
    let highest = segments.last().unwrap().owner;
    for &segment in segments {
        if segment.owner == highest {
            break;
        }
        work.visit(1)?;
        let result = index.visit(segment, cross, work, |other, at, _| {
            let stamp = &mut visited[other as usize];
            if *stamp != segment.owner && accept(segment.owner, other, at) {
                *stamp = segment.owner;
                count += 1;
                if count >= limit {
                    return Ok(ControlFlow::Break(()));
                }
            }
            Ok(ControlFlow::Continue(()))
        })?;
        if result.is_break() {
            break;
        }
    }
    Ok(count)
}
