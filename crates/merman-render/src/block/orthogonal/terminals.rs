//! Shape contacts, marker footprints, and their reserved terminal runways.

use super::{
    Axis, BlockEdgeMarkerGeometry, BlockRectangleKind, BlockShapeBoundary, BlockShapeGeometry,
    ObstacleOwner, OperationLayoutWorkControl, Point, Rect, Result, RouteClearance, RoutePoint,
    Side, Vec2, WallSearch, across_coordinate, face_span, intersects, knot_point, minimum_pitch,
    normal, opposite, route_paint, separation, shape_box, to_point,
};
use merman_layout_shoal::geom::Bounds;

#[derive(Clone, Copy)]
pub(super) struct Terminal {
    pub(super) contact: RoutePoint,
    pub(super) side: Side,
    pub(super) anchor: RoutePoint,
    pub(super) reference: Point,
    pub(super) marker: Option<BlockEdgeMarkerGeometry>,
    pub(super) inward: bool,
}

pub(super) type Anchor = (RoutePoint, Side);

impl Terminal {
    pub(super) fn new(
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
        let shape_bounds = shape_box(shape);
        let base_contact = to_point(&shape.face_contact(side, across)?);
        let normal = normal(side);
        let stroke_outset = if inward {
            0.0
        } else {
            (bounds.x1 - shape_bounds.x1).max(0.0)
        };
        let contact = base_contact + normal * stroke_outset;
        if inward {
            let BlockShapeBoundary::Rectangle {
                kind: BlockRectangleKind::Composite,
                radius,
                ..
            } = shape.boundary
            else {
                return None;
            };
            let [lo, hi] = face_span(shape_bounds, side);
            let inset = radius + marker.map_or(0.0, |mark| mark.routing.width / 2.0) + margin;
            if !((lo + inset)..=(hi - inset)).contains(&across) {
                return None;
            }
        } else if let Some(marker) = marker {
            let [lo, hi] = face_span(shape_bounds, side);
            let inset = marker.routing.width / 2.0 + margin;
            let face = match side {
                Side::Top | Side::Left => shape_bounds.origin(),
                Side::Bottom | Side::Right => Point::new(shape_bounds.x1, shape_bounds.y1),
            };
            // A marker can overhang the end of a flat face without entering its own outline.
            if !((lo + inset)..=(hi - inset)).contains(&across)
                && (base_contact - face).dot(normal) < 0.0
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

    pub(super) fn on_runway(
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

    pub(super) fn align_runway(&mut self, bounds: Rect, margin: f64, depth: f64) {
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

    pub(super) fn marker_bounds(&self) -> Option<Rect> {
        self.marker
            .map(|marker| marker_bounds(marker, self.reference, normal(self.direction())))
    }

    pub(super) fn lead_bounds(&self) -> Rect {
        Rect::from_points(knot_point(self.contact), knot_point(self.anchor))
    }

    pub(super) fn anchor(&self) -> Anchor {
        (self.anchor, self.direction())
    }

    pub(super) fn direction(&self) -> Side {
        if self.inward {
            opposite(self.side)
        } else {
            self.side
        }
    }

    pub(super) fn port_band(&self, margin: f64, stroke_width: f64) -> Bounds {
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

    pub(super) fn clear(
        &self,
        walls: WallSearch<'_>,
        bodies: [u32; 2],
        clearance: RouteClearance,
        lead_pitch: f64,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<bool> {
        Ok(self
            .clear_runway(
                walls,
                bodies,
                clearance,
                lead_pitch,
                knot_point(self.anchor),
                work,
            )?
            .is_some())
    }

    pub(super) fn fit_runway(
        &mut self,
        bounds: Rect,
        walls: WallSearch<'_>,
        bodies: [u32; 2],
        clearance: RouteClearance,
        lead_pitch: f64,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<bool> {
        let minimum = Self::on_runway(
            knot_point(self.contact),
            bounds,
            self.side,
            0.0,
            runway(self.marker),
            self.inward,
        );
        let Some(anchor) =
            self.clear_runway(walls, bodies, clearance, lead_pitch, minimum, work)?
        else {
            return Ok(false);
        };
        self.anchor.x = anchor.x;
        self.anchor.y = anchor.y;
        Ok(true)
    }

    fn clear_runway(
        &self,
        walls: WallSearch<'_>,
        [node, peer]: [u32; 2],
        clearance: RouteClearance,
        lead_pitch: f64,
        minimum: Point,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<Option<Point>> {
        let direction = self.direction();
        let outward = normal(direction);
        let minimum = minimum.to_vec2().dot(outward);
        let mut anchor = knot_point(self.anchor);
        let lead = self.lead_bounds();
        let marker = self.marker_bounds();
        let margin = clearance.margin;
        let clear = walls.clear(
            marker.map_or(lead, |marker| lead.union(marker)),
            clearance.node.max(lead_pitch),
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
                let lead_pad = clearance.wall_pad(wall.owner, [node, peer]);
                if close_parallel || marker.is_some_and(|marker| intersects(marker, blocked)) {
                    return true;
                }
                let halo = wall.rect.inflate(lead_pad, lead_pad);
                if !intersects(Rect::from_points(knot_point(self.contact), anchor), halo) {
                    return false;
                }
                if lead_pad == margin {
                    return true;
                }
                // Keep the contour contact and marker runway. Only the optional lead
                // beyond the runway can shorten when a foreign node closes the gap.
                let face = match direction {
                    Side::Top => -halo.y1,
                    Side::Right => halo.x0,
                    Side::Bottom => halo.y0,
                    Side::Left => -halo.x1,
                }
                .next_down();
                if face < minimum {
                    return true;
                }
                anchor += outward * (face - anchor.to_vec2().dot(outward));
                false
            },
            work,
        )?;
        Ok(clear.then_some(anchor))
    }
}

pub(super) fn marker_bounds(
    marker: BlockEdgeMarkerGeometry,
    reference: Point,
    outward: Vec2,
) -> Rect {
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

pub(super) fn runway(marker: Option<BlockEdgeMarkerGeometry>) -> f64 {
    marker.map_or(route_paint::LEAD, BlockEdgeMarkerGeometry::runway)
}
