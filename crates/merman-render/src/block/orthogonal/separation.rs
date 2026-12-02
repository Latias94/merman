//! Recenter orthogonal shafts when their bends have room to move.

use super::{
    Axis, BlockLayoutPolicy, EdgePlacement, ObstacleOwner, OperationLayoutWorkControl, Point, Rect,
    RequestSelector, Result, RouteClearance, RoutePoint, RouteStyle, SolvedRequest, Spacing,
    Terminal, Wall, WallSearch, across_coordinate, containment, intersects, knot_point,
    minimum_pitch, normal, parallel_spacing, rect_bounds, routing,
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

#[derive(Clone, Copy, Debug)]
struct Shaft {
    edge: usize,
    knots: [usize; 2],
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
    shafts: [Shaft; 2],
    pub(super) overlap: f64,
}

pub(super) type ShiftUndo = Vec<(usize, usize, [RoutePoint; 2])>;

fn collect_shafts(
    solved: &[Option<SolvedRequest>],
    pad: f64,
    work: &mut OperationLayoutWorkControl,
) -> Result<Vec<Shaft>> {
    work.charge_adapter(solved.len())?;
    let mut entries = Vec::new();
    for (edge, route) in solved.iter().enumerate() {
        let Some(route) = route else { continue };
        append_shafts(&mut entries, edge, route, pad, work)?;
    }
    Ok(entries)
}

fn append_shafts(
    entries: &mut Vec<Shaft>,
    edge: usize,
    route: &SolvedRequest,
    pad: f64,
    work: &mut OperationLayoutWorkControl,
) -> Result<()> {
    let route_start = entries.len();
    work.try_reserve_vec(entries, route.points.len())?;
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
            terminal_slots: [false, false],
            envelope: Rect::from_points(a, b).inflate(pad, pad),
        });
        start = end;
    }
    let leg_count = entries.len() - route_start;
    for (leg_index, shaft) in entries[route_start..].iter_mut().enumerate() {
        shaft.terminal_slots = [leg_index <= 1, leg_index + 2 >= leg_count];
    }
    Ok(())
}

fn shared_stub_overlap(
    (a, route_a): (Shaft, &SolvedRequest),
    (b, route_b): (Shaft, &SolvedRequest),
    [lo, hi]: [f64; 2],
) -> f64 {
    let mut shared = 0.0;
    for (slot_a, end_a) in route_a.request.ends.iter().enumerate() {
        if !reaches_terminal(a, route_a, slot_a) {
            continue;
        }
        for (slot_b, end_b) in route_b.request.ends.iter().enumerate() {
            if reaches_terminal(b, route_b, slot_b)
                && route_a.request.placement.bodies[slot_a]
                    == route_b.request.placement.bodies[slot_b]
                && knot_point(end_a.contact) == knot_point(end_b.contact)
                && end_a.direction() == end_b.direction()
                && let Some(stub_a) =
                    Leg::between(knot_point(end_a.contact), knot_point(end_a.anchor))
                && let Some(stub_b) =
                    Leg::between(knot_point(end_b.contact), knot_point(end_b.anchor))
            {
                let start = lo.max(stub_a.span[0]).max(stub_b.span[0]);
                let end = hi.min(stub_a.span[1]).min(stub_b.span[1]);
                shared += (end - start).max(0.0);
            }
        }
    }
    shared
}

fn shaft_overlap(
    (shaft, a): (Shaft, Leg),
    other: Shaft,
    solved: &[Option<SolvedRequest>],
    (margin, long_track_clearance): (f64, f64),
) -> Option<ParallelOverlap> {
    let [start, end] = other.points(solved);
    let b = Leg::between(start, end)?;
    if a.axis != b.axis {
        return None;
    }
    let route_a = solved[shaft.edge].as_ref().expect("indexed route");
    let route_b = solved[other.edge].as_ref().expect("indexed route");
    let stroke_a = route_a.request.placement.stroke_width.max(0.0);
    let stroke_b = route_b.request.placement.stroke_width.max(0.0);
    let pair_clearance = pair_min_clearance(stroke_a, stroke_b, margin);
    let ink_touch = stroke_a / 2.0 + stroke_b / 2.0;
    let dist = (a.fixed - b.fixed).abs();
    let lo = a.span[0].max(b.span[0]);
    let hi = a.span[1].min(b.span[1]);
    let mut overlap = hi - lo;
    if overlap > 0.0 && dist == 0.0 {
        overlap -= shared_stub_overlap((shaft, route_a), (other, route_b), [lo, hi]);
    }
    let visible_conflict = dist + 1e-6 < long_track_clearance && overlap >= LONG_TRACK_LENGTH;
    (visible_conflict
        || (dist + 1e-6 < pair_clearance
            && (overlap >= margin || (dist + 1e-6 < ink_touch && overlap > 0.0))))
        .then_some(ParallelOverlap {
            edges: [shaft.edge, other.edge],
            shafts: [shaft, other],
            overlap,
        })
}

fn overlaps_with_replacement(
    occurrence: usize,
    solved: &[Option<SolvedRequest>],
    spacing: (f64, f64),
    changed: impl Fn(Shaft) -> bool,
    work: &mut OperationLayoutWorkControl,
) -> Result<Vec<ParallelOverlap>> {
    let candidate = solved[occurrence].as_ref().expect("replacement route");
    let mut candidates = work.try_vec_with_capacity(candidate.points.len())?;
    append_shafts(&mut candidates, occurrence, candidate, 0.0, work)?;
    work.charge_adapter(candidates.len())?;
    candidates.retain(|&shaft| changed(shaft));
    let mut overlaps = Vec::new();
    let mut others = Vec::new();
    work.charge_adapter(solved.len())?;
    for (other_edge, other) in solved.iter().enumerate() {
        let Some(other) = other.as_ref().filter(|_| other_edge != occurrence) else {
            continue;
        };
        others.clear();
        append_shafts(&mut others, other_edge, other, 0.0, work)?;
        for &shaft in &candidates {
            work.charge_adapter(others.len())?;
            let [a, b] = shaft.points(solved);
            let Some(leg) = Leg::between(a, b) else {
                continue;
            };
            for &other in &others {
                if let Some(overlap) = shaft_overlap((shaft, leg), other, solved, spacing) {
                    work.try_reserve_vec(&mut overlaps, 1)?;
                    overlaps.push(overlap);
                }
            }
        }
    }
    Ok(overlaps)
}

pub(super) fn replacement_preserves_separation(
    occurrence: usize,
    solved: &[Option<SolvedRequest>],
    (margin, policy): (f64, BlockLayoutPolicy),
    work: &mut OperationLayoutWorkControl,
) -> Result<bool> {
    let spacing = (margin, track_clearance(policy));
    Ok(overlaps_with_replacement(occurrence, solved, spacing, |_| true, work)?.is_empty())
}

pub(super) fn markers_clear_foreign_shafts(
    markers: [Option<Rect>; 2],
    occurrence: usize,
    solved: &[Option<SolvedRequest>],
    clearance: RouteClearance,
    work: &mut OperationLayoutWorkControl,
) -> Result<bool> {
    if markers == [None; 2] {
        return Ok(true);
    }
    work.charge_adapter(solved.len())?;
    for peer in solved
        .iter()
        .flatten()
        .filter(|route| route.request.placement.occurrence != occurrence)
    {
        let pad = clearance
            .margin
            .max(peer.request.placement.stroke_width / 2.0 + clearance.rough);
        let areas = markers.map(|marker| marker.map(|rect| rect.inflate(pad, pad)));
        work.charge_adapter(peer.points.len())?;
        if peer.shafts().any(|shaft| {
            areas
                .iter()
                .flatten()
                .any(|&area| intersects(area, shaft.rect))
        }) {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(super) fn parallel_overlaps(
    solved: &[Option<SolvedRequest>],
    spacing: (f64, f64),
    work: &mut OperationLayoutWorkControl,
) -> Result<Vec<ParallelOverlap>> {
    collect_parallel_overlaps(solved, spacing, None, work)
}

fn collect_parallel_overlaps(
    solved: &[Option<SolvedRequest>],
    spacing: (f64, f64),
    affected: Option<&[bool]>,
    work: &mut OperationLayoutWorkControl,
) -> Result<Vec<ParallelOverlap>> {
    work.charge_adapter(solved.len())?;
    let max_stroke = solved
        .iter()
        .flatten()
        .map(|route| route.request.placement.stroke_width.max(0.0))
        .fold(0.0, f64::max);
    let entries = collect_shafts(solved, 0.0, work)?;
    if entries.len() < 2 {
        return Ok(Vec::new());
    }
    work.charge_adapter(entries.len())?;
    let index = Bvh::build_controlled(entries, |s| rect_bounds(s.envelope), work)
        .map_err(|error| work.map_shoal_error(error))?;
    let affected = |edge| affected.is_none_or(|edges| edges[edge]);
    let mut overlaps = Vec::new();
    for &shaft in (&index).into_iter().filter(|shaft| affected(shaft.edge)) {
        let [pa0, pa1] = shaft.points(solved);
        let Some(leg_a) = Leg::between(pa0, pa1) else {
            continue;
        };
        let (margin, long_track_clearance) = spacing;
        let route_a = solved[shaft.edge].as_ref().expect("indexed route");
        let stroke_a = route_a.request.placement.stroke_width.max(0.0);
        let query_pad = pair_min_clearance(stroke_a, max_stroke, margin).max(long_track_clearance);
        let [x_pad, y_pad] = match leg_a.axis {
            Axis::Horizontal => [0.0, query_pad],
            Axis::Vertical => [query_pad, 0.0],
        };
        let region = shaft.envelope.inflate(x_pad, y_pad);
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
                    if other.edge != shaft.edge
                        && (other.edge > shaft.edge || !affected(other.edge))
                        && touches(region, other.envelope)
                        && let Some(overlap) = shaft_overlap((shaft, leg_a), other, solved, spacing)
                    {
                        work.try_reserve_vec(&mut overlaps, 1)?;
                        overlaps.push(overlap);
                    }
                    Ok(ControlFlow::Continue(true))
                }
            }
        })?;
    }
    Ok(overlaps)
}

const LONG_TRACK_LENGTH: f64 = 12.0;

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
    (style, clearance, long_track_clearance): (RouteStyle, RouteClearance, f64),
    work: &mut OperationLayoutWorkControl,
) -> Result<Option<Bvh<Wall>>> {
    separate_with_undo(
        solved,
        walls,
        (frames, bounds),
        (style, clearance, long_track_clearance),
        None,
        work,
    )
}

pub(super) fn separate_with_undo(
    solved: &mut [Option<SolvedRequest>],
    walls: &[Wall],
    (frames, bounds): (&[Rect], &[Rect]),
    (style, clearance, long_track_clearance): (RouteStyle, RouteClearance, f64),
    mut undo: Option<&mut ShiftUndo>,
    work: &mut OperationLayoutWorkControl,
) -> Result<Option<Bvh<Wall>>> {
    let margin = clearance.margin;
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
        let foreign_node_pad = wall_pad.max(clearance.search_node_outset(edge_half));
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
                    edge_max_clearance.max(long_track_clearance)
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
                        let mut pair_clearance =
                            pair_min_clearance(edge_stroke, other_stroke, margin);
                        if bar.overlap(other_leg) >= LONG_TRACK_LENGTH {
                            pair_clearance = pair_clearance.max(long_track_clearance);
                        }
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
                // The existing portions of the arms already have clearance. Check
                // any extension and the new crossbar against the same hard floor.
                let extensions = [(a, b, moved[0]), (d, c, moved[1])].map(|(end, old, new)| {
                    ((new - end).hypot2() > (old - end).hypot2())
                        .then(|| Rect::from_points(old, new))
                });
                if stays_inside
                    .is_some_and(|body| !containment::encloses(frames[body as usize], swept))
                    || !walls.clear(
                        swept,
                        node_gap.max(foreign_node_pad),
                        |wall| {
                            let foreign_body = other_body(wall);
                            let pad = if foreign_body {
                                foreign_node_pad
                            } else {
                                wall_pad
                            };
                            let tight_halo = wall.rect.inflate(pad, pad);
                            intersects(swept, wall.rect.inflate(margin, margin))
                                || intersects(shifted, tight_halo)
                                || (foreign_body
                                    && extensions
                                        .into_iter()
                                        .flatten()
                                        .any(|leg| intersects(leg, tight_halo)))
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
                            pair_clearance.max(long_track_clearance)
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
                                    let clearance = if trial.overlap(leg) >= LONG_TRACK_LENGTH {
                                        clearance_guard
                                    } else {
                                        pair_clearance
                                    };
                                    return (trial.axis != leg.axis
                                        && trial.meets(leg)
                                        && !original.meets(leg))
                                        || trial
                                            .reduces_parallel_clearance(original, leg, clearance)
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

fn reaches_terminal(shaft: Shaft, route: &SolvedRequest, slot: usize) -> bool {
    shaft.knots[slot] == if slot == 0 { 0 } else { route.points.len() - 1 }
}

fn replace_overlaps(
    previous: &[ParallelOverlap],
    solved: &[Option<SolvedRequest>],
    spacing: (f64, f64),
    affected: &[bool],
    work: &mut OperationLayoutWorkControl,
) -> Result<Vec<ParallelOverlap>> {
    let mut updated = collect_parallel_overlaps(solved, spacing, Some(affected), work)?;
    work.charge_adapter(previous.len())?;
    work.try_reserve_vec(&mut updated, previous.len())?;
    updated.extend(
        previous
            .iter()
            .copied()
            .filter(|overlap| !overlap.edges.into_iter().any(|edge| affected[edge])),
    );
    Ok(updated)
}

fn slide_terminal(
    selector: &RequestSelector<'_>,
    solved: &mut [Option<SolvedRequest>],
    occurrence: usize,
    overlaps: &[ParallelOverlap],
    walls: WallSearch<'_>,
    spacing: (f64, f64),
    work: &mut OperationLayoutWorkControl,
) -> Result<Option<Vec<ParallelOverlap>>> {
    for overlap in overlaps
        .iter()
        .filter(|overlap| overlap.edges.contains(&occurrence))
    {
        work.charge_adapter(1)?;
        let [moving, other] = if overlap.edges[0] == occurrence {
            overlap.shafts
        } else {
            [overlap.shafts[1], overlap.shafts[0]]
        };
        let other_route = solved[other.edge].as_ref().expect("indexed parallel shaft");
        let other_stroke = other_route.request.placement.stroke_width;
        let [a, b] = other.points(solved);
        let Some(other_leg) = Leg::between(a, b) else {
            continue;
        };
        let route = solved[occurrence].as_ref().expect("indexed parallel shaft");
        let placement = route.request.placement;
        let clearance = selector.clearance.for_stroke(placement.stroke_width);
        let pad =
            pair_min_clearance(placement.stroke_width, other_stroke, spacing.0).max(spacing.1);
        let walls = walls.with_exterior(placement, selector.bounds);
        for slot in 0..2 {
            let route = solved[occurrence].as_ref().expect("indexed parallel shaft");
            if !reaches_terminal(moving, route, slot)
                || route.request.label.is_some()
                || route.points.len() <= moving.knots[1] - moving.knots[0] + 1
            {
                continue;
            }
            let original = route.request.ends[slot];
            if original.direction().axis() != other_leg.axis {
                continue;
            }
            let [node, peer] = [placement.bodies[slot], placement.bodies[1 - slot]];
            let shape = &selector.layout.shape_geometries[node as usize];
            let bounds = selector.bounds[node as usize];
            let old_across = across_coordinate(knot_point(original.contact), original.side);
            let fixed = other_leg.fixed;
            let candidates = if old_across <= fixed {
                [fixed - pad, fixed + pad]
            } else {
                [fixed + pad, fixed - pad]
            };
            for across in candidates {
                let route = solved[occurrence].as_ref().expect("indexed parallel shaft");
                work.charge_adapter(super::contact_work(shape))?;
                let Some(mut terminal) = Terminal::new(
                    shape,
                    bounds,
                    original.side,
                    original.marker,
                    clearance.margin,
                    Some(across),
                    original.inward,
                ) else {
                    continue;
                };
                let [head, tail] = moving.knots;
                let bend = moving.knots[1 - slot];
                let toward_bend = normal(original.direction());
                // Honor the original anchor depth, including any runway shared with its face bank.
                let anchor = at(knot_point(original.anchor), other_leg.axis, across);
                terminal.anchor.x = anchor.x;
                terminal.anchor.y = anchor.y;
                let from = knot_point(terminal.contact);
                let old_turn = knot_point(route.points[bend]);
                let turn = at(old_turn, other_leg.axis, across);
                let neighbor =
                    knot_point(route.points[if slot == 0 { bend + 1 } else { bend - 1 }]);
                if Leg::between(old_turn, neighbor).is_none_or(|arm| arm.axis == other_leg.axis)
                    || (turn - anchor).dot(toward_bend) < 0.0
                    || (neighbor - turn).dot(neighbor - old_turn) <= 0.0
                    || !super::clear_pair(
                        &terminal,
                        &route.request.ends[1 - slot],
                        clearance.margin,
                    )
                {
                    continue;
                }
                let legs = [
                    Rect::from_points(from, turn),
                    Rect::from_points(turn, neighbor),
                ];
                let marker = terminal.marker_bounds();
                let area =
                    marker.map_or(legs[0].union(legs[1]), |m| legs[0].union(legs[1]).union(m));
                let enclosure = placement.enclosure().or(placement.shared_enclosure);
                if enclosure.is_some_and(|body| {
                    let frame = selector.frames[body as usize];
                    containment::encloses(frame, Rect::from_points(old_turn, neighbor))
                        && !containment::encloses(frame, Rect::from_points(turn, neighbor))
                }) || !walls.clear(area, clearance.node, |wall| {
                    if wall.owner == ObstacleOwner::Node(node) || wall.text_behind(node, &terminal)
                        || matches!(wall.owner, ObstacleOwner::Marker(edge, _) if edge == occurrence)
                    {
                        return false;
                    }
                    let pad = clearance.wall_pad(wall.owner, [node, peer]);
                    let halo = wall.rect.inflate(pad, pad);
                    legs.into_iter().any(|leg| intersects(leg, halo))
                        || marker.is_some_and(|marker| intersects(marker, wall.rect.inflate(clearance.margin, clearance.margin)))
                }, work)? {
                    continue;
                }
                if !markers_clear_foreign_shafts(
                    [marker, None],
                    occurrence,
                    solved,
                    clearance,
                    work,
                )? {
                    continue;
                }

                let route = solved[occurrence].as_mut().expect("indexed parallel shaft");
                work.charge_adapter(tail - head + 1)?;
                let old = work.try_copy_slice(&route.points[head..=tail])?;
                for point in &mut route.points[head..=tail] {
                    let p = at(knot_point(*point), other_leg.axis, across);
                    point.x = p.x;
                    point.y = p.y;
                }
                route.points[moving.knots[slot]] = terminal.contact;
                route.request.ends[slot] = terminal;
                if routing::simple_path(&route.points, work)? {
                    // The turn remains perpendicular and keeps its direction. Only the lead
                    // and the arm attached to its bend can change their parallel overlaps.
                    let changed = |shaft: Shaft| {
                        shaft.edge == occurrence
                            && shaft.knots.iter().any(|knot| (head..=tail).contains(knot))
                    };
                    let mut replacement =
                        overlaps_with_replacement(occurrence, solved, spacing, changed, work)?;
                    let involves_shift =
                        |overlap: &ParallelOverlap| overlap.shafts.into_iter().any(changed);
                    work.charge_adapter(overlaps.len())?;
                    let previous = overlaps
                        .iter()
                        .filter(|overlap| involves_shift(overlap))
                        .count();
                    if replacement.len() < previous {
                        work.charge_adapter(overlaps.len())?;
                        work.try_reserve_vec(&mut replacement, overlaps.len() - previous)?;
                        replacement.extend(
                            overlaps
                                .iter()
                                .filter(|overlap| !involves_shift(overlap))
                                .copied(),
                        );
                        return Ok(Some(replacement));
                    }
                }
                let route = solved[occurrence].as_mut().expect("indexed parallel shaft");
                route.points[head..=tail].copy_from_slice(&old);
                route.request.ends[slot] = original;
            }
        }
    }
    Ok(None)
}

/// If parallel segments still violate ink clearance inside an over-subscribed corridor after
/// shaft separation, re-seat the most conflicted route onto an uncongested terminal face.
pub(super) fn repair_conflicts(
    selector: &super::RequestSelector<'_>,
    (solved, placement_count): (&mut [Option<SolvedRequest>], usize),
    label_walls: &mut Vec<Wall>,
    wall_index: &mut Option<Bvh<Wall>>,
    route_style: RouteStyle,
    work: &mut OperationLayoutWorkControl,
) -> Result<()> {
    use super::{FaceConstraints, NodeClearance, PortSearch, Reservations, Side, solve_requests};
    let (clearance, frames, bounds) = (selector.clearance, selector.frames, selector.bounds);
    let margin = clearance.margin;
    let long_track_clearance = track_clearance(selector.policy);
    let spacing = (margin, long_track_clearance);
    let mut overlaps = parallel_overlaps(solved, spacing, work)?;
    if !overlaps.is_empty() {
        let side_bit = |side: Side| 1u8 << (side as u8);
        let overlap_rank = |entries: &[ParallelOverlap]| -> (usize, u64) {
            let total: f64 = entries.iter().map(|entry| entry.overlap.max(0.0)).sum();
            (entries.len(), (total * 1024.0).round() as u64)
        };
        let mut forbidden = work.try_filled(solved.len(), [0u8; 2])?;
        let mut exhausted = work.try_filled(solved.len(), false)?;
        let mut affected = work.try_filled(solved.len(), false)?;
        let max_repairs = work.checked_mul(placement_count, 3)?;
        let mut repairs = 0usize;
        while !overlaps.is_empty() && repairs < max_repairs {
            work.charge_adapter(overlaps.len())?;
            let mut counts = work.try_filled(solved.len(), 0usize)?;
            let mut slot_flags = work.try_filled(solved.len(), [false; 2])?;
            for entry in &overlaps {
                for shaft in entry.shafts {
                    let (edge, slots) = (shaft.edge, shaft.terminal_slots);
                    if solved[edge]
                        .as_ref()
                        .is_some_and(|route| !route.reserved_shaft && !exhausted[edge])
                    {
                        counts[edge] += 1;
                        slot_flags[edge][0] |= slots[0];
                        slot_flags[edge][1] |= slots[1];
                    }
                }
            }
            let Some((occurrence, _)) = counts
                .iter()
                .enumerate()
                .filter(|&(_, &count)| count > 0)
                .max_by(|(ia, ca), (ib, cb)| ca.cmp(cb).then_with(|| ib.cmp(ia)))
            else {
                break;
            };
            let walls = match wall_index.as_ref() {
                Some(index) => WallSearch::with_index(label_walls, index),
                None => WallSearch::scan(label_walls),
            };
            if let Some(updated) = slide_terminal(
                selector, solved, occurrence, &overlaps, walls, spacing, work,
            )? {
                work.charge_adapter(label_walls.len())?;
                label_walls.retain(|wall| !matches!(wall.owner, ObstacleOwner::Marker(edge, _) if edge == occurrence));
                work.try_reserve_vec(label_walls, 2)?;
                label_walls.extend(
                    solved[occurrence]
                        .as_ref()
                        .expect("shifted route")
                        .request
                        .marker_walls()
                        .into_iter()
                        .flatten(),
                );
                *wall_index = None;
                overlaps = updated;
                exhausted.fill(false);
                repairs += 1;
                continue;
            }
            let original = solved[occurrence]
                .take()
                .expect("conflicted edge must be solved");
            let placement = original.request.placement;
            let orig_sides = original.request.ends.each_ref().map(|end| end.side);
            let orig_preferred = original.request.ends.each_ref().map(|end| {
                Some((
                    end.side,
                    across_coordinate(knot_point(end.contact), end.side),
                ))
            });
            let base_forbidden = forbidden[occurrence];
            let [touch_start, touch_end] = slot_flags[occurrence];
            let mut masks = [[0u8; 2]; 3];
            let mut mask_len = 0usize;
            let mut push_mask = |mask: [u8; 2]| {
                if mask != base_forbidden && !masks[..mask_len].contains(&mask) {
                    masks[mask_len] = mask;
                    mask_len += 1;
                }
            };
            let end_mask = [
                base_forbidden[0],
                base_forbidden[1] | side_bit(orig_sides[1]),
            ];
            let start_mask = [
                base_forbidden[0] | side_bit(orig_sides[0]),
                base_forbidden[1],
            ];
            let both_mask = [
                base_forbidden[0] | side_bit(orig_sides[0]),
                base_forbidden[1] | side_bit(orig_sides[1]),
            ];
            if touch_end && !touch_start {
                push_mask(end_mask);
                push_mask(both_mask);
                push_mask(start_mask);
            } else if touch_start && !touch_end {
                push_mask(start_mask);
                push_mask(both_mask);
                push_mask(end_mask);
            } else {
                push_mask(end_mask);
                push_mask(start_mask);
                push_mask(both_mask);
            }
            work.charge_adapter(work.checked_add(label_walls.len(), solved.len())?)?;
            let mut repair_walls =
                work.try_vec_with_capacity(work.checked_add(label_walls.len(), 2)?)?;
            repair_walls.extend(label_walls.iter().copied().filter(|wall| {
                !matches!(wall.owner, ObstacleOwner::Marker(owner, _) if owner == occurrence)
            }));
            let mut repair_reserved = Reservations::default();
            for route in solved.iter().flatten() {
                repair_reserved.reserve(&route.request, margin, work)?;
            }
            let repair_index = WallSearch::build(&repair_walls, work)?;
            let before_rank = overlap_rank(&overlaps);
            let mut accepted = false;
            let mut best_mask = base_forbidden;
            for &mask in &masks[..mask_len] {
                let preferred = [
                    (mask[0] == base_forbidden[0])
                        .then_some(orig_preferred[0])
                        .flatten(),
                    (mask[1] == base_forbidden[1])
                        .then_some(orig_preferred[1])
                        .flatten(),
                ];
                let Some(request) = selector.choose(
                    placement,
                    None,
                    WallSearch::with_index(&repair_walls, &repair_index),
                    PortSearch::Repair(&repair_reserved),
                    FaceConstraints {
                        forbidden: mask,
                        preferred,
                    },
                    work,
                )?
                else {
                    continue;
                };
                let mut single = work.try_vec_with_capacity(1)?;
                single.push(request);
                solve_requests(
                    single,
                    &repair_walls,
                    (clearance, route_style),
                    NodeClearance::Hard,
                    (frames, bounds),
                    solved,
                    work,
                )?;
                let Some(candidate_route) = solved[occurrence].as_ref() else {
                    continue;
                };
                let candidate_markers = candidate_route.request.marker_walls();
                let base_wall_len = repair_walls.len();
                work.try_reserve_vec(&mut repair_walls, 2)?;
                repair_walls.extend(candidate_markers.into_iter().flatten());
                let mut undo = ShiftUndo::new();
                let _ = separate_with_undo(
                    solved,
                    &repair_walls,
                    (frames, bounds),
                    (route_style, clearance, long_track_clearance),
                    Some(&mut undo),
                    work,
                )?;
                work.charge_adapter(work.checked_add(affected.len(), undo.len())?)?;
                affected.fill(false);
                affected[occurrence] = true;
                for &(edge, ..) in &undo {
                    affected[edge] = true;
                }
                let candidate_overlaps =
                    replace_overlaps(&overlaps, solved, spacing, &affected, work)?;
                if overlap_rank(&candidate_overlaps) < before_rank {
                    *label_walls = repair_walls;
                    *wall_index = None;
                    overlaps = candidate_overlaps;
                    best_mask = mask;
                    accepted = true;
                    break;
                }
                for (shifted_edge, knot, old_points) in undo.into_iter().rev() {
                    if let Some(route) = solved[shifted_edge].as_mut() {
                        route.points[knot] = old_points[0];
                        route.points[knot + 1] = old_points[1];
                    }
                }
                solved[occurrence] = None;
                repair_walls.truncate(base_wall_len);
            }
            if accepted {
                forbidden[occurrence] = best_mask;
                exhausted.fill(false);
                repairs += 1;
            } else {
                solved[occurrence] = Some(original);
                exhausted[occurrence] = true;
            }
        }
    }
    Ok(())
}

pub(super) fn track_clearance(policy: BlockLayoutPolicy) -> f64 {
    if policy.uses_native_corridors() {
        merman_render_structured::block::SHOAL_LONG_TRACK_CLEARANCE
    } else {
        0.0
    }
}
