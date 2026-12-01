use super::{
    BlockDiagramRenderModel, BlockEdge, BlockShapeBoundary, BlockShapeGeometry, EdgePlacement,
    HashMap, LayoutLabel, OperationLayoutWorkControl, Point, Rect, Request, Reservations, Result,
    SIDES, Terminal, Wall, WallSearch, across_coordinate, contact_work, intersects, knot_point,
    label_box, label_clears_markers, normal,
};

pub(super) fn ancestry(
    model: &BlockDiagramRenderModel,
    bodies: &HashMap<&str, u32>,
    work: &mut OperationLayoutWorkControl,
) -> Result<Vec<[usize; 2]>> {
    work.charge_adapter(model.blocks_flat.len())?;
    let mut ranges = work.try_filled(bodies.len(), [0; 2])?;
    let Some(root) = model
        .blocks_flat
        .iter()
        .position(|block| block.id == "root" && block.block_type == "composite")
    else {
        return Ok(ranges);
    };
    // The placed model has a validated tree. Entering and leaving each record
    // gives every visible body a preorder interval over its descendants.
    let mut stack = work.try_vec_with_capacity(model.blocks_flat.len())?;
    stack.push((root, false));
    let mut next = 0;
    while let Some((index, exit)) = stack.pop() {
        let block = &model.blocks_flat[index];
        let body = (index != root && block.block_type != "space")
            .then(|| bodies.get(block.id.as_str()).copied())
            .flatten();
        if exit {
            if let Some(body) = body {
                ranges[body as usize][1] = next;
            }
        } else {
            let additional = work.checked_add(1, block.children.len())?;
            work.charge_adapter(additional)?;
            if let Some(body) = body {
                ranges[body as usize][0] = next;
                next += 1;
            }
            work.try_reserve_vec(&mut stack, additional)?;
            stack.push((index, true));
            stack.extend(block.children.iter().rev().map(|&child| (child, false)));
        }
    }
    Ok(ranges)
}

pub(super) fn enclosing_slot(ranges: &[[usize; 2]], bodies: [u32; 2]) -> Option<usize> {
    let [[a, end_a], [b, end_b]] = bodies.map(|body| ranges[body as usize]);
    if a < b && b < end_a {
        Some(0)
    } else if b < a && a < end_b {
        Some(1)
    } else {
        None
    }
}

/// Returns the deepest composite body that strictly encloses both endpoints.
pub(super) fn shared_enclosure(
    ranges: &[[usize; 2]],
    bodies: [u32; 2],
    is_composite: impl Fn(u32) -> bool,
) -> Option<u32> {
    let [[a, _], [b, _]] = bodies.map(|body| ranges[body as usize]);
    let lo = a.min(b);
    let hi = a.max(b);
    ranges
        .iter()
        .enumerate()
        .filter_map(|(body, &[start, end])| {
            let body = u32::try_from(body).ok()?;
            (start < lo && hi < end && is_composite(body)).then_some((end - start, body))
        })
        .min_by_key(|&(span, _)| span)
        .map(|(_, body)| body)
}

pub(super) fn frame(shape: &BlockShapeGeometry, rect: Rect, margin: f64) -> Rect {
    let radius = match shape.boundary {
        BlockShapeBoundary::Rectangle { radius, .. } => radius,
        _ => 0.0,
    };
    // Inset the routing rectangle into the rounded corners. The flat outer
    // contact and its lead connect this rectangle to the painted boundary.
    let inset = (1.0 - std::f64::consts::FRAC_1_SQRT_2) * radius + margin;
    rect.inflate(-inset, -inset)
}

pub(super) fn encloses(frame: Rect, rect: Rect) -> bool {
    frame.x0 <= rect.x0 && rect.x1 <= frame.x1 && frame.y0 <= rect.y0 && rect.y1 <= frame.y1
}

#[expect(
    clippy::too_many_arguments,
    reason = "Use the same walls and reservations as the other Block lanes."
)]
pub(super) fn straight(
    placement: EdgePlacement,
    outer: usize,
    edge: &BlockEdge,
    label: Option<&LayoutLabel>,
    shapes: &[BlockShapeGeometry],
    bounds: &[Rect],
    walls: &[Wall],
    reserved: &Reservations,
    margin: f64,
    work: &mut OperationLayoutWorkControl,
) -> Result<Option<(Request, Option<LayoutLabel>)>> {
    let inner = 1 - outer;
    let shapes = placement.bodies.map(|body| &shapes[body as usize]);
    let bounds = placement.bodies.map(|body| bounds[body as usize]);
    let markers = placement.markers(edge);
    let center = Point::new(shapes[inner].allocated.x, shapes[inner].allocated.y);
    let mut nearest: Option<(f64, Request, Option<LayoutLabel>)> = None;
    for side in SIDES {
        let across = across_coordinate(center, side);
        work.charge_adapter(work.checked_add(contact_work(shapes[0]), contact_work(shapes[1]))?)?;
        let ends: [_; 2] = std::array::from_fn(|slot| {
            Terminal::new(
                shapes[slot],
                bounds[slot],
                side,
                markers[slot],
                margin,
                Some(across),
                slot == outer,
            )
        });
        let [Some(a), Some(b)] = ends else { continue };
        let ends = [a, b];
        let shaft = Rect::from_points(knot_point(ends[0].contact), knot_point(ends[1].contact));
        let length =
            (knot_point(ends[outer].contact) - knot_point(ends[inner].contact)).dot(normal(side));
        if nearest.as_ref().is_some_and(|(best, ..)| length >= *best)
            || !encloses(bounds[outer], shaft)
        {
            continue;
        }
        if let Some(request) =
            Request::short_straight(placement, ends, bounds, walls, reserved, margin, work)?
        {
            let caption = if let Some(label) = label {
                let [a, b] = request.ends.each_ref().map(|end| knot_point(end.contact));
                let proposed = LayoutLabel {
                    x: a.x.midpoint(b.x),
                    y: a.y.midpoint(b.y),
                    ..*label
                };
                let area = label_box(&proposed).inflate(margin, margin);
                if !encloses(frame(shapes[outer], bounds[outer], margin), area)
                    || !label_clears_markers(area, &request.ends[0], &request.ends[1])
                    || !reserved.clear_box(area, work)?
                    || !WallSearch::scan(walls).clear(
                        area,
                        0.0,
                        |wall| intersects(area, wall.rect),
                        work,
                    )?
                {
                    continue;
                }
                Some(proposed)
            } else {
                None
            };
            nearest = Some((length, request, caption));
        }
    }
    Ok(nearest.map(|(_, request, caption)| (request, caption)))
}
