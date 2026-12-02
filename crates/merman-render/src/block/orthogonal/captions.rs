use super::{
    EdgePlacement, LabelPass, LayoutLabel, OperationLayoutWorkControl, Point, Rect, Result,
    RoutePoint, Wall, WallSearch, containment, intersects, knot_point, label_box,
};
use crate::model::LayoutEdge;
use kurbo::Vec2;
use merman_render_core::route_paint::ObstacleOwner;

/// Find a label seat on the finished shaft, with an adjacent seat as a fallback.
pub(super) fn seat_on_route(
    points: &[RoutePoint],
    label: &LayoutLabel,
    occurrence: usize,
    walls: WallSearch<'_>,
    shafts: WallSearch<'_>,
    (margin, frame): (f64, Option<Rect>),
    work: &mut OperationLayoutWorkControl,
) -> Result<Option<LayoutLabel>> {
    let mut best = None;
    let original = Point::new(label.x, label.y);
    let Some(first) = points.first() else {
        return Ok(None);
    };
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
        for side in [0.0, -1.0, 1.0] {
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
                let best_possible = (false, side_distance, displacement);
                if best.as_ref().is_some_and(|(old, _)| best_possible >= *old) {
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
                    let covers_foreign = !shafts.clear(area, 0.0, foreign, work)?;
                    let score = (covers_foreign, side_distance, displacement);
                    if best.as_ref().is_none_or(|(old, _)| score < *old) {
                        best = Some((score, proposed));
                    }
                }
            }
        }
    }
    Ok(best.map(|(_, caption)| caption))
}

pub(super) fn seat(
    edge: &LayoutEdge,
    placement: EdgePlacement,
    bounds: &[Rect],
    walls: &[Wall],
    margin: f64,
    work: &mut OperationLayoutWorkControl,
) -> Result<Option<LayoutLabel>> {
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
            if pass.clear(WallSearch::scan(walls), placement.occurrence, margin, work)? {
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
