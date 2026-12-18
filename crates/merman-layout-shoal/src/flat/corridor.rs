//! Metered obstacle indexing, orthogonal corridor routing, and perimeter fallback in canonical coordinates.

use super::ports::{Port, PortRunway};
use super::route_scene::{
    along_side, blocks_ortho, checked_centered, checked_rect, point, simplify_knots,
};
use crate::geom::{Bounds, Bvh, BvhEntry};
use crate::ortho::{OrthoRequest, OrthoRouter};
use crate::work::{LayoutResult, Work, push, reserved};
use crate::{
    Axis, EdgeGeometry, EdgeSpec, LayoutError, MarkerMetrics, PORT_INK_GAP, Point, Rect,
    RoutePoint, Side, Size, Spacing, WorkError,
};
use std::ops::ControlFlow;

pub(crate) const NO_CORRIDOR: LayoutError =
    LayoutError::Unroutable("no open orthogonal corridor between ports");

pub(super) const PRECISION: LayoutError =
    LayoutError::Precision("extra route exceeds coordinate precision");

#[cfg_attr(not(feature = "lanes"), allow(dead_code))]
pub(super) fn boundary_port_gap(spacing: &Spacing) -> f64 {
    (spacing.edge * 0.5).max(PORT_INK_GAP)
}

/// Keep small obstacle sets in a flat slice before engaging the binary-counter BVH forest.
const OBSTACLE_BATCH: usize = 32;
/// Build a per-corridor BVH only when wall counts exceed the linear-scan fast path.
const WALL_BVH_THRESHOLD: usize = 32;

pub(super) fn finite(v: f64) -> LayoutResult<f64> {
    if v.is_finite() {
        Ok(v)
    } else {
        Err(WorkError::ArithmeticOverflow.into())
    }
}

pub(super) fn rect_bounds(rect: Rect) -> LayoutResult<Bounds> {
    checked_rect(rect, PRECISION)
}

pub(super) fn centered_bounds(p: Point, size: Size) -> LayoutResult<Bounds> {
    checked_centered(p, size, PRECISION)
}

pub(super) fn intersects_label(wall: Bounds, label: Bounds) -> bool {
    label.has_area() && wall.overlaps_strictly(label)
}

pub(super) fn advance(p: Point, side: Side, d: f64) -> LayoutResult<Point> {
    let q = match side {
        Side::Left => Point {
            x: finite(p.x - d)?,
            ..p
        },
        Side::Right => Point {
            x: finite(p.x + d)?,
            ..p
        },
        Side::Top => Point {
            y: finite(p.y - d)?,
            ..p
        },
        Side::Bottom => Point {
            y: finite(p.y + d)?,
            ..p
        },
    };
    if d != 0.0 && p == q {
        return Err(PRECISION);
    }
    Ok(q)
}

pub(super) fn route_point(p: Point, axis: Axis) -> RoutePoint {
    RoutePoint::new(p.x, p.y, axis)
}

pub(super) fn projection(p: Point, side: Side) -> f64 {
    along_side(Bounds::between(p, p), side).1
}

pub(super) fn on_normal_line(p: Point, side: Side, line: f64) -> Point {
    match side {
        Side::Right => Point { x: line, ..p },
        Side::Left => Point { x: -line, ..p },
        Side::Bottom => Point { y: line, ..p },
        Side::Top => Point { y: -line, ..p },
    }
}

pub(super) fn norm_bits(v: f64) -> u64 {
    if v == 0.0 {
        0.0_f64.to_bits()
    } else {
        v.to_bits()
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Owner {
    Node,
    Middle(u32),
    Marker(u32, Side),
    #[cfg_attr(not(feature = "lanes"), allow(dead_code))]
    LaneMarker(u32, Side),
    Stroke(u32),
    LaneStroke(u32, u64, Option<(Axis, u64)>),
    End,
}

impl Owner {
    pub(super) fn stroke_id(self) -> Option<u32> {
        match self {
            Self::Stroke(id) | Self::LaneStroke(id, _, _) => Some(id),
            _ => None,
        }
    }

    #[cfg_attr(not(feature = "lanes"), allow(dead_code))]
    fn stroke_half_width(self) -> f64 {
        match self {
            Self::LaneStroke(_, width, _) => f64::from_bits(width),
            _ => 0.0,
        }
    }

    #[cfg_attr(not(feature = "lanes"), allow(dead_code))]
    fn axial_centerline(self, mut bounds: Bounds, axis: Axis) -> Option<Bounds> {
        match self {
            Self::LaneStroke(_, _, Some((stored, line))) if stored == axis => {
                let fixed = [f64::from_bits(line); 2];
                match axis {
                    Axis::Horizontal => bounds.y = fixed,
                    Axis::Vertical => bounds.x = fixed,
                }
                Some(bounds)
            }
            Self::Stroke(_) if stroke_axis(bounds) == Some(axis) => Some(bounds),
            _ => None,
        }
    }
}

#[cfg_attr(not(feature = "lanes"), allow(dead_code))]
fn parallel_ink_distance(half_width: f64, other_half_width: f64, gap: f64) -> f64 {
    (half_width + other_half_width + gap).max(1.0)
}

fn stroke_axis(bounds: Bounds) -> Option<Axis> {
    match (bounds.x[0] < bounds.x[1], bounds.y[0] < bounds.y[1]) {
        (true, false) => Some(Axis::Horizontal),
        (false, true) => Some(Axis::Vertical),
        _ => None,
    }
}

fn inflate(bounds: Bounds, x: f64, y: f64) -> LayoutResult<Bounds> {
    Ok(Bounds {
        x: [finite(bounds.x[0] - x)?, finite(bounds.x[1] + x)?],
        y: [finite(bounds.y[0] - y)?, finite(bounds.y[1] + y)?],
    })
}

/// Deterministic append-only spatial index of `(Owner, Bounds)` using a binary-counter forest of
/// `Bvh` trees with a flat small-count tail fast path and a `u64` occupied-level bitmask.
#[derive(Default)]
struct ObstacleIndex {
    levels: Vec<Option<Bvh<(Owner, Bounds)>>>,
    occupied: u64,
    tail: Vec<(Owner, Bounds)>,
    len: usize,
}

impl ObstacleIndex {
    fn new() -> Self {
        Self::default()
    }

    fn len(&self) -> usize {
        self.len
    }

    fn insert(&mut self, item: (Owner, Bounds), work: &mut Work<'_>) -> LayoutResult<()> {
        if self.tail.len() + 1 < OBSTACLE_BATCH {
            work.charge(1)?;
            push(&mut self.tail, item)?;
            self.len = self
                .len
                .checked_add(1)
                .ok_or(WorkError::ArithmeticOverflow)?;
            return Ok(());
        }
        let level = self.occupied.trailing_ones() as usize;
        if level >= u64::BITS as usize {
            return Err(WorkError::ArithmeticOverflow.into());
        }
        let next_occupied = self
            .occupied
            .checked_add(1)
            .ok_or(WorkError::ArithmeticOverflow)?;
        let count = OBSTACLE_BATCH
            .checked_shl(level as u32)
            .ok_or(WorkError::ArithmeticOverflow)?;
        work.charge(count)?;
        let mut items = reserved(count)?;
        items.extend_from_slice(&self.tail);
        items.push(item);
        for slot in &self.levels[..level] {
            work.visit(1)?;
            items.extend_from_slice(slot.as_ref().expect("occupied carry level").items());
        }
        let tree = Bvh::build_with_work(items, |&(_, bounds)| bounds, work)?;
        // Keep the existing index intact if charging or growing `levels` fails.
        work.charge(level + 1)?;
        if let Some(slot) = self.levels.get_mut(level) {
            *slot = Some(tree);
        } else {
            push(&mut self.levels, Some(tree))?;
        }
        self.levels[..level].fill_with(|| None);
        self.occupied = next_occupied;
        self.tail.clear();
        self.len = self
            .len
            .checked_add(1)
            .ok_or(WorkError::ArithmeticOverflow)?;
        Ok(())
    }

    fn visit_all(
        &self,
        mut on_item: impl FnMut(Owner, Bounds, &mut Work<'_>) -> LayoutResult<()>,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        for &(owner, bounds) in &self.tail {
            work.visit(1)?;
            on_item(owner, bounds, work)?;
        }
        let mut mask = self.occupied;
        while mask != 0 {
            let level = mask.trailing_zeros() as usize;
            mask &= mask - 1;
            let tree = self.levels[level].as_ref().expect("occupied level");
            for &(owner, bounds) in tree.items() {
                work.visit(1)?;
                on_item(owner, bounds, work)?;
            }
        }
        Ok(())
    }

    fn visit_matching(
        &self,
        node_matches: impl Fn(Bounds) -> bool,
        mut on_item: impl FnMut(Owner, Bounds, &mut Work<'_>) -> LayoutResult<ControlFlow<()>>,
        work: &mut Work<'_>,
    ) -> LayoutResult<ControlFlow<()>> {
        for &(owner, bounds) in &self.tail {
            work.visit(1)?;
            if node_matches(bounds) && on_item(owner, bounds, work)?.is_break() {
                return Ok(ControlFlow::Break(()));
            }
        }
        let mut mask = self.occupied;
        while mask != 0 {
            let level = (u64::BITS - 1 - mask.leading_zeros()) as usize;
            mask &= !(1u64 << level);
            let tree = self.levels[level].as_ref().expect("occupied level");
            let flow = tree.visit(|entry| -> LayoutResult<ControlFlow<(), bool>> {
                work.visit(1)?;
                Ok(match entry {
                    BvhEntry::Node(bounds) => ControlFlow::Continue(node_matches(bounds)),
                    BvhEntry::Item(&(owner, bounds)) => {
                        if node_matches(bounds) && on_item(owner, bounds, work)?.is_break() {
                            ControlFlow::Break(())
                        } else {
                            ControlFlow::Continue(true)
                        }
                    }
                })
            })?;
            if flow.is_break() {
                return Ok(ControlFlow::Break(()));
            }
        }
        Ok(ControlFlow::Continue(()))
    }
}

fn skip_for_route(owner: Owner, b: Bounds, edge: u32, ports: [Port; 2]) -> bool {
    match owner {
        Owner::Middle(id) => id == edge,
        Owner::Marker(id, side) | Owner::LaneMarker(id, side) => {
            id == edge
                || ports.iter().any(|p| {
                    if p.side != side {
                        return false;
                    }
                    let [lo, hi] = if p.side.axis() == Axis::Horizontal {
                        b.y
                    } else {
                        b.x
                    };
                    let cross = if p.side.axis() == Axis::Horizontal {
                        p.at.y
                    } else {
                        p.at.x
                    };
                    cross >= lo
                        && cross <= hi
                        && projection(p.at, p.side) == along_side(b, p.side).0
                })
        }
        _ => false,
    }
}

pub(super) struct Obstacles {
    boxes: ObstacleIndex,
    strokes: ObstacleIndex,
    max_stroke_half_width: f64,
    extent_x: Option<[f64; 2]>,
}

impl Obstacles {
    pub(super) fn new() -> Self {
        Self {
            boxes: ObstacleIndex::new(),
            strokes: ObstacleIndex::new(),
            max_stroke_half_width: 0.0,
            extent_x: None,
        }
    }

    fn include_extent_x(&mut self, bounds: Bounds) {
        self.extent_x = Some(match self.extent_x {
            Some([lo, hi]) => [lo.min(bounds.x[0]), hi.max(bounds.x[1])],
            None => bounds.x,
        });
    }

    pub(super) fn add(
        &mut self,
        owner: Owner,
        bounds: Bounds,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        self.boxes.insert((owner, bounds), work)?;
        self.include_extent_x(bounds);
        Ok(())
    }

    pub(super) fn add_stroke(
        &mut self,
        id: u32,
        edge: &EdgeGeometry,
        shaft_width: f64,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        let half = shaft_width * 0.5;
        for pair in edge.points.windows(2) {
            let centerline = Bounds::between(point(pair[0]), point(pair[1]));
            let (owner, ink) = if half == 0.0 {
                (Owner::Stroke(id), centerline)
            } else {
                let (axial, ink) = match stroke_axis(centerline) {
                    Some(Axis::Horizontal) => (
                        Some((Axis::Horizontal, centerline.y[0].to_bits())),
                        inflate(centerline, 0.0, half)?,
                    ),
                    Some(Axis::Vertical) => (
                        Some((Axis::Vertical, centerline.x[0].to_bits())),
                        inflate(centerline, half, 0.0)?,
                    ),
                    None => (None, inflate(centerline, half, half)?),
                };
                (Owner::LaneStroke(id, half.to_bits(), axial), ink)
            };
            self.strokes.insert((owner, ink), work)?;
            self.include_extent_x(ink);
        }
        self.max_stroke_half_width = self.max_stroke_half_width.max(half);
        Ok(())
    }

    #[cfg_attr(not(feature = "lanes"), allow(dead_code))]
    pub(super) fn has_stroked_routes(&self) -> bool {
        self.max_stroke_half_width > 0.0
    }

    #[cfg_attr(not(feature = "lanes"), allow(dead_code))]
    pub(super) fn block_parallel_contacts(
        &self,
        id: u32,
        (at, side): (Point, Side),
        lead: MarkerMetrics,
        (shaft_width, edge_gap): (f64, f64),
        blocked: &mut Vec<(f64, f64)>,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        let stub = Port { at, side }.marker(lead)?;
        let (start, end) = along_side(stub, side);
        let half = shaft_width * 0.5;
        let _ = self.strokes.visit_matching(
            |b| {
                let (lo, hi) = along_side(b, side);
                lo < end && start < hi
            },
            |owner, b, work| {
                if owner.stroke_id() != Some(id)
                    && let Some(centerline) = owner.axial_centerline(b, side.axis())
                {
                    let line = if side.axis() == Axis::Vertical {
                        centerline.x[0]
                    } else {
                        centerline.y[0]
                    };
                    let space = finite(parallel_ink_distance(
                        half,
                        owner.stroke_half_width(),
                        edge_gap,
                    ))?;
                    work.charge(1)?;
                    push(blocked, (finite(line - space)?, finite(line + space)?))?;
                }
                Ok(ControlFlow::Continue(()))
            },
            work,
        )?;
        Ok(())
    }

    #[cfg_attr(not(feature = "lanes"), allow(dead_code))]
    fn parallel_leg_conflict(
        &self,
        id: u32,
        leg: Bounds,
        (half, edge_gap): (f64, f64),
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        work.visit(1)?;
        let Some(axis) = stroke_axis(leg) else {
            return Ok(false);
        };
        let clearance = finite(parallel_ink_distance(
            half,
            self.max_stroke_half_width,
            edge_gap,
        ))?;
        let project = |bounds: Bounds| match axis {
            Axis::Horizontal => (bounds.x, bounds.y),
            Axis::Vertical => (bounds.y, bounds.x),
        };
        let ([lo, hi], [line, _]) = project(leg);
        let guard = [finite(line - clearance)?, finite(line + clearance)?];
        Ok(self
            .strokes
            .visit_matching(
                |bounds| {
                    let ([along_lo, along_hi], [across_lo, across_hi]) = project(bounds);
                    along_lo < hi && lo < along_hi && across_lo <= guard[1] && guard[0] <= across_hi
                },
                |owner, ink, _| {
                    let conflict = owner.stroke_id() != Some(id)
                        && owner.axial_centerline(ink, axis).is_some_and(|centerline| {
                            (line - project(centerline).1[0]).abs()
                                < parallel_ink_distance(half, owner.stroke_half_width(), edge_gap)
                        });
                    Ok(if conflict {
                        ControlFlow::Break(())
                    } else {
                        ControlFlow::Continue(())
                    })
                },
                work,
            )?
            .is_break())
    }

    #[cfg_attr(not(feature = "lanes"), allow(dead_code))]
    fn parallel_stroke_conflict(
        &self,
        id: u32,
        edge: &EdgeGeometry,
        half: f64,
        edge_gap: f64,
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        for pair in edge.points.windows(2) {
            let leg = Bounds::between(point(pair[0]), point(pair[1]));
            if self.parallel_leg_conflict(id, leg, (half, edge_gap), work)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    #[cfg_attr(not(feature = "lanes"), allow(dead_code))]
    pub(super) fn separate_boundary_strokes(
        &self,
        (id, edge): (u32, &mut EdgeGeometry),
        ports: [Port; 2],
        spec: &EdgeSpec,
        options: &crate::Options,
        walls: &RouteWalls,
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        let half = spec.shaft_width * 0.5;
        let edge_gap = options.spacing.edge;
        if self.strokes.len() == 0
            || !self.parallel_stroke_conflict(id, edge, half, edge_gap, work)?
        {
            return Ok(false);
        }
        let gap = edge_gap.max(1.0);
        let [source, target] = PortRunway::for_edge(spec);
        let start = source.stub(ports[0], gap, walls, work)?;
        let end = target.stub(ports[1], gap, walls, work)?;
        for (port, stub) in ports.into_iter().zip([start, end]) {
            let lead = Bounds::between(port.at, stub);
            if self.parallel_leg_conflict(id, lead, (half, edge_gap), work)? {
                return Err(NO_CORRIDOR);
            }
        }
        let mut router = ortho_router(&walls.0, options.caps.max_ortho_grid_nodes, work)?;
        router.set_trail_spacing(finite(parallel_ink_distance(
            half,
            self.max_stroke_half_width,
            edge_gap,
        ))?);
        self.strokes.visit_all(
            |owner, b, work| {
                if owner.stroke_id() != Some(id) {
                    for axis in [Axis::Horizontal, Axis::Vertical] {
                        if let Some(centerline) = owner.axial_centerline(b, axis) {
                            router.record_route(
                                &[
                                    RoutePoint::new(centerline.x[0], centerline.y[0], axis),
                                    RoutePoint::new(centerline.x[1], centerline.y[1], axis),
                                ],
                                work,
                            )?;
                            break;
                        }
                    }
                }
                Ok(())
            },
            work,
        )?;
        let knots = router
            .route_clear_of_trails(
                OrthoRequest {
                    start: route_point(start, ports[0].side.axis()),
                    end: route_point(end, ports[1].side.axis()),
                    start_side: Some(ports[0].side),
                    end_side: Some(ports[1].side),
                    bounds: None,
                },
                work,
            )?
            .ok_or(NO_CORRIDOR)?;
        work.charge(knots.len())?;
        let mut path = reserved(knots.len())?;
        path.extend(knots.into_iter().map(point));
        write_route(edge, ports, &path, work)?;
        if self.parallel_stroke_conflict(id, edge, half, edge_gap, work)? {
            return Err(NO_CORRIDOR);
        }
        Ok(true)
    }

    pub(super) fn exterior(
        &self,
        mid: Point,
        size: Size,
        gap: f64,
        work: &mut Work<'_>,
    ) -> LayoutResult<Point> {
        work.visit(1)?;
        let (left, right) = match self.extent_x {
            Some([lo, hi]) => (mid.x.min(lo), mid.x.max(hi)),
            None => (mid.x, mid.x),
        };
        let room = finite(size.width / 2.0 + gap)?;
        let x = if mid.x - left <= right - mid.x {
            finite((left - room).next_down())?
        } else {
            finite((right + room).next_up())?
        };
        Ok(Point { x, ..mid })
    }

    #[cfg(test)]
    pub(super) fn for_route(
        &self,
        edge: u32,
        ports: [Port; 2],
        work: &mut Work<'_>,
    ) -> LayoutResult<RouteWalls> {
        self.for_stroked_route(edge, ports, 0.0, work)
    }

    pub(super) fn for_stroked_route(
        &self,
        edge: u32,
        ports: [Port; 2],
        half: f64,
        work: &mut Work<'_>,
    ) -> LayoutResult<RouteWalls> {
        let len = self.boxes.len();
        work.charge(len)?;
        let mut rects = reserved(len)?;
        self.boxes.visit_all(
            |owner, b, _| {
                if !skip_for_route(owner, b, edge, ports) {
                    let terminal = owner == Owner::Node
                        && ports.iter().any(|p| {
                            b.encloses(Bounds::between(p.at, p.at))
                                && projection(p.at, p.side) == along_side(b, p.side).1
                        });
                    rects.push(if half > 0.0 && b.has_area() && !terminal {
                        inflate(b, half, half)?
                    } else {
                        b
                    });
                }
                Ok(())
            },
            work,
        )?;
        Ok(RouteWalls(rects))
    }

    #[cfg_attr(not(feature = "lanes"), allow(dead_code))]
    pub(super) fn blocked_contacts(
        &self,
        id: u32,
        (at, side): (Point, Side),
        (lead, spacing): (MarkerMetrics, Option<&Spacing>),
        blocked: &mut Vec<(f64, f64)>,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        blocked.clear();
        let port = Port { at, side };
        let (start, end) = along_side(port.marker(lead)?, side);
        let half = lead.width / 2.0;
        let pair = [port; 2];
        let _ = self.boxes.visit_matching(
            |bounds| {
                let (wall_start, wall_end) = along_side(bounds, side);
                wall_start < end && (wall_end > start || spacing.is_some() && wall_end == start)
            },
            |owner, wall, work| {
                let (wall_start, wall_end) = along_side(wall, side);
                let same_face = matches!(
                    owner,
                    Owner::LaneMarker(other, face) if other != id && face.axis() == side.axis()
                        && if face == side { wall_start == start } else { wall_end == start }
                );
                let separate_face = spacing.is_some() && same_face;
                if !separate_face && (wall_end <= start || skip_for_route(owner, wall, id, pair)) {
                    return Ok(ControlFlow::Continue(()));
                }
                let [low, high] = if side.axis() == Axis::Vertical {
                    wall.x
                } else {
                    wall.y
                };
                let half = if let Some(spacing) = spacing.filter(|_| same_face) {
                    let other_half = (high - low) * 0.5;
                    half + boundary_port_gap(spacing)
                        .max(spacing.min_port_pitch - half - other_half)
                } else {
                    half
                };
                work.charge(1)?;
                push(
                    blocked,
                    (
                        finite(low - half)?.next_down(),
                        finite(high + half)?.next_up(),
                    ),
                )?;
                Ok(ControlFlow::Continue(()))
            },
            work,
        )?;
        Ok(())
    }

    #[cfg_attr(not(feature = "lanes"), allow(dead_code))]
    pub(super) fn block_marker_contacts(
        &self,
        edge: u32,
        (at, side): (Point, Side),
        marker: MarkerMetrics,
        blocked: &mut Vec<(f64, f64)>,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        if marker.length <= 0.0 || marker.width <= 0.0 || !self.has_stroked_routes() {
            return Ok(());
        }
        let (start, end) = along_side(Port { at, side }.marker(marker)?, side);
        let half = marker.width * 0.5;
        let _ = self.strokes.visit_matching(
            |bounds| {
                let (lo, hi) = along_side(bounds, side);
                lo < end && start < hi
            },
            |owner, ink, work| {
                if owner.stroke_id() != Some(edge) && owner.stroke_half_width() > 0.0 {
                    let [lo, hi] = if side.axis() == Axis::Horizontal {
                        ink.y
                    } else {
                        ink.x
                    };
                    work.charge(1)?;
                    push(blocked, (finite(lo - half)?, finite(hi + half)?))?;
                }
                Ok(ControlFlow::Continue(()))
            },
            work,
        )?;
        Ok(())
    }

    #[cfg_attr(not(feature = "lanes"), allow(dead_code))]
    pub(super) fn clear_lane_marker(
        &self,
        edge: u32,
        side: Side,
        ink: Bounds,
        strict: bool,
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        if !ink.has_area() {
            return Ok(true);
        }
        let ink_plane = along_side(ink, side).0;
        let flow = self.boxes.visit_matching(
            |bounds| bounds.overlaps_strictly(ink),
            |owner, wall, _| {
                let same_face = matches!(
                    owner,
                    Owner::LaneMarker(id, face)
                        if id == edge || (!strict && face == side && along_side(wall, side).0 == ink_plane)
                );
                if !same_face && intersects_label(wall, ink) {
                    Ok(ControlFlow::Break(()))
                } else {
                    Ok(ControlFlow::Continue(()))
                }
            },
            work,
        )?;
        if flow.is_break() {
            return Ok(false);
        }
        Ok(!self.has_stroked_routes()
            || self
                .strokes
                .visit_matching(
                    |bounds| bounds.overlaps_strictly(ink),
                    |owner, _, _| {
                        Ok(
                            if owner.stroke_id() != Some(edge) && owner.stroke_half_width() > 0.0 {
                                ControlFlow::Break(())
                            } else {
                                ControlFlow::Continue(())
                            },
                        )
                    },
                    work,
                )?
                .is_continue())
    }

    fn fits_filtered(
        &self,
        b: Bounds,
        blocks: &impl Fn(Owner) -> bool,
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        if !b.has_area() {
            return Ok(true);
        }
        let check = |index: &ObstacleIndex, work: &mut Work<'_>| {
            index.visit_matching(
                |bounds| bounds.overlaps_strictly(b),
                |owner, wall, _| {
                    if blocks(owner) && intersects_label(wall, b) {
                        Ok(ControlFlow::Break(()))
                    } else {
                        Ok(ControlFlow::Continue(()))
                    }
                },
                work,
            )
        };
        if check(&self.boxes, work)?.is_break() {
            return Ok(false);
        }
        Ok(check(&self.strokes, work)?.is_continue())
    }

    pub(super) fn fits(
        &self,
        b: Bounds,
        own_stroke: Option<u32>,
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        self.fits_filtered(
            b,
            &|owner| own_stroke.is_none() || owner.stroke_id() != own_stroke,
            work,
        )
    }

    /// Slide a measured box along a ray by projecting intersecting walls onto forbidden intervals.
    pub(super) fn slide(
        &self,
        origin: Point,
        size: Size,
        side: Side,
        max_slide: Option<f64>,
        blocks: impl Fn(Owner) -> bool,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<(Point, f64)>> {
        let initial = centered_bounds(origin, size)?;
        let start = projection(origin, side);
        let half = match side.axis() {
            Axis::Vertical => size.height / 2.0,
            Axis::Horizontal => size.width / 2.0,
        };
        let limit = max_slide.map(|max| finite(start + max)).transpose()?;
        if half <= 0.0 {
            return Ok(Some((on_normal_line(origin, side, start), 0.0)));
        }
        let mut intervals = Vec::<(f64, f64)>::new();
        let node_in_slab = |b: Bounds| {
            let across = match side.axis() {
                Axis::Vertical => initial.x[0] < b.x[1] && b.x[0] < initial.x[1],
                Axis::Horizontal => initial.y[0] < b.y[1] && b.y[0] < initial.y[1],
            };
            if !across {
                return false;
            }
            let (lo, hi) = along_side(b, side);
            hi + half > start && limit.is_none_or(|lim| lo - half < lim)
        };
        for index in [&self.boxes, &self.strokes] {
            let _ = index.visit_matching(
                node_in_slab,
                |owner, b, work| {
                    if !blocks(owner) {
                        return Ok(ControlFlow::Continue(()));
                    }
                    let (lo, hi) = along_side(b, side);
                    let hi = finite(hi + half)?;
                    if hi <= start {
                        return Ok(ControlFlow::Continue(()));
                    }
                    let lo = finite(lo - half)?;
                    if limit.is_none_or(|lim| lo < lim) {
                        work.charge(1)?;
                        push(&mut intervals, (lo, hi))?;
                    }
                    Ok(ControlFlow::Continue(()))
                },
                work,
            )?;
        }
        work.charge_sort(intervals.len())?;
        intervals.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        let mut at = start;
        for (lo, hi) in intervals {
            work.visit(1)?;
            if at <= lo {
                break;
            }
            if at < hi {
                if limit.is_some_and(|lim| hi > lim) {
                    return Ok(None);
                }
                at = finite(hi.next_up().min(limit.unwrap_or(f64::INFINITY)))?;
            }
        }
        let center = on_normal_line(origin, side, at);
        if limit == Some(at) && at != start {
            let label = centered_bounds(center, size)?;
            if !self.fits_filtered(label, &blocks, work)? {
                return Ok(None);
            }
        }
        Ok(Some((center, finite(at - start)?)))
    }

    pub(super) fn shortest_slide(
        &self,
        at: Point,
        size: Size,
        sides: [Side; 2],
        id: u32,
        work: &mut Work<'_>,
    ) -> LayoutResult<Point> {
        let slide = |side, work: &mut Work<'_>| {
            self.slide(
                at,
                size,
                side,
                None,
                |owner| owner.stroke_id() != Some(id),
                work,
            )
            .and_then(|seat| seat.ok_or(PRECISION))
        };
        let (a, da) = slide(sides[0], work)?;
        if da == 0.0 {
            return Ok(a);
        }
        let (b, db) = slide(sides[1], work)?;
        Ok(if db < da { b } else { a })
    }
}

pub(super) struct RouteWalls(pub(super) Vec<Bounds>);

impl RouteWalls {
    pub(super) fn clear_leg(&self, a: Point, b: Point, work: &mut Work<'_>) -> LayoutResult<bool> {
        if a.x != b.x && a.y != b.y {
            return Ok(false);
        }
        for &wall in &self.0 {
            work.visit(1)?;
            if blocks_ortho(wall, a, b) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub(super) fn clear_path(&self, points: &[Point], work: &mut Work<'_>) -> LayoutResult<bool> {
        for p in points.windows(2) {
            if !self.clear_leg(p[0], p[1], work)? {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

/// Spatial lookup over a fixed wall slice: scans linearly for cheap direct/L-turn checks and
/// builds a BVH lazily only when multi-query search is needed for `walls.len() > WALL_BVH_THRESHOLD`.
struct WallLookup<'a> {
    raw: &'a [Bounds],
    bvh: Option<Bvh<Bounds>>,
    linear_probes: usize,
}

impl<'a> WallLookup<'a> {
    fn new(raw: &'a [Bounds]) -> Self {
        Self {
            raw,
            bvh: None,
            linear_probes: 0,
        }
    }

    fn ensure_bvh(&mut self, work: &mut Work<'_>) -> LayoutResult<()> {
        if self.bvh.is_none() && self.raw.len() > WALL_BVH_THRESHOLD {
            work.charge(self.raw.len())?;
            let mut copy = reserved(self.raw.len())?;
            copy.extend_from_slice(self.raw);
            self.bvh = Some(Bvh::from_bounds(copy, work)?);
        }
        Ok(())
    }

    fn raw(&self) -> &'a [Bounds] {
        self.raw
    }

    fn clear_leg(&self, a: Point, b: Point, work: &mut Work<'_>) -> LayoutResult<bool> {
        if a.x != b.x && a.y != b.y {
            return Ok(false);
        }
        if a == b {
            return Ok(true);
        }
        if let Some(bvh) = &self.bvh {
            let flow = bvh.visit(|entry| -> LayoutResult<ControlFlow<(), bool>> {
                work.visit(1)?;
                Ok(match entry {
                    BvhEntry::Node(bounds) => ControlFlow::Continue(blocks_ortho(bounds, a, b)),
                    BvhEntry::Item(&wall) if blocks_ortho(wall, a, b) => ControlFlow::Break(()),
                    BvhEntry::Item(_) => ControlFlow::Continue(true),
                })
            })?;
            Ok(flow.is_continue())
        } else {
            for &wall in self.raw {
                work.visit(1)?;
                if blocks_ortho(wall, a, b) {
                    return Ok(false);
                }
            }
            Ok(true)
        }
    }

    fn clear_path(&self, points: &[Point], work: &mut Work<'_>) -> LayoutResult<bool> {
        for p in points.windows(2) {
            if !self.clear_leg(p[0], p[1], work)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn union_with(&self, mut outer: Bounds, work: &mut Work<'_>) -> LayoutResult<Bounds> {
        if let Some(bvh) = &self.bvh {
            work.visit(1)?;
            Ok(bvh.root_bounds().map_or(outer, |root| outer.union(root)))
        } else {
            for &r in self.raw {
                work.visit(1)?;
                outer = outer.union(r);
            }
            Ok(outer)
        }
    }

    fn visit_matching(
        &self,
        node_matches: impl Fn(Bounds) -> bool,
        mut on_item: impl FnMut(Bounds, &mut Work<'_>) -> LayoutResult<ControlFlow<()>>,
        work: &mut Work<'_>,
    ) -> LayoutResult<ControlFlow<()>> {
        if let Some(bvh) = &self.bvh {
            bvh.visit(|entry| -> LayoutResult<ControlFlow<(), bool>> {
                work.visit(1)?;
                Ok(match entry {
                    BvhEntry::Node(bounds) => ControlFlow::Continue(node_matches(bounds)),
                    BvhEntry::Item(&wall) => {
                        if node_matches(wall) && on_item(wall, work)?.is_break() {
                            ControlFlow::Break(())
                        } else {
                            ControlFlow::Continue(true)
                        }
                    }
                })
            })
        } else {
            for &wall in self.raw {
                work.visit(1)?;
                if node_matches(wall) && on_item(wall, work)?.is_break() {
                    return Ok(ControlFlow::Break(()));
                }
            }
            Ok(ControlFlow::Continue(()))
        }
    }
}

#[cfg_attr(not(feature = "compound"), allow(dead_code))]
pub(crate) fn route_corridor(
    start: Point,
    end: Point,
    via: &[Point],
    obstacles: &[Rect],
    gap: f64,
    max_ortho_grid_nodes: usize,
    work: &mut Work<'_>,
) -> LayoutResult<Vec<Point>> {
    work.charge(obstacles.len())?;
    let mut bounds = reserved(obstacles.len())?;
    for &rect in obstacles {
        work.visit(1)?;
        bounds.push(rect_bounds(rect)?);
    }
    corridor_path(
        start,
        end,
        via,
        &RouteWalls(bounds),
        gap,
        max_ortho_grid_nodes,
        work,
    )
}

pub(super) fn corridor_path(
    start: Point,
    end: Point,
    via: &[Point],
    walls: &RouteWalls,
    gap: f64,
    max_ortho_grid_nodes: usize,
    work: &mut Work<'_>,
) -> LayoutResult<Vec<Point>> {
    let mut path = Vec::new();
    let mut build = |walls: &[Bounds], work: &mut Work<'_>| -> LayoutResult<()> {
        let mut lookup = WallLookup::new(walls);
        path.clear();
        let mut previous = start;
        for &next in via.iter().chain(std::iter::once(&end)) {
            corridor_connect_with(
                &mut path,
                previous,
                next,
                &mut lookup,
                gap,
                max_ortho_grid_nodes,
                work,
            )?;
            previous = next;
        }
        Ok(())
    };
    if gap > 0.0 {
        work.charge(walls.0.len())?;
        let mut halos = reserved(walls.0.len())?;
        for &r in &walls.0 {
            let mut margin = gap;
            for &p in [start, end].iter().chain(via) {
                work.visit(1)?;
                margin = margin.min(
                    (r.x[0] - p.x)
                        .max(p.x - r.x[1])
                        .max(r.y[0] - p.y)
                        .max(p.y - r.y[1])
                        .max(0.0),
                );
            }
            halos.push(Bounds {
                x: [finite(r.x[0] - margin)?, finite(r.x[1] + margin)?],
                y: [finite(r.y[0] - margin)?, finite(r.y[1] + margin)?],
            });
        }
        match build(&halos, work) {
            Ok(()) => return Ok(path),
            Err(NO_CORRIDOR) => {}
            Err(err) => return Err(err),
        }
    }
    build(&walls.0, work)?;
    Ok(path)
}

fn emit(out: &mut Vec<Point>, points: &[Point]) -> LayoutResult<()> {
    for &p in points {
        if out.last() != Some(&p) {
            push(out, p)?;
        }
    }
    Ok(())
}

#[cfg(test)]
pub(super) fn corridor_connect(
    out: &mut Vec<Point>,
    a: Point,
    b: Point,
    walls: &RouteWalls,
    gap: f64,
    max_ortho_grid_nodes: usize,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    let mut lookup = WallLookup::new(&walls.0);
    corridor_connect_with(out, a, b, &mut lookup, gap, max_ortho_grid_nodes, work)
}

fn corridor_connect_with(
    out: &mut Vec<Point>,
    a: Point,
    b: Point,
    walls: &mut WallLookup<'_>,
    gap: f64,
    max_ortho_grid_nodes: usize,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    if a == b {
        return emit(out, &[a]);
    }
    if walls.linear_probes >= 4 {
        walls.ensure_bvh(work)?;
    }
    for turn in [Point { x: a.x, y: b.y }, Point { x: b.x, y: a.y }] {
        let path = [a, turn, b];
        if walls.bvh.is_none() {
            walls.linear_probes += 1;
        }
        if walls.clear_path(&path, work)? {
            return emit(out, &path);
        }
    }
    walls.ensure_bvh(work)?;
    let outer = walls.union_with(Bounds::between(a, b), work)?;
    let mut best = None;
    for (p, q) in [
        (
            Point {
                x: finite(outer.x[0] - gap)?,
                ..a
            },
            Point {
                x: finite(outer.x[0] - gap)?,
                ..b
            },
        ),
        (
            Point {
                x: finite(outer.x[1] + gap)?,
                ..a
            },
            Point {
                x: finite(outer.x[1] + gap)?,
                ..b
            },
        ),
        (
            Point {
                y: finite(outer.y[0] - gap)?,
                ..a
            },
            Point {
                y: finite(outer.y[0] - gap)?,
                ..b
            },
        ),
        (
            Point {
                y: finite(outer.y[1] + gap)?,
                ..a
            },
            Point {
                y: finite(outer.y[1] + gap)?,
                ..b
            },
        ),
    ] {
        let candidate = [a, p, q, b];
        let cost = finite(
            candidate
                .windows(2)
                .map(|s| (s[0].x - s[1].x).abs() + (s[0].y - s[1].y).abs())
                .sum(),
        )?;
        if best.as_ref().is_none_or(|(old, _)| cost < *old) && walls.clear_path(&candidate, work)? {
            best = Some((cost, candidate));
        }
    }
    if let Some((_, path)) = best {
        return emit(out, &path);
    }
    if let Some(local) = local_ortho(a, b, walls, gap, max_ortho_grid_nodes, work)? {
        return emit(out, &local);
    }
    if let Some(routed) = route_ortho(a, b, walls.raw(), None, max_ortho_grid_nodes, work)? {
        return emit(out, &routed);
    }
    let fallback = perimeter_fallback(a, b, outer, walls, gap, work)?.ok_or(NO_CORRIDOR)?;
    emit(out, &fallback)
}

#[derive(Clone, Copy)]
struct PerimeterEscape {
    side: Side,
    bend: Option<Point>,
    rail: Point,
}

fn find_clear_coordinate(
    coord: f64,
    lo: f64,
    hi: f64,
    intervals: &mut [(f64, f64)],
    work: &mut Work<'_>,
) -> LayoutResult<Option<f64>> {
    if lo > hi {
        return Ok(None);
    }
    work.charge_sort(intervals.len())?;
    intervals.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)));
    let mut covered_end = lo;
    // Track `(is_zero_width, distance, candidate)` so any genuinely open corridor beats a
    // zero-width seam touching an obstacle face.
    let mut best: Option<(bool, f64, f64)> = None;
    let mut consider = |g_lo: f64, g_hi: f64| {
        if g_lo <= g_hi {
            let zero_width = g_hi == g_lo;
            // Keep `coord` when it already sits strictly inside an open gap; otherwise pick
            // the interior midpoint away from both obstacle faces rather than clamping flush.
            let candidate = if zero_width {
                g_lo
            } else if g_lo < coord && coord < g_hi {
                coord
            } else {
                g_lo.midpoint(g_hi)
            };
            let dist = (candidate - coord).abs();
            if best.is_none_or(|(old_zero, old_dist, _)| {
                (!zero_width && old_zero) || (zero_width == old_zero && dist < old_dist)
            }) {
                best = Some((zero_width, dist, candidate));
            }
        }
    };
    for &(start, end) in intervals.iter() {
        work.visit(1)?;
        if end <= covered_end {
            continue;
        }
        if start >= covered_end {
            consider(covered_end, start.min(hi));
        }
        covered_end = covered_end.max(end);
        if covered_end > hi {
            break;
        }
    }
    if covered_end <= hi {
        consider(covered_end, hi);
    }
    Ok(best.map(|(_, _, value)| value))
}

fn perimeter_escapes(
    p: Point,
    rails: [f64; 4], // [top, right, bottom, left] matching Side as usize
    walls: &WallLookup<'_>,
    work: &mut Work<'_>,
) -> LayoutResult<[Option<PerimeterEscape>; 4]> {
    let [top, right, bottom, left] = rails;
    let mut stop_left = f64::NEG_INFINITY;
    let mut stop_right = f64::INFINITY;
    let mut stop_top = f64::NEG_INFINITY;
    let mut stop_bottom = f64::INFINITY;
    let rail_pts = [
        Point { x: p.x, y: top },
        Point { x: right, y: p.y },
        Point { x: p.x, y: bottom },
        Point { x: left, y: p.y },
    ];
    let _ = walls.visit_matching(
        |bounds| {
            blocks_ortho(bounds, p, rail_pts[Side::Left as usize])
                || blocks_ortho(bounds, p, rail_pts[Side::Right as usize])
                || blocks_ortho(bounds, p, rail_pts[Side::Top as usize])
                || blocks_ortho(bounds, p, rail_pts[Side::Bottom as usize])
        },
        |w, _| {
            if blocks_ortho(w, p, rail_pts[Side::Left as usize]) {
                stop_left = stop_left.max(w.x[1].min(p.x));
            }
            if blocks_ortho(w, p, rail_pts[Side::Right as usize]) {
                stop_right = stop_right.min(w.x[0].max(p.x));
            }
            if blocks_ortho(w, p, rail_pts[Side::Top as usize]) {
                stop_top = stop_top.max(w.y[1].min(p.y));
            }
            if blocks_ortho(w, p, rail_pts[Side::Bottom as usize]) {
                stop_bottom = stop_bottom.min(w.y[0].max(p.y));
            }
            Ok(ControlFlow::Continue(()))
        },
        work,
    )?;
    let mut out = [None; 4];
    if stop_top == f64::NEG_INFINITY {
        out[Side::Top as usize] = Some(PerimeterEscape {
            side: Side::Top,
            bend: None,
            rail: rail_pts[Side::Top as usize],
        });
    }
    if stop_right == f64::INFINITY {
        out[Side::Right as usize] = Some(PerimeterEscape {
            side: Side::Right,
            bend: None,
            rail: rail_pts[Side::Right as usize],
        });
    }
    if stop_bottom == f64::INFINITY {
        out[Side::Bottom as usize] = Some(PerimeterEscape {
            side: Side::Bottom,
            bend: None,
            rail: rail_pts[Side::Bottom as usize],
        });
    }
    if stop_left == f64::NEG_INFINITY {
        out[Side::Left as usize] = Some(PerimeterEscape {
            side: Side::Left,
            bend: None,
            rail: rail_pts[Side::Left as usize],
        });
    }
    if out.iter().any(Option::is_some) {
        return Ok(out);
    }
    // All four direct rays hit an obstacle (e.g. a dense staggered flat layout whose
    // OrthoRouter exceeded `max_ortho_grid_nodes`). Search for a 1-bend escape along the
    // open vertical/horizontal span around `p` into a clear cross-corridor to the perimeter.
    let y_lo = stop_top.max(top);
    let y_hi = stop_bottom.min(bottom);
    let x_lo = stop_left.max(left);
    let x_hi = stop_right.min(right);
    let mut intervals = Vec::<(f64, f64)>::new();
    for (side, target_x) in [(Side::Left, left), (Side::Right, right)] {
        if y_lo > y_hi {
            continue;
        }
        intervals.clear();
        let (rx0, rx1) = (p.x.min(target_x), p.x.max(target_x));
        let _ = walls.visit_matching(
            |w| rx0 < w.x[1] && w.x[0] < rx1 && w.y[0] < y_hi && y_lo < w.y[1],
            |w, work| {
                work.charge(1)?;
                push(&mut intervals, (w.y[0], w.y[1]))?;
                Ok(ControlFlow::Continue(()))
            },
            work,
        )?;
        if let Some(y) = find_clear_coordinate(p.y, y_lo, y_hi, &mut intervals, work)? {
            let bend = Point { x: p.x, y };
            let rail = Point { x: target_x, y };
            if walls.clear_path(&[p, bend, rail], work)? {
                out[side as usize] = Some(PerimeterEscape {
                    side,
                    bend: (bend != p).then_some(bend),
                    rail,
                });
            }
        }
    }
    for (side, target_y) in [(Side::Top, top), (Side::Bottom, bottom)] {
        if x_lo > x_hi {
            continue;
        }
        intervals.clear();
        let (ry0, ry1) = (p.y.min(target_y), p.y.max(target_y));
        let _ = walls.visit_matching(
            |w| ry0 < w.y[1] && w.y[0] < ry1 && w.x[0] < x_hi && x_lo < w.x[1],
            |w, work| {
                work.charge(1)?;
                push(&mut intervals, (w.x[0], w.x[1]))?;
                Ok(ControlFlow::Continue(()))
            },
            work,
        )?;
        if let Some(x) = find_clear_coordinate(p.x, x_lo, x_hi, &mut intervals, work)? {
            let bend = Point { x, y: p.y };
            let rail = Point { x, y: target_y };
            if walls.clear_path(&[p, bend, rail], work)? {
                out[side as usize] = Some(PerimeterEscape {
                    side,
                    bend: (bend != p).then_some(bend),
                    rail,
                });
            }
        }
    }
    Ok(out)
}

fn perimeter_fallback(
    a: Point,
    b: Point,
    outer: Bounds,
    walls: &WallLookup<'_>,
    gap: f64,
    work: &mut Work<'_>,
) -> LayoutResult<Option<Vec<Point>>> {
    let left = finite(if gap > 0.0 {
        outer.x[0] - gap
    } else {
        outer.x[0].next_down()
    })?;
    let right = finite(if gap > 0.0 {
        outer.x[1] + gap
    } else {
        outer.x[1].next_up()
    })?;
    let top = finite(if gap > 0.0 {
        outer.y[0] - gap
    } else {
        outer.y[0].next_down()
    })?;
    let bottom = finite(if gap > 0.0 {
        outer.y[1] + gap
    } else {
        outer.y[1].next_up()
    })?;
    let rails = [top, right, bottom, left];
    let escapes_a = perimeter_escapes(a, rails, walls, work)?;
    if !escapes_a.iter().any(Option::is_some) {
        return Ok(None);
    }
    let escapes_b = perimeter_escapes(b, rails, walls, work)?;
    if !escapes_b.iter().any(Option::is_some) {
        return Ok(None);
    }
    let corner = |s1: Side, s2: Side| -> Point {
        let x = if s1 == Side::Left || s2 == Side::Left {
            left
        } else {
            right
        };
        let y = if s1 == Side::Top || s2 == Side::Top {
            top
        } else {
            bottom
        };
        Point { x, y }
    };
    work.charge(8)?;
    let mut candidate = reserved(8)?;
    let mut best_cost = f64::INFINITY;
    let mut best_path = Vec::<Point>::new();
    let mut consider = |ea: PerimeterEscape,
                        eb: PerimeterEscape,
                        mids: &[Point],
                        work: &mut Work<'_>|
     -> LayoutResult<()> {
        work.visit(1)?;
        candidate.clear();
        emit(&mut candidate, &[a])?;
        if let Some(bend) = ea.bend {
            emit(&mut candidate, &[bend])?;
        }
        emit(&mut candidate, &[ea.rail])?;
        emit(&mut candidate, mids)?;
        emit(&mut candidate, &[eb.rail])?;
        if let Some(bend) = eb.bend {
            emit(&mut candidate, &[bend])?;
        }
        emit(&mut candidate, &[b])?;
        let cost = finite(
            candidate
                .windows(2)
                .map(|s| (s[0].x - s[1].x).abs() + (s[0].y - s[1].y).abs())
                .sum(),
        )?;
        if cost < best_cost && walls.clear_path(&candidate, work)? {
            work.charge(candidate.len())?;
            best_path.clear();
            best_path
                .try_reserve(candidate.len())
                .map_err(|_| LayoutError::AllocationLimit)?;
            best_path.extend_from_slice(&candidate);
            best_cost = cost;
        }
        Ok(())
    };
    for ea in escapes_a.into_iter().flatten() {
        for eb in escapes_b.into_iter().flatten() {
            if ea.side == eb.side {
                consider(ea, eb, &[], work)?;
            } else if ea.side.axis() != eb.side.axis() {
                consider(ea, eb, &[corner(ea.side, eb.side)], work)?;
            } else if ea.side.axis() == Axis::Vertical {
                for rail_side in [Side::Left, Side::Right] {
                    consider(
                        ea,
                        eb,
                        &[corner(ea.side, rail_side), corner(eb.side, rail_side)],
                        work,
                    )?;
                }
            } else {
                for rail_side in [Side::Top, Side::Bottom] {
                    consider(
                        ea,
                        eb,
                        &[corner(ea.side, rail_side), corner(eb.side, rail_side)],
                        work,
                    )?;
                }
            }
        }
    }
    Ok((!best_path.is_empty()).then_some(best_path))
}

pub(super) fn bounds_to_rect(b: Bounds) -> LayoutResult<Option<Rect>> {
    if !b.has_area() {
        return Ok(None);
    }
    let mut width = finite(b.x[1] - b.x[0])?;
    let mut height = finite(b.y[1] - b.y[0])?;
    while b.x[0] + width < b.x[1] {
        width = finite(width.next_up())?;
    }
    while b.y[0] + height < b.y[1] {
        height = finite(height.next_up())?;
    }
    Ok((width > 0.0 && height > 0.0).then_some(Rect {
        x: b.x[0],
        y: b.y[0],
        width,
        height,
    }))
}

fn ortho_router(
    walls: &[Bounds],
    max_ortho_grid_nodes: usize,
    work: &mut Work<'_>,
) -> LayoutResult<OrthoRouter> {
    work.charge(walls.len())?;
    let mut rects = reserved(walls.len())?;
    for &wall in walls {
        work.visit(1)?;
        if let Some(rect) = bounds_to_rect(wall)? {
            rects.push(rect);
        }
    }
    let key = |r: &Rect| {
        (
            norm_bits(r.x),
            norm_bits(r.y),
            norm_bits(r.width),
            norm_bits(r.height),
        )
    };
    work.charge_sort(rects.len())?;
    rects.sort_unstable_by_key(key);
    rects.dedup_by(|x, y| key(x) == key(y));
    OrthoRouter::new(&rects, 0.0, max_ortho_grid_nodes, work)
}

fn route_ortho(
    a: Point,
    b: Point,
    walls: &[Bounds],
    frame: Option<Rect>,
    max_ortho_grid_nodes: usize,
    work: &mut Work<'_>,
) -> LayoutResult<Option<Vec<Point>>> {
    let mut router = ortho_router(walls, max_ortho_grid_nodes, work)?;
    let Some(knots) = router.route(
        OrthoRequest {
            start: route_point(a, Axis::Vertical),
            end: route_point(b, Axis::Vertical),
            start_side: None,
            end_side: None,
            bounds: frame,
        },
        work,
    )?
    else {
        return Ok(None);
    };
    work.charge(knots.len())?;
    let mut out = reserved(knots.len())?;
    out.extend(knots.into_iter().map(point));
    Ok(Some(out))
}

fn local_ortho(
    a: Point,
    b: Point,
    walls: &WallLookup<'_>,
    gap: f64,
    max_ortho_grid_nodes: usize,
    work: &mut Work<'_>,
) -> LayoutResult<Option<Vec<Point>>> {
    if gap <= 0.0 {
        return Ok(None);
    }
    let extent = Bounds::between(a, b);
    let window = Bounds {
        x: [extent.x[0] - gap, extent.x[1] + gap],
        y: [extent.y[0] - gap, extent.y[1] + gap],
    };
    let Some(frame) = window
        .finite()
        .then(|| bounds_to_rect(window))
        .transpose()?
        .flatten()
    else {
        return Ok(None);
    };
    let cap = walls.raw().len() / 2;
    let mut local = Vec::new();
    let exceeded = walls
        .visit_matching(
            |bounds| bounds.overlaps(window),
            |wall, work| {
                if local.len() == cap {
                    return Ok(ControlFlow::Break(()));
                }
                work.charge(1)?;
                push(&mut local, wall)?;
                Ok(ControlFlow::Continue(()))
            },
            work,
        )?
        .is_break();
    if exceeded {
        return Ok(None);
    }
    let Some(candidate) = route_ortho(a, b, &local, Some(frame), max_ortho_grid_nodes, work)?
    else {
        return Ok(None);
    };
    let margin = [
        extent.x[0] - window.x[0],
        window.x[1] - extent.x[1],
        extent.y[0] - window.y[0],
        window.y[1] - extent.y[1],
    ]
    .into_iter()
    .map(f64::next_down)
    .fold(gap, f64::min);
    let direct = ((extent.x[1] - extent.x[0]).next_down()
        + (extent.y[1] - extent.y[0]).next_down())
    .next_down();
    let exit_length = (direct + 2.0 * margin).next_down();
    let mut length = 0.0;
    for [from, to] in candidate.array_windows() {
        work.visit(1)?;
        let leg = (to.x - from.x).abs().max((to.y - from.y).abs());
        length = (length + leg.next_up()).next_up();
    }
    Ok((length < exit_length).then_some(candidate))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn redraw(
    edge: &mut EdgeGeometry,
    ports: [Port; 2],
    spec: &EdgeSpec,
    via: &[Point],
    gap: f64,
    walls: &RouteWalls,
    max_ortho_grid_nodes: usize,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    let [source, target] = PortRunway::for_edge(spec);
    let start = source.stub(ports[0], gap, walls, work)?;
    let end = target.stub(ports[1], gap, walls, work)?;
    let path = corridor_path(start, end, via, walls, gap, max_ortho_grid_nodes, work)?;
    write_route(edge, ports, &path, work)
}

pub(super) fn write_route(
    edge: &mut EdgeGeometry,
    [a, b]: [Port; 2],
    path: &[Point],
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    let mut simple = Vec::new();
    simplify_knots(path.iter().copied(), &mut simple, work)?;
    let count = simple
        .len()
        .checked_add(2)
        .ok_or(WorkError::ArithmeticOverflow)?;
    work.charge(count)?;
    let mut points = reserved(count)?;
    points.push(route_point(a.at, a.side.axis()));
    let mut prev = a.at;
    for (i, p) in simple.into_iter().enumerate() {
        work.visit(1)?;
        let axis = if i == 0 {
            a.side.axis()
        } else if prev.y == p.y {
            Axis::Horizontal
        } else {
            Axis::Vertical
        };
        points.push(route_point(p, axis));
        prev = p;
    }
    points.push(route_point(b.at, b.side.axis()));
    edge.points = points;
    edge.corridor_clearance = 0.0;
    edge.ports = (a.side, b.side);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{NoopWorkControl, WorkControl};

    fn rect(x: f64, y: f64, width: f64, height: f64) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    fn p(x: f64, y: f64) -> Point {
        Point { x, y }
    }

    fn route(points: &[Point]) -> EdgeGeometry {
        EdgeGeometry {
            points: points
                .iter()
                .enumerate()
                .map(|(index, at)| {
                    let axis = if index > 0 && points[index - 1].x == at.x {
                        Axis::Vertical
                    } else {
                        Axis::Horizontal
                    };
                    route_point(*at, axis)
                })
                .collect(),
            ports: (Side::Right, Side::Left),
            label_center: None,
            start_label_center: None,
            end_label_center: None,
            corridor_clearance: 0.0,
            shared_bus: false,
            reversed_for_ranking: false,
        }
    }

    #[test]
    fn boundary_corridor_reserves_clearance_beyond_measured_parallel_ink() {
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let track = |y| route(&[p(0.0, y), p(100.0, y)]);
        let mut obstacles = Obstacles::new();
        obstacles
            .add_stroke(0, &track(0.0), 50.0, &mut work)
            .unwrap();
        assert!(
            obstacles
                .parallel_stroke_conflict(1, &track(63.0), 25.0, 14.0, &mut work)
                .unwrap()
        );
        assert!(
            !obstacles
                .parallel_stroke_conflict(1, &track(64.0), 25.0, 14.0, &mut work)
                .unwrap()
        );
        let mut blocked = Vec::new();
        obstacles
            .block_parallel_contacts(
                1,
                (p(0.0, 63.0), Side::Right),
                MarkerMetrics {
                    length: 10.0,
                    width: 10.0,
                },
                (50.0, 14.0),
                &mut blocked,
                &mut work,
            )
            .unwrap();
        assert_eq!(blocked, [(-64.0, 64.0)]);
    }

    #[test]
    fn corridor_label_and_marker_queries_use_stroke_envelopes() {
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let mut obstacles = Obstacles::new();
        obstacles
            .add_stroke(0, &route(&[p(0.0, 0.0), p(100.0, 0.0)]), 50.0, &mut work)
            .unwrap();
        let ink = Bounds::of(rect(40.0, 8.0, 20.0, 4.0));
        assert!(!obstacles.fits(ink, Some(1), &mut work).unwrap());
        assert!(obstacles.fits(ink, Some(0), &mut work).unwrap());
        assert!(
            !obstacles
                .clear_lane_marker(1, Side::Right, ink, false, &mut work)
                .unwrap()
        );
        assert!(
            obstacles
                .clear_lane_marker(0, Side::Right, ink, false, &mut work)
                .unwrap()
        );
        let outside = Bounds::of(rect(40.0, 25.0, 20.0, 4.0));
        assert!(obstacles.fits(outside, Some(1), &mut work).unwrap());
    }

    fn measured_spec() -> EdgeSpec {
        let mut spec = EdgeSpec::new(crate::NodeId(0).into(), crate::NodeId(1).into());
        spec.start_marker = MarkerMetrics {
            length: 10.0,
            width: 8.0,
        };
        spec.end_marker = MarkerMetrics {
            length: 6.0,
            width: 8.0,
        };
        spec.set_marker_runways([80.0, 64.0]);
        spec
    }

    #[test]
    fn corridor_redraw_keeps_both_measured_marker_runways() {
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let options = crate::Options::default();
        let ports = [
            Port {
                at: p(0.0, 0.0),
                side: Side::Right,
            },
            Port {
                at: p(240.0, 60.0),
                side: Side::Left,
            },
        ];
        let mut edge = route(&[]);
        redraw(
            &mut edge,
            ports,
            &measured_spec(),
            &[],
            options.spacing.edge,
            &RouteWalls(Vec::new()),
            options.caps.max_ortho_grid_nodes,
            &mut work,
        )
        .unwrap();
        assert_eq!(point(edge.points[1]), p(94.0, 0.0));
        assert_eq!(point(edge.points[edge.points.len() - 2]), p(162.0, 60.0));
    }

    #[test]
    fn strict_boundary_parallel_reroute_keeps_both_measured_marker_runways() {
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let options = crate::Options {
            strict_lane_routing: true,
            ..Default::default()
        };
        let mut spec = measured_spec();
        spec.shaft_width = 3.0;
        let ports = [
            Port {
                at: p(0.0, 200.0),
                side: Side::Right,
            },
            Port {
                at: p(300.0, 200.0),
                side: Side::Left,
            },
        ];
        let mut edge = route(&[
            ports[0].at,
            p(50.0, 200.0),
            p(50.0, 240.0),
            p(250.0, 240.0),
            p(250.0, 200.0),
            ports[1].at,
        ]);
        let mut obstacles = Obstacles::new();
        obstacles
            .add_stroke(
                0,
                &route(&[p(100.0, 240.0), p(200.0, 240.0)]),
                3.0,
                &mut work,
            )
            .unwrap();
        assert!(
            obstacles
                .separate_boundary_strokes(
                    (1, &mut edge),
                    ports,
                    &spec,
                    &options,
                    &RouteWalls(Vec::new()),
                    &mut work,
                )
                .unwrap()
        );
        assert_eq!(point(edge.points[1]), p(94.0, 200.0));
        assert_eq!(point(edge.points[edge.points.len() - 2]), p(222.0, 200.0));
    }

    #[test]
    fn find_clear_coordinate_picks_interior_midpoint_instead_of_clamping_flush_onto_obstacle_face()
    {
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);

        // Blocking obstacle covers `coord = 132.0`, leaving open corridors [84, 120] and [144, 180].
        // Must pick interior midpoint 102.0 (or 162.0), never 120.0 flush on the obstacle face.
        let mut intervals = vec![(120.0, 144.0)];
        let y = find_clear_coordinate(132.0, 84.0, 180.0, &mut intervals, &mut work)
            .unwrap()
            .unwrap();
        assert!(
            (84.0 < y && y < 120.0) || (144.0 < y && y < 180.0),
            "coordinate {y} must sit strictly inside an open gap, not flush on an obstacle face"
        );
        assert_eq!(y, 102.0);

        // Zero-width boundary seam at `lo = 100.0` (closer to `coord = 105.0`) must yield to
        // a genuine open corridor `[120.0, 180.0]` at its interior midpoint `150.0`.
        let mut seam_and_gap = vec![(100.0, 120.0)];
        let y = find_clear_coordinate(105.0, 100.0, 180.0, &mut seam_and_gap, &mut work)
            .unwrap()
            .unwrap();
        assert_eq!(y, 150.0);

        // When `coord` is already strictly inside an open gap, keep `coord`.
        let mut open = vec![(144.0, 160.0)];
        let y = find_clear_coordinate(132.0, 100.0, 180.0, &mut open, &mut work)
            .unwrap()
            .unwrap();
        assert_eq!(y, 132.0);

        // Only when no positive-width corridor exists should a touching seam be selected.
        let mut touching = vec![(100.0, 140.0), (140.0, 180.0)];
        let y = find_clear_coordinate(132.0, 100.0, 180.0, &mut touching, &mut work)
            .unwrap()
            .unwrap();
        assert_eq!(y, 140.0);
    }

    #[test]
    fn staggered_perimeter_escape_uses_interior_corridor_away_from_obstacle_faces() {
        let mut staggered = Vec::new();
        for row in 0..6 {
            let shift = if row % 2 == 0 { 0.0 } else { 15.0 };
            for col in 0..8 {
                staggered.push(rect(
                    shift + col as f64 * 40.0,
                    row as f64 * 60.0,
                    28.0,
                    24.0,
                ));
            }
        }
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let bounds: Vec<_> = staggered.iter().map(|&r| rect_bounds(r).unwrap()).collect();
        let mut lookup = WallLookup::new(&bounds);
        lookup.ensure_bvh(&mut work).unwrap();
        let a = p(148.0, 132.0);
        let b = p(228.0, 252.0);
        let outer = lookup.union_with(Bounds::between(a, b), &mut work).unwrap();
        let path = perimeter_fallback(a, b, outer, &lookup, 4.0, &mut work)
            .unwrap()
            .expect("staggered grid must have a 1-bend perimeter escape");
        assert!(path.len() >= 4, "expected 1-bend escape path: {path:?}");
        // The first bend from `a` escapes into an open horizontal corridor strictly between rows
        // (y in (84, 120) or (144, 180)), never skimming flush on y=120 or y=144.
        let bend = path[1];
        assert_eq!(bend.x, a.x);
        assert!(
            (84.0 < bend.y && bend.y < 120.0) || (144.0 < bend.y && bend.y < 180.0),
            "escape bend {bend:?} sat flush on an obstacle face instead of corridor interior"
        );
    }

    #[test]
    fn obstacle_bvh_index_matches_linear_semantics_across_multiple_merges() {
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let mut obstacles = Obstacles::new();
        let mut raw = Vec::new();
        for i in 0..100 {
            let x = (i % 10) as f64 * 30.0;
            let y = (i / 10) as f64 * 30.0;
            let b = rect_bounds(rect(x, y, 14.0, 12.0)).unwrap();
            obstacles.add(Owner::Node, b, &mut work).unwrap();
            raw.push(b);
        }
        let inside = centered_bounds(
            p(35.0, 35.0),
            Size {
                width: 8.0,
                height: 8.0,
            },
        )
        .unwrap();
        assert!(!obstacles.fits(inside, None, &mut work).unwrap());
        let clear = centered_bounds(
            p(22.0, 22.0),
            Size {
                width: 8.0,
                height: 8.0,
            },
        )
        .unwrap();
        assert!(obstacles.fits(clear, None, &mut work).unwrap());
        let (slid, dist) = obstacles
            .slide(
                p(35.0, 35.0),
                Size {
                    width: 8.0,
                    height: 8.0,
                },
                Side::Right,
                None,
                |_| true,
                &mut work,
            )
            .unwrap()
            .unwrap();
        assert!(dist > 0.0);
        assert!(
            obstacles
                .fits(
                    centered_bounds(
                        slid,
                        Size {
                            width: 8.0,
                            height: 8.0
                        }
                    )
                    .unwrap(),
                    None,
                    &mut work,
                )
                .unwrap()
        );
        let ext = obstacles
            .exterior(
                p(100.0, 100.0),
                Size {
                    width: 20.0,
                    height: 10.0,
                },
                8.0,
                &mut work,
            )
            .unwrap();
        assert!(ext.x < -18.0);
    }

    #[test]
    fn perimeter_fallback_respects_tight_work_budget() {
        struct Budget(u64);
        impl WorkControl for Budget {
            fn check(&mut self) -> Result<(), WorkError> {
                Ok(())
            }
            fn charge(&mut self, units: u64) -> Result<(), WorkError> {
                self.0 = self.0.checked_sub(units).ok_or(WorkError::Interrupted)?;
                Ok(())
            }
        }
        let walls = RouteWalls(vec![
            rect_bounds(rect(-3.0, -1.0, 2.0, 2.0)).unwrap(),
            rect_bounds(rect(1.0, -1.0, 2.0, 2.0)).unwrap(),
            rect_bounds(rect(-1.0, 1.0, 2.0, 2.0)).unwrap(),
        ]);
        let mut budget = Budget(4);
        let mut work = Work::new(&mut budget);
        let lookup = WallLookup::new(&walls.0);
        let outer = Bounds {
            x: [-3.0, 10.0],
            y: [-3.0, 3.0],
        };
        let res = perimeter_fallback(p(0.0, 0.0), p(8.0, 0.0), outer, &lookup, 2.0, &mut work);
        assert_eq!(res, Err(LayoutError::Work(WorkError::Interrupted)));
    }

    #[test]
    fn wall_lookup_builds_bvh_lazily_only_when_direct_and_l_turn_fail() {
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let walls: Vec<Bounds> = (0..128)
            .map(|i| rect_bounds(rect(i as f64 * 20.0, 100.0, 12.0, 12.0)).unwrap())
            .collect();

        // Clean direct/1-bend segment far above all 128 walls skips BVH construction completely.
        let mut clean = WallLookup::new(&walls);
        let mut path = Vec::new();
        corridor_connect_with(
            &mut path,
            p(0.0, 0.0),
            p(400.0, 40.0),
            &mut clean,
            4.0,
            10_000,
            &mut work,
        )
        .unwrap();
        assert!(
            clean.bvh.is_none(),
            "clean L-turn should not eagerly build WallLookup BVH"
        );
        assert_eq!(path.len(), 3);

        // Blocked route crossing the wall row triggers lazy BVH build and detours cleanly.
        let mut blocked = WallLookup::new(&walls);
        let mut detour = Vec::new();
        corridor_connect_with(
            &mut detour,
            p(4.0, 50.0),
            p(4.0, 150.0),
            &mut blocked,
            4.0,
            10_000,
            &mut work,
        )
        .unwrap();
        assert!(
            blocked.bvh.is_some(),
            "blocked multi-query corridor should lazily materialize WallLookup BVH"
        );
        assert!(detour.len() >= 4);
    }

    #[test]
    fn obstacle_index_bitmask_tracks_only_occupied_levels() {
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let mut index = ObstacleIndex::new();
        // 128 items = 4 * OBSTACLE_BATCH(32) -> only level 2 (bit 2) should be occupied.
        for i in 0..128 {
            let b = rect_bounds(rect(i as f64 * 20.0, 0.0, 10.0, 10.0)).unwrap();
            index.insert((Owner::Node, b), &mut work).unwrap();
        }
        assert_eq!(index.occupied, 0b100);
        assert!(index.levels[0].is_none());
        assert!(index.levels[1].is_none());
        assert!(index.levels[2].is_some());

        let mut seen = 0usize;
        index
            .visit_all(
                |_, _, _| {
                    seen += 1;
                    Ok(())
                },
                &mut work,
            )
            .unwrap();
        assert_eq!(seen, 128);
    }
}
