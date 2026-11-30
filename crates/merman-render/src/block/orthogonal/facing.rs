use super::{
    BlockDiagramLayout, BlockDiagramRenderModel, BlockEdge, BlockShapeBoundary, BlockShapeGeometry,
    EdgePlacement, LabelPass, LayoutLabel, OperationLayoutWorkControl, Rect, Request, Reservations,
    Result, RoutePoint, Side, SolvedRequest, Spacing, Terminal, Wall, WallSearch, clear_pair,
    contact_work, containment, edge_marker_geometry, intersects, is_composite, knot_point,
    label_box, minimum_pitch, route_paint,
};
use merman_render_core::route_paint::ObstacleOwner;
use std::collections::HashMap;

#[derive(Default)]
struct LaneGroup {
    count: usize,
    next: usize,
    marker_width: f64,
}

#[expect(
    clippy::too_many_arguments,
    reason = "Block routing shares its walls, reservations, and edge results across passes."
)]
pub(super) fn place(
    placements: &[EdgePlacement],
    model: &BlockDiagramRenderModel,
    layout: &BlockDiagramLayout,
    bounds: &[Rect],
    walls: &mut Vec<Wall>,
    reservations: &mut Reservations,
    captions: &mut [Option<LayoutLabel>],
    solved: &mut [Option<SolvedRequest>],
    margin: f64,
    work: &mut OperationLayoutWorkControl,
) -> Result<()> {
    work.charge_adapter(work.checked_mul(placements.len(), 2)?)?;
    let shapes = &layout.shape_geometries;
    let mut groups = HashMap::<_, LaneGroup>::new();
    let facing: Vec<_> = placements
        .iter()
        .map(|&placement| {
            let unlabeled = layout.edges[placement.index].label.is_none();
            let facing = Facing::new(placement, shapes, bounds, unlabeled)?;
            let group = groups.entry(facing.nodes).or_default();
            group.count += 1;
            for start in [true, false] {
                if let Some(marker) =
                    edge_marker_geometry(&model.edges[placement.occurrence], start)
                {
                    group.marker_width = group.marker_width.max(marker.routing.width);
                }
            }
            Some(facing)
        })
        .collect();
    for (&placement, facing) in placements.iter().zip(facing) {
        let occurrence = placement.occurrence;
        let edge = &model.edges[occurrence];
        let label = layout.edges[placement.index].label.as_ref();
        let result = if let Some(facing) = facing {
            let group = groups.get_mut(&facing.nodes).unwrap();
            let result = facing.route(
                placement,
                edge,
                label,
                shapes,
                bounds,
                walls,
                reservations,
                group,
                margin,
                work,
            )?;
            group.next += 1;
            result
        } else if let Some(outer) = placement.enclosing_slot
            && label.is_none()
        {
            containment::straight(
                placement,
                outer,
                edge,
                shapes,
                bounds,
                walls,
                reservations,
                margin,
                work,
            )?
            .map(|request| (request.solve(std::iter::empty()), None))
        } else {
            None
        };
        if let Some((route, caption)) = result {
            let mut route = route;
            route.reserved_shaft = true;
            reservations.reserve(&route.request, margin, work)?;
            work.charge_adapter(route.points.len())?;
            walls.extend(route.shafts());
            walls.extend(route.request.marker_walls().into_iter().flatten());
            if let Some(label) = caption.as_ref() {
                walls.push(Wall::label(label, occurrence));
            }
            captions[occurrence] = caption;
            solved[occurrence] = Some(route);
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct Facing {
    nodes: [u32; 2],
    reverse: bool,
    short_exterior: bool,
}

impl Facing {
    fn new(
        placement: EdgePlacement,
        shapes: &[BlockShapeGeometry],
        bounds: &[Rect],
        unlabeled: bool,
    ) -> Option<Self> {
        if placement.enclosure().is_some() {
            return None;
        }
        let [a, b] = placement.bodies;
        let [from, to] = [a, b].map(|body| bounds[body as usize]);
        let [left, right] = if from.x1 <= to.x0 {
            [a, b]
        } else if to.x1 <= from.x0 {
            [b, a]
        } else {
            return None;
        };
        let rectangular = |node: u32| {
            matches!(
                shapes[node as usize].boundary,
                BlockShapeBoundary::Rectangle { .. }
            )
        };
        let short_exterior = unlabeled
            && [left, right]
                .into_iter()
                .any(|node| is_composite(&shapes[node as usize]));
        (left != right
            && from.y0 < to.y1
            && to.y0 < from.y1
            && (short_exterior || !(rectangular(left) && rectangular(right))))
        .then_some(Self {
            nodes: [left, right],
            reverse: left != a,
            short_exterior,
        })
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Facing lanes share the ordinary Block walls and reservations."
    )]
    fn route(
        self,
        placement: EdgePlacement,
        edge: &BlockEdge,
        label: Option<&LayoutLabel>,
        shapes: &[BlockShapeGeometry],
        bounds: &[Rect],
        walls: &[Wall],
        reserved: &Reservations,
        group: &LaneGroup,
        margin: f64,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<Option<(SolvedRequest, Option<LayoutLabel>)>> {
        let nodes = self.nodes;
        let shapes = nodes.map(|node| &shapes[node as usize]);
        let bounds = nodes.map(|node| bounds[node as usize]);
        let sides = [Side::Right, Side::Left];
        let markers = [!self.reverse, self.reverse].map(|start| edge_marker_geometry(edge, start));
        let LaneGroup {
            count,
            next: rank,
            marker_width: widest,
        } = *group;
        let pitch = (widest + margin).max(minimum_pitch(margin));
        let inset = (widest / 2.0 + margin).max(minimum_pitch(margin) / 2.0);
        let low = bounds[0].y0.max(bounds[1].y0) + inset;
        let high = bounds[0].y1.min(bounds[1].y1) - inset;
        let room = high - low;
        if room < 0.0 || !room.is_finite() {
            return Ok(None);
        }
        let slots = 1 + ((room / pitch) as usize).min(count - 1);
        if rank >= slots {
            return Ok(None);
        }
        // Fill both contours from the center outward in the same physical order.
        let center_slot = slots / 2;
        let lane_index =
            center_slot as f64 + rank.div_ceil(2) as f64 * if rank % 2 == 0 { 1.0 } else { -1.0 };
        let offset = lane_index - (slots - 1) as f64 / 2.0;
        let lane_pitch = if slots == 1 {
            pitch
        } else {
            (room / (slots - 1) as f64).min(Spacing::default().port_pitch.max(pitch))
        };
        let mid_lane = low.midpoint(high);
        let shift = if slots.is_multiple_of(2) && room >= slots as f64 * lane_pitch {
            lane_pitch / 2.0
        } else {
            0.0
        };
        let lane = (mid_lane + offset * lane_pitch - shift).clamp(low, high);
        work.charge_adapter(work.checked_add(contact_work(shapes[0]), contact_work(shapes[1]))?)?;
        let [a, b] = std::array::from_fn(|slot| {
            Terminal::new(
                shapes[slot],
                bounds[slot],
                sides[slot],
                markers[slot],
                margin,
                Some(lane),
                false,
            )
        });
        let (Some(a), Some(b)) = (a, b) else {
            return Ok(None);
        };
        let mut ends = [a, b];

        // A facing lane belongs to a single gap. Leave edges that skip over a block
        // to the general router, even if their captions could be seated above it.
        let corridor = Rect::from_points(knot_point(ends[0].contact), knot_point(ends[1].contact));
        work.charge_adapter(walls.len())?;
        if walls.iter().any(|wall| {
            matches!(wall.owner, ObstacleOwner::Node(node) if !nodes.contains(&node))
                && intersects(corridor, wall.rect.inflate(margin, margin))
        }) {
            return Ok(None);
        }

        let center = label.map_or(bounds[0].x1.midpoint(bounds[1].x0), |label| label.x);
        let shelf_step = label.map_or(pitch, |label| label.height + 2.0 * margin);
        let direction = if lane > mid_lane { 1.0 } else { -1.0 };
        let shelves = [
            lane,
            lane + direction * shelf_step,
            lane - direction * shelf_step,
            lane + direction * 2.0 * shelf_step,
            lane - direction * 2.0 * shelf_step,
        ];
        let count = if label.is_some() { shelves.len() } else { 1 };
        for shelf in shelves.into_iter().take(count) {
            work.charge_adapter(1)?;
            let [left, right] = std::array::from_fn(|slot| {
                let end = &ends[slot];
                let marker = end.marker.map(|marker| marker.routing).unwrap_or_default();
                let runway = marker.trim
                    + route_paint::LEAD.max(marker.depth)
                    + if shelf == lane { 0.0 } else { margin };
                let sign = if slot == 0 { 1.0 } else { -1.0 };
                (end.contact.x + sign * runway) * sign
            });
            let mut turns = [left, right];
            for slot in 0..2 {
                let strip = [lane.min(shelf) - margin, lane.max(shelf) + margin];
                if let Some(extent) =
                    strip_extent(shapes[slot], bounds[slot], sides[slot], strip, work)?
                {
                    turns[slot] = turns[slot].max((extent + margin).next_up());
                }
            }
            let [left, right] = [turns[0], -turns[1]];
            if left >= right {
                if self.short_exterior
                    && ends
                        .iter()
                        .zip(bounds.into_iter().rev())
                        .all(|(end, peer)| {
                            end.marker_bounds().is_none_or(|ink| !intersects(ink, peer))
                        })
                {
                    // The contacts face one another across the exterior gap. A straight
                    // run keeps the shaft out of both bodies even when turn leads cannot fit.
                    if self.reverse {
                        ends.reverse();
                    }
                    return Ok(Request::short_straight(
                        placement, ends, walls, reserved, margin, work,
                    )?
                    .map(|request| (request.solve(std::iter::empty()), None)));
                }
                continue;
            }
            for (end, x) in ends.iter_mut().zip([left, right]) {
                end.anchor.x = x;
            }
            if !clear_pair(&ends[0], &ends[1], margin) {
                continue;
            }
            let wall_search = WallSearch::scan(walls);
            if !ends[0].clear(wall_search, nodes[0], margin, 0.0, work)?
                || !ends[1].clear(wall_search, nodes[1], margin, 0.0, work)?
                || !reserved.clear(&ends[0], nodes[0], margin, work)?
                || !reserved.clear(&ends[1], nodes[1], margin, work)?
            {
                continue;
            }
            let bridge = Rect::new(left, shelf, right, shelf);
            let legs = [
                Rect::new(left, lane.min(shelf), left, lane.max(shelf)),
                bridge,
                Rect::new(right, lane.min(shelf), right, lane.max(shelf)),
            ];
            work.charge_adapter(walls.len())?;
            if walls.iter().any(|wall| {
                !matches!(wall.owner, ObstacleOwner::Node(node) if nodes.contains(&node))
                    && legs
                        .iter()
                        .any(|&leg| intersects(leg, wall.rect.inflate(margin, margin)))
            }) || !reserved.clear_box(bridge.inflate(margin, margin), work)?
                || !reserved.clear_box(legs[0].inflate(margin, margin), work)?
                || !reserved.clear_box(legs[2].inflate(margin, margin), work)?
            {
                continue;
            }
            let caption = if let Some(label) = label {
                let area = Rect::from_center_size((center, shelf), (label.width, label.height));
                let mut limit = [left, right];
                for slot in 0..2 {
                    if let Some(extent) = strip_extent(
                        shapes[slot],
                        bounds[slot],
                        sides[slot],
                        [area.y0 - margin, area.y1 + margin],
                        work,
                    )? {
                        let inset = extent + margin + label.width / 2.0;
                        if slot == 0 {
                            limit[0] = limit[0].max(inset);
                        } else {
                            limit[1] = limit[1].min(-inset);
                        }
                    }
                }
                for (slot, end) in ends.iter().enumerate() {
                    if let Some(marker) = end.marker_bounds()
                        && area.y0 < marker.y1 + margin
                        && marker.y0 - margin < area.y1
                    {
                        if slot == 0 {
                            limit[0] = limit[0].max(marker.x1 + margin + label.width / 2.0);
                        } else {
                            limit[1] = limit[1].min(marker.x0 - margin - label.width / 2.0);
                        }
                    }
                }
                if shelf != lane {
                    // Keep the caption clear of both transverse approaches to the shelf.
                    let half = label.width / 2.0 + margin;
                    limit[0] = limit[0].max(left + half);
                    limit[1] = limit[1].min(right - half);
                }
                if limit[0] > limit[1] {
                    continue;
                }
                // Keep the caption outside the full endpoint boxes when the gap permits.
                // Narrow curved gaps can still fit the caption against the actual contour.
                let mut preferred = limit;
                if area.y0 - margin < bounds[0].y1 && bounds[0].y0 < area.y1 + margin {
                    preferred[0] = preferred[0].max(bounds[0].x1 + margin + label.width / 2.0);
                }
                if area.y0 - margin < bounds[1].y1 && bounds[1].y0 < area.y1 + margin {
                    preferred[1] = preferred[1].min(bounds[1].x0 - margin - label.width / 2.0);
                }
                let [lo, hi] = if preferred[0] <= preferred[1] {
                    preferred
                } else {
                    limit
                };
                let caption = LayoutLabel {
                    x: center.clamp(lo, hi),
                    y: shelf,
                    ..label.clone()
                };
                let area = label_box(&caption).inflate(margin, margin);
                work.charge_adapter(walls.len())?;
                if walls.iter().any(|wall| {
                    !matches!(wall.owner, ObstacleOwner::Node(node) if nodes.contains(&node))
                        && intersects(area, wall.rect)
                }) || !reserved.clear_box(area, work)?
                {
                    continue;
                }
                Some(caption)
            } else {
                None
            };
            let mut inner = [
                ends[0].anchor,
                RoutePoint::gap_boundary(left, shelf, Side::Right.axis()),
                RoutePoint::gap_boundary(right, shelf, Side::Left.axis()),
                ends[1].anchor,
            ];
            let mut pass = [(inner[1], Side::Left), (inner[2], Side::Right)];
            if self.reverse {
                ends.reverse();
                inner.reverse();
                pass.reverse();
            }
            let request = Request {
                placement,
                ends,
                label: caption.as_ref().map(|_| LabelPass(pass)),
            };
            let route = request.solve(inner.into_iter());
            work.charge_adapter(route.points.len())?;
            return Ok(Some((route, caption)));
        }
        Ok(None)
    }
}

/// Farthest extent of a facing outline over a vertical strip. The maximum is
/// at the center for symmetric shapes and at a strip edge or vertex for polygons.
fn strip_extent(
    shape: &BlockShapeGeometry,
    bounds: Rect,
    side: Side,
    [lo, hi]: [f64; 2],
    work: &mut OperationLayoutWorkControl,
) -> Result<Option<f64>> {
    let lo = lo.max(bounds.y0);
    let hi = hi.min(bounds.y1);
    if lo > hi {
        return Ok(None);
    }
    let sign = if side == Side::Right { 1.0 } else { -1.0 };
    if let BlockShapeBoundary::Polygon {
        points,
        translation,
    } = &shape.boundary
    {
        work.charge_adapter(work.checked_mul(contact_work(shape), 3)?)?;
        let vertex = points.iter().filter_map(|point| {
            let y = shape.allocated.y + (point.y + translation.y);
            (lo..=hi)
                .contains(&y)
                .then_some(sign * (shape.allocated.x + (point.x + translation.x)))
        });
        let cut = [lo, hi]
            .into_iter()
            .filter_map(|y| shape.face_contact(side, y).map(|p| sign * p.x));
        return Ok(vertex.chain(cut).reduce(f64::max));
    }
    work.charge_adapter(1)?;
    Ok(shape
        .face_contact(side, shape.allocated.y.clamp(lo, hi))
        .map(|p| sign * p.x))
}
