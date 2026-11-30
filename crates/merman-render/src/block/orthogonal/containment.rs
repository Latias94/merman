use super::{
    BlockDiagramRenderModel, BlockEdge, BlockShapeBoundary, BlockShapeGeometry, EdgePlacement,
    HashMap, ObstacleOwner, OperationLayoutWorkControl, Point, Rect, Request, Reservations, Result,
    SIDES, Terminal, Wall, across_coordinate, clear_pair, contact_work, edge_marker_geometry,
    intersects, knot_point, normal,
};

pub(super) fn ancestry(
    model: &BlockDiagramRenderModel,
    bodies: &HashMap<&str, u32>,
    work: &mut OperationLayoutWorkControl,
) -> Result<Vec<[usize; 2]>> {
    work.charge_adapter(model.blocks_flat.len())?;
    let mut ranges = vec![[0; 2]; bodies.len()];
    let Some(root) = model
        .blocks_flat
        .iter()
        .position(|block| block.id == "root" && block.block_type == "composite")
    else {
        return Ok(ranges);
    };
    // The placed model has a validated tree. Entering and leaving each record
    // gives every visible body a preorder interval over its descendants.
    let mut stack = vec![(root, false)];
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
            work.charge_adapter(1 + block.children.len())?;
            if let Some(body) = body {
                ranges[body as usize][0] = next;
                next += 1;
            }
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
    shapes: &[BlockShapeGeometry],
    bounds: &[Rect],
    walls: &[Wall],
    reserved: &Reservations,
    margin: f64,
    work: &mut OperationLayoutWorkControl,
) -> Result<Option<Request>> {
    let inner = 1 - outer;
    let shapes = placement.bodies.map(|body| &shapes[body as usize]);
    let bounds = placement.bodies.map(|body| bounds[body as usize]);
    let markers = [true, false].map(|start| edge_marker_geometry(edge, start));
    let occupied = markers
        .iter()
        .flatten()
        .map(|marker| marker.routing.trim + marker.routing.depth)
        .sum::<f64>();
    let center = Point::new(shapes[inner].allocated.x, shapes[inner].allocated.y);
    let mut nearest: Option<(f64, Request)> = None;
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
        let mut ends = [a, b];
        let shaft = Rect::from_points(knot_point(ends[0].contact), knot_point(ends[1].contact));
        let length =
            (knot_point(ends[outer].contact) - knot_point(ends[inner].contact)).dot(normal(side));
        if length <= 0.0
            || length < occupied
            || nearest.as_ref().is_some_and(|(best, _)| length >= *best)
            || !encloses(bounds[outer], shaft)
        {
            continue;
        }
        // A straight shaft needs space for the ink of both markers but no
        // extra runways for turns. A marker may just touch its peer's outline.
        for end in &mut ends {
            end.anchor = end.contact;
        }
        let ink = ends.each_ref().map(Terminal::marker_bounds);
        if !clear_pair(&ends[0], &ends[1], 0.0)
            || ink
                .iter()
                .flatten()
                .any(|&rect| !encloses(bounds[outer], rect))
            || ink[outer].is_some_and(|rect| intersects(rect, bounds[inner]))
        {
            continue;
        }
        work.charge_adapter(walls.len())?;
        let inner_node = placement.bodies[inner];
        if walls.iter().any(|wall| {
            if wall.owner == ObstacleOwner::Node(inner_node)
                || wall.text_behind(inner_node, &ends[inner])
            {
                return false;
            }
            let obstacle = wall.rect.inflate(margin, margin);
            intersects(shaft, obstacle)
                || ink.iter().flatten().any(|&rect| intersects(rect, obstacle))
        }) || !reserved.clear_box(shaft.inflate(margin, margin), work)?
            || !reserved.clear(&ends[0], placement.bodies[0], margin, work)?
            || !reserved.clear(&ends[1], placement.bodies[1], margin, work)?
        {
            continue;
        }
        nearest = Some((
            length,
            Request {
                placement,
                ends,
                label: None,
            },
        ));
    }
    Ok(nearest.map(|(_, request)| request))
}
