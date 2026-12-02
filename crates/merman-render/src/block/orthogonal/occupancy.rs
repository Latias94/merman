use super::{
    BlockOrthogonalRoute, EdgeLayoutUpdate, EdgePlacement, LayoutLabel, LayoutPoint,
    OperationLayoutWorkControl, Rect, Reservations, Result, SolvedRequest, fallback::GridEdge,
    knot_point, layout_point, loops::LoopPlan, to_point,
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
    markers: Vec<Vec<Rect>>,
}

impl RouteOccupancy {
    pub(super) fn new(
        occurrences: usize,
        bodies: usize,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<Self> {
        work.charge_adapter(work.checked_add(occurrences, bodies)?)?;
        let mut routes = work.try_vec_with_capacity(occurrences)?;
        routes.resize_with(occurrences, || None);
        Ok(Self {
            draft: Reservations::default(),
            routes,
            updates: work.try_vec_with_capacity(occurrences)?,
            markers: work.try_filled(bodies, Vec::new())?,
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

        let claims = std::array::from_fn(|slot| {
            markers[slot].map(|wall| (placement.bodies[slot] as usize, wall.rect))
        });
        for &(body, marker) in claims.iter().flatten() {
            let occupied = &self.markers[body];
            work.charge_adapter(occupied.len())?;
            if !marker.is_finite() || occupied.iter().any(|&other| ink_overlap(marker, other)) {
                return Ok(false);
            }
        }
        if let [Some((_, first)), Some((_, second))] = claims
            && ink_overlap(first, second)
        {
            return Ok(false);
        }
        for &(body, _) in claims.iter().flatten() {
            work.try_reserve_vec(&mut self.markers[body], 2)?;
        }
        work.try_reserve_vec(&mut self.updates, 1)?;

        for (body, marker) in claims.into_iter().flatten() {
            self.markers[body].push(marker);
        }
        self.routes[placement.occurrence] = painted;
        self.updates.push((placement.index, points, caption));
        Ok(true)
    }

    pub(super) fn finish(self) -> (Vec<Option<BlockOrthogonalRoute>>, Vec<EdgeLayoutUpdate>) {
        (self.routes, self.updates)
    }
}

fn ink_overlap(first: Rect, second: Rect) -> bool {
    first.x0.max(second.x0).next_up() < first.x1.min(second.x1)
        && first.y0.max(second.y0).next_up() < first.y1.min(second.y1)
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
            let frame = frame.inflate(1e-6, 1e-6);
            frame.contains(bounds.origin()) && bounds.x1 <= frame.x1 && bounds.y1 <= frame.y1
        })
}

fn contains_route(frame: Option<Rect>, points: &[LayoutPoint]) -> bool {
    let frame = frame.map(|rect| rect.inflate(1e-6, 1e-6));
    points.len() >= 2
        && points.iter().all(|point| {
            let point = to_point(point);
            point.is_finite() && frame.is_none_or(|frame| frame.contains(point))
        })
}
