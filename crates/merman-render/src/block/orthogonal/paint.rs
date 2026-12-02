//! Convert validated route knots and their terminal markers to painted geometry.

use super::{
    BlockOrthogonalRoute, EdgeClearance, Marker, ObstacleOwner, OperationLayoutWorkControl,
    PathSeg, Point, Rect, Request, Result, RoutePoint, RouteStyle, Terminal, Wall,
    canonical_number, canonicalize_number, knot_point, layout_point, route_paint,
};
use kurbo::Line;
use merman_render_core::route_paint::{CurveTerminals, RoutePaintError};

pub(super) struct SolvedRequest {
    pub(super) request: Request,
    pub(super) points: Vec<RoutePoint>,
    pub(super) reserved_shaft: bool,
}

impl SolvedRequest {
    pub(super) fn shafts(&self) -> impl Iterator<Item = Wall> + '_ {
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

    pub(super) fn paint(
        &self,
        style: RouteStyle,
        clearance: Option<EdgeClearance<'_>>,
        scratch: &mut route_paint::RoutePaintScratch,
        recorded: Option<&mut Vec<PathSeg>>,
        work: &mut OperationLayoutWorkControl,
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
        .paint_svg_controlled(scratch, work);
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
                return Err(work.map_shoal_error(merman_layout_shoal::LayoutError::AllocationLimit));
            }
            Err(RoutePaintError::Work(error)) => return Err(work.map_shoal_error(error.into())),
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
