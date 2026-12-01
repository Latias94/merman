//! Recenter orthogonal shafts when their bends have room to move.

use super::{
    Axis, EdgePlacement, ObstacleOwner, OperationLayoutWorkControl, Point, Rect, Result,
    RoutePoint, RouteStyle, SolvedRequest, Spacing, Wall, WallSearch, containment, intersects,
    knot_point, minimum_pitch, normal, parallel_spacing, rect_bounds,
};
use merman_layout_shoal::geom::{Bounds, Bvh, BvhEntry};
use std::ops::ControlFlow;

/// Minimum visible clear gap between the painted strokes of two parallel edges.
pub(super) const MIN_INK_GAP: f64 = 1.0;

pub(super) fn pair_min_clearance(stroke_a: f64, stroke_b: f64, margin: f64) -> f64 {
    let ink = stroke_a.max(0.0) / 2.0 + stroke_b.max(0.0) / 2.0 + MIN_INK_GAP;
    margin.max(ink)
}

#[derive(Clone, Copy)]
struct Leg {
    axis: Axis,
    fixed: f64,
    span: [f64; 2],
}

impl Leg {
    fn between(a: Point, b: Point) -> Option<Self> {
        let (axis, fixed, x, y) = match (a.x == b.x, a.y == b.y) {
            (false, true) => (Axis::Horizontal, a.y, a.x, b.x),
            (true, false) => (Axis::Vertical, a.x, a.y, b.y),
            _ => return None,
        };
        Some(Self {
            axis,
            fixed,
            span: [x.min(y), x.max(y)],
        })
    }

    fn visible_overlap(self, other: Self, radius: f64, gap: f64) -> f64 {
        if self.axis != other.axis || (self.fixed - other.fixed).abs() >= gap {
            return 0.0;
        }
        self.overlap(other) - 2.0 * radius
    }

    fn overlap(self, other: Self) -> f64 {
        self.span[1].min(other.span[1]) - self.span[0].max(other.span[0])
    }

    fn reduces_parallel_clearance(self, original: Self, other: Self, gap: f64) -> bool {
        let separation = (self.fixed - other.fixed).abs();
        if self.axis != other.axis || separation >= gap {
            return false;
        }
        let overlap = self.overlap(other);
        overlap > 0.0
            && (overlap > original.overlap(other)
                || separation < (original.fixed - other.fixed).abs())
    }

    fn meets(self, other: Self) -> bool {
        if self.axis == other.axis {
            self.fixed == other.fixed
                && self.span[0] <= other.span[1]
                && other.span[0] <= self.span[1]
        } else {
            (self.span[0]..=self.span[1]).contains(&other.fixed)
                && (other.span[0]..=other.span[1]).contains(&self.fixed)
        }
    }
}

#[derive(Clone, Copy)]
struct Shaft {
    edge: usize,
    knots: [usize; 2],
    interior: bool,
    terminal_slots: [bool; 2],
    envelope: Rect,
}

impl Shaft {
    fn points(self, solved: &[Option<SolvedRequest>]) -> [Point; 2] {
        let points = &solved[self.edge].as_ref().expect("indexed shaft").points;
        self.knots.map(|knot| knot_point(points[knot]))
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct ParallelOverlap {
    pub(super) edges: [usize; 2],
    pub(super) terminal_slots: [[bool; 2]; 2],
    pub(super) overlap: f64,
}

pub(super) type ShiftUndo = Vec<(usize, usize, [RoutePoint; 2])>;

fn collect_shafts(
    solved: &[Option<SolvedRequest>],
    pad: f64,
    work: &mut OperationLayoutWorkControl,
) -> Result<Vec<Shaft>> {
    let mut entries = Vec::new();
    for (edge, route) in solved.iter().enumerate() {
        let Some(route) = route else { continue };
        let route_start = entries.len();
        work.try_reserve_vec(&mut entries, route.points.len())?;
        let mut start = 0;
        for end in 1..route.points.len() {
            work.charge_adapter(1)?;
            let [a, b] = [route.points[start], route.points[end]].map(knot_point);
            if let Some(&after) = route.points.get(end + 1)
                && let Some(previous) = Leg::between(a, b)
                && let Some(next) = Leg::between(b, knot_point(after))
                && previous.axis == next.axis
                && previous.overlap(next) == 0.0
            {
                // A runway anchor in the middle of a straight leg cannot create or
                // remove a crossing when another shaft moves past that anchor.
                continue;
            }
            entries.push(Shaft {
                edge,
                knots: [start, end],
                interior: false,
                terminal_slots: [false, false],
                envelope: Rect::from_points(a, b).inflate(pad, pad),
            });
            start = end;
        }
        let leg_count = entries.len() - route_start;
        for (leg_index, shaft) in entries[route_start..].iter_mut().enumerate() {
            shaft.interior = leg_index > 0 && leg_index + 1 < leg_count;
            shaft.terminal_slots = [leg_index <= 1, leg_index + 2 >= leg_count];
        }
    }
    Ok(entries)
}

pub(super) fn parallel_overlaps(
    solved: &[Option<SolvedRequest>],
    margin: f64,
    work: &mut OperationLayoutWorkControl,
) -> Result<Vec<ParallelOverlap>> {
    work.charge_adapter(solved.len())?;
    let max_stroke = solved
        .iter()
        .flatten()
        .map(|route| route.request.placement.stroke_width.max(0.0))
        .fold(0.0, f64::max);
    let max_pair_clearance = pair_min_clearance(max_stroke, max_stroke, margin);
    let entries = collect_shafts(solved, max_pair_clearance, work)?;
    if entries.len() < 2 {
        return Ok(Vec::new());
    }
    let index = Bvh::build_controlled(entries, |s| rect_bounds(s.envelope), work)
        .map_err(|error| work.map_shoal_error(error))?;
    let mut overlaps = Vec::new();
    for &shaft in &index {
        let [pa0, pa1] = shaft.points(solved);
        let Some(leg_a) = Leg::between(pa0, pa1) else {
            continue;
        };
        let stroke_a = solved[shaft.edge]
            .as_ref()
            .expect("indexed route")
            .request
            .placement
            .stroke_width
            .max(0.0);
        let query_pad = pair_min_clearance(stroke_a, max_stroke, margin);
        let region = Rect::from_points(pa0, pa1).inflate(query_pad, query_pad);
        let _ = index.visit(|entry| -> Result<_> {
            work.charge_adapter(1)?;
            match entry {
                BvhEntry::Node(Bounds {
                    x: [x0, x1],
                    y: [y0, y1],
                }) => Ok(ControlFlow::Continue(touches(
                    region,
                    Rect::new(x0, y0, x1, y1),
                ))),
                BvhEntry::Item(&other) => {
                    if other.edge > shaft.edge
                        && (shaft.interior || other.interior)
                        && touches(region, other.envelope)
                    {
                        let [pb0, pb1] = other.points(solved);
                        if let Some(leg_b) = Leg::between(pb0, pb1)
                            && leg_a.axis == leg_b.axis
                        {
                            let stroke_b = solved[other.edge]
                                .as_ref()
                                .expect("indexed route")
                                .request
                                .placement
                                .stroke_width
                                .max(0.0);
                            let pair_clearance = pair_min_clearance(stroke_a, stroke_b, margin);
                            let ink_touch = stroke_a / 2.0 + stroke_b / 2.0;
                            let dist = (leg_a.fixed - leg_b.fixed).abs();
                            let overlap = leg_a.overlap(leg_b);
                            if dist + 1e-6 < pair_clearance
                                && (overlap >= margin || (dist + 1e-6 < ink_touch && overlap > 0.0))
                            {
                                work.try_reserve_vec(&mut overlaps, 1)?;
                                overlaps.push(ParallelOverlap {
                                    edges: [shaft.edge, other.edge],
                                    terminal_slots: [shaft.terminal_slots, other.terminal_slots],
                                    overlap,
                                });
                            }
                        }
                    }
                    Ok(ControlFlow::Continue(true))
                }
            }
        })?;
    }
    Ok(overlaps)
}

fn clear(
    shafts: &Bvh<Shaft>,
    region: Rect,
    mut blocks: impl FnMut(Shaft) -> bool,
    work: &mut OperationLayoutWorkControl,
) -> Result<bool> {
    Ok(shafts
        .visit(|entry| -> Result<_> {
            work.charge_adapter(1)?;
            Ok(match entry {
                BvhEntry::Node(Bounds {
                    x: [x0, x1],
                    y: [y0, y1],
                }) => ControlFlow::Continue(touches(region, Rect::new(x0, y0, x1, y1))),
                BvhEntry::Item(&shaft) if touches(region, shaft.envelope) && blocks(shaft) => {
                    ControlFlow::Break(())
                }
                BvhEntry::Item(_) => ControlFlow::Continue(true),
            })
        })?
        .is_continue())
}

pub(super) fn separate(
    solved: &mut [Option<SolvedRequest>],
    walls: &[Wall],
    (frames, bounds): (&[Rect], &[Rect]),
    (style, margin): (RouteStyle, f64),
    work: &mut OperationLayoutWorkControl,
) -> Result<Option<Bvh<Wall>>> {
    separate_with_undo(solved, walls, (frames, bounds), (style, margin), None, work)
}

pub(super) fn separate_with_undo(
    solved: &mut [Option<SolvedRequest>],
    walls: &[Wall],
    (frames, bounds): (&[Rect], &[Rect]),
    (style, margin): (RouteStyle, f64),
    mut undo: Option<&mut ShiftUndo>,
    work: &mut OperationLayoutWorkControl,
) -> Result<Option<Bvh<Wall>>> {
    let radius = match style {
        RouteStyle::Rounded(radius) => radius,
        RouteStyle::Step | RouteStyle::StepBefore | RouteStyle::StepAfter => 0.0,
        _ => return Ok(None),
    };
    work.charge_adapter(solved.len())?;
    let max_stroke = solved
        .iter()
        .flatten()
        .map(|route| route.request.placement.stroke_width.max(0.0))
        .fold(0.0, f64::max);
    let max_pair_clearance = pair_min_clearance(max_stroke, max_stroke, margin);
    let gap = minimum_pitch(margin).max(max_pair_clearance);
    let pitch = parallel_spacing(margin).max(gap);
    let node_gap = gap.max(margin + pitch * 0.25);
    // Two rounded corners can consume up to two radii of straight track.
    let minimum_overlap = Spacing::default().corner_clearance;
    if !solved.iter().flatten().any(can_shift) {
        return Ok(None);
    }
    let entries = collect_shafts(solved, pitch, work)?;
    if entries.is_empty() {
        return Ok(None);
    }
    // Each bend can move once along each axis. The original envelopes therefore
    // stay valid while queries read the current coordinates of earlier shifts.
    let index = Bvh::build_controlled(entries, |s| rect_bounds(s.envelope), work)
        .map_err(|error| work.map_shoal_error(error))?;
    let mut wall_index = None;
    for edge in 0..solved.len() {
        let Some(route) = &solved[edge] else { continue };
        let placement = route.request.placement;
        if !can_shift(route) {
            continue;
        }
        let edge_stroke = placement.stroke_width.max(0.0);
        let edge_half = edge_stroke / 2.0;
        let edge_max_clearance = pair_min_clearance(edge_stroke, max_stroke, margin);
        let wall_pad = margin.max(edge_half + 0.5);
        let count = route.points.len();
        // A bend can move along a terminal's lead if the full runway survives.
        for knot in 1..count - 2 {
            work.charge_adapter(1)?;
            let route = solved[edge].as_ref().expect("indexed route");
            let [a, b, c, d] = &route.points[knot - 1..knot + 3] else {
                unreachable!()
            };
            if [b, c]
                .into_iter()
                .any(|point| point.kind != merman_layout_shoal::KnotKind::Free)
            {
                continue;
            }
            let [a, b, c, d] = [a, b, c, d].map(|point| knot_point(*point));
            let (Some(first), Some(bar), Some(last)) =
                (Leg::between(a, b), Leg::between(b, c), Leg::between(c, d))
            else {
                continue;
            };
            if first.axis == bar.axis || last.axis == bar.axis {
                continue;
            }
            let walls = match &wall_index {
                Some(index) => WallSearch::with_index(walls, index),
                None => WallSearch::with_index(
                    walls,
                    wall_index.insert(WallSearch::build(walls, work)?),
                ),
            }
            .with_exterior(placement, bounds);
            let other_body = |wall: &Wall| matches!(wall.owner, ObstacleOwner::Node(body) if !placement.bodies.contains(&body));
            let bar_bounds = Rect::from_points(b, c);
            let mut blocked = [f64::INFINITY, f64::NEG_INFINITY];
            walls.clear(
                bar_bounds,
                node_gap,
                |wall| {
                    if other_body(wall) {
                        let halo = wall.rect.inflate(node_gap, node_gap);
                        if intersects(bar_bounds, halo) {
                            let [lo, hi] = match bar.axis {
                                Axis::Horizontal => [halo.y0, halo.y1],
                                Axis::Vertical => [halo.x0, halo.x1],
                            };
                            blocked = [blocked[0].min(lo), blocked[1].max(hi)];
                        }
                    }
                    false
                },
                work,
            )?;
            let near_body = blocked[0] <= blocked[1];
            let long_interior = !near_body
                && knot >= 2
                && knot < count - 3
                && bar.span[1] - bar.span[0] >= minimum_overlap + 2.0 * radius;
            let mut close_parallel = false;
            let mut coincident = false;
            let mut coincident_blocked = [f64::INFINITY, f64::NEG_INFINITY];
            let mut required_clearance = margin;
            if long_interior || bar.span[1] - bar.span[0] >= margin {
                let query_pad = if long_interior {
                    gap
                } else {
                    edge_max_clearance
                };
                let _ = clear(
                    &index,
                    bar_bounds.inflate(query_pad, query_pad),
                    |other| {
                        if other.edge == edge {
                            return false;
                        }
                        let [a, b] = other.points(solved);
                        let Some(other_leg) = Leg::between(a, b) else {
                            return false;
                        };
                        let other_placement = solved[other.edge]
                            .as_ref()
                            .expect("indexed route")
                            .request
                            .placement;
                        let other_stroke = other_placement.stroke_width.max(0.0);
                        let pair_clearance = pair_min_clearance(edge_stroke, other_stroke, margin);
                        let ink_touch = edge_half + other_stroke / 2.0;
                        let dist = (bar.fixed - other_leg.fixed).abs();
                        if bar.axis == other_leg.axis
                            && dist < pair_clearance
                            && (bar.overlap(other_leg) >= margin
                                || (dist < ink_touch && bar.overlap(other_leg) > 0.0))
                        {
                            coincident = true;
                            required_clearance = required_clearance.max(pair_clearance);
                            coincident_blocked = [
                                coincident_blocked[0].min(other_leg.fixed - pair_clearance),
                                coincident_blocked[1].max(other_leg.fixed + pair_clearance),
                            ];
                            return false;
                        }
                        if long_interior
                            && !close_parallel
                            && !same_endpoint(placement, other_placement)
                            && bar.visible_overlap(other_leg, radius, gap.max(pair_clearance))
                                >= minimum_overlap
                        {
                            close_parallel = true;
                        }
                        false
                    },
                    work,
                )?;
            }
            if !near_body && !close_parallel && !coincident {
                continue;
            }
            let mut faces = [blocked[0].next_down(), blocked[1].next_up()];
            if (faces[0] - bar.fixed).abs() > (faces[1] - bar.fixed).abs() {
                faces.swap(0, 1);
            }
            let mut coincident_faces = [
                coincident_blocked[0].next_down(),
                coincident_blocked[1].next_up(),
            ];
            if (coincident_faces[0] - bar.fixed).abs() > (coincident_faces[1] - bar.fixed).abs() {
                coincident_faces.swap(0, 1);
            }
            let has_coincident_faces = coincident && coincident_blocked[0] <= coincident_blocked[1];
            let offsets = [-gap, gap, -pitch, pitch].map(|offset| bar.fixed + offset);
            let tight_offsets =
                [-required_clearance, required_clearance].map(|offset| bar.fixed + offset);
            let stays_inside = placement.enclosure().or_else(|| {
                placement
                    .shared_enclosure
                    .filter(|&body| containment::encloses(frames[body as usize], bar_bounds))
            });
            for (fixed, tight_shift) in faces
                .into_iter()
                .filter(|_| near_body)
                .map(|fixed| (fixed, coincident && (fixed - bar.fixed).abs() < gap))
                .chain(
                    offsets
                        .into_iter()
                        .take(if gap == pitch { 2 } else { 4 })
                        .map(|fixed| (fixed, false)),
                )
                .chain(
                    coincident_faces
                        .into_iter()
                        .filter(|_| has_coincident_faces)
                        .map(|fixed| (fixed, true)),
                )
                .chain(
                    tight_offsets
                        .into_iter()
                        .filter(|_| {
                            coincident && required_clearance > 0.0 && required_clearance < gap
                        })
                        .map(|fixed| (fixed, true)),
                )
                .chain(
                    offsets
                        .into_iter()
                        .take(2)
                        .filter(|_| coincident)
                        .map(|fixed| (fixed, true)),
                )
            {
                if fixed == bar.fixed
                    || !fixed.is_finite()
                    || !(offsets[2].next_down()..=offsets[3].next_up()).contains(&fixed)
                {
                    continue;
                }
                let across = |p: Point| {
                    if bar.axis == Axis::Horizontal {
                        p.y
                    } else {
                        p.x
                    }
                };
                let arm = |at: Point| {
                    let old = bar.fixed - across(at);
                    let new = fixed - across(at);
                    let min_arm = if tight_shift {
                        old.abs().min((margin * 0.5).min(radius))
                    } else {
                        old.abs().min(radius)
                    };
                    new.abs() >= min_arm
                        && new.is_sign_positive() == old.is_sign_positive()
                        && new != 0.0
                };
                if !arm(a) || !arm(d) {
                    continue;
                }
                let moved = [at(b, bar.axis, fixed), at(c, bar.axis, fixed)];
                if [knot == 1, knot == count - 3]
                    .into_iter()
                    .zip(route.request.ends.iter().zip(moved))
                    .any(|(terminal, (end, at))| {
                        terminal && (at - knot_point(end.anchor)).dot(normal(end.direction())) < 0.0
                    })
                {
                    continue;
                }
                let swept = Rect::from_points(b, moved[1]);
                let shifted = Rect::from_points(moved[0], moved[1]);
                if stays_inside
                    .is_some_and(|body| !containment::encloses(frames[body as usize], swept))
                    || !walls.clear(
                        swept,
                        node_gap.max(wall_pad),
                        |wall| {
                            let tight_halo = wall.rect.inflate(wall_pad, wall_pad);
                            intersects(swept, wall.rect.inflate(margin, margin))
                                || intersects(shifted, tight_halo)
                                || (!intersects(bar_bounds, tight_halo)
                                    && intersects(swept, tight_halo))
                                || (near_body
                                    && !tight_shift
                                    && other_body(wall)
                                    && intersects(shifted, wall.rect.inflate(node_gap, node_gap)))
                        },
                        work,
                    )?
                {
                    continue;
                }
                let changed = [(a, moved[0]), (moved[0], moved[1]), (moved[1], d)]
                    .map(|(a, b)| Leg::between(a, b).expect("axis-preserving shift"));
                let originals = [first, bar, last];
                let ok = clear(
                    &index,
                    swept.inflate(gap, gap),
                    |other| {
                        let [start, end] = other.knots;
                        if other.edge == edge && start < knot + 2 && end > knot - 1 {
                            return false;
                        }
                        let [u, v] = other.points(solved);
                        let Some(leg) = Leg::between(u, v) else {
                            return touches(swept, Rect::from_points(u, v));
                        };
                        let other_stroke = solved[other.edge]
                            .as_ref()
                            .expect("indexed route")
                            .request
                            .placement
                            .stroke_width
                            .max(0.0);
                        let pair_clearance = pair_min_clearance(edge_stroke, other_stroke, margin);
                        let pair_gap = gap.max(pair_clearance);
                        let clearance_guard = if tight_shift {
                            pair_clearance
                        } else {
                            pair_gap
                        };
                        changed.into_iter().zip(originals).enumerate().any(
                            |(i, (trial, original))| {
                                if other.edge == edge {
                                    let trial_knot = knot - 1 + i;
                                    return start != trial_knot + 1
                                        && end != trial_knot
                                        && (trial.meets(leg)
                                            || trial.reduces_parallel_clearance(
                                                original,
                                                leg,
                                                clearance_guard,
                                            ));
                                }
                                let coincident_overlap = trial.axis == leg.axis
                                    && (trial.fixed - leg.fixed).abs() < pair_clearance
                                    && trial.overlap(leg) > 0.0;
                                if tight_shift {
                                    return (trial.axis != leg.axis
                                        && trial.meets(leg)
                                        && !original.meets(leg))
                                        || trial.reduces_parallel_clearance(
                                            original,
                                            leg,
                                            pair_clearance,
                                        )
                                        || (coincident_overlap
                                            && (i == 1
                                                || trial.overlap(leg) > original.overlap(leg)));
                                }
                                let overlap = trial.visible_overlap(leg, radius, pair_gap);
                                (trial.axis != leg.axis && trial.meets(leg) && !original.meets(leg))
                                    || trial.reduces_parallel_clearance(original, leg, pair_gap)
                                    || (coincident_overlap
                                        && (i == 1 || trial.overlap(leg) > original.overlap(leg)))
                                    || (overlap >= minimum_overlap
                                        && (i == 1
                                            || overlap
                                                > original.visible_overlap(leg, radius, pair_gap)))
                            },
                        )
                    },
                    work,
                )?;
                if ok {
                    let points = &mut solved[edge].as_mut().expect("indexed route").points;
                    if let Some(undo) = undo.as_deref_mut() {
                        work.try_reserve_vec(undo, 1)?;
                        undo.push((edge, knot, [points[knot], points[knot + 1]]));
                    }
                    for (point, at) in points[knot..knot + 2].iter_mut().zip(moved) {
                        *point = RoutePoint {
                            x: at.x,
                            y: at.y,
                            ..*point
                        };
                    }
                    break;
                }
            }
        }
    }
    Ok(wall_index)
}

fn can_shift(route: &SolvedRequest) -> bool {
    !route.reserved_shaft && route.request.label.is_none() && route.points.len() >= 4
}

fn touches(a: Rect, b: Rect) -> bool {
    a.x0 <= b.x1 && b.x0 <= a.x1 && a.y0 <= b.y1 && b.y0 <= a.y1
}

fn at(p: Point, axis: Axis, fixed: f64) -> Point {
    match axis {
        Axis::Horizontal => Point { y: fixed, ..p },
        Axis::Vertical => Point { x: fixed, ..p },
    }
}

fn same_endpoint(a: EdgePlacement, b: EdgePlacement) -> bool {
    a.bodies.into_iter().any(|body| b.bodies.contains(&body))
}
