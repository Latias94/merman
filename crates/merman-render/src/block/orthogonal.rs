//! Route edges over the grid's placed shapes in drawing coordinates.

use super::edge_geometry::BlockOrthogonalRoute;
use super::{
    BlockRectangleKind, BlockShapeBoundary, BlockShapeGeometry, BlockTypographyThemePlan,
    block_label_is_effectively_empty, decode_block_label_html, resolve_block_node_sources,
};
use crate::Result;
use crate::layout_work::OperationLayoutWorkControl;
use crate::model::{BlockDiagramLayout, LayoutLabel, LayoutPoint};
use crate::resources::OperationWorkMeter;
use kurbo::{Line, PathSeg, Point, Rect, Vec2};
use merman_layout_shoal::geom::{Bounds, BoundsIndex, Bvh, BvhEntry};
use merman_layout_shoal::{
    Axis, OrthogonalSpan, Rect as Obstacle, RoutePoint, Side, Spacing,
    route_grid_spans_with_blockers,
};
use merman_model::families::block::{BlockDiagramRenderModel, BlockEdge, BlockEdgeThickness};
use merman_render_core::graph_layout::{Endpoint, Marker};
use merman_render_core::number_format::{canonical_number, canonicalize_number};
use merman_render_core::route_paint::{
    self, Clearance, CurveTerminals, EdgeClearance, ObstacleOwner, RoutePaintError, RouteStyle,
    TerminalContact,
};
#[cfg(test)]
use merman_render_core::svg_edge_parity::markers::BaseEdgeMarkerKind;
use merman_render_structured::block::{
    BlockEdgeMarkerGeometry, BlockEdgeMarkerTheme, BlockLoopFootprint, BlockLoopPorts,
    SHOAL_CAPTION_OUTSET, block_render_marked_edge_points,
};
use merman_theme_contract::v2::EdgeStyle;
use std::{
    collections::{HashMap, HashSet},
    ops::ControlFlow,
    sync::Arc,
};

mod captions;
mod containment;
mod facing;
mod fallback;
mod loops;
mod separation;

#[cfg(test)]
mod tests;

const CORNER_RADIUS: f64 = 10.0;
const SIDES: [Side; 4] = [Side::Top, Side::Right, Side::Bottom, Side::Left];

#[derive(Clone, Copy)]
struct EdgePlacement {
    occurrence: usize,
    index: usize,
    bodies: [u32; 2],
    enclosing_slot: Option<usize>,
    shared_enclosure: Option<u32>,
    exterior_composites: [Option<u32>; 2],
    marker_theme: BlockEdgeMarkerTheme,
    stroke_width: f64,
}

fn edge_stroke_width(edge: &BlockEdge, typography: &BlockTypographyThemePlan) -> f64 {
    let width = match typography.native() {
        Some(style) => canonicalize_number(match edge.thickness {
            BlockEdgeThickness::Normal => style.form.connector_width,
            BlockEdgeThickness::Thick => style.form.connector_width * 2.0,
        }),
        None if edge.thickness == BlockEdgeThickness::Thick => 3.5,
        None => typography
            .css_binding()
            .edge_stroke_width_px
            .map(f64::abs)
            .unwrap_or(1.0),
    };
    if width.is_finite() {
        width.max(0.0)
    } else {
        0.0
    }
}

impl EdgePlacement {
    fn is_loop(self) -> bool {
        self.bodies[0] == self.bodies[1]
    }

    fn enclosure(self) -> Option<u32> {
        self.enclosing_slot.map(|slot| self.bodies[slot])
    }

    fn markers(self, edge: &BlockEdge) -> [Option<BlockEdgeMarkerGeometry>; 2] {
        [true, false].map(|start| BlockEdgeMarkerGeometry::for_edge(edge, start, self.marker_theme))
    }

    fn exterior_walls(self, bounds: &[Rect]) -> [Option<Wall>; 2] {
        self.exterior_composites.map(|body| {
            body.map(|body| Wall {
                rect: bounds[body as usize],
                owner: ObstacleOwner::Node(body),
            })
        })
    }
}

#[cfg(test)]
fn edge_marker_geometry(edge: &BlockEdge, start: bool) -> Option<BlockEdgeMarkerGeometry> {
    BlockEdgeMarkerGeometry::for_edge(edge, start, BlockEdgeMarkerTheme::CLASSIC)
}

fn marker_bounds(marker: BlockEdgeMarkerGeometry, reference: Point, outward: Vec2) -> Rect {
    // The routing extents are already the exact AABB along a coordinate axis.
    if outward.x != 0.0
        && outward.y != 0.0
        && let Some(bounds) = marker
            .canonical()
            .and_then(|spec| spec.bounds([reference.x, reference.y], [-outward.x, -outward.y]))
    {
        return Rect::new(bounds.min_x, bounds.min_y, bounds.max_x, bounds.max_y);
    }
    let across = Vec2::new(-outward.y, outward.x) * (marker.routing.width / 2.0);
    let front = reference - outward * marker.front;
    let back = reference + outward * marker.routing.depth;
    Rect::from_points(front - across, front + across)
        .union(Rect::from_points(back - across, back + across))
}

#[derive(Clone, Copy)]
struct Wall {
    rect: Rect,
    owner: ObstacleOwner,
}

impl Wall {
    fn marker(rect: Rect, edge: usize, body: u32, contact: RoutePoint) -> Self {
        Self {
            rect,
            owner: ObstacleOwner::Marker(edge, TerminalContact::new(Endpoint::Node(body), contact)),
        }
    }

    fn label(label: &LayoutLabel, edge: usize) -> Self {
        Self {
            rect: label_box(label),
            owner: ObstacleOwner::EdgeLabel(edge),
        }
    }

    fn outset(self, distance: f64) -> Self {
        Self {
            rect: self.rect.inflate(distance, distance),
            ..self
        }
    }

    #[cfg(test)]
    fn obstacle(self, node_outset: f64) -> Obstacle {
        let rect = if matches!(self.owner, ObstacleOwner::Node(_)) {
            self.rect.inflate(node_outset, node_outset)
        } else {
            self.rect
        };
        Obstacle {
            x: rect.x0,
            y: rect.y0,
            width: rect.width(),
            height: rect.height(),
        }
    }

    fn text_behind(self, node: u32, terminal: &Terminal) -> bool {
        if self.owner != ObstacleOwner::GroupTitle(node) {
            return false;
        }
        let contact = knot_point(terminal.contact);
        match terminal.direction() {
            Side::Top => self.rect.y0 >= contact.y,
            Side::Right => self.rect.x1 <= contact.x,
            Side::Bottom => self.rect.y1 <= contact.y,
            Side::Left => self.rect.x0 >= contact.x,
        }
    }
}

#[derive(Clone, Copy)]
struct WallSearch<'a> {
    walls: &'a [Wall],
    indexed: Option<&'a Bvh<Wall>>,
    exterior: [Option<Wall>; 2],
}

impl<'a> WallSearch<'a> {
    fn scan(walls: &'a [Wall]) -> Self {
        Self {
            walls,
            indexed: None,
            exterior: [None; 2],
        }
    }

    fn build(walls: &[Wall], work: &mut OperationLayoutWorkControl) -> Result<Bvh<Wall>> {
        work.charge_adapter(walls.len())?;
        let copy = work.try_copy_slice(walls)?;
        Bvh::build_controlled(copy, |wall| rect_bounds(wall.rect), work)
            .map_err(|error| work.map_shoal_error(error))
    }

    fn with_index(walls: &'a [Wall], index: &'a Bvh<Wall>) -> Self {
        // The tree indexes the unchanged prefix. Terminal selection can append fallback
        // footprints between requests without rebuilding the shared obstacles.
        Self {
            walls,
            indexed: Some(index),
            exterior: [None; 2],
        }
    }

    fn with_exterior(mut self, placement: EdgePlacement, bounds: &[Rect]) -> Self {
        self.exterior = placement.exterior_walls(bounds);
        self
    }

    fn clear(
        self,
        region: Rect,
        outset: f64,
        mut blocks: impl FnMut(&Wall) -> bool,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<bool> {
        let prefix = if let Some(index) = self.indexed {
            let hit = index.visit(|entry| -> Result<_> {
                work.charge_adapter(1)?;
                Ok(match entry {
                    BvhEntry::Node(Bounds {
                        x: [x0, x1],
                        y: [y0, y1],
                    }) => {
                        let halo = Rect::new(x0, y0, x1, y1).inflate(outset, outset);
                        ControlFlow::Continue(intersects(region, halo))
                    }
                    BvhEntry::Item(wall) if blocks(wall) => ControlFlow::Break(()),
                    BvhEntry::Item(_) => ControlFlow::Continue(true),
                })
            })?;
            if hit.is_break() {
                return Ok(false);
            }
            index.into_iter().len()
        } else {
            0
        };
        for wall in self.walls[prefix..]
            .iter()
            .chain(self.exterior.iter().flatten())
        {
            work.charge_adapter(1)?;
            if blocks(wall) {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

struct Terminal {
    contact: RoutePoint,
    side: Side,
    anchor: RoutePoint,
    reference: Point,
    marker: Option<BlockEdgeMarkerGeometry>,
    inward: bool,
}

type Anchor = (RoutePoint, Side);

impl Terminal {
    fn new(
        shape: &BlockShapeGeometry,
        bounds: Rect,
        side: Side,
        marker: Option<BlockEdgeMarkerGeometry>,
        margin: f64,
        across: Option<f64>,
        inward: bool,
    ) -> Option<Self> {
        if !bounds.is_finite() {
            return None;
        }
        let center = Point::new(shape.allocated.x, shape.allocated.y);
        let across = across.unwrap_or_else(|| across_coordinate(center, side));
        let contact = to_point(&shape.face_contact(side, across)?);
        let normal = normal(side);
        if inward {
            let BlockShapeBoundary::Rectangle {
                kind: BlockRectangleKind::Composite,
                radius,
                ..
            } = shape.boundary
            else {
                return None;
            };
            let [lo, hi] = face_span(bounds, side);
            let inset = radius + marker.map_or(0.0, |mark| mark.routing.width / 2.0) + margin;
            if !((lo + inset)..=(hi - inset)).contains(&across) {
                return None;
            }
        } else if let Some(marker) = marker {
            let [lo, hi] = face_span(bounds, side);
            let inset = marker.routing.width / 2.0 + margin;
            let face = match side {
                Side::Top | Side::Left => bounds.origin(),
                Side::Bottom | Side::Right => Point::new(bounds.x1, bounds.y1),
            };
            // A marker can overhang the end of a flat face without entering its own outline.
            if !((lo + inset)..=(hi - inset)).contains(&across)
                && (contact - face).dot(normal) < 0.0
            {
                return None;
            }
        }
        let marker_metrics = marker.map(|marker| marker.routing).unwrap_or_default();
        let reference = contact
            + normal
                * if inward {
                    -marker_metrics.trim
                } else {
                    marker_metrics.trim
                };
        let anchor = Self::on_runway(contact, bounds, side, margin, runway(marker), inward);
        if !contact.is_finite() || !anchor.is_finite() || contact == center || contact == anchor {
            return None;
        }
        Some(Self {
            contact: RoutePoint::new(contact.x, contact.y, side.axis()),
            side,
            anchor: RoutePoint::new(anchor.x, anchor.y, side.axis()),
            reference,
            marker,
            inward,
        })
    }

    fn on_runway(
        contact: Point,
        bounds: Rect,
        side: Side,
        margin: f64,
        depth: f64,
        inward: bool,
    ) -> Point {
        // The router reconstructs high bounds from origin and extent. Start every
        // terminal at the same normal coordinate regardless of contour setback.
        let face = match side {
            Side::Top => -bounds.y0,
            Side::Right => bounds.x0 + bounds.width(),
            Side::Bottom => bounds.y0 + bounds.height(),
            Side::Left => -bounds.x0,
        };
        let plane = if inward {
            (face - (depth + margin)).next_down()
        } else {
            (face + (depth + margin)).next_up()
        };
        match side {
            Side::Top => Point::new(contact.x, -plane),
            Side::Right => Point::new(plane, contact.y),
            Side::Bottom => Point::new(contact.x, plane),
            Side::Left => Point::new(-plane, contact.y),
        }
    }

    fn align_runway(&mut self, bounds: Rect, margin: f64, depth: f64) {
        let point = Self::on_runway(
            knot_point(self.contact),
            bounds,
            self.side,
            margin,
            depth,
            self.inward,
        );
        self.anchor = RoutePoint::new(point.x, point.y, self.side.axis());
    }

    fn marker_bounds(&self) -> Option<Rect> {
        self.marker
            .map(|marker| marker_bounds(marker, self.reference, normal(self.direction())))
    }

    fn lead_bounds(&self) -> Rect {
        Rect::from_points(knot_point(self.contact), knot_point(self.anchor))
    }

    fn anchor(&self) -> Anchor {
        (self.anchor, self.direction())
    }

    fn direction(&self) -> Side {
        if self.inward {
            opposite(self.side)
        } else {
            self.side
        }
    }

    fn port_band(&self, margin: f64, stroke_width: f64) -> Bounds {
        let across = across_coordinate(knot_point(self.contact), self.side);
        let half_pitch = minimum_pitch(margin).max(separation::pair_min_clearance(
            stroke_width,
            stroke_width,
            margin,
        )) / 2.0;
        Bounds {
            x: [across - half_pitch, across + half_pitch],
            y: [0.0, 1.0],
        }
    }

    fn clear(
        &self,
        walls: WallSearch<'_>,
        node: u32,
        margin: f64,
        lead_pitch: f64,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<bool> {
        let lead = self.lead_bounds();
        let marker = self.marker_bounds();
        walls.clear(
            marker.map_or(lead, |marker| lead.union(marker)),
            margin.max(lead_pitch),
            |wall| {
                // Inflation alone can cover a zero-padding port. The entire measured text
                // box must lie behind the actual outline contact to clear that owner's lead.
                if wall.owner == ObstacleOwner::Node(node) || wall.text_behind(node, self) {
                    return false;
                }
                let blocked = wall.rect.inflate(margin, margin);
                let close_parallel = matches!(wall.owner, ObstacleOwner::EdgeLabel(_))
                    && match self.side.axis() {
                        Axis::Horizontal if wall.rect.height() == 0.0 => {
                            intersects(lead, wall.rect.inflate(0.0, lead_pitch))
                        }
                        Axis::Vertical if wall.rect.width() == 0.0 => {
                            intersects(lead, wall.rect.inflate(lead_pitch, 0.0))
                        }
                        _ => false,
                    };
                close_parallel
                    || intersects(lead, blocked)
                    || marker.is_some_and(|marker| intersects(marker, blocked))
            },
            work,
        )
    }
}

/// Keep an existing label attached to its edge with a straight bridge beneath it.
/// The approach and departure are distinct spans guarded by the full label box.
#[derive(Clone, Copy)]
struct LabelPass([Anchor; 2]);

impl LabelPass {
    fn candidates(label: &LayoutLabel, [a, b]: [Point; 2], margin: f64) -> [Self; 2] {
        let rect = label_box(label);
        let pair = |a, b| -> Self {
            Self([a, b].map(|(x, y, side): (_, _, Side)| {
                (RoutePoint::gap_boundary(x, y, side.axis()), side)
            }))
        };
        let horizontal = pair(
            ((rect.x0 - margin).next_down(), label.y, Side::Left),
            (
                (rect.x0 + rect.width() + margin).next_up(),
                label.y,
                Side::Right,
            ),
        );
        let vertical = pair(
            (label.x, (rect.y0 - margin).next_down(), Side::Top),
            (
                label.x,
                (rect.y0 + rect.height() + margin).next_up(),
                Side::Bottom,
            ),
        );
        let orient = |mut pass: Self, forward: bool| {
            if !forward {
                pass.0.reverse();
            }
            pass
        };
        [orient(horizontal, a.x <= b.x), orient(vertical, a.y <= b.y)]
    }

    fn clear(
        self,
        walls: WallSearch<'_>,
        edge: usize,
        margin: f64,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<bool> {
        let bridge = self.bridge();
        if !bridge.is_finite() {
            return Ok(false);
        }
        walls.clear(
            bridge,
            margin,
            |wall| {
                wall.owner != ObstacleOwner::EdgeLabel(edge)
                    && intersects(bridge, wall.rect.inflate(margin, margin))
            },
            work,
        )
    }

    fn bridge(self) -> Rect {
        Rect::from_points(knot_point(self.0[0].0), knot_point(self.0[1].0))
    }
}

struct Request {
    placement: EdgePlacement,
    ends: [Terminal; 2],
    label: Option<LabelPass>,
}

impl Request {
    fn short_straight(
        placement: EdgePlacement,
        mut ends: [Terminal; 2],
        bounds: [Rect; 2],
        walls: &[Wall],
        reserved: &Reservations,
        margin: f64,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<Option<Self>> {
        let [a, b] = ends.each_ref().map(|end| knot_point(end.contact));
        let direction = normal(ends[0].direction());
        let length = (b - a).dot(direction);
        let occupied = BlockEdgeMarkerGeometry::straight_gap(
            ends.each_ref()
                .map(|end| end.marker.map(|marker| marker.routing).unwrap_or_default()),
        );
        // Face computations round independently. Compare at the scale of the endpoints
        // so a nominal 8 px gap can admit 8 px of ink without accepting a real overlap.
        let magnitude = |point: Point| point.to_vec2().dot(direction).abs();
        let tolerance = 4.0 * f64::EPSILON * magnitude(a).max(magnitude(b)).max(1.0);
        if length <= 0.0
            || length + tolerance < occupied
            || (ends[1].reference - ends[0].reference).dot(direction) <= 0.0
        {
            return Ok(None);
        }
        // A straight gap needs space for the marker ink without the leads used to turn.
        for end in &mut ends {
            end.anchor = end.contact;
        }
        let shaft = Rect::from_points(a, b);
        let ink = ends.each_ref().map(Terminal::marker_bounds);
        if let Some(outer) = placement.enclosing_slot {
            let inside = bounds[outer].inflate(tolerance, tolerance);
            if ink
                .into_iter()
                .flatten()
                .any(|rect| !containment::encloses(inside, rect))
                || ink[outer].is_some_and(|rect| marker_enters(rect, bounds[1 - outer], tolerance))
            {
                return Ok(None);
            }
        } else if ink
            .into_iter()
            .zip(bounds.into_iter().rev())
            .any(|(marker, peer)| marker.is_some_and(|rect| marker_enters(rect, peer, tolerance)))
        {
            return Ok(None);
        }
        let [from, to] = placement.bodies;
        work.charge_adapter(walls.len())?;
        if walls.iter().any(|wall| {
            if matches!(wall.owner, ObstacleOwner::Node(node) if node == from || node == to)
                || wall.text_behind(from, &ends[0])
                || wall.text_behind(to, &ends[1])
            {
                return false;
            }
            let obstacle = wall.rect.inflate(margin, margin);
            intersects(shaft, obstacle)
                || ink.iter().flatten().any(|&rect| intersects(rect, obstacle))
        }) || !reserved.clear_box(shaft.inflate(margin, margin), work)?
            || !reserved.clear(&ends[0], from, margin, placement.stroke_width, work)?
            || !reserved.clear(&ends[1], to, margin, placement.stroke_width, work)?
        {
            return Ok(None);
        }
        Ok(Some(Self {
            placement,
            ends,
            label: None,
        }))
    }

    fn score(&self) -> f64 {
        score(&self.ends[0], &self.ends[1], self.label)
    }

    fn marker_walls(&self) -> [Option<Wall>; 2] {
        std::array::from_fn(|slot| {
            let end = &self.ends[slot];
            let rect = end.marker_bounds()?;
            Some(Wall::marker(
                rect,
                self.placement.occurrence,
                self.placement.bodies[slot],
                end.contact,
            ))
        })
    }

    fn clear(
        &self,
        walls: WallSearch<'_>,
        reserved: &Reservations,
        margin: f64,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<bool> {
        let [a, b] = &self.ends;
        let [from, to] = self.placement.bodies;
        let pitch = parallel_spacing(margin);
        if !clear_pair(a, b, margin)
            || !a.clear(walls, from, margin, pitch, work)?
            || !b.clear(walls, to, margin, pitch, work)?
            || !reserved.clear(a, from, margin, self.placement.stroke_width, work)?
            || !reserved.clear(b, to, margin, self.placement.stroke_width, work)?
        {
            return Ok(false);
        }
        self.label.map_or(Ok(true), |label| {
            let bridge = label.bridge().inflate(margin, margin);
            Ok(label.clear(walls, self.placement.occurrence, margin, work)?
                && label_clears_markers(bridge, a, b)
                && reserved.clear_box(bridge, work)?)
        })
    }

    fn spans(&self) -> impl Iterator<Item = OrthogonalSpan> {
        let [a, b] = &self.ends;
        let end = b.anchor();
        let (first_end, second) =
            self.label
                .map_or((end, None), |LabelPass([entry, departure])| {
                    (
                        entry,
                        Some(OrthogonalSpan {
                            start: departure,
                            end,
                        }),
                    )
                });
        std::iter::once(OrthogonalSpan {
            start: a.anchor(),
            end: first_end,
        })
        .chain(second)
    }

    fn solve(
        self,
        inner: [&[RoutePoint]; 2],
        work: &OperationLayoutWorkControl,
    ) -> Result<SolvedRequest> {
        let [a, b] = self.ends.each_ref().map(|end| end.contact);
        let len = work.checked_add(inner[0].len(), inner[1].len())?;
        let mut points = work.try_vec_with_capacity(work.checked_add(len, 2)?)?;
        points.push(a);
        points.extend_from_slice(inner[0]);
        points.extend_from_slice(inner[1]);
        points.push(b);
        points.dedup_by(|a, b| a.x == b.x && a.y == b.y);
        Ok(SolvedRequest {
            request: self,
            points,
            reserved_shaft: false,
        })
    }
}

struct SolvedRequest {
    request: Request,
    points: Vec<RoutePoint>,
    reserved_shaft: bool,
}

impl SolvedRequest {
    fn shafts(&self) -> impl Iterator<Item = Wall> + '_ {
        let first = self.points[0];
        let last = self.points[self.points.len() - 1];
        let straight = self.points.iter().all(|point| point.y == first.y)
            || self.points.iter().all(|point| point.x == first.x);
        let leg = straight.then(|| Rect::from_points(knot_point(first), knot_point(last)));
        let count = if straight { 0 } else { self.points.len() - 1 };
        leg.into_iter()
            .chain(
                self.points
                    .windows(2)
                    .take(count)
                    .map(|pair| Rect::from_points(knot_point(pair[0]), knot_point(pair[1]))),
            )
            .map(|rect| Wall {
                rect,
                owner: ObstacleOwner::EdgeLabel(self.request.placement.occurrence),
            })
    }

    fn paint(
        &self,
        style: RouteStyle,
        clearance: Option<EdgeClearance<'_>>,
        scratch: &mut route_paint::RoutePaintScratch,
        recorded: Option<&mut Vec<PathSeg>>,
    ) -> Result<Option<BlockOrthogonalRoute>> {
        let [a, b] = &self.request.ends;
        let marker = |end: &Terminal| -> Marker {
            end.marker.map(|marker| marker.routing).unwrap_or_default()
        };
        let markers = (marker(a), marker(b));
        let marker_refs = [a.reference, b.reference].map(layout_point);
        if a.anchor == a.contact && b.anchor == b.contact {
            // Short straight requests have already reserved the full ink footprint. Their
            // shaft needs neither turn leads nor a second comparison of marker depth.
            let bounds = Rect::from_points(a.reference, b.reference);
            if let Some(recorded) = recorded {
                recorded
                    .try_reserve(1)
                    .map_err(|_| crate::Error::LayoutAllocationFailed { backend: "shoal" })?;
                let [start, end] = [a.reference, b.reference].map(|point| {
                    Point::new(canonicalize_number(point.x), canonicalize_number(point.y))
                });
                recorded.push(PathSeg::Line(Line::new(start, end)));
            }
            return Ok(Some(BlockOrthogonalRoute {
                path: format!(
                    "M{},{}L{},{}",
                    canonical_number(a.reference.x),
                    canonical_number(a.reference.y),
                    canonical_number(b.reference.x),
                    canonical_number(b.reference.y),
                ),
                bounds: merman_render_core::Bounds {
                    min_x: bounds.x0,
                    min_y: bounds.y0,
                    max_x: bounds.x1,
                    max_y: bounds.y1,
                },
                marker_refs,
                markers,
            }));
        }
        if recorded.is_some() {
            scratch.record_segments();
        }
        let painted = route_paint::RoutePaintRequest {
            points: &self.points,
            sides: (a.direction(), b.direction()),
            style,
            markers,
            curve_terminals: CurveTerminals::Fixed,
            stitches: &[],
            clearance: clearance.map(|guard| guard.with_terminal_contacts((a.contact, b.contact))),
        }
        .paint_svg(scratch);
        let path = match painted {
            Ok(path) => path,
            Err(
                RoutePaintError::InvalidGeometry
                | RoutePaintError::NoClearDetour
                | RoutePaintError::DetourBudgetExceeded,
            ) => return Ok(None),
            Err(
                RoutePaintError::ClearanceAllocationFailed | RoutePaintError::ShaftAllocationFailed,
            ) => {
                return Err(crate::Error::LayoutAllocationFailed { backend: "shoal" });
            }
            Err(error) => {
                return Err(crate::Error::InvalidModel {
                    message: format!("Block route {}: {error}", self.request.placement.occurrence),
                });
            }
        };
        if let Some(recorded) = recorded {
            let segments = scratch.segments();
            recorded
                .try_reserve(segments.len())
                .map_err(|_| crate::Error::LayoutAllocationFailed { backend: "shoal" })?;
            recorded.extend_from_slice(segments);
        }
        Ok(Some(BlockOrthogonalRoute {
            path: path.d,
            bounds: path.bounds,
            marker_refs,
            markers,
        }))
    }
}

fn runway(marker: Option<BlockEdgeMarkerGeometry>) -> f64 {
    marker.map_or(route_paint::LEAD, BlockEdgeMarkerGeometry::runway)
}

fn normal(side: Side) -> Vec2 {
    match side {
        Side::Top => Vec2::new(0.0, -1.0),
        Side::Right => Vec2::new(1.0, 0.0),
        Side::Bottom => Vec2::new(0.0, 1.0),
        Side::Left => Vec2::new(-1.0, 0.0),
    }
}

fn opposite(side: Side) -> Side {
    match side {
        Side::Top => Side::Bottom,
        Side::Right => Side::Left,
        Side::Bottom => Side::Top,
        Side::Left => Side::Right,
    }
}

fn shape_box(shape: &BlockShapeGeometry) -> Rect {
    let (x0, y0, x1, y1) = shape.rendered_extents();
    Rect::new(x0, y0, x1, y1)
}

fn is_composite(shape: &BlockShapeGeometry) -> bool {
    matches!(
        shape.boundary,
        BlockShapeBoundary::Rectangle {
            kind: BlockRectangleKind::Composite,
            ..
        }
    )
}

fn across_coordinate(point: Point, side: Side) -> f64 {
    match side {
        Side::Top | Side::Bottom => point.x,
        Side::Left | Side::Right => point.y,
    }
}

fn face_span(bounds: Rect, side: Side) -> [f64; 2] {
    match side {
        Side::Top | Side::Bottom => [bounds.x0, bounds.x1],
        Side::Left | Side::Right => [bounds.y0, bounds.y1],
    }
}

fn contact_work(shape: &BlockShapeGeometry) -> usize {
    match &shape.boundary {
        BlockShapeBoundary::Polygon { points, .. } => points.len().max(1),
        _ => 1,
    }
}

fn minimum_pitch(margin: f64) -> f64 {
    Spacing::default().min_port_pitch.max(2.0 * margin)
}

fn parallel_spacing(margin: f64) -> f64 {
    Spacing::default().edge.max(margin + 6.0)
}

fn rect_bounds(rect: Rect) -> Bounds {
    Bounds {
        x: [rect.x0, rect.x1],
        y: [rect.y0, rect.y1],
    }
}

fn label_box(label: &LayoutLabel) -> Rect {
    Rect::from_center_size((label.x, label.y), (label.width, label.height))
}

fn knot_point(p: RoutePoint) -> Point {
    Point::new(p.x, p.y)
}
fn to_point(p: &LayoutPoint) -> Point {
    Point::new(p.x, p.y)
}
fn layout_point(point: Point) -> LayoutPoint {
    LayoutPoint {
        x: point.x,
        y: point.y,
    }
}

fn intersects(a: Rect, b: Rect) -> bool {
    a.x0 < b.x1 && b.x0 < a.x1 && a.y0 < b.y1 && b.y0 < a.y1
}

fn marker_enters(marker: Rect, body: Rect, tolerance: f64) -> bool {
    let overlap = marker.intersect(body);
    overlap.width() > tolerance && overlap.height() > tolerance
}

fn simple_path(points: &[RoutePoint], work: &mut OperationLayoutWorkControl) -> Result<bool> {
    work.charge_adapter(points.len())?;
    if points.len() < 2
        || points.windows(3).any(|knots| {
            let u = knot_point(knots[1]) - knot_point(knots[0]);
            let v = knot_point(knots[2]) - knot_point(knots[1]);
            u.cross(v) == 0.0 && u.dot(v) < 0.0
        })
    {
        return Ok(false);
    }
    // An approach and departure are solved separately around a caption. Check the
    // joined path, including its terminal leads, before publishing either span.
    let mut legs = work.try_vec_with_capacity(points.len() - 1)?;
    legs.extend(points.windows(2).enumerate().map(|(index, pair)| {
        let line = Line::new(knot_point(pair[0]), knot_point(pair[1]));
        (index, line, Rect::from_points(line.p0, line.p1))
    }));
    let legs = Bvh::build_controlled(legs, |&(_, _, bounds)| rect_bounds(bounds), work)
        .map_err(|error| work.map_shoal_error(error))?;
    let touches = |a: Rect, b: Rect| a.x0 <= b.x1 && b.x0 <= a.x1 && a.y0 <= b.y1 && b.y0 <= a.y1;
    for &(i, a, bounds) in &legs {
        let hit = legs.visit(|entry| -> Result<ControlFlow<(), bool>> {
            work.charge_adapter(1)?;
            match entry {
                BvhEntry::Node(Bounds {
                    x: [x0, x1],
                    y: [y0, y1],
                }) => Ok(ControlFlow::Continue(touches(
                    bounds,
                    Rect::new(x0, y0, x1, y1),
                ))),
                BvhEntry::Item(&(j, b, other)) => {
                    if j > i + 1 && touches(bounds, other) {
                        let u = a.p1 - a.p0;
                        let v = b.p1 - b.p0;
                        let delta = b.p0 - a.p0;
                        let determinant = u.cross(v);
                        let meets = if determinant == 0.0 {
                            delta.cross(u) == 0.0
                        } else {
                            let segment = 0.0..=1.0;
                            segment.contains(&(delta.cross(v) / determinant))
                                && segment.contains(&(delta.cross(u) / determinant))
                        };
                        if meets {
                            return Ok(ControlFlow::Break(()));
                        }
                    }
                    Ok(ControlFlow::Continue(true))
                }
            }
        })?;
        if hit.is_break() {
            return Ok(false);
        }
    }
    Ok(true)
}

fn clear_pair(a: &Terminal, b: &Terminal, margin: f64) -> bool {
    if knot_point(a.contact) == knot_point(b.contact)
        || knot_point(a.anchor) == knot_point(b.anchor)
    {
        return false;
    }
    let a_marker = a.marker_bounds();
    let b_marker = b.marker_bounds();
    a_marker.is_none_or(|a_mark| {
        let halo = a_mark.inflate(margin, margin);
        !intersects(b.lead_bounds(), halo)
            && b_marker.is_none_or(|b_mark| !intersects(halo, b_mark))
    }) && b_marker.is_none_or(|b_mark| !intersects(a.lead_bounds(), b_mark.inflate(margin, margin)))
}

fn label_clears_markers(bridge: Rect, a: &Terminal, b: &Terminal) -> bool {
    [a, b]
        .into_iter()
        .filter_map(Terminal::marker_bounds)
        .all(|marker| !intersects(bridge, marker))
}

fn backtracking_ends((a, a_side): Anchor, (b, b_side): Anchor) -> usize {
    let between = knot_point(b) - knot_point(a);
    usize::from(between.dot(normal(a_side)) < 0.0) + usize::from(between.dot(normal(b_side)) > 0.0)
}

fn has_clear_elbow(
    (a, a_side): Anchor,
    (b, b_side): Anchor,
    walls: WallSearch<'_>,
    margin: f64,
    work: &mut OperationLayoutWorkControl,
) -> Result<bool> {
    let [a, b] = [a, b].map(knot_point);
    for elbow in [Point::new(a.x, b.y), Point::new(b.x, a.y)] {
        if (elbow - a).dot(normal(a_side)) < 0.0 || (elbow - b).dot(normal(b_side)) < 0.0 {
            continue;
        }
        let legs = [Rect::from_points(a, elbow), Rect::from_points(elbow, b)];
        if walls.clear(
            legs[0].union(legs[1]),
            margin,
            |wall| {
                let halo = wall.rect.inflate(margin, margin);
                legs.iter().any(|&leg| intersects(leg, halo))
            },
            work,
        )? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn span_score(a: Anchor, b: Anchor) -> f64 {
    let (a_point, b_point) = (a.0, b.0);
    let between = knot_point(b_point) - knot_point(a_point);
    // Favor the ports facing one another when several pairs have the same runway.
    between.x.abs() + between.y.abs() + 40.0 * backtracking_ends(a, b) as f64
}

fn score(a: &Terminal, b: &Terminal, label: Option<LabelPass>) -> f64 {
    let leads = (knot_point(a.anchor) - knot_point(a.contact)).hypot()
        + (knot_point(b.anchor) - knot_point(b.contact)).hypot();
    leads
        + match label {
            Some(LabelPass([entry, departure])) => {
                span_score(a.anchor(), entry)
                    + (knot_point(entry.0) - knot_point(departure.0)).hypot()
                    + span_score(departure, b.anchor())
            }
            None => span_score(a.anchor(), b.anchor()),
        }
}

fn facing_sides(deltas: [Vec2; 2], bounds: [Rect; 2], labeled: bool) -> [Option<Side>; 2] {
    let scaled = std::array::from_fn::<_, 2, _>(|slot| {
        let Vec2 { x, y } = deltas[slot];
        let bounds = bounds[slot];
        Vec2::new(x / bounds.width().max(1.0), y / bounds.height().max(1.0))
    });
    // Unlabeled edges use one facing axis across the gap. Both outlines contribute
    // to its choice so a short or narrow peer can still take a straight runway.
    let horizontal = scaled[0].x.abs() + scaled[1].x.abs() > scaled[0].y.abs() + scaled[1].y.abs();
    scaled.map(|delta| {
        if delta == Vec2::ZERO {
            return None;
        }
        let horizontal = if labeled {
            delta.x.abs() > delta.y.abs()
        } else {
            horizontal
        };
        Some(match (horizontal, delta.x < 0.0, delta.y < 0.0) {
            (true, true, _) => Side::Left,
            (true, false, _) => Side::Right,
            (false, _, true) => Side::Top,
            (false, _, false) => Side::Bottom,
        })
    })
}

#[derive(Default)]
struct Reservations {
    // Terminal leads and label bridges sit outside the spans sent to the router.
    boxes: BoundsIndex,
    ports: HashMap<(u32, u8), BoundsIndex>,
}

impl Reservations {
    fn clear(
        &self,
        end: &Terminal,
        node: u32,
        margin: f64,
        stroke_width: f64,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<bool> {
        if let Some(ports) = self.ports.get(&(node, end.side as u8))
            && ports
                .any_overlap(end.port_band(margin, stroke_width), work)
                .map_err(|error| work.map_shoal_error(error))?
        {
            return Ok(false);
        }
        if !self.clear_box(end.lead_bounds().inflate(margin, margin), work)? {
            return Ok(false);
        }
        match end.marker_bounds() {
            Some(marker) => self.clear_box(marker.inflate(margin, margin), work),
            None => Ok(true),
        }
    }

    fn clear_box(&self, rect: Rect, work: &mut OperationLayoutWorkControl) -> Result<bool> {
        self.boxes
            .any_overlap(rect_bounds(rect), work)
            .map(|overlap| !overlap)
            .map_err(|error| work.map_shoal_error(error))
    }

    fn reserve(
        &mut self,
        request: &Request,
        margin: f64,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<()> {
        for (end, node) in request.ends.iter().zip(request.placement.bodies) {
            self.ports.try_reserve(1).map_err(|_| {
                work.map_shoal_error(merman_layout_shoal::LayoutError::AllocationLimit)
            })?;
            self.ports
                .entry((node, end.side as u8))
                .or_default()
                .insert(end.port_band(margin, request.placement.stroke_width), work)
                .map_err(|error| work.map_shoal_error(error))?;
        }
        let marker_rects = request.ends.iter().filter_map(Terminal::marker_bounds);
        let leads = request
            .ends
            .iter()
            .map(|end| end.lead_bounds().inflate(margin, margin));
        for rect in marker_rects.chain(leads).chain(
            request
                .label
                .map(|pass| pass.bridge().inflate(margin, margin)),
        ) {
            self.boxes
                .insert(rect_bounds(rect), work)
                .map_err(|error| work.map_shoal_error(error))?;
        }
        Ok(())
    }
}

struct FaceEndpoint {
    request: usize,
    slot: usize,
    node: u32,
    side: Side,
    peer_across: f64,
    peer_heading: merman_layout_shoal::Point,
    peer_distance: f64,
}

fn spread_face_terminals(
    requests: &mut [Request],
    shapes: &[BlockShapeGeometry],
    bounds: &[Rect],
    walls: WallSearch<'_>,
    margin: f64,
    work: &mut OperationLayoutWorkControl,
) -> Result<()> {
    let count = work.checked_mul(requests.len(), 2)?;
    let levels = count.checked_ilog2().map_or(0, |n| n as usize + 1);
    work.charge_adapter(work.checked_mul(count, levels)?)?;
    let mut endpoints = work.try_vec_with_capacity(count)?;
    for (request, edge) in requests.iter().enumerate() {
        // An inset port must retain the lead that was checked inside its enclosure.
        if edge.placement.enclosure().is_some() {
            continue;
        }
        for (slot, end) in edge.ends.iter().enumerate() {
            let peer = &shapes[edge.placement.bodies[1 - slot] as usize].allocated;
            let peer = edge
                .label
                .map_or(Point::new(peer.x, peer.y), |pass| pass.bridge().center());
            let contact = knot_point(end.contact);
            let peer_across = across_coordinate(peer, end.side);
            let peer_distance = (peer - contact).dot(normal(end.side));
            endpoints.push(FaceEndpoint {
                request,
                slot,
                node: edge.placement.bodies[slot],
                side: end.side,
                peer_across,
                peer_heading: merman_layout_shoal::Point {
                    x: peer_distance.max(0.0),
                    y: peer_across - across_coordinate(contact, end.side),
                },
                peer_distance,
            });
        }
    }
    endpoints.sort_unstable_by(|a, b| {
        (a.node, a.side as u8)
            .cmp(&(b.node, b.side as u8))
            .then_with(|| merman_layout_shoal::geom::compare_rays(a.peer_heading, b.peer_heading))
            .then_with(|| a.peer_across.total_cmp(&b.peer_across))
            // Equal projections order from nearer to farther along the outward normal.
            .then_with(|| a.peer_distance.total_cmp(&b.peer_distance))
            .then_with(|| (a.request, a.slot).cmp(&(b.request, b.slot)))
    });
    let spacing = Spacing::default();
    for face in endpoints.chunk_by(|a, b| a.node == b.node && a.side == b.side) {
        let [first, _, ..] = face else { continue };
        let shape = &shapes[first.node as usize];
        let bounds = bounds[first.node as usize];
        let [lo, hi] = face_span(bounds, first.side);
        let widest = face
            .iter()
            .filter_map(|end| requests[end.request].ends[end.slot].marker)
            .map(|marker| marker.routing.width)
            .fold(0.0, f64::max);
        let thickest = face
            .iter()
            .map(|end| requests[end.request].placement.stroke_width.max(0.0))
            .fold(0.0, f64::max);
        let depth = face
            .iter()
            .map(|end| runway(requests[end.request].ends[end.slot].marker))
            .fold(0.0, f64::max);
        let required_pitch = (widest + margin)
            .max(minimum_pitch(margin))
            .max(separation::pair_min_clearance(thickest, thickest, margin));
        let end_inset = (widest / 2.0 + margin).max(required_pitch / 2.0);
        let room_per_side = (hi - lo - (face.len() - 1) as f64 * required_pitch) / 2.0;
        let inset = spacing.corner_clearance.min(room_per_side).max(end_inset);
        let (mut lo, mut hi) = (lo + inset, hi - inset);
        let span = hi - lo;
        if span < 0.0 || !span.is_finite() {
            continue;
        }
        let slots = 1 + ((span / required_pitch) as usize).min(face.len() - 1);
        let pitch = if slots == face.len() {
            spacing
                .port_pitch
                .max(required_pitch)
                .min(span / (slots - 1) as f64)
        } else {
            // Fill available slots at the minimum pitch. The remaining endpoints
            // keep their draft position and can retry once against the reserved ports.
            let center = lo + span / 2.0;
            let half = (slots - 1) as f64 * required_pitch / 2.0;
            lo = center - half;
            hi = center + half;
            required_pitch
        };
        let mut next = lo;
        for (rank, end) in face.iter().take(slots).enumerate() {
            let last = hi - pitch * (slots - 1 - rank) as f64;
            let across = end.peer_across.clamp(next.min(last), last);
            next = across + pitch;
            work.charge_adapter(contact_work(shape))?;
            let request = &requests[end.request];
            let marker = request.ends[end.slot].marker;
            if let Some(mut terminal) =
                Terminal::new(shape, bounds, end.side, marker, margin, Some(across), false)
            {
                terminal.align_runway(bounds, margin, depth);
                if !terminal.clear(walls, end.node, margin, parallel_spacing(margin), work)? {
                    continue;
                }
                requests[end.request].ends[end.slot] = terminal;
            }
        }
    }
    Ok(())
}

fn retry_contacts(bounds: [f64; 2], inset: f64, pitch: f64) -> impl Iterator<Item = f64> {
    let [lo, hi] = bounds;
    let center = lo + (hi - lo) / 2.0;
    let (lo, hi) = (lo + inset, hi - inset);
    [
        center,
        center - pitch,
        center + pitch,
        center - 2.0 * pitch,
        center + 2.0 * pitch,
        lo,
        hi,
    ]
    .into_iter()
    .filter(move |coord| (lo..=hi).contains(coord))
}

fn face_contacts(
    center: f64,
    projection: Option<f64>,
    retry: impl Iterator<Item = f64>,
    shoulders: Option<[f64; 2]>,
    beside_text: Option<[f64; 2]>,
) -> impl Iterator<Item = f64> {
    // The center and peer projection, seven pitch samples, and two auxiliary pairs
    // can coincide. Keep only the occupied prefix so zero remains a valid contact.
    let mut tried = [0.0; 2 + 7 + 2 + 2];
    let mut tried_len = 0;
    std::iter::once(center)
        .chain(projection)
        .chain(retry)
        .chain(shoulders.into_iter().flatten())
        .chain(beside_text.into_iter().flatten())
        .filter(move |&across| {
            if tried[..tried_len].contains(&across) {
                return false;
            }
            tried[tried_len] = across;
            tried_len += 1;
            true
        })
}

fn fixed_walls(
    model: &BlockDiagramRenderModel,
    layout: &BlockDiagramLayout,
    bounds: &[Rect],
    padding: f64,
    work: &mut OperationLayoutWorkControl,
) -> Result<Option<Vec<Wall>>> {
    work.charge_adapter(model.blocks_flat.len())?;
    let sources = resolve_block_node_sources(model);
    let mut walls = work.try_vec_with_capacity(work.checked_mul(layout.nodes.len(), 2)?)?;
    for (index, (node, shape)) in layout
        .nodes
        .iter()
        .zip(&layout.shape_geometries)
        .enumerate()
    {
        work.charge_adapter(1)?;
        let body = u32::try_from(index).map_err(|_| work.record_arithmetic_overflow())?;
        if !is_composite(shape) {
            walls.push(Wall {
                rect: bounds[index],
                owner: ObstacleOwner::Node(body),
            });
        }
        if let Some(source) = sources.get(node.id.as_str())
            && !block_label_is_effectively_empty(&decode_block_label_html(source.label))
            && let Some(width) = node.label_width.filter(|&w| w > 0.0)
            && let Some(height) = node.label_height.filter(|&h| h > 0.0)
        {
            let offset = shape.label_offset(source.block_type, height, Some(padding));
            walls.push(Wall {
                rect: Rect::from_center_size(
                    (node.x + offset.x, node.y + offset.y),
                    (width, height),
                ),
                owner: ObstacleOwner::GroupTitle(body),
            });
        }
    }
    // Some compatibility-only grid constructions have nonfinite slot geometry.
    if walls.iter().any(|wall| !wall.rect.is_finite())
        || layout
            .edges
            .iter()
            .filter_map(|edge| edge.label.as_ref())
            .any(|label| !label_box(label).is_finite())
    {
        return Ok(None);
    }
    Ok(Some(walls))
}

fn active_caption_wall(
    occurrence: usize,
    caption: Option<&LayoutLabel>,
    grid_label: Option<&LayoutLabel>,
    solved: bool,
    blocked_grid: bool,
    fallback_to_grid_label: bool,
) -> Option<Wall> {
    let label = if solved {
        caption.or_else(|| grid_label.filter(|_| fallback_to_grid_label))
    } else {
        caption.or_else(|| grid_label.filter(|_| !blocked_grid || fallback_to_grid_label))
    };
    label.map(|label| Wall::label(label, occurrence))
}

fn obstacle_of(rect: Rect) -> Obstacle {
    Obstacle {
        x: rect.x0,
        y: rect.y0,
        width: rect.width(),
        height: rect.height(),
    }
}

fn obstacle_bounds(r: Obstacle) -> Bounds {
    rect_bounds(Rect::new(r.x, r.y, r.x + r.width, r.y + r.height))
}

fn rect_key(rect: Rect) -> [u64; 4] {
    [rect.x0, rect.y0, rect.width(), rect.height()].map(f64::to_bits)
}

fn encloses_bounds(outer: Bounds, inner: Bounds) -> bool {
    outer.x[0] <= inner.x[0]
        && inner.x[1] <= outer.x[1]
        && outer.y[0] <= inner.y[0]
        && inner.y[1] <= outer.y[1]
}

fn inflate_bounds(bounds: Bounds, outset: f64) -> Bounds {
    Bounds {
        x: [bounds.x[0] - outset, bounds.x[1] + outset],
        y: [bounds.y[0] - outset, bounds.y[1] + outset],
    }
}

fn touches_bounds(a: Bounds, b: Bounds) -> bool {
    a.x[0] <= b.x[1] && b.x[0] <= a.x[1] && a.y[0] <= b.y[1] && b.y[0] <= a.y[1]
}

#[derive(Clone, Copy)]
struct OtherWall {
    rect: Rect,
    guide: bool,
    title_node: Option<u32>,
}

#[derive(Clone, Copy)]
struct BaseBvhItem {
    rect: Rect,
    is_node: bool,
    guide: bool,
    title_node: Option<u32>,
}

impl BaseBvhItem {
    fn bounds(self, node_outset: f64) -> Bounds {
        let rect = if self.is_node {
            self.rect.inflate(node_outset, node_outset)
        } else {
            self.rect
        };
        obstacle_bounds(obstacle_of(rect))
    }
}

/// Shared obstacle set derived once per `solve_requests` call from the invariant `walls`
/// and request marker footprints, then materialized linearly per batch and `node_outset`.
struct BaseSpanObstacles {
    body_by_node: Vec<Option<Rect>>,
    base_bodies: Vec<Rect>,
    base_other_walls: Vec<OtherWall>,
    base_other_guides: usize,
    base_other_blockers: usize,
    has_composites: bool,
    base_bvh: Option<Bvh<BaseBvhItem>>,
}

impl BaseSpanObstacles {
    fn new(
        walls: &[Wall],
        markers: &[Wall],
        min_nodes: usize,
        has_composites: bool,
        need_bvh: bool,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<Self> {
        let count = work.checked_add(walls.len(), markers.len())?;
        work.charge_adapter(work.checked_add(count, walls.len())?)?;
        let mut node_slots = min_nodes;
        let mut body_count = 0usize;
        for wall in walls {
            match wall.owner {
                ObstacleOwner::Node(node) => {
                    body_count += 1;
                    node_slots = node_slots.max(work.checked_add(node as usize, 1)?);
                }
                ObstacleOwner::GroupTitle(node) => {
                    node_slots = node_slots.max(work.checked_add(node as usize, 1)?);
                }
                _ => {}
            }
        }
        let mut body_by_node = work.try_filled(node_slots, None)?;
        let mut seen_bodies: HashMap<[u64; 4], ()> = work.try_hash_map(body_count)?;
        let mut base_bodies = work.try_vec_with_capacity(body_count)?;
        for wall in walls {
            if let ObstacleOwner::Node(node) = wall.owner {
                body_by_node[node as usize] = Some(wall.rect);
                if seen_bodies.insert(rect_key(wall.rect), ()).is_none() {
                    base_bodies.push(wall.rect);
                }
            }
        }
        let other_cap = count.saturating_sub(body_count);
        let mut seen_others: HashMap<[u64; 4], usize> = work.try_hash_map(other_cap)?;
        let mut base_other_walls: Vec<OtherWall> = work.try_vec_with_capacity(other_cap)?;
        for &wall in walls.iter().chain(markers) {
            if matches!(wall.owner, ObstacleOwner::Node(_)) {
                continue;
            }
            // A node and an enclosed caption give the same exclusion region as the node alone
            // for every non-negative node outset.
            if let ObstacleOwner::GroupTitle(node) = wall.owner
                && let Some(body) = body_by_node[node as usize]
                && encloses_bounds(
                    obstacle_bounds(obstacle_of(body)),
                    obstacle_bounds(obstacle_of(wall.rect)),
                )
            {
                continue;
            }
            let guide = !matches!(wall.owner, ObstacleOwner::Marker(..));
            let title_node = match wall.owner {
                ObstacleOwner::GroupTitle(node) => Some(node),
                _ => None,
            };
            let key = rect_key(wall.rect);
            match seen_others.entry(key) {
                std::collections::hash_map::Entry::Occupied(entry) => {
                    let existing = &mut base_other_walls[*entry.get()];
                    existing.guide |= guide;
                    if existing.title_node != title_node {
                        existing.title_node = None;
                    }
                }
                std::collections::hash_map::Entry::Vacant(entry) => {
                    entry.insert(base_other_walls.len());
                    base_other_walls.push(OtherWall {
                        rect: wall.rect,
                        guide,
                        title_node,
                    });
                }
            }
        }
        let mut base_other_guides = 0usize;
        let mut base_other_blockers = 0usize;
        for other in &base_other_walls {
            if other.guide {
                base_other_guides += 1;
            } else {
                base_other_blockers += 1;
            }
        }
        let base_bvh = if need_bvh {
            let bvh_cap = work.checked_add(base_bodies.len(), base_other_walls.len())?;
            work.charge_adapter(bvh_cap)?;
            let mut bvh_items = work.try_vec_with_capacity(bvh_cap)?;
            for &rect in &base_bodies {
                bvh_items.push(BaseBvhItem {
                    rect,
                    is_node: true,
                    guide: true,
                    title_node: None,
                });
            }
            // Keep zero-thickness guide shaft walls in `base_bvh` so marker blockers
            // that enclose them retain guide-promotion symmetry in `subsumes_guide`.
            for &other in &base_other_walls {
                bvh_items.push(BaseBvhItem {
                    rect: other.rect,
                    is_node: false,
                    guide: other.guide,
                    title_node: other.title_node,
                });
            }
            Some(
                Bvh::build_controlled(
                    bvh_items,
                    |item| obstacle_bounds(obstacle_of(item.rect)),
                    work,
                )
                .map_err(|error| work.map_shoal_error(error))?,
            )
        } else {
            None
        };
        Ok(Self {
            body_by_node,
            base_bodies,
            base_other_walls,
            base_other_guides,
            base_other_blockers,
            has_composites,
            base_bvh,
        })
    }

    fn body_for(&self, node: u32, exterior_walls: &[Wall]) -> Option<Rect> {
        self.body_by_node
            .get(node as usize)
            .copied()
            .flatten()
            .or_else(|| {
                exterior_walls
                    .iter()
                    .find(|wall| wall.owner == ObstacleOwner::Node(node))
                    .map(|wall| wall.rect)
            })
    }

    fn title_enclosed(
        &self,
        title_node: Option<u32>,
        rect: Rect,
        exterior_walls: &[Wall],
        node_outset: f64,
    ) -> bool {
        let Some(node) = title_node else {
            return false;
        };
        let Some(body) = self.body_for(node, exterior_walls) else {
            return false;
        };
        encloses_bounds(
            obstacle_bounds(obstacle_of(body.inflate(node_outset, node_outset))),
            obstacle_bounds(obstacle_of(rect)),
        )
    }

    fn materialize(
        &self,
        exterior_walls: &[Wall],
        node_outset: f64,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<[Vec<Obstacle>; 2]> {
        let mut ext_rects = [Rect::ZERO; 2];
        let mut ext_len = 0usize;
        for wall in exterior_walls {
            let key = rect_key(wall.rect);
            if ext_rects[..ext_len]
                .iter()
                .all(|&existing| rect_key(existing) != key)
            {
                ext_rects[ext_len] = wall.rect;
                ext_len += 1;
            }
        }
        let guides_cap = work.checked_add(
            work.checked_add(self.base_bodies.len(), ext_len)?,
            self.base_other_guides,
        )?;
        let blockers_cap = self.base_other_blockers;
        work.charge_adapter(work.checked_add(guides_cap, blockers_cap)?)?;

        if !self.has_composites || node_outset <= 0.0 {
            let mut guides = work.try_vec_with_capacity(guides_cap)?;
            let mut blockers = work.try_vec_with_capacity(blockers_cap)?;
            for &rect in self.base_bodies.iter().chain(&ext_rects[..ext_len]) {
                guides.push(obstacle_of(rect.inflate(node_outset, node_outset)));
            }
            for &other in &self.base_other_walls {
                if self.title_enclosed(other.title_node, other.rect, exterior_walls, node_outset) {
                    continue;
                }
                let obstacle = obstacle_of(other.rect);
                if other.guide {
                    guides.push(obstacle);
                } else {
                    blockers.push(obstacle);
                }
            }
            return Ok([guides, blockers]);
        }

        let index = self
            .base_bvh
            .as_ref()
            .expect("base_bvh is built whenever composite subsumption runs");
        let ext_inflated = [
            if ext_len > 0 {
                obstacle_bounds(obstacle_of(ext_rects[0].inflate(node_outset, node_outset)))
            } else {
                Bounds {
                    x: [0.0, 0.0],
                    y: [0.0, 0.0],
                }
            },
            if ext_len > 1 {
                obstacle_bounds(obstacle_of(ext_rects[1].inflate(node_outset, node_outset)))
            } else {
                Bounds {
                    x: [0.0, 0.0],
                    y: [0.0, 0.0],
                }
            },
        ];
        let is_covered = |bounds: Bounds,
                          is_other_non_guide: bool,
                          work: &mut OperationLayoutWorkControl|
         -> Result<bool> {
            for &outer in &ext_inflated[..ext_len] {
                if (outer != bounds || is_other_non_guide) && encloses_bounds(outer, bounds) {
                    return Ok(true);
                }
            }
            let covered = index.visit(|entry| -> Result<_> {
                work.charge_adapter(1)?;
                Ok(match entry {
                    BvhEntry::Node(outer) => ControlFlow::Continue(encloses_bounds(
                        inflate_bounds(outer, node_outset),
                        bounds,
                    )),
                    BvhEntry::Item(item) => {
                        if self.title_enclosed(
                            item.title_node,
                            item.rect,
                            exterior_walls,
                            node_outset,
                        ) {
                            return Ok(ControlFlow::Continue(true));
                        }
                        let outer = item.bounds(node_outset);
                        let same_as_guide = is_other_non_guide && item.is_node && outer == bounds;
                        if (outer != bounds || same_as_guide) && encloses_bounds(outer, bounds) {
                            ControlFlow::Break(())
                        } else {
                            ControlFlow::Continue(true)
                        }
                    }
                })
            })?;
            Ok(covered.is_break())
        };
        let subsumes_guide =
            |bounds: Bounds, work: &mut OperationLayoutWorkControl| -> Result<bool> {
                for &inner in &ext_inflated[..ext_len] {
                    if encloses_bounds(bounds, inner) {
                        return Ok(true);
                    }
                }
                let found = index.visit(|entry| -> Result<_> {
                    work.charge_adapter(1)?;
                    Ok(match entry {
                        BvhEntry::Node(outer) => ControlFlow::Continue(touches_bounds(
                            bounds,
                            inflate_bounds(outer, node_outset),
                        )),
                        BvhEntry::Item(item) if item.guide => {
                            if self.title_enclosed(
                                item.title_node,
                                item.rect,
                                exterior_walls,
                                node_outset,
                            ) {
                                return Ok(ControlFlow::Continue(true));
                            }
                            if encloses_bounds(bounds, item.bounds(node_outset)) {
                                ControlFlow::Break(())
                            } else {
                                ControlFlow::Continue(true)
                            }
                        }
                        BvhEntry::Item(_) => ControlFlow::Continue(true),
                    })
                })?;
                Ok(found.is_break())
            };

        let mut guides = work.try_vec_with_capacity(work.checked_add(guides_cap, blockers_cap)?)?;
        let mut blockers = work.try_vec_with_capacity(blockers_cap)?;
        for &rect in self.base_bodies.iter().chain(&ext_rects[..ext_len]) {
            let obstacle = obstacle_of(rect.inflate(node_outset, node_outset));
            let bounds = obstacle_bounds(obstacle);
            if !is_covered(bounds, false, work)? {
                guides.push(obstacle);
            }
        }
        for &other in &self.base_other_walls {
            if self.title_enclosed(other.title_node, other.rect, exterior_walls, node_outset) {
                continue;
            }
            let obstacle = obstacle_of(other.rect);
            let bounds = obstacle_bounds(obstacle);
            if is_covered(bounds, !other.guide, work)? {
                continue;
            }
            let guide = other.guide || subsumes_guide(bounds, work)?;
            if guide {
                guides.push(obstacle);
            } else {
                blockers.push(obstacle);
            }
        }
        Ok([guides, blockers])
    }
}

fn solve_requests(
    requests: Vec<Request>,
    walls: &[Wall],
    (edge_sep, route_style): (f64, RouteStyle),
    prefer_node_clearance: bool,
    (frames, bounds): (&[Rect], &[Rect]),
    solved: &mut [Option<SolvedRequest>],
    work: &mut OperationLayoutWorkControl,
) -> Result<()> {
    if requests.is_empty() {
        return Ok(());
    }
    let marker_capacity = work.checked_mul(requests.len(), 2)?;
    work.charge_adapter(marker_capacity)?;
    let mut all_markers = work.try_vec_with_capacity(marker_capacity)?;
    all_markers.extend(requests.iter().flat_map(Request::marker_walls).flatten());
    let has_composites = requests.iter().any(|request| {
        request.placement.enclosure().is_some()
            || request.placement.shared_enclosure.is_some()
            || request.placement.exterior_composites != [None; 2]
    });
    let pitch = parallel_spacing(edge_sep / 2.0);
    let extra = (pitch - edge_sep) / 2.0;
    let need_bvh = has_composites && prefer_node_clearance && extra > 0.0;
    let base = BaseSpanObstacles::new(
        walls,
        &all_markers,
        bounds.len(),
        has_composites,
        need_bvh,
        work,
    )?;
    if !has_composites {
        let _ = solve_batch(
            requests,
            &base,
            &[],
            (edge_sep, route_style),
            prefer_node_clearance,
            None,
            false,
            solved,
            work,
        )?;
        return Ok(());
    }
    let levels = requests.len().checked_ilog2().map_or(0, |n| n as usize + 1);
    work.charge_adapter(work.checked_mul(requests.len(), levels)?)?;
    let mut ordered = work.try_vec_with_capacity(requests.len())?;
    ordered.extend(requests.into_iter().enumerate());
    let batch_key = |request: &Request| {
        (
            request.placement.enclosure(),
            request.placement.shared_enclosure,
            request.placement.exterior_composites,
        )
    };
    ordered.sort_unstable_by(|(ia, a), (ib, b)| {
        batch_key(a).cmp(&batch_key(b)).then_with(|| ia.cmp(ib))
    });
    let mut iter = ordered.into_iter().peekable();
    while let Some((_, first)) = iter.next() {
        let key = batch_key(&first);
        let mut ext_walls = [Wall {
            rect: Rect::ZERO,
            owner: ObstacleOwner::Node(0),
        }; 2];
        let mut ext_len = 0usize;
        for wall in first.placement.exterior_walls(bounds).into_iter().flatten() {
            ext_walls[ext_len] = wall;
            ext_len += 1;
        }
        // A composite is a wall for its external endpoints. Interior edges and edges
        // leaving descendants still use the existing scope and may cross its boundary.
        work.charge_adapter(ext_len)?;
        let mut batch = work.try_vec_with_capacity(1)?;
        batch.push(first);
        while let Some((_, next)) = iter.next_if(|(_, req)| batch_key(req) == key) {
            work.try_reserve_vec(&mut batch, 1)?;
            batch.push(next);
        }
        if let Some(body) = key.0 {
            let _ = solve_batch(
                batch,
                &base,
                &ext_walls[..ext_len],
                (edge_sep, route_style),
                prefer_node_clearance,
                Some(obstacle_of(frames[body as usize])),
                false,
                solved,
                work,
            )?;
        } else if let Some(body) = key.1 {
            // Try routing descendant-to-descendant edges inside their shared composite
            // first so routes do not needlessly escape and re-enter the enclosing block;
            // any request without an interior path falls back to unbounded routing.
            let soft_rect = frames[body as usize];
            work.charge_adapter(batch.len())?;
            let mut interior = work.try_vec_with_capacity(batch.len())?;
            let mut unbounded = Vec::new();
            for request in batch {
                let inside = request
                    .ends
                    .iter()
                    .all(|end| soft_rect.contains(knot_point(end.anchor)))
                    && request
                        .label
                        .is_none_or(|pass| containment::encloses(soft_rect, pass.bridge()));
                if inside {
                    interior.push(request);
                } else {
                    work.try_reserve_vec(&mut unbounded, 1)?;
                    unbounded.push(request);
                }
            }
            if !interior.is_empty() {
                let unsolved = solve_batch(
                    interior,
                    &base,
                    &ext_walls[..ext_len],
                    (edge_sep, route_style),
                    prefer_node_clearance,
                    Some(obstacle_of(soft_rect)),
                    true,
                    solved,
                    work,
                )?;
                if !unsolved.is_empty() {
                    work.try_reserve_vec(&mut unbounded, unsolved.len())?;
                    unbounded.extend(unsolved);
                }
            }
            if !unbounded.is_empty() {
                let _ = solve_batch(
                    unbounded,
                    &base,
                    &ext_walls[..ext_len],
                    (edge_sep, route_style),
                    prefer_node_clearance,
                    None,
                    false,
                    solved,
                    work,
                )?;
            }
        } else {
            let _ = solve_batch(
                batch,
                &base,
                &ext_walls[..ext_len],
                (edge_sep, route_style),
                prefer_node_clearance,
                None,
                false,
                solved,
                work,
            )?;
        }
    }
    Ok(())
}

#[expect(
    clippy::too_many_arguments,
    reason = "Batch routing shares precomputed base obstacles, frame bounds, and work budget."
)]
fn solve_batch(
    mut requests: Vec<Request>,
    base: &BaseSpanObstacles,
    exterior_walls: &[Wall],
    (edge_sep, route_style): (f64, RouteStyle),
    prefer_node_clearance: bool,
    frame: Option<Obstacle>,
    return_unsolved: bool,
    solved: &mut [Option<SolvedRequest>],
    work: &mut OperationLayoutWorkControl,
) -> Result<Vec<Request>> {
    let pitch = parallel_spacing(edge_sep / 2.0);
    let extra = (pitch - edge_sep) / 2.0;
    // A detour should use the available channel instead of tracing the ink halo.
    // A tight authored grid can still keep a route with the ordinary minimum clearance.
    let outsets = (prefer_node_clearance && extra > 0.0)
        .then_some(extra)
        .into_iter()
        .chain([0.0]);
    for node_outset in outsets {
        if requests.is_empty() {
            break;
        }
        let [guides, blockers] = base.materialize(exterior_walls, node_outset, work)?;
        let span_capacity = requests.iter().try_fold(requests.len(), |count, request| {
            count.checked_add(usize::from(request.label.is_some()))
        });
        let span_capacity = span_capacity.ok_or_else(|| work.record_arithmetic_overflow())?;
        let mut spans = work.try_vec_with_capacity(span_capacity)?;
        spans.extend(requests.iter().flat_map(Request::spans));
        work.charge_adapter(solved.len())?;
        let mut tracks = work.try_vec_with_capacity(solved.len())?;
        tracks.extend(
            solved
                .iter()
                .flatten()
                // The bypass pass already has the fixed shafts as walls. Score the
                // free routes as tracks to preserve their spacing and crossing costs.
                .filter(|route| !prefer_node_clearance || !route.reserved_shaft)
                .map(|route| route.points.as_slice()),
        );
        let mut paths = route_grid_spans_with_blockers(
            (&guides, &blockers),
            frame,
            edge_sep,
            (pitch, &tracks),
            &spans,
            route_style.routing_style(),
            work,
        )
        .map_err(|error| work.map_shoal_error(error))?
        .into_iter();
        let keep_pending = node_outset > 0.0 || return_unsolved;
        let mut pending = if keep_pending {
            work.try_vec_with_capacity(requests.len())?
        } else {
            Vec::new()
        };
        for request in requests {
            let first = paths.next().flatten();
            let second = if request.label.is_some() {
                paths.next().flatten()
            } else {
                Some(Vec::new())
            };
            if let (Some(first), Some(second)) = (first, second) {
                work.charge_adapter(
                    work.checked_add(work.checked_add(first.len(), second.len())?, 2)?,
                )?;
                let occurrence = request.placement.occurrence;
                let route = request.solve([&first, &second], work)?;
                if simple_path(&route.points, work)? {
                    solved[occurrence] = Some(route);
                    continue;
                }
                if keep_pending {
                    pending.push(route.request);
                }
            } else if keep_pending {
                pending.push(request);
            }
        }
        requests = pending;
    }
    Ok(requests)
}

#[cfg(test)]
fn span_obstacles(
    walls: &[Wall],
    markers: &[Wall],
    node_outset: f64,
    work: &mut OperationLayoutWorkControl,
) -> Result<[Vec<Obstacle>; 2]> {
    let base = BaseSpanObstacles::new(walls, markers, 0, true, node_outset > 0.0, work)?;
    base.materialize(&[], node_outset, work)
}

#[cfg(test)]
fn prepare(
    model: &BlockDiagramRenderModel,
    layout: &mut BlockDiagramLayout,
    typography: &BlockTypographyThemePlan,
    meter: &Arc<OperationWorkMeter>,
) -> Result<Vec<Option<BlockOrthogonalRoute>>> {
    prepare_with_shafts(model, layout, typography, meter, None)
}

type EdgeLayoutUpdate = (usize, Option<Vec<LayoutPoint>>, Option<LayoutLabel>);

pub(super) fn prepare_with_shafts(
    model: &BlockDiagramRenderModel,
    layout: &mut BlockDiagramLayout,
    typography: &BlockTypographyThemePlan,
    meter: &Arc<OperationWorkMeter>,
    recorded: Option<&mut Vec<Vec<PathSeg>>>,
) -> Result<Vec<Option<BlockOrthogonalRoute>>> {
    if layout.edges.is_empty() || layout.nodes.len() != layout.shape_geometries.len() {
        return Ok(Vec::new());
    }
    let (routes, updates) = OperationLayoutWorkControl::scope(Arc::clone(meter), |work| {
        prepare_with_shafts_in_scope(model, layout, typography, recorded, work)
    })?;
    for (index, points, caption) in updates {
        let edge = &mut layout.edges[index];
        if let Some(points) = points {
            edge.points = points;
        }
        if let Some(caption) = caption {
            edge.label = Some(caption);
        }
    }
    Ok(routes)
}

fn prepare_with_shafts_in_scope(
    model: &BlockDiagramRenderModel,
    layout: &BlockDiagramLayout,
    typography: &BlockTypographyThemePlan,
    mut recorded: Option<&mut Vec<Vec<PathSeg>>>,
    work: &mut OperationLayoutWorkControl,
) -> Result<(Vec<Option<BlockOrthogonalRoute>>, Vec<EdgeLayoutUpdate>)> {
    work.charge_adapter(work.checked_add(layout.nodes.len(), layout.edges.len())?)?;
    let mut bodies: HashMap<_, _> = work.try_hash_map(layout.shape_geometries.len())?;
    for (ordinal, shape) in layout.shape_geometries.iter().enumerate() {
        let index = u32::try_from(ordinal).map_err(|_| work.record_arithmetic_overflow())?;
        bodies.insert(shape.id.as_str(), index);
    }
    let mut edge_indices: HashMap<_, _> = work.try_hash_map(layout.edges.len())?;
    edge_indices.extend(
        layout
            .edges
            .iter()
            .enumerate()
            .map(|(index, edge)| (edge.id.as_str(), index)),
    );
    // Duplicate ids retain the renderer's historical first match.
    if bodies.len() != layout.nodes.len() || edge_indices.len() != layout.edges.len() {
        return Ok((Vec::new(), Vec::new()));
    }
    work.charge_adapter(model.edges.len())?;
    let marker_theme = typography.edge_marker_theme();
    let mut placements = work.try_vec_with_capacity(model.edges.len())?;
    placements.extend(
        model
            .edges
            .iter()
            .enumerate()
            .filter_map(|(occurrence, edge)| {
                let nodes = [
                    *bodies.get(edge.start.as_str())?,
                    *bodies.get(edge.end.as_str())?,
                ];
                Some(EdgePlacement {
                    occurrence,
                    index: *edge_indices.get(edge.id.as_str())?,
                    bodies: nodes,
                    enclosing_slot: None,
                    shared_enclosure: None,
                    exterior_composites: [None; 2],
                    marker_theme,
                    stroke_width: edge_stroke_width(edge, typography),
                })
            }),
    );
    let is_composite_body = |body: u32| is_composite(&layout.shape_geometries[body as usize]);
    if layout.shape_geometries.iter().any(is_composite) {
        let ancestry = containment::ancestry(model, &bodies, work)?;
        work.charge_adapter(placements.len())?;
        for placement in &mut placements {
            placement.enclosing_slot = ancestry
                .enclosing_slot(placement.bodies)
                .filter(|&slot| is_composite_body(placement.bodies[slot]));
            if placement.enclosing_slot.is_none() && !placement.is_loop() {
                placement.shared_enclosure =
                    ancestry.shared_enclosure(placement.bodies, is_composite_body, work)?;
                placement.exterior_composites = placement
                    .bodies
                    .map(|body| is_composite_body(body).then_some(body));
                placement.exterior_composites.sort_unstable();
            }
        }
    }
    let edge_style = typography.native().map(|style| style.form.edge_style);
    let route_style = match edge_style {
        None | Some(EdgeStyle::Curved) => RouteStyle::Rounded(CORNER_RADIUS),
        Some(style) => RouteStyle::from_theme(style),
    };
    let mut bounds = work.try_vec_with_capacity(layout.shape_geometries.len())?;
    for shape in &layout.shape_geometries {
        work.charge_adapter(contact_work(shape))?;
        bounds.push(shape_box(shape));
    }
    let Some(mut walls) = fixed_walls(model, layout, &bounds, typography.padding(), work)? else {
        return Ok((Vec::new(), Vec::new()));
    };
    let mut group_title_wall = work.try_filled(layout.nodes.len(), None)?;
    for wall in &walls {
        if let ObstacleOwner::GroupTitle(node) = wall.owner {
            group_title_wall[node as usize] = Some(wall.rect);
        }
    }
    let stroke_width = typography
        .css_binding()
        .edge_stroke_width_px
        .unwrap_or(2.0)
        .max(0.0);
    let edge_sep = 2.0 * stroke_width.max(SHOAL_CAPTION_OUTSET);
    if !edge_sep.is_finite() {
        return Ok((Vec::new(), Vec::new()));
    }
    let margin = edge_sep / 2.0;
    let mut frames = Vec::new();
    if placements
        .iter()
        .any(|placement| placement.enclosure().is_some() || placement.shared_enclosure.is_some())
    {
        work.charge_adapter(bounds.len())?;
        frames = work.try_vec_with_capacity(bounds.len())?;
        frames.extend(
            layout
                .shape_geometries
                .iter()
                .zip(&bounds)
                .map(|(shape, &rect)| containment::frame(shape, rect, margin)),
        );
    }
    let node_wall_count = walls.len();
    work.charge_adapter(work.checked_mul(model.edges.len(), 2)?)?;
    let mut captions = work.try_filled(model.edges.len(), None)?;
    let mut solved = work.try_vec_with_capacity(model.edges.len())?;
    solved.resize_with(model.edges.len(), || None);
    let mut reserved = Reservations::default();
    facing::place(
        &placements,
        model,
        layout,
        &bounds,
        &mut walls,
        &mut reserved,
        &mut captions,
        &mut solved,
        (margin, typography.padding()),
        work,
    )?;
    let loop_plans = loops::place(
        &placements,
        model,
        layout,
        &bounds,
        &walls,
        (margin, route_style),
        work,
    )?;
    let mut placed_loops = work.try_filled(model.edges.len(), false)?;
    for (placement, plan) in &loop_plans {
        work.charge_adapter(1)?;
        placed_loops[placement.occurrence] = true;
        let wall_count = plan.walls(placement.occurrence, 0.0).count();
        work.try_reserve_vec(&mut walls, wall_count)?;
        for wall in plan.walls(placement.occurrence, 0.0) {
            work.charge_adapter(1)?;
            walls.push(wall);
        }
    }
    let fixed_index = WallSearch::build(&walls, work)?;
    let mut grid = fallback::LazyGridEdges::new(
        model,
        layout,
        &placements,
        &placed_loops,
        &fixed_index,
        &captions,
        edge_style,
        work,
    )?;
    #[derive(Clone, Copy, Default)]
    struct FaceConstraints {
        forbidden: [u8; 2],
        preferred: [Option<(Side, f64)>; 2],
    }

    let choose_request = |placement: EdgePlacement,
                          label: Option<&LayoutLabel>,
                          walls: WallSearch<'_>,
                          reserved: Option<&Reservations>,
                          repairing: bool,
                          constraints: FaceConstraints,
                          work: &mut OperationLayoutWorkControl|
     -> Result<Option<Request>> {
        let EdgePlacement {
            occurrence,
            bodies,
            enclosing_slot,
            ..
        } = placement;
        let walls = walls.with_exterior(placement, &bounds);
        let frame = placement.enclosure().map(|body| frames[body as usize]);
        let soft_frame = frame
            .is_none()
            .then(|| placement.shared_enclosure.map(|body| frames[body as usize]))
            .flatten();
        if let (Some(frame), Some(label)) = (frame, label)
            && !containment::encloses(frame, label_box(label).inflate(margin, margin))
        {
            return Ok(None);
        }
        let markers = placement.markers(&model.edges[occurrence]);
        let centers = bodies.map(|i| {
            let shape = &layout.shape_geometries[i as usize];
            Point::new(shape.allocated.x, shape.allocated.y)
        });
        let targets = label.map_or([centers[1], centers[0]], |label| {
            [Point::new(label.x, label.y); 2]
        });
        let bounds = bodies.map(|node| bounds[node as usize]);
        let face_preference = if label.is_some() {
            bounds
        } else {
            bodies.map(|body| {
                let slot = &layout.shape_geometries[body as usize].allocated;
                Rect::from_center_size((slot.x, slot.y), (slot.width, slot.height))
            })
        };
        let facing = if frame.is_some() {
            [None; 2]
        } else {
            facing_sides(
                [targets[0] - centers[0], targets[1] - centers[1]],
                face_preference,
                label.is_some(),
            )
        };
        let mut label_passes = [None; 2];
        let mut label_pass_count = 0usize;
        if let Some(label) = label {
            for pass in LabelPass::candidates(label, centers, margin) {
                if frame.is_none_or(|frame| containment::encloses(frame, pass.bridge()))
                    && pass.clear(walls, occurrence, margin, work)?
                    && reserved.map_or(Ok(true), |reserved| {
                        reserved.clear_box(pass.bridge().inflate(margin, margin), work)
                    })?
                {
                    label_passes[label_pass_count] = Some(pass);
                    label_pass_count += 1;
                }
            }
        } else {
            label_pass_count = 1;
        }
        if label_pass_count == 0 {
            return Ok(None);
        }
        let label_passes = &label_passes[..label_pass_count];
        let mut ends = [Vec::new(), Vec::new()];
        for (slot, node) in bodies.into_iter().enumerate() {
            let shape = &layout.shape_geometries[node as usize];
            let bounds = bounds[slot];
            let marker = markers[slot];
            let inward = enclosing_slot == Some(slot);
            let half_width = marker.map_or(0.0, |marker| marker.routing.width / 2.0);
            let stroke_clearance = separation::pair_min_clearance(
                placement.stroke_width,
                placement.stroke_width,
                margin,
            );
            let min_port_pitch = minimum_pitch(margin).max(stroke_clearance);
            let inset = (half_width + margin).max(min_port_pitch / 2.0);
            let pitch = (2.0 * half_width + margin).max(min_port_pitch);
            let title = if reserved.is_some() || inward {
                group_title_wall[node as usize].map(|rect| rect.inflate(margin, margin))
            } else {
                None
            };
            for side in SIDES {
                if (constraints.forbidden[slot] & (1u8 << (side as u8))) != 0 {
                    continue;
                }
                let face = face_span(bounds, side);
                let retry = reserved
                    .into_iter()
                    .flat_map(|_| retry_contacts(face, inset, pitch));
                // A wide caption can cover every inset port while leaving a flat shoulder free.
                let shoulders = match (&shape.boundary, repairing) {
                    (BlockShapeBoundary::Rectangle { radius, .. }, true) => {
                        let lo = (face[0] + radius).next_up();
                        let hi = (face[1] - radius).next_down();
                        (lo <= hi).then_some([lo, hi])
                    }
                    _ => None,
                };
                // A narrow curved outline can have a usable port beside its text even
                // when the center and all evenly spaced retries are covered by that text.
                let beside_text = title.map(|rect| {
                    let [lo, hi] = face_span(rect, side);
                    [(lo - half_width).next_down(), (hi + half_width).next_up()]
                });
                let center = across_coordinate(centers[slot], side);
                let projection = frame
                    .map(|_| across_coordinate(targets[slot], side))
                    .or_else(|| {
                        constraints.preferred[slot]
                            .filter(|&(pref_side, _)| pref_side == side)
                            .map(|(_, coord)| coord)
                    });
                for across in face_contacts(center, projection, retry, shoulders, beside_text) {
                    work.charge_adapter(contact_work(shape))?;
                    if let Some(terminal) =
                        Terminal::new(shape, bounds, side, marker, margin, Some(across), inward)
                        && frame.is_none_or(|frame| frame.contains(knot_point(terminal.anchor)))
                        && terminal.clear(walls, node, margin, parallel_spacing(margin), work)?
                        && reserved.map_or(Ok(true), |reserved| {
                            reserved.clear(&terminal, node, margin, placement.stroke_width, work)
                        })?
                    {
                        let mut elbows = [true; 2];
                        for (clear, pass) in elbows.iter_mut().zip(label_passes) {
                            if let Some(pass) = pass {
                                *clear = has_clear_elbow(
                                    terminal.anchor(),
                                    pass.0[slot],
                                    walls,
                                    margin,
                                    work,
                                )?;
                            }
                        }
                        work.try_reserve_vec(&mut ends[slot], 1)?;
                        ends[slot].push((terminal, elbows));
                    }
                }
            }
        }
        let [starts, finishes] = &ends;
        // One retry samples a fixed stencil on each face. Charge even the pairs
        // discarded before scoring so crowded faces cannot bypass the work budget.
        work.charge_adapter(work.checked_mul(
            work.checked_mul(starts.len(), finishes.len())?,
            label_passes.len(),
        )?)?;
        let pair = starts
            .iter()
            .enumerate()
            .flat_map(|(a, (start, start_elbows))| {
                let passes = label_passes;
                finishes
                    .iter()
                    .enumerate()
                    .filter(move |(_, (end, _))| clear_pair(start, end, margin))
                    .flat_map(move |(b, (end, end_elbows))| {
                        passes
                            .iter()
                            .enumerate()
                            .filter(move |(_, label)| {
                                label.is_none_or(|pass| {
                                    label_clears_markers(
                                        pass.bridge().inflate(margin, margin),
                                        start,
                                        end,
                                    )
                                })
                            })
                            .map(move |(p, &label)| {
                                // Facing contacts are useful only when their runways do not pass
                                // one another. Otherwise the straight painter loses its diagonal.
                                let backtracking = label.is_none()
                                    && backtracking_ends(start.anchor(), end.anchor()) > 0;
                                let escapes = soft_frame.map_or(0, |frame| {
                                    usize::from(!frame.contains(knot_point(start.anchor)))
                                        + usize::from(!frame.contains(knot_point(end.anchor)))
                                });
                                let away =
                                    usize::from(facing[0].is_some_and(|side| side != start.side))
                                        + usize::from(
                                            facing[1].is_some_and(|side| side != end.side),
                                        );
                                let detours =
                                    usize::from(!start_elbows[p]) + usize::from(!end_elbows[p]);
                                (
                                    (backtracking, escapes, detours, away),
                                    score(start, end, label),
                                    a,
                                    b,
                                    label,
                                )
                            })
                    })
            })
            .min_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)));
        Ok(pair.map(|(_, _, a, b, label)| {
            let [mut starts, mut finishes] = ends;
            let ends = [starts.swap_remove(a).0, finishes.swap_remove(b).0];
            Request {
                placement,
                ends,
                label,
            }
        }))
    };
    let mut requests = work.try_vec_with_capacity(placements.len())?;
    let mut candidate = work.try_filled(model.edges.len(), false)?;
    for &placement in &placements {
        work.charge_adapter(1)?;
        if !placement.is_loop()
            && solved[placement.occurrence].is_none()
            && let Some(request) = choose_request(
                placement,
                None,
                WallSearch::with_index(&walls, &fixed_index),
                None,
                false,
                FaceConstraints::default(),
                work,
            )?
        {
            candidate[placement.occurrence] = true;
            requests.push(request);
        }
    }
    let mut seating_walls = walls;
    work.charge_adapter(model.edges.len())?;
    for (occurrence, (is_candidate, route)) in candidate.into_iter().zip(&solved).enumerate() {
        if !is_candidate && route.is_none() && grid.has_placement(occurrence) {
            let fallback_edge = grid.get(occurrence, work)?;
            work.try_reserve_vec(&mut seating_walls, 3)?;
            seating_walls.extend(fallback_edge.safe_walls());
        }
    }
    // Cap bypass endpoints assigned to a face whose outward turn corridor is too narrow to carry
    // all of them with positive ink clearance, spilling the excess to alternate faces before
    // spreading and routing.
    let mut spilled_forbidden = work.try_filled(requests.len(), [0u8; 2])?;
    if requests.len() >= 2 {
        let cap = work.checked_mul(requests.len(), 2)?;
        work.charge_adapter(cap)?;
        let mut blocked_ends = work.try_vec_with_capacity(cap)?;
        for (req_idx, request) in requests.iter().enumerate() {
            if request.placement.enclosure().is_some()
                || !grid.is_blocked(request.placement.occurrence, work)?
            {
                continue;
            }
            for (slot, end) in request.ends.iter().enumerate() {
                blocked_ends.push((
                    request.placement.bodies[slot],
                    end.side as u8,
                    req_idx,
                    slot,
                    end.side,
                ));
            }
        }
        let levels = blocked_ends
            .len()
            .checked_ilog2()
            .map_or(0, |n| n as usize + 1);
        work.charge_adapter(work.checked_mul(blocked_ends.len(), levels)?)?;
        blocked_ends.sort_unstable_by_key(|&(node, side_key, req_idx, slot, _)| {
            (node, side_key, req_idx, slot)
        });
        let corridor_walls = WallSearch::with_index(&seating_walls, &fixed_index);
        for face in blocked_ends.chunk_by(|a, b| a.0 == b.0 && a.1 == b.1) {
            if face.len() < 2 {
                continue;
            }
            let (node, _, _, _, side) = face[0];
            let b = bounds[node as usize];
            let max_runway = face
                .iter()
                .map(|&(_, _, req_idx, slot, _)| runway(requests[req_idx].ends[slot].marker))
                .fold(0.0, f64::max);
            let max_stroke = face
                .iter()
                .map(|&(_, _, req_idx, _, _)| requests[req_idx].placement.stroke_width.max(0.0))
                .fold(0.0, f64::max);
            let pair_clearance = separation::pair_min_clearance(max_stroke, max_stroke, margin);
            let wall_pad = margin.max(max_stroke / 2.0 + 0.5);
            let d_anchor = max_runway + margin;
            let max_reach = d_anchor + (face.len() as f64) * pair_clearance + wall_pad;
            let inset_span = |lo: f64, hi: f64| {
                if lo + margin < hi - margin {
                    (lo + margin, hi - margin)
                } else {
                    (lo, hi)
                }
            };
            let slab = match side {
                Side::Right => {
                    let (y0, y1) = inset_span(b.y0, b.y1);
                    Rect::new(b.x1, y0, b.x1 + max_reach, y1)
                }
                Side::Left => {
                    let (y0, y1) = inset_span(b.y0, b.y1);
                    Rect::new(b.x0 - max_reach, y0, b.x0, y1)
                }
                Side::Bottom => {
                    let (x0, x1) = inset_span(b.x0, b.x1);
                    Rect::new(x0, b.y1, x1, b.y1 + max_reach)
                }
                Side::Top => {
                    let (x0, x1) = inset_span(b.x0, b.x1);
                    Rect::new(x0, b.y0 - max_reach, x1, b.y0)
                }
            };
            let mut d_wall = f64::INFINITY;
            let _ = corridor_walls.clear(
                slab,
                0.0,
                |wall| {
                    if let ObstacleOwner::Node(body) = wall.owner
                        && body != node
                        && intersects(slab, wall.rect)
                    {
                        let dist = match side {
                            Side::Right => wall.rect.x0 - b.x1,
                            Side::Left => b.x0 - wall.rect.x1,
                            Side::Bottom => wall.rect.y0 - b.y1,
                            Side::Top => b.y0 - wall.rect.y1,
                        };
                        if dist >= 0.0 {
                            d_wall = d_wall.min(dist);
                        }
                    }
                    false
                },
                work,
            )?;
            if !d_wall.is_finite() {
                continue;
            }
            let tracks = if d_wall - margin < d_anchor {
                0
            } else {
                let corridor = (d_wall - wall_pad) - d_anchor;
                if corridor < 0.0 {
                    1
                } else {
                    1 + (corridor / pair_clearance).floor() as usize
                }
            };
            let capacity = tracks.saturating_mul(2);
            if face.len() > capacity {
                let keep_head = capacity / 2;
                let keep_tail = capacity - keep_head;
                let side_mask = 1u8 << (side as u8);
                for &(_, _, req_idx, slot, _) in &face[keep_head..face.len() - keep_tail] {
                    spilled_forbidden[req_idx][slot] |= side_mask;
                }
            }
        }
    }
    let mut kept_requests = work.try_vec_with_capacity(requests.len())?;
    let mut rejected: Vec<(Request, [u8; 2])> = Vec::new();
    for (request, forbidden) in requests.into_iter().zip(spilled_forbidden) {
        if forbidden == [0, 0] {
            kept_requests.push(request);
        } else {
            work.try_reserve_vec(&mut rejected, 1)?;
            rejected.push((request, forbidden));
        }
    }
    requests = kept_requests;
    spread_face_terminals(
        &mut requests,
        &layout.shape_geometries,
        &bounds,
        WallSearch::with_index(&seating_walls, &fixed_index),
        margin,
        work,
    )?;
    let mut admitted = work.try_vec_with_capacity(requests.len())?;
    for request in requests {
        if request.clear(
            WallSearch::with_index(&seating_walls, &fixed_index)
                .with_exterior(request.placement, &bounds),
            &reserved,
            margin,
            work,
        )? {
            reserved.reserve(&request, margin, work)?;
            admitted.push(request);
        } else {
            work.try_reserve_vec(&mut rejected, 1)?;
            rejected.push((request, [0, 0]));
        }
    }
    for (original, forbidden) in rejected {
        let mut chosen = choose_request(
            original.placement,
            None,
            WallSearch::with_index(&seating_walls, &fixed_index),
            Some(&reserved),
            false,
            FaceConstraints {
                forbidden,
                preferred: [None, None],
            },
            work,
        )?;
        if chosen.is_none() && forbidden != [0, 0] {
            chosen = choose_request(
                original.placement,
                None,
                WallSearch::with_index(&seating_walls, &fixed_index),
                Some(&reserved),
                false,
                FaceConstraints::default(),
                work,
            )?;
        }
        if let Some(request) = chosen {
            reserved.reserve(&request, margin, work)?;
            admitted.push(request);
        } else {
            let fallback_edge = grid.get(original.placement.occurrence, work)?;
            work.try_reserve_vec(&mut seating_walls, 3)?;
            seating_walls.extend(fallback_edge.safe_walls());
        }
    }
    // Inner branches take their short corridors first. A farther branch can then leave the
    // shared face before crossing over to its lane instead of sealing off a nearer destination.
    let levels = admitted.len().checked_ilog2().map_or(0, |n| n as usize + 1);
    work.charge_adapter(work.checked_mul(admitted.len(), levels)?)?;
    admitted.sort_unstable_by(|a, b| {
        a.score()
            .total_cmp(&b.score())
            .then_with(|| a.placement.occurrence.cmp(&b.placement.occurrence))
    });
    // Defer a later branch when a bypass already precedes it on the same fan face.
    // Otherwise the direct pass can seal the inner lane before the nearer branch uses it.
    let face_budget = work.checked_mul(admitted.len(), 2)?;
    work.charge_adapter(face_budget)?;
    let mut bypass_faces: HashSet<(u32, u8, Option<u32>, usize)> =
        work.try_hash_set(face_budget)?;
    let mut bypasses = Vec::new();
    let mut direct = Vec::new();
    for request in admitted {
        let faces = [0, 1].map(|slot| {
            (
                request.placement.bodies[slot],
                request.ends[slot].side as u8,
                request.placement.enclosure(),
                slot,
            )
        });
        let defer = faces.iter().any(|face| bypass_faces.contains(face))
            || grid.is_blocked(request.placement.occurrence, work)?;
        if defer {
            bypass_faces.extend(faces);
            work.try_reserve_vec(&mut bypasses, 1)?;
            bypasses.push(request);
        } else {
            work.try_reserve_vec(&mut direct, 1)?;
            direct.push(request);
        }
    }
    let draft_wall_start = seating_walls.len();
    let bypass_markers = work.checked_mul(bypasses.len(), 2)?;
    work.charge_adapter(bypass_markers)?;
    work.try_reserve_vec(&mut seating_walls, bypass_markers)?;
    seating_walls.extend(bypasses.iter().flat_map(Request::marker_walls).flatten());
    solve_requests(
        direct,
        &seating_walls,
        (edge_sep, route_style),
        false,
        (&frames, &bounds),
        &mut solved,
        work,
    )?;
    seating_walls.truncate(draft_wall_start);
    let solved_markers = work.checked_mul(solved.len(), 2)?;
    work.charge_adapter(solved_markers)?;
    work.try_reserve_vec(&mut seating_walls, solved_markers)?;
    seating_walls.extend(
        solved
            .iter()
            .flatten()
            .filter(|route| !route.reserved_shaft)
            .flat_map(|route| route.request.marker_walls())
            .flatten(),
    );
    solve_requests(
        bypasses,
        &seating_walls,
        (edge_sep, route_style),
        true,
        (&frames, &bounds),
        &mut solved,
        work,
    )?;
    seating_walls.truncate(draft_wall_start);
    fallback::restore(&mut solved, &mut grid, margin, work)?;
    let rounded = matches!(route_style, RouteStyle::Rounded(_));
    let active_walls = |solved: &[Option<SolvedRequest>],
                        captions: &[Option<LayoutLabel>],
                        grid: &mut fallback::LazyGridEdges<'_>,
                        fallback_to_grid_label: bool,
                        work: &mut OperationLayoutWorkControl|
     -> Result<Vec<Wall>> {
        let base_cap = work.checked_add(node_wall_count, work.checked_mul(solved.len(), 3)?)?;
        work.charge_adapter(base_cap)?;
        let caption_outset = if fallback_to_grid_label {
            typography.canvas_caption_outset()
        } else {
            0.0
        };
        let mut walls = work.try_vec_with_capacity(base_cap)?;
        walls.extend_from_slice(&seating_walls[..node_wall_count]);
        for (placement, plan) in &loop_plans {
            let wall_count = plan.walls(placement.occurrence, caption_outset).count();
            work.try_reserve_vec(&mut walls, wall_count)?;
            for wall in plan.walls(placement.occurrence, caption_outset) {
                work.charge_adapter(1)?;
                walls.push(wall);
            }
        }
        work.try_reserve_vec(&mut walls, placements.len())?;
        for placement in &placements {
            let occurrence = placement.occurrence;
            if placed_loops[occurrence] {
                // The loop plan already reserved the caption at its new position.
                continue;
            }
            let is_solved = solved[occurrence].is_some();
            let grid_label = layout.edges[placement.index].label.as_ref();
            let blocked_grid = if !is_solved && grid_label.is_some() {
                grid.is_blocked(occurrence, work)?
            } else {
                false
            };
            if let Some(wall) = active_caption_wall(
                occurrence,
                captions[occurrence].as_ref(),
                grid_label,
                is_solved,
                blocked_grid,
                fallback_to_grid_label,
            ) {
                walls.push(wall.outset(caption_outset));
            }
        }
        work.try_reserve_vec(&mut walls, work.checked_mul(solved.len(), 2)?)?;
        for (occurrence, route) in solved.iter().enumerate() {
            let markers = match route {
                Some(route) => route.request.marker_walls(),
                None if grid.has_placement(occurrence) => {
                    let fallback_edge = grid.get(occurrence, work)?;
                    if fallback_to_grid_label {
                        fallback_edge.rendered_markers()
                    } else {
                        fallback_edge.safe_markers()
                    }
                }
                None => [None; 2],
            };
            walls.extend(markers.into_iter().flatten());
        }
        for route in solved.iter().flatten().filter(|route| route.reserved_shaft) {
            work.charge_adapter(route.points.len())?;
            work.try_reserve_vec(&mut walls, route.points.len())?;
            walls.extend(route.shafts());
        }
        Ok(walls)
    };
    let mut label_walls = active_walls(&solved, &captions, &mut grid, false, work)?;
    // Settle shaft positions before measuring caption seats against them.
    let mut wall_index = separation::separate(
        &mut solved,
        &label_walls,
        (&frames, &bounds),
        (route_style, margin),
        work,
    )?;
    // If parallel segments still violate ink clearance inside an over-subscribed corridor after
    // shaft separation, re-seat the most conflicted route onto an uncongested terminal face.
    let mut overlaps = separation::parallel_overlaps(&solved, margin, work)?;
    if !overlaps.is_empty() {
        let side_bit = |side: Side| 1u8 << (side as u8);
        let overlap_rank = |entries: &[separation::ParallelOverlap]| -> (usize, u64) {
            let total: f64 = entries.iter().map(|entry| entry.overlap.max(0.0)).sum();
            (entries.len(), (total * 1024.0).round() as u64)
        };
        let mut forbidden = work.try_filled(model.edges.len(), [0u8; 2])?;
        let mut exhausted = work.try_filled(model.edges.len(), false)?;
        let max_repairs = work.checked_mul(placements.len(), 3)?;
        let mut repairs = 0usize;
        while !overlaps.is_empty() && repairs < max_repairs {
            work.charge_adapter(overlaps.len())?;
            let mut counts = work.try_filled(model.edges.len(), 0usize)?;
            let mut slot_flags = work.try_filled(model.edges.len(), [false; 2])?;
            for entry in &overlaps {
                for (&edge, &slots) in entry.edges.iter().zip(&entry.terminal_slots) {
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
                let Some(request) = choose_request(
                    placement,
                    None,
                    WallSearch::with_index(&repair_walls, &repair_index),
                    Some(&repair_reserved),
                    true,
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
                    (edge_sep, route_style),
                    false,
                    (&frames, &bounds),
                    &mut solved,
                    work,
                )?;
                let Some(candidate_route) = solved[occurrence].as_ref() else {
                    continue;
                };
                let candidate_markers = candidate_route.request.marker_walls();
                let base_wall_len = repair_walls.len();
                work.try_reserve_vec(&mut repair_walls, 2)?;
                repair_walls.extend(candidate_markers.into_iter().flatten());
                let mut undo = separation::ShiftUndo::new();
                let _ = separation::separate_with_undo(
                    &mut solved,
                    &repair_walls,
                    (&frames, &bounds),
                    (route_style, margin),
                    Some(&mut undo),
                    work,
                )?;
                let candidate_overlaps = separation::parallel_overlaps(&solved, margin, work)?;
                if overlap_rank(&candidate_overlaps) < before_rank {
                    label_walls = repair_walls;
                    wall_index = None;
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
    let mut shafts = Vec::new();
    for route in solved.iter().flatten() {
        work.charge_adapter(route.points.len())?;
        work.try_reserve_vec(&mut shafts, route.points.len())?;
        shafts.extend(route.shafts());
    }
    let mut shaft_index = None;
    work.charge_adapter(placements.len())?;
    for &placement in &placements {
        let occurrence = placement.occurrence;
        if placed_loops[occurrence] || captions[occurrence].is_some() {
            continue;
        }
        let frame = placement.enclosure().map(|body| frames[body as usize]);
        let edge = &layout.edges[placement.index];
        if placement.is_loop() {
            // Crowded self-loop fallback: preserve grid path, but displace any colliding caption.
            if let Some(displaced) = captions::seat_fallback(
                edge,
                placement,
                &bounds,
                &label_walls,
                &shafts,
                true,
                (margin, frame),
                work,
            )? {
                work.try_reserve_vec(&mut label_walls, 1)?;
                label_walls.push(Wall::label(&displaced, occurrence));
                captions[occurrence] = Some(displaced);
            }
            continue;
        }
        let blocked_grid = if solved[occurrence].is_none() {
            grid.is_blocked(occurrence, work)?
        } else {
            false
        };
        if let Some(route) = &solved[occurrence] {
            let Some(label) = &edge.label else { continue };
            let wall_index = match &wall_index {
                Some(index) => index,
                None => wall_index.insert(WallSearch::build(&label_walls, work)?),
            };
            let shaft_index = match &shaft_index {
                Some(index) => index,
                None => shaft_index.insert(WallSearch::build(&shafts, work)?),
            };
            if let Some(caption) = captions::seat_on_route(
                &route.points,
                label,
                occurrence,
                WallSearch::with_index(&label_walls, wall_index).with_exterior(placement, &bounds),
                WallSearch::with_index(&shafts, shaft_index),
                (margin, frame),
                work,
            )? {
                work.try_reserve_vec(&mut label_walls, 1)?;
                label_walls.push(Wall::label(&caption, occurrence));
                captions[occurrence] = Some(caption);
                continue;
            }
        } else if !blocked_grid {
            // Unblocked fallback: keep the grid caption unless it collides with nodes,
            // markers, or another edge's caption.
            let base = label_walls.len();
            work.try_reserve_vec(&mut label_walls, 2)?;
            label_walls.extend(placement.exterior_walls(&bounds).into_iter().flatten());
            let displaced = captions::seat_fallback(
                edge,
                placement,
                &bounds,
                &label_walls,
                &shafts,
                false,
                (margin, frame),
                work,
            )?;
            label_walls.truncate(base);
            if let Some(displaced) = displaced {
                work.charge_adapter(label_walls.len())?;
                label_walls.retain(|wall| wall.owner != ObstacleOwner::EdgeLabel(occurrence));
                work.try_reserve_vec(&mut label_walls, 1)?;
                label_walls.push(Wall::label(&displaced, occurrence));
                wall_index = None;
                captions[occurrence] = Some(displaced);
            }
            continue;
        }
        // A route with no nearby caption seat (or a blocked grid fallback) needs a clear
        // bridge of its own. Exclude the current route's draft footprints during that retry.
        work.charge_adapter(work.checked_add(label_walls.len(), solved.len())?)?;
        let mut repair_walls =
            work.try_vec_with_capacity(work.checked_add(label_walls.len(), 3)?)?;
        repair_walls.extend(label_walls.iter().copied().filter(
            |wall| !matches!(wall.owner, ObstacleOwner::Marker(owner, _) if owner == occurrence),
        ));
        let mut reserved = Reservations::default();
        for route in solved.iter().flatten() {
            if route.request.placement.occurrence != occurrence {
                reserved.reserve(&route.request, margin, work)?;
            }
        }
        let base = repair_walls.len();
        repair_walls.extend(placement.exterior_walls(&bounds).into_iter().flatten());
        let caption = captions::seat(edge, placement, &bounds, &repair_walls, margin, work)?
            .filter(|label| {
                frame.is_none_or(|frame| {
                    containment::encloses(frame, label_box(label).inflate(margin, margin))
                })
            });
        repair_walls.truncate(base);
        let label = caption.as_ref().or(edge.label.as_ref());
        let repair_index = WallSearch::build(&repair_walls, work)?;
        if let Some(request) = choose_request(
            placement,
            label,
            WallSearch::with_index(&repair_walls, &repair_index),
            Some(&reserved),
            true,
            FaceConstraints::default(),
            work,
        )? {
            repair_walls.extend(label.map(|label| Wall::label(label, occurrence)));
            let draft = solved[occurrence].take();
            let mut single = work.try_vec_with_capacity(1)?;
            single.push(request);
            let prefer_clearance = grid.is_blocked(occurrence, work)?;
            solve_requests(
                single,
                &repair_walls,
                (edge_sep, route_style),
                prefer_clearance,
                (&frames, &bounds),
                &mut solved,
                work,
            )?;
            if let Some(route) = &solved[occurrence] {
                captions[occurrence] = caption.or_else(|| edge.label.clone());
                label_walls = repair_walls;
                work.try_reserve_vec(&mut label_walls, 2)?;
                label_walls.extend(route.request.marker_walls().into_iter().flatten());
                work.charge_adapter(work.checked_add(shafts.len(), route.points.len())?)?;
                shafts.retain(|shaft| shaft.owner != ObstacleOwner::EdgeLabel(occurrence));
                work.try_reserve_vec(&mut shafts, route.points.len())?;
                shafts.extend(route.shafts());
                // A successful repair replaces marker walls and shafts within the indexed prefixes.
                wall_index = None;
                shaft_index = None;
                continue;
            }
            solved[occurrence] = draft;
        }
        if solved[occurrence].is_some() {
            let base = label_walls.len();
            work.try_reserve_vec(&mut label_walls, 2)?;
            label_walls.extend(placement.exterior_walls(&bounds).into_iter().flatten());
            let displaced = captions::seat_fallback(
                edge,
                placement,
                &bounds,
                &label_walls,
                &shafts,
                false,
                (margin, frame),
                work,
            )?;
            label_walls.truncate(base);
            if let Some(label) = displaced.as_ref().or(edge.label.as_ref()) {
                work.try_reserve_vec(&mut label_walls, 1)?;
                label_walls.push(Wall::label(label, occurrence));
            }
            if let Some(displaced) = displaced {
                captions[occurrence] = Some(displaced);
            }
        } else {
            // Genuine fallback path: preserve the semantic edge on its grid path, while
            // keeping its rendered markers and displaced caption registered in the shared scene.
            let fallback_markers = if grid.has_placement(occurrence) {
                grid.get(occurrence, work)?.rendered_markers()
            } else {
                [None; 2]
            };
            work.try_reserve_vec(&mut label_walls, 2)?;
            label_walls.extend(fallback_markers.into_iter().flatten());
            let base = label_walls.len();
            work.try_reserve_vec(&mut label_walls, 2)?;
            label_walls.extend(placement.exterior_walls(&bounds).into_iter().flatten());
            let displaced = captions::seat_fallback(
                edge,
                placement,
                &bounds,
                &label_walls,
                &shafts,
                blocked_grid,
                (margin, frame),
                work,
            )?;
            label_walls.truncate(base);
            if let Some(label) = displaced.as_ref().or(edge.label.as_ref()) {
                work.try_reserve_vec(&mut label_walls, 1)?;
                label_walls.push(Wall::label(label, occurrence));
            }
            if let Some(displaced) = displaced {
                captions[occurrence] = Some(displaced);
            }
        }
    }
    let clearance = if rounded {
        let active = active_walls(&solved, &captions, &mut grid, true, work)?;
        let mut walls = work.try_vec_with_capacity(active.len())?;
        walls.extend(active.into_iter().map(|wall| (wall.rect, wall.owner)));
        let levels = walls.len().checked_ilog2().map_or(0, |n| n as usize + 1);
        work.charge_adapter(work.checked_mul(walls.len(), levels)?)?;
        Some(
            Clearance::new(walls).map_err(|error| crate::Error::InvalidModel {
                message: format!("Block route clearance: {error}"),
            })?,
        )
    } else {
        None
    };
    work.charge_adapter(solved.len())?;
    let mut routes = work.try_vec_with_capacity(model.edges.len())?;
    routes.resize_with(model.edges.len(), || None);
    let mut was_solved = work.try_vec_with_capacity(solved.len())?;
    was_solved.extend(solved.iter().map(Option::is_some));
    // A rough shaft has different geometry after its jitter is generated during emission.
    if edge_style == Some(EdgeStyle::Sketch) || typography.css_binding().is_hand_drawn() {
        recorded = None;
    }
    if let Some(shafts) = recorded.as_deref_mut() {
        work.charge_adapter(model.edges.len())?;
        *shafts = work.try_vec_with_capacity(model.edges.len())?;
        shafts.resize_with(model.edges.len(), Vec::new);
    }
    let mut updates = work.try_vec_with_capacity(work.checked_add(
        work.checked_add(solved.len(), loop_plans.len())?,
        placements.len(),
    )?)?;
    let mut scratch = route_paint::RoutePaintScratch::default();
    let mut paint_declined = false;
    for slot in &mut solved {
        let Some(route) = slot else { continue };
        work.charge_adapter(route.points.len())?;
        let placement = route.request.placement;
        let [from, to] = placement.bodies.map(Endpoint::Node);
        let guard = clearance.as_ref().map(|clearance| {
            clearance.for_edge(
                placement.occurrence,
                (from, to),
                Vec2::ZERO,
                placement.stroke_width / 2.0,
            )
        });
        let shaft = recorded
            .as_deref_mut()
            .map(|shafts| &mut shafts[placement.occurrence]);
        let painted = route.paint(route_style, guard, &mut scratch, shaft)?;
        if let Some(shafts) = recorded.as_deref() {
            work.charge_adapter(shafts[placement.occurrence].len())?;
        }
        if painted.is_none() {
            *slot = None;
            paint_declined = true;
        }
        routes[placement.occurrence] = painted;
    }
    if paint_declined {
        fallback::restore(&mut solved, &mut grid, margin, work)?;
        // Any route declined during paint or evicted by fallback restore now renders via its
        // grid path; reset its route-seated caption and re-seat if its grid caption collides.
        work.charge_adapter(placements.len())?;
        for &placement in &placements {
            let occurrence = placement.occurrence;
            if was_solved[occurrence] && solved[occurrence].is_none() {
                captions[occurrence] = None;
            }
        }
        let mut fallback_walls = active_walls(&solved, &captions, &mut grid, true, work)?;
        let mut fallback_shafts = Vec::new();
        for route in solved.iter().flatten() {
            work.charge_adapter(route.points.len())?;
            work.try_reserve_vec(&mut fallback_shafts, route.points.len())?;
            fallback_shafts.extend(route.shafts());
        }
        work.charge_adapter(placements.len())?;
        for &placement in &placements {
            let occurrence = placement.occurrence;
            if !was_solved[occurrence] || solved[occurrence].is_some() || placed_loops[occurrence] {
                continue;
            }
            let edge = &layout.edges[placement.index];
            if edge.label.is_none() {
                continue;
            }
            let blocked_grid = if placement.is_loop() {
                true
            } else {
                grid.is_blocked(occurrence, work)?
            };
            let frame = placement.enclosure().map(|body| frames[body as usize]);
            let base = fallback_walls.len();
            work.try_reserve_vec(&mut fallback_walls, 2)?;
            fallback_walls.extend(placement.exterior_walls(&bounds).into_iter().flatten());
            let displaced = captions::seat_fallback(
                edge,
                placement,
                &bounds,
                &fallback_walls,
                &fallback_shafts,
                blocked_grid,
                (margin, frame),
                work,
            )?;
            fallback_walls.truncate(base);
            if let Some(displaced) = displaced {
                work.charge_adapter(fallback_walls.len())?;
                fallback_walls.retain(|wall| wall.owner != ObstacleOwner::EdgeLabel(occurrence));
                work.try_reserve_vec(&mut fallback_walls, 1)?;
                fallback_walls.push(Wall::label(&displaced, occurrence));
                captions[occurrence] = Some(displaced);
            }
        }
    }
    drop(grid);
    work.charge_adapter(work.checked_add(solved.len(), placements.len())?)?;
    for (solved, painted) in solved.into_iter().zip(&mut routes) {
        let Some(solved) = solved else {
            *painted = None;
            continue;
        };
        let placement = solved.request.placement;
        let mut points = work.try_vec_with_capacity(solved.points.len())?;
        points.extend(
            solved
                .points
                .into_iter()
                .map(|point| layout_point(knot_point(point))),
        );
        updates.push((
            placement.index,
            Some(points),
            captions[placement.occurrence].take(),
        ));
    }
    for &placement in &placements {
        if let Some(caption) = captions[placement.occurrence].take() {
            updates.push((placement.index, None, Some(caption)));
        }
    }
    for (placement, plan) in loop_plans {
        routes[placement.occurrence] = Some(plan.route);
        updates.push((placement.index, Some(plan.points), plan.caption));
    }
    work.charge_adapter(updates.len())?;
    Ok((routes, updates))
}
