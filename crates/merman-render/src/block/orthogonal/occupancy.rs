use merman_layout_shoal::geom::BoundsIndex;

use super::{
    BlockOrthogonalRoute, EdgeLayoutUpdate, EdgePlacement, LayoutLabel, LayoutPoint,
    OperationLayoutWorkControl, Point, Rect, Reservations, Result, SolvedRequest,
    fallback::GridEdge, knot_point, layout_point, loops::LoopPlan, rect_bounds, to_point,
};

pub(super) enum Candidate<'a> {
    Solved(&'a SolvedRequest, BlockOrthogonalRoute, Option<LayoutLabel>),
    Loop(LoopPlan),
    Grid(GridEdge, Option<LayoutLabel>),
}

pub(super) struct RouteOccupancy {
    pub(super) draft: Reservations,
    routes: Vec<Option<BlockOrthogonalRoute>>,
    updates: Vec<EdgeLayoutUpdate>,
    markers: BoundsIndex,
}

impl RouteOccupancy {
    pub(super) fn new(occurrences: usize, work: &mut OperationLayoutWorkControl) -> Result<Self> {
        work.charge_adapter(occurrences)?;
        let mut routes = work.try_vec_with_capacity(occurrences)?;
        routes.resize_with(occurrences, || None);
        Ok(Self {
            draft: Reservations::default(),
            routes,
            updates: work.try_vec_with_capacity(occurrences)?,
            markers: BoundsIndex::default(),
        })
    }

    pub(super) fn admit(
        &mut self,
        placement: EdgePlacement,
        candidate: Candidate<'_>,
        ancestor: Option<Rect>,
        expected_markers: usize,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<bool> {
        let (painted, points, caption, markers) = match candidate {
            Candidate::Solved(solved, route, caption) => {
                work.charge_adapter(solved.points.len())?;
                let mut points = work.try_vec_with_capacity(solved.points.len())?;
                points.extend(
                    solved
                        .points
                        .iter()
                        .copied()
                        .map(knot_point)
                        .map(layout_point),
                );
                (
                    Some(route),
                    Some(points),
                    caption,
                    solved.request.marker_walls(),
                )
            }
            Candidate::Loop(plan) => {
                let mut markers = [None, None];
                for (slot, &wall) in markers.iter_mut().zip(plan.marker_walls()) {
                    *slot = Some(wall);
                }
                (Some(plan.route), Some(plan.points), plan.caption, markers)
            }
            Candidate::Grid(grid, caption) => {
                if grid.blocked {
                    return Ok(false);
                }
                (None, None, caption, grid.markers)
            }
        };
        work.charge_adapter(points.as_ref().map_or(1, Vec::len))?;
        if markers.iter().flatten().count() != expected_markers
            || painted
                .as_ref()
                .is_some_and(|route| !paint_is_valid(route, ancestor))
            || points
                .as_deref()
                .is_some_and(|points| !contains_route(ancestor, points))
        {
            return Ok(false);
        }

        let claims = markers.map(|wall| wall.map(|wall| wall.rect));
        if claims.iter().flatten().any(|rect| !rect.is_finite()) {
            return Ok(false);
        }
        let claims = claims.map(|rect| rect.map(marker_occupancy));
        for &marker in claims.iter().flatten() {
            if self
                .markers
                .any_overlap(rect_bounds(marker), work)
                .map_err(|error| work.map_shoal_error(error))?
            {
                return Ok(false);
            }
        }
        if let [Some(first), Some(second)] = claims
            && first.intersect(second).area() > 0.0
        {
            return Ok(false);
        }
        work.try_reserve_vec(&mut self.updates, 1)?;

        for marker in claims.into_iter().flatten() {
            self.markers
                .insert(rect_bounds(marker), work)
                .map_err(|error| work.map_shoal_error(error))?;
        }
        self.routes[placement.occurrence] = painted;
        self.updates.push((placement.index, points, caption));
        Ok(true)
    }

    pub(super) fn finish(self) -> (Vec<Option<BlockOrthogonalRoute>>, Vec<EdgeLayoutUpdate>) {
        (self.routes, self.updates)
    }
}

fn marker_occupancy(rect: Rect) -> Rect {
    Rect::new(
        rect.x0.next_up().min(rect.x1),
        rect.y0.next_up().min(rect.y1),
        rect.x1,
        rect.y1,
    )
}

fn contains_closed(frame: Rect, point: Point) -> bool {
    let scale = [frame.x0, frame.y0, frame.x1, frame.y1, point.x, point.y]
        .into_iter()
        .map(f64::abs)
        .fold(1.0_f64, f64::max);
    let tolerance = 1e-6_f64.max(16.0 * f64::EPSILON * scale);
    frame.x0 - tolerance <= point.x
        && point.x <= frame.x1 + tolerance
        && frame.y0 - tolerance <= point.y
        && point.y <= frame.y1 + tolerance
}

fn paint_is_valid(route: &BlockOrthogonalRoute, frame: Option<Rect>) -> bool {
    let bounds = &route.bounds;
    let bounds = Rect::new(bounds.min_x, bounds.min_y, bounds.max_x, bounds.max_y);
    !route.path.is_empty()
        && bounds.is_finite()
        && (bounds.width() > 0.0 || bounds.height() > 0.0)
        && route
            .marker_refs
            .iter()
            .all(|point| to_point(point).is_finite())
        && frame.is_none_or(|frame| {
            contains_closed(frame, bounds.origin())
                && contains_closed(frame, Point::new(bounds.x1, bounds.y1))
        })
}

fn contains_route(frame: Option<Rect>, points: &[LayoutPoint]) -> bool {
    points.len() >= 2
        && points.iter().all(|point| {
            let point = to_point(point);
            point.is_finite() && frame.is_none_or(|frame| contains_closed(frame, point))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use merman_render_core::Bounds;

    #[test]
    fn block_occupancy_accepts_large_coordinate_frame_contacts_but_not_escapes() {
        let frame = Rect::new(40_000_000_000.0, -80.0, 40_000_000_120.0, 80.0);
        assert_eq!(frame.x1 + 1e-6, frame.x1);
        let points = [
            LayoutPoint {
                x: frame.x0 + 10.0,
                y: frame.y1,
            },
            LayoutPoint {
                x: frame.x1,
                y: frame.y1,
            },
        ];
        let mut route = BlockOrthogonalRoute {
            path: "M40000000010,80 L40000000120,80".into(),
            bounds: Bounds {
                min_x: points[0].x,
                min_y: frame.y1,
                max_x: frame.x1,
                max_y: frame.y1,
            },
            marker_refs: points.clone(),
            markers: Default::default(),
        };
        assert!(contains_route(Some(frame), &points));
        assert!(paint_is_valid(&route, Some(frame)));

        route.bounds.max_x = frame.x1.next_up();
        assert!(paint_is_valid(&route, Some(frame)));
        route.bounds.max_x = frame.x1 + 0.25;
        let escaped = [
            points[0].clone(),
            LayoutPoint {
                x: route.bounds.max_x,
                y: frame.y1,
            },
        ];
        assert!(!contains_route(Some(frame), &escaped));
        assert!(!paint_is_valid(&route, Some(frame)));
    }
}
