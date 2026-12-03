//! Fixed and active walls in the placed Block diagram.

use super::{
    BlockDiagramLayout, BlockDiagramRenderModel, BlockTypographyThemePlan, EdgePlacement, Endpoint,
    LayoutLabel, ObstacleOwner, OperationLayoutWorkControl, Rect, Result, RoutePoint, Side,
    SolvedRequest, Terminal, TerminalContact, block_label_is_effectively_empty,
    decode_block_label_html, fallback, intersects, is_composite, knot_point, label_box, loops,
    rect_bounds,
};
#[cfg(test)]
use merman_layout_shoal::Rect as Obstacle;
use merman_layout_shoal::geom::{Bounds, Bvh, BvhEntry};
use std::ops::ControlFlow;

#[derive(Clone, Copy)]
pub(super) struct Wall {
    pub(super) rect: Rect,
    pub(super) owner: ObstacleOwner,
}

impl Wall {
    pub(super) fn marker(rect: Rect, edge: usize, body: u32, contact: RoutePoint) -> Self {
        Self {
            rect,
            owner: ObstacleOwner::Marker(edge, TerminalContact::new(Endpoint::Node(body), contact)),
        }
    }

    pub(super) fn label(label: &LayoutLabel, edge: usize) -> Self {
        Self {
            rect: label_box(label),
            owner: ObstacleOwner::EdgeLabel(edge),
        }
    }

    pub(super) fn outset(self, distance: f64) -> Self {
        Self {
            rect: self.rect.inflate(distance, distance),
            ..self
        }
    }

    #[cfg(test)]
    pub(super) fn obstacle(self, node_outset: f64) -> Obstacle {
        let rect = if matches!(self.owner, ObstacleOwner::Node(_)) {
            self.rect.inflate(node_outset, node_outset)
        } else {
            self.rect
        };
        Obstacle {
            x: rect.x0,
            y: rect.y0,
            width: rect.width(),
            height: rect.height(),
        }
    }

    pub(super) fn text_behind(self, node: u32, terminal: &Terminal) -> bool {
        if self.owner != ObstacleOwner::GroupTitle(node) {
            return false;
        }
        let contact = knot_point(terminal.contact);
        match terminal.direction() {
            Side::Top => self.rect.y0 >= contact.y,
            Side::Right => self.rect.x1 <= contact.x,
            Side::Bottom => self.rect.y1 <= contact.y,
            Side::Left => self.rect.x0 >= contact.x,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct WallSearch<'a> {
    walls: &'a [Wall],
    indexed: Option<&'a Bvh<Wall>>,
    exterior: [Option<Wall>; 2],
}

impl<'a> WallSearch<'a> {
    pub(super) fn walls(self) -> impl Iterator<Item = Wall> + 'a {
        self.walls
            .iter()
            .copied()
            .chain(self.exterior.into_iter().flatten())
    }

    pub(super) fn scan(walls: &'a [Wall]) -> Self {
        Self {
            walls,
            indexed: None,
            exterior: [None; 2],
        }
    }

    pub(super) fn build(
        walls: &[Wall],
        work: &mut OperationLayoutWorkControl,
    ) -> Result<Bvh<Wall>> {
        work.charge_adapter(walls.len())?;
        let copy = work.try_copy_slice(walls)?;
        Bvh::build_controlled(copy, |wall| rect_bounds(wall.rect), work)
            .map_err(|error| work.map_shoal_error(error))
    }

    pub(super) fn with_index(walls: &'a [Wall], index: &'a Bvh<Wall>) -> Self {
        // The tree indexes the unchanged prefix. Terminal selection can append fallback
        // footprints between requests without rebuilding the shared obstacles.
        Self {
            walls,
            indexed: Some(index),
            exterior: [None; 2],
        }
    }

    pub(super) fn with_exterior(mut self, placement: EdgePlacement, bounds: &[Rect]) -> Self {
        self.exterior = placement.exterior_walls(bounds);
        self
    }

    pub(super) fn clear(
        self,
        region: Rect,
        outset: f64,
        mut blocks: impl FnMut(&Wall) -> bool,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<bool> {
        let prefix = if let Some(index) = self.indexed {
            let hit = index.visit(|entry| -> Result<_> {
                work.charge_adapter(1)?;
                Ok(match entry {
                    BvhEntry::Node(Bounds {
                        x: [x0, x1],
                        y: [y0, y1],
                    }) => {
                        let halo = Rect::new(x0, y0, x1, y1).inflate(outset, outset);
                        ControlFlow::Continue(intersects(region, halo))
                    }
                    BvhEntry::Item(wall) if blocks(wall) => ControlFlow::Break(()),
                    BvhEntry::Item(_) => ControlFlow::Continue(true),
                })
            })?;
            if hit.is_break() {
                return Ok(false);
            }
            index.into_iter().len()
        } else {
            0
        };
        for wall in self.walls[prefix..]
            .iter()
            .chain(self.exterior.iter().flatten())
        {
            work.charge_adapter(1)?;
            if blocks(wall) {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

pub(super) fn fixed_walls(
    model: &BlockDiagramRenderModel,
    layout: &BlockDiagramLayout,
    bounds: &[Rect],
    typography: &BlockTypographyThemePlan,
    work: &mut OperationLayoutWorkControl,
) -> Result<Option<Vec<Wall>>> {
    let mut walls = work.try_vec_with_capacity(work.checked_mul(layout.nodes.len(), 2)?)?;
    for (index, ((node, shape), &record)) in layout
        .nodes
        .iter()
        .zip(&layout.shape_geometries)
        .zip(&layout.node_records)
        .enumerate()
    {
        work.charge_adapter(1)?;
        let body = u32::try_from(index).map_err(|_| work.record_arithmetic_overflow())?;
        let source = &model.blocks_flat[record];
        if !is_composite(shape) {
            walls.push(Wall {
                rect: bounds[index],
                owner: ObstacleOwner::Node(body),
            });
        }
        if let Some(width) = node.label_width.filter(|&w| w > 0.0)
            && let Some(height) = node.label_height.filter(|&h| h > 0.0)
            && !block_label_is_effectively_empty(&decode_block_label_html(&source.label))
        {
            let offset = shape.label_offset(&source.block_type, height, Some(typography.padding()));
            walls.push(Wall {
                rect: Rect::from_center_size(
                    (node.x + offset.x, node.y + offset.y),
                    (width, height),
                ),
                owner: ObstacleOwner::GroupTitle(body),
            });
        }
    }
    // Some compatibility-only grid constructions have nonfinite slot geometry.
    if walls.iter().any(|wall| !wall.rect.is_finite())
        || layout
            .edges
            .iter()
            .filter_map(|edge| edge.label.as_ref())
            .any(|label| !label_box(label).is_finite())
    {
        return Ok(None);
    }
    Ok(Some(walls))
}

pub(super) fn active_caption_wall(
    occurrence: usize,
    caption: Option<&LayoutLabel>,
    grid_label: Option<&LayoutLabel>,
    solved: bool,
    blocked_grid: bool,
    fallback_to_grid_label: bool,
) -> Option<Wall> {
    let label = if solved {
        caption.or_else(|| grid_label.filter(|_| fallback_to_grid_label))
    } else {
        caption.or_else(|| grid_label.filter(|_| !blocked_grid || fallback_to_grid_label))
    };
    label.map(|label| Wall::label(label, occurrence))
}

pub(super) struct ActiveWalls<'a> {
    pub(super) fixed: &'a [Wall],
    pub(super) loop_plans: &'a [(EdgePlacement, loops::LoopPlan)],
    pub(super) placements: &'a [EdgePlacement],
    pub(super) placed_loops: &'a [bool],
    pub(super) layout: &'a BlockDiagramLayout,
    pub(super) canvas_caption_outset: f64,
}

impl ActiveWalls<'_> {
    pub(super) fn collect(
        &self,
        solved: &[Option<SolvedRequest>],
        captions: &[Option<LayoutLabel>],
        grid: &mut fallback::LazyGridEdges<'_>,
        fallback_to_grid_label: bool,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<Vec<Wall>> {
        let Self {
            fixed,
            loop_plans,
            placements,
            placed_loops,
            layout,
            canvas_caption_outset,
        } = *self;
        let base_cap = work.checked_add(fixed.len(), work.checked_mul(solved.len(), 3)?)?;
        work.charge_adapter(base_cap)?;
        let caption_outset = if fallback_to_grid_label {
            canvas_caption_outset
        } else {
            0.0
        };
        let mut walls = work.try_vec_with_capacity(base_cap)?;
        walls.extend_from_slice(fixed);
        for (placement, plan) in loop_plans {
            let wall_count = plan.walls(placement.occurrence, caption_outset).count();
            work.try_reserve_vec(&mut walls, wall_count)?;
            for wall in plan.walls(placement.occurrence, caption_outset) {
                work.charge_adapter(1)?;
                walls.push(wall);
            }
        }
        work.try_reserve_vec(&mut walls, placements.len())?;
        for placement in placements {
            let occurrence = placement.occurrence;
            if placed_loops[occurrence] {
                // The loop plan already reserved the caption at its new position.
                continue;
            }
            let is_solved = solved[occurrence].is_some();
            let grid_label = layout.edges[placement.index].label.as_ref();
            let blocked_grid = if !is_solved && grid_label.is_some() {
                grid.is_blocked(occurrence, work)?
            } else {
                false
            };
            if let Some(wall) = active_caption_wall(
                occurrence,
                captions[occurrence].as_ref(),
                grid_label,
                is_solved,
                blocked_grid,
                fallback_to_grid_label,
            ) {
                walls.push(wall.outset(caption_outset));
            }
        }
        work.try_reserve_vec(&mut walls, work.checked_mul(solved.len(), 2)?)?;
        for (occurrence, route) in solved.iter().enumerate() {
            let markers = match route {
                Some(route) => route.request.marker_walls(),
                None if grid.has_placement(occurrence) => {
                    let fallback_edge = grid.get(occurrence, work)?;
                    if fallback_to_grid_label {
                        fallback_edge.rendered_markers()
                    } else {
                        fallback_edge.safe_markers()
                    }
                }
                None => [None; 2],
            };
            walls.extend(markers.into_iter().flatten());
        }
        for route in solved.iter().flatten().filter(|route| route.reserved_shaft) {
            work.charge_adapter(route.points.len())?;
            work.try_reserve_vec(&mut walls, route.points.len())?;
            walls.extend(route.shafts());
        }
        Ok(walls)
    }
}
