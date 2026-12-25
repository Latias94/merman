#[cfg(any(test, feature = "resources"))]
use super::RoutePaintScratch;
use super::pen::svg_cubic;
use super::{
    EdgeClearance, LEAD, ObstacleOwner, RoutePaintError, RoutePaintWork, RouteStyle,
    TerminalContact, clearance,
};
use crate::LayoutPoint;
use crate::route_types::{Axis, KnotKind, Marker, RoutePoint, Side, sweep_handle_fraction};
use kurbo::{CubicBez, Line, Point, Vec2};

const STEP_INSET: f64 = 12.0;
const TURN_HANDLE: f64 = 0.62;
const TERMINAL_TURN_RADIUS: f64 = 24.0;
const MAX_CORNER_ARM: f64 = TERMINAL_TURN_RADIUS;
const MAX_CORNER_ASPECT: f64 = 3.0;
const QUARTER_CIRCLE_HANDLE: f64 = 0.552_284_749_830_793_6;
#[cfg(feature = "layout-shoal")]
use merman_layout_shoal::{MIN_CROSSBAR_ARM, steep_sweep_run_limit};
#[cfg(not(feature = "layout-shoal"))]
const MIN_CROSSBAR_ARM: f64 = 8.0;
const MICRO_JOG_LIMIT: f64 = 8.0;

#[cfg(not(feature = "layout-shoal"))]
fn steep_sweep_run_limit(across: f64) -> f64 {
    let across = across.abs();
    if across > 48.0 && across <= 960.0 {
        across / 2.2
    } else {
        0.0
    }
}

pub(super) fn suppresses_crossbar(start: RoutePoint, end: RoutePoint) -> bool {
    start.kind == KnotKind::ContourDeparture
        || (start.kind == KnotKind::SmoothSweep && end.kind == KnotKind::SmoothSweep)
}

pub(super) fn outward(side: Side) -> Vec2 {
    match side {
        Side::Top => Vec2::new(0.0, -1.0),
        Side::Right => Vec2::new(1.0, 0.0),
        Side::Bottom => Vec2::new(0.0, 1.0),
        Side::Left => Vec2::new(-1.0, 0.0),
    }
}

pub fn group_lead_side(side: Side, port: RoutePoint, next: RoutePoint) -> Side {
    match side {
        Side::Top if next.y > port.y => Side::Bottom,
        Side::Right if next.x < port.x => Side::Left,
        Side::Bottom if next.y < port.y => Side::Top,
        Side::Left if next.x > port.x => Side::Right,
        _ => side,
    }
}

pub(super) fn position(p: RoutePoint) -> Point {
    Point::new(p.x, p.y)
}

pub(super) fn at(p: Point, axis: Axis) -> RoutePoint {
    RoutePoint::new(p.x, p.y, axis)
}

pub(super) const ALIGN_EPS: f64 = 1e-9;

pub(super) fn aligned(a: Point, b: Point) -> bool {
    (a.x - b.x).abs() <= ALIGN_EPS || (a.y - b.y).abs() <= ALIGN_EPS
}

pub(super) fn has_offset_leg(route: &[RoutePoint]) -> bool {
    route
        .windows(2)
        .any(|leg| !aligned(position(leg[0]), position(leg[1])))
}

/// Drop only redundant orthogonal knots. In particular a U-turn or a shelf between two
/// diagonal legs carries geometry even if two of its coordinates match nearby points.
pub(super) fn push_knot(knots: &mut Vec<RoutePoint>, p: RoutePoint) {
    let Some(&last) = knots.last() else {
        knots.push(p);
        return;
    };
    let (b, c) = (position(last), position(p));
    if (b - c).hypot() <= ALIGN_EPS {
        if p.kind == KnotKind::GapBoundary
            || (p.kind == KnotKind::SmoothSweep && last.kind != KnotKind::GapBoundary)
            || (p.kind == KnotKind::ContourDeparture && last.kind == KnotKind::Free)
        {
            knots.last_mut().unwrap().kind = p.kind;
        }
        return;
    }
    if last.kind == KnotKind::Free
        && let [.., a, _] = knots.as_slice()
    {
        let a = position(*a);
        if (((a.x - b.x).abs() <= ALIGN_EPS && (b.x - c.x).abs() <= ALIGN_EPS)
            || ((a.y - b.y).abs() <= ALIGN_EPS && (b.y - c.y).abs() <= ALIGN_EPS))
            && (b - a).dot(c - b) > 0.0
        {
            knots.pop();
        }
    }
    knots.push(p);
}

fn step_level(
    style: RouteStyle,
    from: f64,
    to: f64,
    terminals: (Option<&Terminal>, Option<&Terminal>),
    existing_level: Option<f64>,
) -> f64 {
    let delta = to - from;
    let sign = delta.signum();
    let trims = (
        terminals.0.map_or(0.0, |end| end.marker.trim),
        terminals.1.map_or(0.0, |end| end.marker.trim),
    );
    let available = (delta.abs() - trims.0 - trims.1).max(0.0);
    let inset = STEP_INSET.min(available / 4.0);
    let offset = match style {
        RouteStyle::StepBefore => trims.0 + inset,
        RouteStyle::StepAfter => delta.abs() - trims.1 - inset,
        _ => existing_level.map_or(delta.abs() * 0.5, |level| sign * (level - from)),
    };
    let reserved = |end: Option<&Terminal>| end.map_or(0.0, |end| end.marker.trim + end.lead());
    let lo = reserved(terminals.0);
    let hi = delta.abs() - reserved(terminals.1);
    from + sign
        * if lo <= hi {
            offset.clamp(lo, hi)
        } else {
            delta.abs() * 0.5
        }
}

#[derive(Clone, Copy)]
pub(super) struct StepCrossbar {
    from: f64,
    level: f64,
    to: f64,
    axis: Axis,
    b_index: usize,
    c_index: usize,
}

impl StepCrossbar {
    pub(super) fn from_knots(knots: &[RoutePoint]) -> Option<Self> {
        let len = knots.len();
        if len < 4 {
            return None;
        }
        let a = knots[0];
        let d = knots[len - 1];
        if a.x != d.x
            && let Some(c_index) = knots.iter().position(|p| p.x != a.x)
            && c_index >= 2
            && c_index + 1 < len
        {
            let b_index = c_index - 1;
            let b = knots[b_index];
            let c = knots[c_index];
            if b.y == c.y
                && knots[..=b_index].iter().all(|p| p.x == a.x)
                && knots[c_index..].iter().all(|p| p.x == d.x)
            {
                return Some(Self {
                    from: a.y,
                    level: b.y,
                    to: d.y,
                    axis: Axis::Vertical,
                    b_index,
                    c_index,
                });
            }
        }
        if a.y != d.y
            && let Some(c_index) = knots.iter().position(|p| p.y != a.y)
            && c_index >= 2
            && c_index + 1 < len
        {
            let b_index = c_index - 1;
            let b = knots[b_index];
            let c = knots[c_index];
            if b.x == c.x
                && knots[..=b_index].iter().all(|p| p.y == a.y)
                && knots[c_index..].iter().all(|p| p.y == d.y)
            {
                return Some(Self {
                    from: a.x,
                    level: b.x,
                    to: d.x,
                    axis: Axis::Horizontal,
                    b_index,
                    c_index,
                });
            }
        }
        None
    }

    pub(super) fn follows(self, normal: Vec2) -> bool {
        let sign = match self.axis {
            Axis::Horizontal => normal.x,
            Axis::Vertical => normal.y,
        };
        sign * (self.level - self.from) > 0.0 && sign * (self.to - self.level) > 0.0
    }
}

/// v13 moves an existing single-crossbar step only when its crossbar lies between the ends,
/// both endpoints are real terminals (not a compound border stitch), and the relocated
/// segments remain clear of obstacles.
pub(super) fn move_step(
    style: RouteStyle,
    knots: &mut Vec<RoutePoint>,
    crossbar: StepCrossbar,
    terminals: (&Terminal, &Terminal),
    clearance: Option<EdgeClearance<'_>>,
) -> Result<(), RoutePaintError> {
    if knots.len() < 4 {
        return Ok(());
    }
    let StepCrossbar {
        from,
        level,
        to,
        axis,
        b_index,
        c_index,
    } = crossbar;
    let a = knots[0];
    let b = knots[b_index];
    let c = knots[c_index];
    let d = knots[knots.len() - 1];
    let shortened = terminals.0.lead_limit.is_finite();
    let sign = (to - from).signum();
    if !shortened
        && (!matches!(style, RouteStyle::StepBefore | RouteStyle::StepAfter)
            || sign * (level - from) <= terminals.0.marker.trim
            || sign * (to - level) <= terminals.1.marker.trim)
    {
        return Ok(());
    }
    let ends = (Some(terminals.0), Some(terminals.1));
    let next_level = step_level(style, from, to, ends, Some(level));
    if (next_level - level).abs() <= ALIGN_EPS {
        return Ok(());
    }
    let (mut next_b, mut next_c) = (b, c);
    match axis {
        Axis::Horizontal => {
            next_b.x = next_level;
            next_c.x = next_level;
        }
        Axis::Vertical => {
            next_b.y = next_level;
            next_c.y = next_level;
        }
    }
    if let Some(clearance) = clearance
        && clearance.blocks_path(&[a, next_b, next_c, d].map(position))?
    {
        if shortened
            && (step_level(RouteStyle::Step, from, to, ends, Some(level)) - level).abs() > ALIGN_EPS
        {
            return Err(RoutePaintError::NoClearDetour);
        }
        return Ok(());
    }
    if knots.len() == 4 {
        knots[1] = next_b;
        knots[2] = next_c;
    } else {
        knots.clear();
        knots.extend_from_slice(&[a, next_b, next_c, d]);
    }
    Ok(())
}

pub(super) fn steps(
    out: &mut Vec<RoutePoint>,
    style: RouteStyle,
    route: &[RoutePoint],
    terminals: (Option<&Terminal>, Option<&Terminal>),
    clearance: Option<EdgeClearance<'_>>,
    work: RoutePaintWork<'_>,
) -> Result<(), RoutePaintError> {
    out.clear();
    work.debit(route.len())?;
    RoutePaintWork::try_reserve_route(out, route.len())?;
    out.push(route[0]);
    for (i, pair) in route.windows(2).enumerate() {
        let [a, b] = [pair[0], pair[1]];
        if !aligned(position(a), position(b)) {
            let ends = (
                if i == 0 { terminals.0 } else { None },
                if i + 2 == route.len() {
                    terminals.1
                } else {
                    None
                },
            );
            for candidate in std::iter::once(style).chain(
                [
                    RouteStyle::Step,
                    RouteStyle::StepBefore,
                    RouteStyle::StepAfter,
                ]
                .into_iter()
                .filter(|candidate| *candidate != style),
            ) {
                let (p, q) = match b.axis {
                    Axis::Vertical => {
                        let y = step_level(candidate, a.y, b.y, ends, None);
                        (RoutePoint { y, ..a }, RoutePoint { y, ..b })
                    }
                    Axis::Horizontal => {
                        let x = step_level(candidate, a.x, b.x, ends, None);
                        (RoutePoint { x, ..a }, RoutePoint { x, ..b })
                    }
                };
                if let Some(guard) = clearance
                    && guard.blocks_path(&[a, p, q, b].map(position))?
                {
                    continue;
                }
                work.reserve_route(out, 3)?;
                push_knot(out, p);
                push_knot(out, q);
                break;
            }
            // An offset leg without a clear crossbar reaches the bounded rectilinear detour.
        }
        work.reserve_route(out, 1)?;
        push_knot(out, b);
    }
    Ok(())
}

/// Reduce multiple same-direction offsets between fixed borders to one clear turn near the caption.
pub(super) fn caption_crossbar(
    route: &[RoutePoint],
    style: RouteStyle,
    guard: EdgeClearance<'_>,
) -> Result<Option<[RoutePoint; 4]>, RoutePaintError> {
    let (&[first, second, .., penultimate, last], Some(label)) = (route, guard.label_bounds) else {
        return Ok(None);
    };
    if !label.is_finite() || label.width() <= 0.0 || label.height() <= 0.0 {
        return Ok(None);
    }
    let vertical = (first.x - second.x).abs() <= ALIGN_EPS;
    let axes = |p: Point| if vertical { (p.y, p.x) } else { (p.x, p.y) };
    let (start_run, start_lane) = axes(position(first));
    let (end_run, end_lane) = axes(position(last));
    let (run, lane) = axes(label.center());
    let inside = |from: f64, value: f64, to: f64| from.min(to) < value && value < from.max(to);
    let caption_half_span = if vertical {
        label.width()
    } else {
        label.height()
    } / 2.0;
    let gap = LEAD + guard.stroke_outset();
    let attaches = |shaft_lane: f64| (shaft_lane - lane).abs() + gap < caption_half_span;
    if !inside(start_run, run, end_run)
        || start_lane == end_lane
        || !(attaches(start_lane) || attaches(end_lane))
        || (axes(position(second)).1 - start_lane).abs() > ALIGN_EPS
        || (axes(position(penultimate)).1 - end_lane).abs() > ALIGN_EPS
    {
        return Ok(None);
    }
    let mut changes = 0;
    let mut first_turn = None;
    let mut last_turn = start_run;
    let mut lateral_reversal = 0.0;
    for pair in route.windows(2) {
        let (a, b) = (axes(position(pair[0])), axes(position(pair[1])));
        if (b.0 - a.0) * (end_run - start_run).signum() < -ALIGN_EPS {
            return Ok(None);
        }
        if (b.1 - a.1).abs() > ALIGN_EPS {
            changes += 1;
            first_turn.get_or_insert(a.0);
            last_turn = b.0;
            lateral_reversal += ((a.1 - b.1) * (end_lane - start_lane).signum()).max(0.0);
        }
    }
    let Some(first_turn) = first_turn else {
        return Ok(None);
    };
    if changes < 2 || lateral_reversal > STEP_INSET || !inside(first_turn, run, last_turn) {
        return Ok(None);
    }
    let axis = if vertical {
        Axis::Horizontal
    } else {
        Axis::Vertical
    };
    let (lo, hi) = if vertical {
        (label.y0, label.y1)
    } else {
        (label.x0, label.x1)
    };
    // Keep a visible lead between the label backplate and the bend. The parallel arm may
    // still meet the caption so its backplate interrupts the shaft across its short axis.
    let levels = if (end_run > start_run) == (style == RouteStyle::StepBefore) {
        [lo - gap, hi + gap]
    } else {
        [hi + gap, lo - gap]
    };
    for level in levels {
        if !inside(first_turn, level, last_turn) {
            continue;
        }
        let lane_at_caption = if inside(start_run, run, level) {
            start_lane
        } else {
            end_lane
        };
        if !attaches(lane_at_caption) {
            continue;
        }
        let on_plane = |p: RoutePoint| {
            if vertical {
                RoutePoint {
                    y: level,
                    axis,
                    ..p
                }
            } else {
                RoutePoint {
                    x: level,
                    axis,
                    ..p
                }
            }
        };
        let candidate = [first, on_plane(first), on_plane(last), last];
        if !guard.blocks_path(&candidate.map(position))? {
            return Ok(Some(candidate));
        }
    }
    Ok(None)
}

pub(super) fn sweep_curve(
    from: Point,
    end: RoutePoint,
    contour_departure: bool,
    scale: f64,
) -> CubicBez {
    #[cfg(feature = "layout-shoal")]
    if !contour_departure {
        let [a, b, c, d] =
            merman_layout_shoal::sweep_controls(shoal_point(from), end, scale).map(kurbo_point);
        return CubicBez::new(a, b, c, d);
    }
    let to = position(end);
    let delta = to - from;
    let (run, across) = match end.axis {
        Axis::Vertical => (delta.y, delta.x),
        Axis::Horizontal => (delta.x, delta.y),
    };
    let length = run * sweep_handle_fraction(across, run) * scale;
    let across_handle = if contour_departure {
        (0.35 * length.abs())
            .min(0.25 * across.abs())
            .copysign(across)
    } else {
        0.0
    };
    let (departure, arrival) = match end.axis {
        Axis::Vertical => (Vec2::new(across_handle, length), Vec2::new(0.0, length)),
        Axis::Horizontal => (Vec2::new(length, across_handle), Vec2::new(length, 0.0)),
    };
    CubicBez::new(from, from + departure, to - arrival, to)
}

#[cfg(feature = "layout-shoal")]
fn shoal_point(point: Point) -> merman_layout_shoal::Point {
    merman_layout_shoal::Point {
        x: point.x,
        y: point.y,
    }
}

#[cfg(feature = "layout-shoal")]
fn kurbo_point(point: merman_layout_shoal::Point) -> Point {
    Point::new(point.x, point.y)
}

#[cfg(feature = "layout-shoal")]
fn crossbar_turns(crossbar: &merman_layout_shoal::RoundedCrossbar, scale: f64) -> [CubicBez; 2] {
    crossbar.corners(scale).map(|curve| {
        let [a, b, c, d] = curve.map(kurbo_point);
        CubicBez::new(a, b, c, d)
    })
}

#[cfg(feature = "layout-shoal")]
pub(super) fn centered_crossbar(from: Point, end: RoutePoint) -> Option<[CubicBez; 2]> {
    let crossbar = merman_layout_shoal::RoundedCrossbar::new(shoal_point(from), end, 0.5)?;
    Some(crossbar_turns(&crossbar, 1.0))
}

fn corner_curve(
    corner: Point,
    incoming: Vec2,
    outgoing: Vec2,
    before: f64,
    after: f64,
    handle: f64,
) -> CubicBez {
    let start = corner - incoming * before;
    let end = corner + outgoing * after;
    CubicBez::new(
        start,
        start + incoming * (handle * before),
        end - outgoing * (handle * after),
        end,
    )
}

pub(super) fn steep_offset(from: Point, end: RoutePoint) -> Option<(f64, f64)> {
    let (run, across) = match end.axis {
        Axis::Vertical => (end.y - from.y, end.x - from.x),
        Axis::Horizontal => (end.x - from.x, end.y - from.y),
    };
    (run.abs() >= 2.0 * MIN_CROSSBAR_ARM && run.abs() < steep_sweep_run_limit(across))
        .then_some((run, across))
}

#[cfg(any(test, feature = "resources"))]
fn prepare_sweep_body(
    points: &[RoutePoint],
    sides: (Side, Side),
    markers: (Marker, Marker),
    scratch: &mut RoutePaintScratch,
    work: RoutePaintWork<'_>,
) -> Result<bool, RoutePaintError> {
    let [first, .., last] = points else {
        return Ok(false);
    };
    let start = Terminal::new(*first, sides.0, markers.0, true);
    let end = Terminal::new(*last, sides.1, markers.1, true);
    let route = &mut scratch.knots;
    route.clear();
    work.debit(points.len())?;
    RoutePaintWork::try_reserve_route(route, points.len())?;
    for &point in points {
        push_knot(route, point);
    }
    if route.len() < 2 {
        return Ok(false);
    }
    prepare_body(route, &mut scratch.body, (Some(&start), Some(&end)), work)?;
    Ok(true)
}

#[cfg(any(test, feature = "resources"))]
pub(super) fn may_use_rounded_crossbar(
    points: &[RoutePoint],
    sides: (Side, Side),
    markers: (Marker, Marker),
    scratch: &mut RoutePaintScratch,
    work: RoutePaintWork<'_>,
) -> Result<bool, RoutePaintError> {
    if !prepare_sweep_body(points, sides, markers, scratch, work)? {
        return Ok(false);
    }
    Ok(scratch.body.windows(2).any(|pair| {
        !suppresses_crossbar(pair[0], pair[1]) && steep_offset(position(pair[0]), pair[1]).is_some()
    }))
}

#[cfg(all(feature = "layout-shoal", feature = "resources"))]
pub(super) fn centered_crossbar_is_certified(
    points: &[RoutePoint],
    sides: (Side, Side),
    scratch: &RoutePaintScratch,
    roundoff: f64,
    work: RoutePaintWork<'_>,
) -> Result<bool, RoutePaintError> {
    use merman_layout_shoal::adjacent_sweep_leg;

    work.debit(points.len())?;
    work.debit(scratch.body.len())?;
    let Some(Some([from, to])) = adjacent_sweep_leg(&scratch.body) else {
        return Ok(false);
    };
    let normal = outward(sides.0);
    let forward = position(to) - position(from);
    if sides.0.axis() != to.axis
        || normal != -outward(sides.1)
        || forward.dot(normal) <= 0.0
        || !matches!(adjacent_sweep_leg(points), Some(Some(_)))
    {
        return Ok(false);
    }
    let Some((run, across)) = steep_offset(position(from), to) else {
        return Ok(false);
    };
    let across = across.abs();
    let run = run.abs();
    Ok(across - 48.0 > roundoff
        && 960.0 - across > roundoff
        && run - 2.0 * MIN_CROSSBAR_ARM > roundoff
        && steep_sweep_run_limit(across) - run > roundoff)
}

pub(super) fn steep_crossbar(
    from: Point,
    end: RoutePoint,
    guard: EdgeClearance<'_>,
    candidates: &mut Vec<kurbo::Rect>,
) -> Result<Option<[CubicBez; 2]>, RoutePaintError> {
    let to = position(end);
    let Some((run, span)) = steep_offset(from, end) else {
        return Ok(None);
    };
    #[cfg(feature = "layout-shoal")]
    let _ = (run, span);
    #[cfg(not(feature = "layout-shoal"))]
    let (u, v) = match end.axis {
        Axis::Vertical => (Vec2::new(0.0, run.signum()), Vec2::new(span.signum(), 0.0)),
        Axis::Horizontal => (Vec2::new(run.signum(), 0.0), Vec2::new(0.0, span.signum())),
    };
    let cubic_meets_label = |curve, label| {
        clearance::overlaps(clearance::control_bounds(curve), label)
            && clearance::cubic_enters(curve, label)
    };
    let attached_label = guard
        .label_bounds
        .filter(|label| label.is_finite() && label.width() > 0.0 && label.height() > 0.0)
        .filter(|&label| cubic_meets_label(sweep_curve(from, end, false, 1.0), label));
    for fraction in [0.5_f64, 0.35, 0.65] {
        #[cfg(feature = "layout-shoal")]
        let Some(crossbar) =
            merman_layout_shoal::RoundedCrossbar::new(shoal_point(from), end, fraction)
        else {
            continue;
        };
        #[cfg(feature = "layout-shoal")]
        let (arm, [first, last]) = (crossbar.arm, crossbar.apices.map(kurbo_point));
        #[cfg(not(feature = "layout-shoal"))]
        let arm = (run.abs() * fraction.min(1.0 - fraction))
            .min(span.abs() / 2.0)
            .min(MAX_CORNER_ARM);
        #[cfg(not(feature = "layout-shoal"))]
        let [first, last] = match end.axis {
            Axis::Vertical => [from, to].map(|p| Point::new(p.x, from.y + run * fraction)),
            Axis::Horizontal => [from, to].map(|p| Point::new(from.x + run * fraction, p.y)),
        };
        if arm < MIN_CROSSBAR_ARM || guard.blocks_path(&[from, first, last, to])? {
            continue;
        }
        let turns = |scale| {
            #[cfg(feature = "layout-shoal")]
            return crossbar_turns(&crossbar, scale);
            #[cfg(not(feature = "layout-shoal"))]
            {
                let arm = arm * scale;
                [
                    corner_curve(first, u, v, arm, arm, QUARTER_CIRCLE_HANDLE),
                    corner_curve(last, v, u, arm, arm, QUARTER_CIRCLE_HANDLE),
                ]
            }
        };
        let [full_a, full_b] = turns(1.0);
        guard.collect_candidates_multi(
            &[
                clearance::control_bounds(svg_cubic(full_a)),
                clearance::control_bounds(svg_cubic(full_b)),
            ],
            candidates,
        )?;
        let scale = if candidates.is_empty()
            || (!guard.candidates_block_cubic(candidates, full_a)?
                && !guard.candidates_block_cubic(candidates, full_b)?)
        {
            1.0
        } else {
            let Some(scale) = shrink_smoothing_scale(|scale| {
                let [a, b] = turns(scale);
                Ok(guard.candidates_block_cubic(candidates, a)?
                    || guard.candidates_block_cubic(candidates, b)?)
            })?
            else {
                continue;
            };
            scale
        };
        if arm * scale < MIN_CROSSBAR_ARM {
            continue;
        }
        let [a, b] = turns(scale);
        // Off-center candidates can clear the blockers by leaving the host caption behind.
        if attached_label.is_some_and(|label| {
            ![
                Line::new(from, a.p0),
                Line::new(a.p3, b.p0),
                Line::new(b.p3, to),
            ]
            .into_iter()
            .any(|leg| clearance::line_enters(leg.p0, leg.p1, label))
                && !cubic_meets_label(a, label)
                && !cubic_meets_label(b, label)
        }) {
            continue;
        }
        return Ok(Some([a, b]));
    }
    Ok(None)
}

fn right_angle(route: &[RoutePoint], i: usize) -> bool {
    if i == 0 || i + 1 >= route.len() {
        return false;
    }
    let a = position(route[i - 1]);
    let b = position(route[i]);
    let c = position(route[i + 1]);
    let ab_vert = (a.x - b.x).abs() <= ALIGN_EPS && (a.y - b.y).abs() > ALIGN_EPS;
    let ab_horiz = (a.y - b.y).abs() <= ALIGN_EPS && (a.x - b.x).abs() > ALIGN_EPS;
    let bc_vert = (b.x - c.x).abs() <= ALIGN_EPS && (b.y - c.y).abs() > ALIGN_EPS;
    let bc_horiz = (b.y - c.y).abs() <= ALIGN_EPS && (b.x - c.x).abs() > ALIGN_EPS;
    (ab_vert && bc_horiz) || (ab_horiz && bc_vert)
}

pub(super) struct RightAngle {
    knot: Point,
    pub(super) incoming: Vec2,
    pub(super) outgoing: Vec2,
    pub(super) before: f64,
    pub(super) after: f64,
    previous_turn: bool,
    next_turn: bool,
}

impl RightAngle {
    pub(super) fn at(body: &[RoutePoint], i: usize) -> Option<Self> {
        if !right_angle(body, i) {
            return None;
        }
        let knot = position(body[i]);
        let incoming = knot - position(body[i - 1]);
        let outgoing = position(body[i + 1]) - knot;
        let before = incoming.hypot();
        let after = outgoing.hypot();
        let previous_turn = right_angle(body, i - 1);
        let next_turn = right_angle(body, i + 1);
        Some(Self {
            knot,
            incoming: incoming / before,
            outgoing: outgoing / after,
            before: if previous_turn { before * 0.5 } else { before },
            after: if next_turn { after * 0.5 } else { after },
            previous_turn,
            next_turn,
        })
    }

    pub(super) fn cubic(
        self,
        body: &[RoutePoint],
        i: usize,
        terminals: (Option<&Terminal>, Option<&Terminal>),
    ) -> impl Fn(f64) -> CubicBez {
        let on_normal = |terminal: &Terminal| {
            let delta = self.knot - terminal.tip;
            delta.cross(terminal.normal) == 0.0 && delta.dot(terminal.normal) > 0.0
        };
        let previous_boundary = body[i - 1].kind == KnotKind::GapBoundary;
        let next_boundary = body[i + 1].kind == KnotKind::GapBoundary;
        // Use equal arms when a side terminal turns onto a rail before it leaves the rank.
        let terminal_turn = !self.previous_turn
            && !self.next_turn
            && ((i == 1 && next_boundary && terminals.0.is_some_and(on_normal))
                || (i + 2 == body.len()
                    && previous_boundary
                    && terminals.1.is_some_and(on_normal)));
        let (before, after, handle) = if terminal_turn {
            let arm = self.before.min(self.after).min(TERMINAL_TURN_RADIUS);
            (arm, arm, QUARTER_CIRCLE_HANDLE)
        } else {
            // A long straight corridor meeting a short jog needs similarly sized arms.
            let aspect_cap = self.before.min(self.after) * MAX_CORNER_ASPECT;
            let cap = if previous_boundary || next_boundary {
                aspect_cap
            } else {
                aspect_cap.min(MAX_CORNER_ARM)
            };
            (self.before.min(cap), self.after.min(cap), TURN_HANDLE)
        };
        move |scale| {
            corner_curve(
                self.knot,
                self.incoming,
                self.outgoing,
                before * scale,
                after * scale,
                handle,
            )
        }
    }
}

pub(super) fn teardrop_self_loop(
    body: &[RoutePoint],
    terminals: (Option<&Terminal>, Option<&Terminal>),
) -> Option<[CubicBez; 2]> {
    let (Some(start), Some(end)) = terminals else {
        return None;
    };
    if start.normal != end.normal {
        return None;
    }
    let normal = start.normal;
    // Case 1: unobstructed 4-knot same-side U-loop.
    if body.len() == 4 {
        let turn1 = RightAngle::at(body, 1)?;
        let turn2 = RightAngle::at(body, 2)?;
        if (turn1.incoming - normal).hypot() > ALIGN_EPS
            || (turn2.outgoing + normal).hypot() > ALIGN_EPS
            || (turn1.outgoing - turn2.incoming).hypot() > ALIGN_EPS
        {
            return None;
        }
        let tangent = turn1.outgoing;
        let [p0, p1, p2, p3] = [
            position(body[0]),
            position(body[1]),
            position(body[2]),
            position(body[3]),
        ];
        let d0 = (p1 - p0).dot(normal);
        let d1 = (p2 - p3).dot(normal);
        let spread = (p2 - p1).dot(tangent);
        if d0 < 8.0 || d1 < 8.0 || spread < 2.0 {
            return None;
        }
        let apex = p1.midpoint(p2);
        let half_spread = spread * 0.5;
        let d_min = d0.min(d1);
        let belly = half_spread.max((d_min * 0.45).min(half_spread + 10.0));
        let handle_apex = belly * 0.62;
        let c1 = CubicBez::new(
            p0,
            p0 + normal * (d0 * 0.65),
            apex - tangent * handle_apex,
            apex,
        );
        let c2 = CubicBez::new(
            apex,
            apex + tangent * handle_apex,
            p3 + normal * (d1 * 0.65),
            p3,
        );
        return Some([c1, c2]);
    }
    // Case 2: unobstructed coincident or narrow-stem lollipop ring.
    if body.len() == 8 {
        let p0 = position(body[0]);
        let p1 = position(body[1]);
        let p2 = position(body[2]);
        let outer_a = position(body[3]);
        let outer_b = position(body[4]);
        let p5 = position(body[5]);
        let p6 = position(body[6]);
        let p_last = position(body[7]);
        let bar = outer_b - outer_a;
        let bar_len = bar.hypot();
        if bar_len < 8.0 || bar.dot(normal).abs() > ALIGN_EPS * bar_len.max(1.0) {
            return None;
        }
        let tangent = bar / bar_len;
        let stem_gap = (p_last - p0).hypot();
        let along_diff = (p_last - p0).dot(normal).abs();
        let d_fork0 = (p1 - p0).dot(normal);
        let d_fork1 = (p6 - p_last).dot(normal);
        let d_outer0 = (outer_a - p0).dot(normal);
        let d_outer1 = (outer_b - p_last).dot(normal);
        // Verify symmetric lollipop topology: outward stems, transverse shoulders widening
        // past the stem tips, and an outer transverse bar beyond the fork.
        if along_diff > ALIGN_EPS
            || stem_gap > bar_len * 0.6
            || d_fork0 <= ALIGN_EPS
            || d_fork1 <= ALIGN_EPS
            || d_outer0 <= d_fork0 + ALIGN_EPS
            || d_outer1 <= d_fork1 + ALIGN_EPS
            || (p2 - p1).dot(normal).abs() > ALIGN_EPS
            || (p5 - p6).dot(normal).abs() > ALIGN_EPS
            || (outer_a - p2).dot(tangent).abs() > ALIGN_EPS
            || (outer_b - p5).dot(tangent).abs() > ALIGN_EPS
        {
            return None;
        }
        let radius = bar_len * 0.5;
        let apex = outer_a.midpoint(outer_b);
        let d0 = (apex - p0).dot(normal);
        let d1 = (apex - p_last).dot(normal);
        if d0 < 8.0 || d1 < 8.0 {
            return None;
        }
        // Angle outgoing stroke cleanly away from the incoming arrowhead stem while keeping
        // the incoming terminal tangent aligned with `-normal` into the marker shaft.
        let out_flare = if unmarked(start.marker) {
            radius * 1.15
        } else {
            radius * 0.55
        };
        let in_flare = if unmarked(end.marker) {
            radius * 0.55
        } else {
            0.0
        };
        let handle_apex = radius * 0.85;
        let c1 = CubicBez::new(
            p0,
            p0 + normal * (d0 * 0.48) - tangent * out_flare,
            apex - tangent * handle_apex,
            apex,
        );
        let c2 = CubicBez::new(
            apex,
            apex + tangent * handle_apex,
            p_last + normal * (d1 * 0.62) + tangent * in_flare,
            p_last,
        );
        return Some([c1, c2]);
    }
    None
}

pub(super) fn sweep_shortcut(
    from: Point,
    body: &[RoutePoint],
    i: usize,
    terminals: (Option<&Terminal>, Option<&Terminal>),
) -> Option<(CubicBez, usize)> {
    let [join, next, ..] = body.get(i..)? else {
        return None;
    };
    if (from - position(body[i - 1])).hypot() > ALIGN_EPS
        || body[i - 1].kind == KnotKind::ContourDeparture
        || join.kind == KnotKind::ContourDeparture
        || steep_offset(from, *join).is_some()
    {
        return None;
    }
    let along = |delta: Vec2| match join.axis {
        Axis::Horizontal => delta.x,
        Axis::Vertical => delta.y,
    };
    let (end, elbow_join, through) = if let Some(first) = RightAngle::at(body, i + 1) {
        let last = RightAngle::at(body, i + 2)?;
        if next.kind != KnotKind::Free
            || body[i + 2].kind != KnotKind::Free
            || along(first.incoming).abs() < 1.0 - ALIGN_EPS
            || (first.incoming - last.outgoing).hypot() > ALIGN_EPS
        {
            return None;
        }
        let first = first.cubic(body, i + 1, terminals)(1.0);
        let last = last.cubic(body, i + 2, terminals)(1.0);
        // The elbows must consume the entire shelf. This can release a gap boundary
        // at the first join because there is no straight track left to turn onto.
        if (first.p0 - position(*join)).hypot() > ALIGN_EPS
            || (first.p3 - last.p0).hypot() > ALIGN_EPS
        {
            return None;
        }
        (at(last.p3, join.axis), Some(first.p3), i + 2)
    } else {
        if join.kind != KnotKind::Free
            || join.axis != next.axis
            || aligned(position(*join), position(*next))
            || steep_offset(position(*join), *next).is_some()
        {
            return None;
        }
        (*next, None, i + 1)
    };
    let chord = position(end) - from;
    let length = chord.hypot();
    let run = along(chord);
    let mut previous = 0.0;
    let near_chord = |point: Point| {
        let delta = point - from;
        let advance = along(delta) * run.signum();
        let ordered = previous < advance && advance < run.abs();
        previous = advance;
        ordered && chord.cross(delta).abs() < MICRO_JOG_LIMIT * length
    };
    if length.is_finite()
        && std::iter::once(position(*join))
            .chain(elbow_join)
            .all(near_chord)
    {
        Some((sweep_curve(from, end, false, 1.0), through))
    } else {
        None
    }
}

pub(super) fn shrink_smoothing_scale(
    blocked: impl Fn(f64) -> Result<bool, RoutePaintError>,
) -> Result<Option<f64>, RoutePaintError> {
    // The caller has already checked that scale 1.0 is blocked.
    let mut safe: f64 = 0.0;
    let mut limit: f64 = 1.0;
    for _ in 0..12 {
        let scale = safe.midpoint(limit);
        if blocked(scale)? {
            limit = scale;
        } else {
            safe = scale;
        }
    }
    Ok((safe > 0.0 || !blocked(0.0)?).then_some(safe))
}

#[derive(Clone, Copy)]
pub(super) struct Terminal {
    pub(super) tip: Point,
    pub(super) normal: Vec2,
    pub(super) marker: Marker,
    pub(super) smooth: bool,
    pub(super) min_reach: f64,
    pub(super) lead_limit: f64,
}

pub(super) fn unmarked(marker: Marker) -> bool {
    marker.trim == 0.0 && marker.depth == 0.0 && marker.width == 0.0
}

/// Minimum smooth reach from contact tip to curve start required by `marker`.
pub fn smooth_marker_reach(marker: Marker) -> f64 {
    if unmarked(marker) {
        0.0
    } else {
        marker.trim + marker.lead(true)
    }
}

impl Marker {
    fn lead(self, smooth: bool) -> f64 {
        if smooth {
            if unmarked(self) {
                return 0.0;
            }
            LEAD.max(self.depth).max(self.trim)
        } else {
            LEAD.max(self.depth)
        }
    }

    #[cfg(feature = "lean-shoal-bridge")]
    pub(crate) fn smooth_runway(self) -> f64 {
        self.trim + self.lead(true)
    }
}

impl Terminal {
    pub(super) fn new(knot: RoutePoint, side: Side, marker: Marker, smooth: bool) -> Self {
        Self {
            tip: position(knot),
            normal: outward(side),
            marker,
            smooth,
            min_reach: 0.0,
            lead_limit: f64::INFINITY,
        }
    }

    pub(super) fn with_min_reach(mut self, min_reach: f64) -> Self {
        self.min_reach = if min_reach.is_finite() && min_reach > 0.0 {
            min_reach
        } else {
            0.0
        };
        self
    }

    pub(super) fn shaft_end(&self) -> Point {
        self.tip + self.normal * self.marker.trim
    }

    pub(super) fn lead_end(&self) -> Point {
        self.shaft_end() + self.normal * self.lead()
    }

    pub(super) fn lead(&self) -> f64 {
        let own = self.marker.lead(self.smooth);
        let synced = if self.smooth && self.min_reach > 0.0 {
            own.max((self.min_reach - self.marker.trim).max(0.0))
        } else {
            own
        };
        synced.min(self.lead_limit)
    }

    fn covers(&self, knot: RoutePoint) -> bool {
        let delta = position(knot) - self.tip;
        delta.cross(self.normal).abs() <= ALIGN_EPS
            && (0.0..=self.marker.trim + self.lead() + ALIGN_EPS).contains(&delta.dot(self.normal))
    }
}

pub fn marker_lead(port: RoutePoint, side: Side, marker: Marker) -> (LayoutPoint, LayoutPoint) {
    let terminal = Terminal::new(port, side, marker, false);
    let point = |p: Point| LayoutPoint { x: p.x, y: p.y };
    (point(terminal.shaft_end()), point(terminal.lead_end()))
}

/// Marker ink envelope at a canonical contour contact, before the edge's stroke outset.
pub fn marker_bounds(port: RoutePoint, side: Side, marker: Marker) -> Option<kurbo::Rect> {
    if marker.depth == 0.0 || marker.width == 0.0 {
        return None;
    }
    let start = position(port);
    let outward = outward(side);
    let end = start + outward * (marker.trim + marker.depth);
    let width = marker.width / 2.0;
    Some(
        kurbo::Rect::from_points(start, end)
            .inflate(outward.y.abs() * width, outward.x.abs() * width),
    )
}

pub fn marker_obstacle(
    edge: usize,
    endpoint: crate::route_types::Endpoint,
    port: RoutePoint,
    side: Side,
    marker: Marker,
) -> Option<(kurbo::Rect, ObstacleOwner)> {
    let rect = marker_bounds(port, side, marker)?;
    Some((
        rect,
        ObstacleOwner::Marker(edge, TerminalContact::new(endpoint, port).on_side(side)),
    ))
}

/// Temporary route points reusable across the edges of one SVG operation.
pub(super) fn prepare_body(
    route: &[RoutePoint],
    body: &mut Vec<RoutePoint>,
    terminals: (Option<&Terminal>, Option<&Terminal>),
    work: RoutePaintWork<'_>,
) -> Result<(), RoutePaintError> {
    let last = route.len() - 1;
    body.clear();
    work.debit(route.len())?;
    RoutePaintWork::try_reserve_route(body, route.len())?;
    let mut start_kind = route[0].kind;
    let mut end_kind = route[last].kind;
    push_knot(
        body,
        terminals.0.map_or(route[0], |start| RoutePoint {
            kind: start_kind,
            ..at(start.lead_end(), route[0].axis)
        }),
    );
    for (i, &p) in route[1..last].iter().enumerate() {
        if i == 0 && terminals.0.is_some_and(|start| start.covers(p)) {
            if p.kind == KnotKind::SmoothSweep && start_kind == KnotKind::Free {
                start_kind = KnotKind::SmoothSweep;
                if let Some(first) = body.first_mut() {
                    first.kind = KnotKind::SmoothSweep;
                }
            }
            continue;
        }
        if i + 2 == last && terminals.1.is_some_and(|end| end.covers(p)) {
            if p.kind == KnotKind::SmoothSweep && end_kind == KnotKind::Free {
                end_kind = KnotKind::SmoothSweep;
            }
            continue;
        }
        push_knot(body, p);
    }
    push_knot(
        body,
        terminals.1.map_or(route[last], |end| RoutePoint {
            kind: end_kind,
            ..at(end.lead_end(), route[last].axis)
        }),
    );
    Ok(())
}
