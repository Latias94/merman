use super::{
    Axis, BlockDiagramLayout, BlockDiagramRenderModel, BlockEdge, BlockShapeBoundary,
    BlockShapeGeometry, EdgePlacement, HashMap, LabelPass, LayoutLabel, OperationLayoutWorkControl,
    Point, Rect, Request, Reservations, Result, RouteClearance, RoutePoint, Side, SolvedRequest,
    Spacing, Terminal, Wall, WallSearch, clear_pair, contact_work, containment, intersects,
    is_composite, knot_point, label_box, minimum_pitch, opposite, route_paint,
};
use merman_render_core::route_paint::ObstacleOwner;

#[derive(Default)]
struct LaneGroup {
    count: usize,
    next: usize,
    marker_width: f64,
    stroke_width: f64,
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
    (clearance, padding): (RouteClearance, f64),
    work: &mut OperationLayoutWorkControl,
) -> Result<()> {
    work.charge_adapter(work.checked_mul(placements.len(), 2)?)?;
    let shapes = &layout.shape_geometries;
    let fixed_count = walls.len();
    let fixed = WallSearch::build(walls, work)?;
    let mut groups: HashMap<[u32; 2], LaneGroup> = work.try_hash_map(placements.len())?;
    let mut facing = work.try_vec_with_capacity(placements.len())?;
    for &placement in placements {
        let lane = Facing::new(placement, shapes, bounds, padding == 0.0);
        if let Some(lane) = lane {
            let group = groups.entry(lane.nodes).or_default();
            group.count += 1;
            group.stroke_width = group.stroke_width.max(placement.stroke_width.max(0.0));
            for marker in placement
                .markers(&model.edges[placement.occurrence])
                .into_iter()
                .flatten()
            {
                group.marker_width = group.marker_width.max(marker.routing.width);
            }
        }
        facing.push(lane);
    }
    for (&placement, facing) in placements.iter().zip(facing) {
        let clearance = clearance.for_stroke(placement.stroke_width);
        let occurrence = placement.occurrence;
        let edge = &model.edges[occurrence];
        let label = layout.edges[placement.index].label.as_ref();
        let search = WallSearch::with_index(&walls[..fixed_count], &fixed);
        let result = if let Some(facing) = facing {
            let group = groups.get_mut(&facing.nodes).unwrap();
            let result = facing.route(
                placement,
                edge,
                label,
                shapes,
                bounds,
                search,
                reservations,
                group,
                clearance,
                work,
            )?;
            group.next += 1;
            result
        } else if let Some(outer) = placement.enclosing_slot {
            containment::straight(
                placement,
                outer,
                edge,
                label,
                shapes,
                bounds,
                search,
                reservations,
                clearance,
                work,
            )?
            .map(|(request, caption)| {
                request
                    .solve([&[], &[]], work)
                    .map(|route| (route, caption))
            })
            .transpose()?
        } else {
            None
        };
        if let Some((route, caption)) = result {
            let mut route = route;
            route.reserved_shaft = true;
            reservations.reserve_route(&route, caption.as_ref(), clearance, work)?;
            work.charge_adapter(route.points.len())?;
            work.try_reserve_vec(walls, work.checked_add(route.points.len(), 3)?)?;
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
    axis: Axis,
    reverse: bool,
    short_gaps: bool,
}

impl Facing {
    fn new(
        placement: EdgePlacement,
        shapes: &[BlockShapeGeometry],
        bounds: &[Rect],
        tight_grid: bool,
    ) -> Option<Self> {
        if placement.enclosure().is_some() || placement.is_loop() {
            return None;
        }
        let [a, b] = placement.bodies;
        let composite = [a, b]
            .into_iter()
            .any(|node| is_composite(&shapes[node as usize]));
        let rectangular = [a, b].into_iter().all(|node| {
            matches!(
                shapes[node as usize].boundary,
                BlockShapeBoundary::Rectangle { .. }
            )
        });
        if !composite && rectangular && !tight_grid {
            return None;
        }
        let short_gaps = composite || tight_grid && rectangular;
        let axes = std::iter::once(Axis::Horizontal).chain(short_gaps.then_some(Axis::Vertical));
        for axis in axes {
            let [from, to] = [a, b].map(|body| axis_rect(axis, bounds[body as usize]));
            if from.y0 >= to.y1 || to.y0 >= from.y1 {
                continue;
            }
            let nodes = if from.x1 <= to.x0 {
                [a, b]
            } else if to.x1 <= from.x0 {
                [b, a]
            } else {
                continue;
            };
            return Some(Self {
                nodes,
                axis,
                reverse: nodes[0] != a,
                short_gaps,
            });
        }
        None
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
        walls: WallSearch<'_>,
        reserved: &Reservations,
        group: &LaneGroup,
        clearance: RouteClearance,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<Option<(SolvedRequest, Option<LayoutLabel>)>> {
        let margin = clearance.margin;
        let nodes = self.nodes;
        let shapes = nodes.map(|node| &shapes[node as usize]);
        let world_bounds = nodes.map(|node| bounds[node as usize]);
        let bounds = world_bounds.map(|bounds| axis_rect(self.axis, bounds));
        let sides = match self.axis {
            Axis::Horizontal => [Side::Right, Side::Left],
            Axis::Vertical => [Side::Bottom, Side::Top],
        };
        let coordinates = |point| axis_point(self.axis, point);
        let rect = |along0, across0, along1, across1| {
            Rect::from_points(
                coordinates(Point::new(along0, across0)),
                coordinates(Point::new(along1, across1)),
            )
        };
        let mut markers = placement.markers(edge);
        if self.reverse {
            markers.reverse();
        }
        let LaneGroup {
            count,
            next: rank,
            marker_width: widest,
            stroke_width: thickest,
        } = *group;
        let stroke_pitch = super::separation::pair_min_clearance(thickest, thickest, margin);
        let pitch = (widest + margin)
            .max(minimum_pitch(margin))
            .max(stroke_pitch);
        let inset = (widest / 2.0 + margin).max(pitch / 2.0);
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
        let lane = (mid_lane + offset * lane_pitch).clamp(low, high);
        work.charge_adapter(work.checked_add(contact_work(shapes[0]), contact_work(shapes[1]))?)?;
        let [a, b] = std::array::from_fn(|slot| {
            Terminal::new(
                shapes[slot],
                world_bounds[slot],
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
        if !walls.clear(
            corridor,
            clearance.node,
            |wall| {
                matches!(wall.owner, ObstacleOwner::Node(node) if !nodes.contains(&node))
                    && intersects(corridor, wall.rect.inflate(clearance.node, clearance.node))
            },
            work,
        )? {
            return Ok(None);
        }

        let label_size = label.map(|label| coordinates(Point::new(label.width, label.height)));
        let center = label.map_or(bounds[0].x1.midpoint(bounds[1].x0), |label| {
            coordinates(Point::new(label.x, label.y)).x
        });
        let shelf_step = label_size.map_or(pitch, |size| size.y + 2.0 * margin);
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
                (coordinates(knot_point(end.contact)).x + sign * runway) * sign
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
                if self.short_gaps && label.is_none() {
                    // The contacts face one another across the exterior gap. A straight
                    // run keeps the shaft out of both bodies even when turn leads cannot fit.
                    let mut bounds = world_bounds;
                    if self.reverse {
                        ends.reverse();
                        bounds.reverse();
                    }
                    return Request::short_straight(
                        placement, ends, bounds, walls, reserved, clearance, work,
                    )?
                    .map(|request| request.solve([&[], &[]], work).map(|route| (route, None)))
                    .transpose();
                }
                continue;
            }
            for (end, along) in ends.iter_mut().zip([left, right]) {
                let anchor = coordinates(Point::new(along, lane));
                end.anchor = RoutePoint::new(anchor.x, anchor.y, self.axis);
            }
            if !clear_pair(&ends[0], &ends[1], margin) {
                continue;
            }
            if !ends[0].clear(walls, nodes, clearance, 0.0, work)?
                || !ends[1].clear(walls, [nodes[1], nodes[0]], clearance, 0.0, work)?
                || !reserved.clear(&ends[0], nodes[0], margin, placement.stroke_width, work)?
                || !reserved.clear(&ends[1], nodes[1], margin, placement.stroke_width, work)?
            {
                continue;
            }
            let bridge = rect(left, shelf, right, shelf);
            let legs = [
                rect(left, lane, left, shelf),
                bridge,
                rect(right, lane, right, shelf),
            ];
            let envelope = legs[0].union(bridge).union(legs[2]);
            if !walls.clear(
                envelope,
                clearance.node,
                |wall| {
                    let pad = clearance.wall_pad(wall.owner, nodes);
                    !matches!(wall.owner, ObstacleOwner::Node(node) if nodes.contains(&node))
                        && legs
                            .iter()
                            .any(|&leg| intersects(leg, wall.rect.inflate(pad, pad)))
                },
                work,
            )? {
                continue;
            }
            let mut clear = true;
            for leg in legs {
                clear &= reserved.clear_box(leg.inflate(margin, margin), work)?;
                if !clear {
                    break;
                }
            }
            if !clear {
                continue;
            }
            let caption =
                if let Some((label, size)) = label.zip(label_size) {
                    let area = Rect::from_center_size((center, shelf), (size.x, size.y));
                    let mut limit = [left, right];
                    for slot in 0..2 {
                        if let Some(extent) = strip_extent(
                            shapes[slot],
                            bounds[slot],
                            sides[slot],
                            [area.y0 - margin, area.y1 + margin],
                            work,
                        )? {
                            let inset = extent + margin + size.x / 2.0;
                            if slot == 0 {
                                limit[0] = limit[0].max(inset);
                            } else {
                                limit[1] = limit[1].min(-inset);
                            }
                        }
                    }
                    for (slot, end) in ends.iter().enumerate() {
                        if let Some(marker) = end
                            .marker_bounds()
                            .map(|bounds| axis_rect(self.axis, bounds))
                            && area.y0 < marker.y1 + margin
                            && marker.y0 - margin < area.y1
                        {
                            if slot == 0 {
                                limit[0] = limit[0].max(marker.x1 + margin + size.x / 2.0);
                            } else {
                                limit[1] = limit[1].min(marker.x0 - margin - size.x / 2.0);
                            }
                        }
                    }
                    if shelf != lane {
                        // Keep the caption clear of both transverse approaches to the shelf.
                        let half = size.x / 2.0 + margin;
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
                        preferred[0] = preferred[0].max(bounds[0].x1 + margin + size.x / 2.0);
                    }
                    if area.y0 - margin < bounds[1].y1 && bounds[1].y0 < area.y1 + margin {
                        preferred[1] = preferred[1].min(bounds[1].x0 - margin - size.x / 2.0);
                    }
                    let [lo, hi] = if preferred[0] <= preferred[1] {
                        preferred
                    } else {
                        limit
                    };
                    let seat = coordinates(Point::new(center.clamp(lo, hi), shelf));
                    let caption = LayoutLabel {
                        x: seat.x,
                        y: seat.y,
                        ..label.clone()
                    };
                    let area = label_box(&caption).inflate(margin, margin);
                    if !walls.clear(area, 0.0, |wall| {
                    !matches!(wall.owner, ObstacleOwner::Node(node) if nodes.contains(&node))
                        && intersects(area, wall.rect)
                }, work)? || !reserved.clear_box(area, work)?
                {
                    continue;
                }
                    Some(caption)
                } else {
                    None
                };
            let gap_knot = |along| {
                let point = coordinates(Point::new(along, shelf));
                RoutePoint::gap_boundary(point.x, point.y, self.axis)
            };
            let mut inner = [
                ends[0].anchor,
                gap_knot(left),
                gap_knot(right),
                ends[1].anchor,
            ];
            let mut pass = [
                (inner[1], opposite(sides[0])),
                (inner[2], opposite(sides[1])),
            ];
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
            let route = request.solve([&inner, &[]], work)?;
            work.charge_adapter(route.points.len())?;
            return Ok(Some((route, caption)));
        }
        Ok(None)
    }
}

fn axis_point(axis: Axis, point: Point) -> Point {
    match axis {
        Axis::Horizontal => point,
        Axis::Vertical => Point::new(point.y, point.x),
    }
}

fn axis_rect(axis: Axis, rect: Rect) -> Rect {
    match axis {
        Axis::Horizontal => rect,
        Axis::Vertical => Rect::new(rect.y0, rect.x0, rect.y1, rect.x1),
    }
}

/// Farthest extent of a facing outline over a crosswise strip. The maximum is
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
    let axis = side.axis();
    let coordinates = |point| axis_point(axis, point);
    let sign = if matches!(side, Side::Right | Side::Bottom) {
        1.0
    } else {
        -1.0
    };
    if let BlockShapeBoundary::Polygon {
        points,
        translation,
    } = &shape.boundary
    {
        work.charge_adapter(work.checked_mul(contact_work(shape), 3)?)?;
        let vertex = points.iter().filter_map(|point| {
            let point = coordinates(Point::new(
                shape.allocated.x + (point.x + translation.x),
                shape.allocated.y + (point.y + translation.y),
            ));
            (lo..=hi).contains(&point.y).then_some(sign * point.x)
        });
        let cut = [lo, hi].into_iter().filter_map(|across| {
            shape
                .face_contact(side, across)
                .map(|p| sign * coordinates(super::to_point(&p)).x)
        });
        return Ok(vertex.chain(cut).reduce(f64::max));
    }
    work.charge_adapter(1)?;
    let center = coordinates(Point::new(shape.allocated.x, shape.allocated.y));
    Ok(shape
        .face_contact(side, center.y.clamp(lo, hi))
        .map(|p| sign * coordinates(super::to_point(&p)).x))
}
