use super::{
    EdgePlacement, LabelPass, LayoutLabel, NodeClearance, OperationLayoutWorkControl, Point, Rect,
    Request, RequestSelector, Result, RouteClearance, RoutePoint, RouteStyle, SolvedRequest, Wall,
    WallSearch, containment, intersects, knot_point, label_box, separation, solve_requests,
};
use crate::model::LayoutEdge;
use kurbo::Vec2;
use merman_render_core::route_paint::ObstacleOwner;

/// Find a label seat on the finished shaft, with an adjacent seat as a fallback.
pub(super) fn seat_on_route(
    points: &[RoutePoint],
    label: &LayoutLabel,
    occurrence: usize,
    (walls, shafts, bends): (WallSearch<'_>, WallSearch<'_>, WallSearch<'_>),
    (margin, frame, shaft_outset): (f64, Option<Rect>, f64),
    work: &mut OperationLayoutWorkControl,
) -> Result<Option<LayoutLabel>> {
    let mut best = None;
    let original = Point::new(label.x, label.y);
    let Some(first) = points.first() else {
        return Ok(None);
    };
    // Any clear seat on the shaft outranks every side seat. Search the shaft
    // first so those side seats need no obstacle queries in the common case.
    for sides in [&[0.0][..], &[-1.0, 1.0][..]] {
        if matches!(best, Some(((false, false, _, _), _, _))) {
            break;
        }
        work.charge_adapter(points.len())?;
        let mut start = knot_point(*first);
        for (i, pair) in points.windows(2).enumerate() {
            let a = knot_point(pair[0]);
            let end = knot_point(pair[1]);
            let delta = end - a;
            if points.get(i + 2).is_some_and(|next| {
                let next = knot_point(*next) - end;
                delta.cross(next) == 0.0 && delta.dot(next) > 0.0
            }) {
                continue;
            }
            let travel = end - start;
            let origin = start;
            start = end;
            let length = travel.hypot();
            if length <= 2.0 * margin || !length.is_finite() {
                continue;
            }
            let axis = travel / length;
            let normal = Vec2::new(-axis.y, axis.x);
            let half_extent = |direction: Vec2| {
                (direction.x.abs() * label.width + direction.y.abs() * label.height) / 2.0
            };
            let along = half_extent(axis) + margin;
            let outside = half_extent(normal) + 2.0 * margin;
            let nearest = (original - origin).dot(axis);
            for &side in sides {
                if side == 0.0 && length < 2.0 * margin + 12.0 {
                    continue;
                }
                let lo = if side == 0.0 {
                    along.min(length / 2.0)
                } else {
                    margin
                };
                let hi = length - lo;
                // Include the original projected position for stable placement and the
                // interior of the clear run for labels whose old seat is already occupied.
                let offsets = [nearest.clamp(lo, hi), lo.midpoint(hi), lo, hi];
                for (i, &offset) in offsets.iter().enumerate() {
                    work.charge_adapter(1)?;
                    if offsets[..i].contains(&offset) {
                        continue;
                    }
                    let center = origin + axis * offset + normal * (side * outside);
                    let side_distance = side.abs();
                    let displacement = (center - original).hypot2();
                    // A candidate can only acquire a foreign-shaft penalty. Its best score
                    // is known before testing any of the walls or shafts.
                    let best_possible = (false, false, side_distance, displacement);
                    if best
                        .as_ref()
                        .is_some_and(|(old, _, _)| best_possible >= *old)
                    {
                        continue;
                    }
                    let proposed = LayoutLabel {
                        x: center.x,
                        y: center.y,
                        ..*label
                    };
                    let area = label_box(&proposed).inflate(margin, margin);
                    if frame.is_some_and(|frame| !containment::encloses(frame, area)) {
                        continue;
                    }
                    let foreign = |wall: &Wall| {
                        wall.owner != ObstacleOwner::EdgeLabel(occurrence)
                            && intersects(area, wall.rect)
                    };
                    if walls.clear(area, 0.0, foreign, work)? {
                        // A narrow channel may have no seat that clears every shaft. Only
                        // use such a seat after checking the full inventory of clear choices.
                        let shaft_area = area.inflate(shaft_outset, shaft_outset);
                        let covers_foreign = !shafts.clear(
                            shaft_area,
                            0.0,
                            |wall| {
                                wall.owner != ObstacleOwner::EdgeLabel(occurrence)
                                    && intersects(shaft_area, wall.rect)
                            },
                            work,
                        )?;
                        if best.as_ref().is_some_and(|(old, _, _)| {
                            (false, covers_foreign, side_distance, displacement) >= *old
                        }) {
                            continue;
                        }
                        // If a crossing is unavoidable, prefer to cross a straight run.
                        // Covering a foreign bend can block all of its rounded radii.
                        let covers_bend = covers_foreign
                            && !bends.clear(
                                shaft_area,
                                0.0,
                                |wall| {
                                    wall.owner != ObstacleOwner::EdgeLabel(occurrence)
                                        && intersects(shaft_area, wall.rect)
                                },
                                work,
                            )?;
                        let score = (covers_bend, covers_foreign, side_distance, displacement);
                        if score == (false, false, 0.0, 0.0) {
                            return Ok(Some(proposed));
                        }
                        if best.as_ref().is_none_or(|(old, _, _)| score < *old) {
                            best = Some((score, proposed, axis.x.abs() >= axis.y.abs()));
                        }
                    }
                }
            }
        }
    }
    let Some(((_, covers_foreign, _, _), caption, horizontal)) = best else {
        return Ok(None);
    };
    if covers_foreign
        && shaft_outset > 0.0
        && let Some(clear) = slide_clear_of_sketch(
            &caption,
            occurrence,
            horizontal,
            (walls, shafts),
            (margin, frame, shaft_outset),
            work,
        )?
    {
        return Ok(Some(clear));
    }
    Ok(Some(caption))
}

fn slide_clear_of_sketch(
    caption: &LayoutLabel,
    occurrence: usize,
    horizontal: bool,
    (walls, shafts): (WallSearch<'_>, WallSearch<'_>),
    (margin, frame, shaft_outset): (f64, Option<Rect>, f64),
    work: &mut OperationLayoutWorkControl,
) -> Result<Option<LayoutLabel>> {
    let project = |rect: Rect| {
        if horizontal {
            ([rect.x0, rect.x1], [rect.y0, rect.y1])
        } else {
            ([rect.y0, rect.y1], [rect.x0, rect.x1])
        }
    };
    let area = label_box(caption).inflate(margin, margin);
    let ([along_min, along_max], [cross_min, cross_max]) = project(area);
    let half_cross = (cross_max - cross_min) / 2.0;
    let original = cross_min.midpoint(cross_max);
    let mut occupied = Vec::new();
    for (obstacles, outset) in [(walls, 0.0), (shafts, shaft_outset)] {
        for wall in obstacles.walls() {
            work.charge_adapter(1)?;
            if wall.owner == ObstacleOwner::EdgeLabel(occurrence) {
                continue;
            }
            let ([left, right], [start, end]) = project(wall.rect.inflate(outset, outset));
            if left < along_max && along_min < right {
                work.try_reserve_vec(&mut occupied, 1)?;
                occupied.push([start - half_cross, end + half_cross]);
            }
        }
    }
    let levels = occupied.len().checked_ilog2().map_or(0, |n| n as usize + 1);
    work.charge_adapter(work.checked_mul(occupied.len(), levels)?)?;
    occupied.sort_unstable_by(|left, right| left[0].total_cmp(&right[0]));
    let shifted = closest_free(original, &occupied);
    let moved = if horizontal {
        LayoutLabel {
            y: shifted,
            ..*caption
        }
    } else {
        LayoutLabel {
            x: shifted,
            ..*caption
        }
    };
    Ok((shifted != original
        && frame.is_none_or(|frame| {
            containment::encloses(frame, label_box(&moved).inflate(margin, margin))
        }))
    .then_some(moved))
}

pub(super) fn seat(
    edge: &LayoutEdge,
    placement: EdgePlacement,
    bounds: &[Rect],
    walls: &[Wall],
    clearance: RouteClearance,
    work: &mut OperationLayoutWorkControl,
) -> Result<Option<LayoutLabel>> {
    let margin = clearance.margin;
    let (Some(label), [start, mid, end]) = (&edge.label, edge.points.as_slice()) else {
        return Ok(None);
    };
    let bodies = placement.bodies;
    if bodies[0] == bodies[1] || (label.x, label.y) != (mid.x, mid.y) {
        return Ok(None);
    }
    let horizontal = (end.x - start.x).abs() >= (end.y - start.y).abs();
    let project = |rect: Rect| {
        if horizontal {
            ([rect.x0, rect.x1], [rect.y0, rect.y1])
        } else {
            ([rect.y0, rect.y1], [rect.x0, rect.x1])
        }
    };
    let [a, b] = bodies.map(|node| project(bounds[node as usize]).0);
    let gap = [a[1].min(b[1]), a[0].max(b[0])];
    let caption = label_box(label);
    work.charge_adapter(walls.len())?;
    let blocked = walls.iter().any(|wall| {
        let endpoint = match wall.owner {
            ObstacleOwner::Node(node) | ObstacleOwner::GroupTitle(node) => bodies.contains(&node),
            _ => false,
        };
        intersects(caption, wall.rect) && (!endpoint || gap[0] < gap[1])
    });
    if !blocked {
        if gap[0] >= gap[1] {
            return Ok(None);
        }
        let centers = [Point::new(start.x, start.y), Point::new(end.x, end.y)];
        for pass in LabelPass::candidates(label, centers, margin) {
            if pass.clear(WallSearch::scan(walls), placement, clearance, work)? {
                return Ok(None);
            }
        }
    }

    // A bridge knot and the router's obstacle halo each need one margin.
    let area = caption.inflate(2.0 * margin, 2.0 * margin);
    let (along, across) = project(area);
    let initial = across[0].midpoint(across[1]);
    let along_center = if gap[0] < gap[1] {
        gap[0].midpoint(gap[1])
    } else {
        along[0].midpoint(along[1])
    };
    let half_along = (along[1] - along[0]) / 2.0;
    let half_across = (across[1] - across[0]) / 2.0;
    work.charge_adapter(walls.len())?;
    let mut occupied = work.try_vec_with_capacity(walls.len())?;
    occupied.extend(walls.iter().filter_map(|wall| {
        let ([lo, hi], [a, b]) = project(wall.rect);
        (lo < along_center + half_along && along_center - half_along < hi)
            .then_some([a - half_across, b + half_across])
    }));
    let levels = occupied.len().checked_ilog2().map_or(0, |n| n as usize + 1);
    work.charge_adapter(work.checked_mul(occupied.len(), levels)?)?;
    occupied.sort_unstable_by(|a, b| a[0].total_cmp(&b[0]));
    let cross_center = closest_free(initial, &occupied);
    let center = if horizontal {
        Point::new(along_center, cross_center)
    } else {
        Point::new(cross_center, along_center)
    };
    Ok(
        (center.is_finite() && (center.x, center.y) != (label.x, label.y)).then_some(LayoutLabel {
            x: center.x,
            y: center.y,
            ..*label
        }),
    )
}

/// Displace a fallback edge's caption off any obstacle (nodes, titles, markers,
/// sibling captions, and preferably solved shafts) so a congested fallback never
/// paints its label onto a node's text or another label.
#[expect(
    clippy::too_many_arguments,
    reason = "Fallback caption placement checks the same walls, shafts, frame, and work budget."
)]
pub(super) fn seat_fallback(
    edge: &LayoutEdge,
    placement: EdgePlacement,
    bounds: &[Rect],
    walls: &[Wall],
    shafts: &[Wall],
    blocked_grid: bool,
    (margin, frame): (f64, Option<Rect>),
    work: &mut OperationLayoutWorkControl,
) -> Result<Option<LayoutLabel>> {
    let Some(label) = &edge.label else {
        return Ok(None);
    };
    let caption = label_box(label);
    if !caption.is_finite() {
        return Ok(None);
    }
    let bodies = placement.bodies;
    let (start, end) = match (edge.points.first(), edge.points.last()) {
        (Some(a), Some(b)) if edge.points.len() >= 2 => {
            (Point::new(a.x, a.y), Point::new(b.x, b.y))
        }
        _ => (
            bounds[bodies[0] as usize].center(),
            bounds[bodies[1] as usize].center(),
        ),
    };
    let horizontal = if start == end {
        let body = bounds[bodies[0] as usize];
        body.width() >= body.height()
    } else {
        (end.x - start.x).abs() >= (end.y - start.y).abs()
    };
    let project = |rect: Rect| {
        if horizontal {
            ([rect.x0, rect.x1], [rect.y0, rect.y1])
        } else {
            ([rect.y0, rect.y1], [rect.x0, rect.x1])
        }
    };
    let [a, b] = bodies.map(|node| project(bounds[node as usize]).0);
    let gap = [a[1].min(b[1]), a[0].max(b[0])];
    work.charge_adapter(walls.len())?;
    let collides = walls.iter().any(|wall| {
        if wall.owner == ObstacleOwner::EdgeLabel(placement.occurrence) {
            return false;
        }
        let endpoint = match wall.owner {
            ObstacleOwner::Node(node) | ObstacleOwner::GroupTitle(node) => bodies.contains(&node),
            _ => false,
        };
        intersects(caption, wall.rect) && (blocked_grid || !endpoint || gap[0] < gap[1])
    });
    if !collides {
        return Ok(None);
    }

    let area = caption.inflate(margin, margin);
    let (along, across) = project(area);
    let initial = across[0].midpoint(across[1]);
    let along_center = if bodies[0] != bodies[1] && gap[0] < gap[1] {
        gap[0].midpoint(gap[1])
    } else {
        along[0].midpoint(along[1])
    };
    let half_along = (along[1] - along[0]) / 2.0;
    let half_across = (across[1] - across[0]) / 2.0;

    let solve_cross = |extra_shafts: &[Wall],
                       work: &mut OperationLayoutWorkControl|
     -> Result<Option<LayoutLabel>> {
        let total = work.checked_add(walls.len(), extra_shafts.len())?;
        work.charge_adapter(total)?;
        let mut occupied = work.try_vec_with_capacity(total)?;
        for wall in walls.iter().chain(extra_shafts) {
            if wall.owner == ObstacleOwner::EdgeLabel(placement.occurrence) {
                continue;
            }
            let ([lo, hi], [wa, wb]) = project(wall.rect);
            if lo < along_center + half_along && along_center - half_along < hi {
                occupied.push([wa - half_across, wb + half_across]);
            }
        }
        let levels = occupied.len().checked_ilog2().map_or(0, |n| n as usize + 1);
        work.charge_adapter(work.checked_mul(occupied.len(), levels)?)?;
        occupied.sort_unstable_by(|left, right| left[0].total_cmp(&right[0]));
        let cross_center = closest_free(initial, &occupied);
        let center = if horizontal {
            Point::new(along_center, cross_center)
        } else {
            Point::new(cross_center, along_center)
        };
        Ok(
            (center.is_finite() && (center.x, center.y) != (label.x, label.y)).then_some(
                LayoutLabel {
                    x: center.x,
                    y: center.y,
                    ..*label
                },
            ),
        )
    };

    let fits_frame = |proposed: &LayoutLabel| {
        frame.is_none_or(|frame| {
            containment::encloses(frame, label_box(proposed).inflate(margin, margin))
        })
    };
    let preferred = solve_cross(shafts, work)?;
    if let Some(candidate) = preferred.as_ref().filter(|candidate| fits_frame(candidate)) {
        return Ok(Some(candidate.clone()));
    }
    if frame.is_some() {
        let walls_only = solve_cross(&[], work)?;
        if let Some(candidate) = walls_only
            .as_ref()
            .filter(|candidate| fits_frame(candidate))
        {
            return Ok(Some(candidate.clone()));
        }
        if preferred.is_some() {
            return Ok(preferred);
        }
        return Ok(walls_only);
    }
    Ok(preferred)
}

fn closest_free(initial: f64, occupied: &[[f64; 2]]) -> f64 {
    let mut intervals = occupied.iter().copied().peekable();
    while let Some([lo, mut hi]) = intervals.next() {
        if initial < lo {
            break;
        }
        while let Some(&[start, end]) = intervals.peek() {
            if start > hi {
                break;
            }
            hi = hi.max(end);
            intervals.next();
        }
        if initial <= hi {
            let options = [lo.next_down(), hi.next_up()];
            return options
                .into_iter()
                .filter(|end| end.is_finite())
                .min_by(|a, b| (initial - a).abs().total_cmp(&(initial - b).abs()))
                .unwrap_or(initial);
        }
    }
    initial
}

pub(super) fn try_reroute(
    selector: &RequestSelector<'_>,
    request: Request,
    walls: &[Wall],
    (style, preference): (RouteStyle, NodeClearance),
    solved: &mut [Option<SolvedRequest>],
    work: &mut OperationLayoutWorkControl,
) -> Result<bool> {
    let occurrence = request.placement.occurrence;
    let markers = request.ends.each_ref().map(super::Terminal::marker_bounds);
    let changed_markers = std::array::from_fn(|slot| {
        markers[slot].filter(|marker| {
            solved[occurrence]
                .as_ref()
                .and_then(|route| route.request.ends[slot].marker_bounds())
                != Some(*marker)
        })
    });
    if !separation::markers_clear_foreign_shafts(
        changed_markers,
        occurrence,
        solved,
        selector.clearance,
        work,
    )? {
        return Ok(false);
    }
    let mut single = work.try_vec_with_capacity(1)?;
    single.push(request);
    let draft = solved[occurrence].take();
    let accepted = solve_requests(
        single,
        walls,
        (selector.clearance, style),
        preference,
        (selector.frames, selector.bounds),
        solved,
        work,
    )
    .and_then(|()| {
        if solved[occurrence].is_none() {
            return Ok(false);
        }
        separation::replacement_preserves_separation(
            occurrence,
            solved,
            (selector.clearance.margin, selector.policy),
            work,
        )
    });
    if !matches!(accepted, Ok(true)) {
        solved[occurrence] = draft;
    }
    accepted
}

/// Seat captions on accepted shafts and retry blocked captions with a reserved bridge.
#[expect(
    clippy::too_many_arguments,
    reason = "Caption placement shares the solved routes and their obstacle scene."
)]
pub(super) fn place_remaining(
    selector: &super::RequestSelector<'_>,
    (placements, placed_loops): (&[EdgePlacement], &[bool]),
    grid: &mut super::fallback::LazyGridEdges<'_>,
    (solved, captions): (
        &mut [Option<super::SolvedRequest>],
        &mut [Option<LayoutLabel>],
    ),
    mut label_walls: Vec<Wall>,
    mut wall_index: Option<merman_layout_shoal::geom::Bvh<Wall>>,
    route_style: super::RouteStyle,
    work: &mut OperationLayoutWorkControl,
) -> Result<()> {
    use super::{FaceConstraints, PortSearch, Reservations};
    let (layout, clearance, frames, bounds) = (
        selector.layout,
        selector.clearance,
        selector.frames,
        selector.bounds,
    );
    let margin = clearance.margin;
    let mut shafts = Vec::new();
    let mut bends = Vec::new();
    let rounded =
        selector.policy.uses_native_corridors() && matches!(route_style, RouteStyle::Rounded(_));
    for route in solved.iter().flatten() {
        work.charge_adapter(route.points.len())?;
        work.try_reserve_vec(&mut shafts, route.points.len())?;
        shafts.extend(route.shafts());
        if rounded {
            add_bends(route, &mut bends, work)?;
        }
    }
    let mut shaft_index = None;
    let mut bend_index = None;
    work.charge_adapter(placements.len())?;
    for &placement in placements {
        let occurrence = placement.occurrence;
        if placed_loops[occurrence] || captions[occurrence].is_some() {
            continue;
        }
        let frame = placement.enclosure().map(|body| frames[body as usize]);
        let edge = &layout.edges[placement.index];
        if placement.is_loop() {
            // Crowded self-loop fallback: preserve grid path, but displace any colliding caption.
            if let Some(displaced) = seat_fallback(
                edge,
                placement,
                bounds,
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
            let bend_search = if bends.is_empty() {
                WallSearch::scan(&[])
            } else {
                let index = match &bend_index {
                    Some(index) => index,
                    None => bend_index.insert(WallSearch::build(&bends, work)?),
                };
                WallSearch::with_index(&bends, index)
            };
            if let Some(caption) = seat_on_route(
                &route.points,
                label,
                occurrence,
                (
                    WallSearch::with_index(&label_walls, wall_index)
                        .with_exterior(placement, bounds),
                    WallSearch::with_index(&shafts, shaft_index),
                    bend_search,
                ),
                (margin, frame, clearance.rough),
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
            label_walls.extend(placement.exterior_walls(bounds).into_iter().flatten());
            let displaced = seat_fallback(
                edge,
                placement,
                bounds,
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
        repair_walls.extend(placement.exterior_walls(bounds).into_iter().flatten());
        let caption =
            seat(edge, placement, bounds, &repair_walls, clearance, work)?.filter(|label| {
                frame.is_none_or(|frame| {
                    containment::encloses(frame, label_box(label).inflate(margin, margin))
                })
            });
        repair_walls.truncate(base);
        let label = caption.as_ref().or(edge.label.as_ref());
        let repair_index = WallSearch::build(&repair_walls, work)?;
        if let Some(request) = selector.choose(
            placement,
            label,
            WallSearch::with_index(&repair_walls, &repair_index),
            PortSearch::Repair(&reserved),
            FaceConstraints::default(),
            work,
        )? {
            repair_walls.extend(label.map(|label| Wall::label(label, occurrence)));
            let preference = if grid.is_blocked(occurrence, work)? {
                NodeClearance::bypass(selector.policy.prefers_row_ports())
            } else {
                NodeClearance::Hard
            };
            if try_reroute(
                selector,
                request,
                &repair_walls,
                (route_style, preference),
                solved,
                work,
            )? {
                let route = solved[occurrence].as_ref().expect("accepted caption route");
                captions[occurrence] = caption.or_else(|| edge.label.clone());
                label_walls = repair_walls;
                work.try_reserve_vec(&mut label_walls, 2)?;
                label_walls.extend(route.request.marker_walls().into_iter().flatten());
                work.charge_adapter(work.checked_add(shafts.len(), route.points.len())?)?;
                shafts.retain(|shaft| shaft.owner != ObstacleOwner::EdgeLabel(occurrence));
                work.try_reserve_vec(&mut shafts, route.points.len())?;
                shafts.extend(route.shafts());
                if rounded {
                    work.charge_adapter(bends.len())?;
                    bends.retain(|bend| bend.owner != ObstacleOwner::EdgeLabel(occurrence));
                    add_bends(route, &mut bends, work)?;
                    bend_index = None;
                }
                // A successful repair replaces marker walls and shafts within the indexed prefixes.
                wall_index = None;
                shaft_index = None;
                continue;
            }
        }
        if solved[occurrence].is_some() {
            let base = label_walls.len();
            work.try_reserve_vec(&mut label_walls, 2)?;
            label_walls.extend(placement.exterior_walls(bounds).into_iter().flatten());
            let displaced = seat_fallback(
                edge,
                placement,
                bounds,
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
            label_walls.extend(placement.exterior_walls(bounds).into_iter().flatten());
            let displaced = seat_fallback(
                edge,
                placement,
                bounds,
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
    Ok(())
}

fn add_bends(
    route: &SolvedRequest,
    bends: &mut Vec<Wall>,
    work: &mut OperationLayoutWorkControl,
) -> Result<()> {
    work.charge_adapter(route.points.len())?;
    let owner = ObstacleOwner::EdgeLabel(route.request.placement.occurrence);
    for points in route.points.windows(3) {
        let [a, b, c] = [points[0], points[1], points[2]].map(knot_point);
        let (into, out) = (b - a, c - b);
        if into.dot(out) == 0.0 && into.cross(out) != 0.0 {
            work.try_reserve_vec(bends, 1)?;
            bends.push(Wall {
                rect: Rect::from_points(b, b),
                owner,
            });
        }
    }
    Ok(())
}
