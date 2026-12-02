use super::{
    BlockDiagramRenderModel, BlockEdge, BlockShapeBoundary, BlockShapeGeometry, EdgePlacement,
    HashMap, LayoutLabel, OperationLayoutWorkControl, Point, Rect, Request, Reservations, Result,
    RouteClearance, SIDES, Terminal, Wall, WallSearch, across_coordinate, contact_work, intersects,
    knot_point, label_box, label_clears_markers, normal,
};

pub(super) struct Ancestry {
    ranges: Vec<[usize; 2]>,
    parent: Vec<Option<usize>>,
    depth: Vec<u32>,
}

impl Ancestry {
    pub(super) fn enclosing_slot(&self, bodies: [u32; 2]) -> Option<usize> {
        let [[a, end_a], [b, end_b]] = bodies.map(|body| self.ranges[body as usize]);
        if a < b && b < end_a {
            Some(0)
        } else if b < a && a < end_b {
            Some(1)
        } else {
            None
        }
    }

    /// Returns the deepest composite body that strictly encloses both endpoints.
    ///
    /// Exits in O(1) without touching the work meter beyond the caller's per-edge charge when
    /// either endpoint is a top-level block outside every composite.
    pub(super) fn shared_enclosure(
        &self,
        bodies: [u32; 2],
        is_composite: impl Fn(u32) -> bool,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<Option<u32>> {
        let (Some(mut a), Some(mut b)) = (
            self.parent[bodies[0] as usize],
            self.parent[bodies[1] as usize],
        ) else {
            return Ok(None);
        };
        while self.depth[a] > self.depth[b] {
            work.charge_adapter(1)?;
            let Some(next) = self.parent[a].filter(|&next| self.depth[next] < self.depth[a]) else {
                return Ok(None);
            };
            a = next;
        }
        while self.depth[b] > self.depth[a] {
            work.charge_adapter(1)?;
            let Some(next) = self.parent[b].filter(|&next| self.depth[next] < self.depth[b]) else {
                return Ok(None);
            };
            b = next;
        }
        while a != b {
            work.charge_adapter(1)?;
            let (Some(next_a), Some(next_b)) = (
                self.parent[a].filter(|&next| self.depth[next] < self.depth[a]),
                self.parent[b].filter(|&next| self.depth[next] < self.depth[b]),
            ) else {
                return Ok(None);
            };
            a = next_a;
            b = next_b;
        }
        loop {
            work.charge_adapter(1)?;
            let body = u32::try_from(a).map_err(|_| work.record_arithmetic_overflow())?;
            if is_composite(body) {
                return Ok(Some(body));
            }
            let Some(next) = self.parent[a].filter(|&next| self.depth[next] < self.depth[a]) else {
                return Ok(None);
            };
            a = next;
        }
    }
}

pub(super) fn ancestry(
    model: &BlockDiagramRenderModel,
    bodies: &HashMap<&str, u32>,
    work: &mut OperationLayoutWorkControl,
) -> Result<Ancestry> {
    work.charge_adapter(work.checked_add(model.blocks_flat.len(), bodies.len())?)?;
    let mut ranges = work.try_filled(bodies.len(), [0; 2])?;
    let mut parent = work.try_filled(bodies.len(), None)?;
    let mut depth = work.try_filled(bodies.len(), 0u32)?;
    let Some(root) = model
        .blocks_flat
        .iter()
        .position(|block| block.id == "root" && block.block_type == "composite")
    else {
        return Ok(Ancestry {
            ranges,
            parent,
            depth,
        });
    };
    enum Frame {
        Enter(usize),
        Exit(Option<usize>),
    }
    // The placed model has a validated tree. Entering and leaving each record
    // gives every visible body a preorder interval plus direct parent pointers and depths.
    let mut visited = work.try_filled(bodies.len(), false)?;
    let mut stack = work.try_vec_with_capacity(model.blocks_flat.len())?;
    let mut ancestors: Vec<usize> = Vec::new();
    stack.push(Frame::Enter(root));
    let mut next = 0;
    while let Some(frame) = stack.pop() {
        match frame {
            Frame::Exit(Some(slot)) => {
                ranges[slot][1] = next;
                let popped = ancestors.pop();
                debug_assert_eq!(popped, Some(slot));
            }
            Frame::Exit(None) => {}
            Frame::Enter(index) => {
                let block = &model.blocks_flat[index];
                let additional = work.checked_add(1, block.children.len())?;
                work.charge_adapter(additional)?;
                let body = (index != root && block.block_type != "space")
                    .then(|| bodies.get(block.id.as_str()).copied())
                    .flatten()
                    .map(|body| body as usize);
                let entered = if let Some(slot) = body
                    && !visited[slot]
                {
                    visited[slot] = true;
                    ranges[slot][0] = next;
                    next += 1;
                    parent[slot] = ancestors.last().copied();
                    depth[slot] = u32::try_from(ancestors.len())
                        .map_err(|_| work.record_arithmetic_overflow())?;
                    work.try_reserve_vec(&mut ancestors, 1)?;
                    ancestors.push(slot);
                    Some(slot)
                } else {
                    None
                };
                work.try_reserve_vec(&mut stack, additional)?;
                stack.push(Frame::Exit(entered));
                stack.extend(
                    block
                        .children
                        .iter()
                        .rev()
                        .map(|&child| Frame::Enter(child)),
                );
            }
        }
    }
    Ok(Ancestry {
        ranges,
        parent,
        depth,
    })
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
    clearance: RouteClearance,
    work: &mut OperationLayoutWorkControl,
) -> Result<Option<(Request, Option<LayoutLabel>)>> {
    let margin = clearance.margin;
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
            Request::short_straight(placement, ends, bounds, walls, reserved, clearance, work)?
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
