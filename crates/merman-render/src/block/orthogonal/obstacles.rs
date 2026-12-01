//! Share immutable span obstacles across batches and materialize their per-search halos.

use super::{
    HashMap, Obstacle, ObstacleOwner, OperationLayoutWorkControl, Rect, Result, Wall, rect_bounds,
};
use merman_layout_shoal::geom::{Bounds, Bvh, BvhEntry};
use std::ops::ControlFlow;

pub(super) fn obstacle_of(rect: Rect) -> Obstacle {
    Obstacle {
        x: rect.x0,
        y: rect.y0,
        width: rect.width(),
        height: rect.height(),
    }
}

fn obstacle_bounds(r: Obstacle) -> Bounds {
    rect_bounds(Rect::new(r.x, r.y, r.x + r.width, r.y + r.height))
}

fn rect_key(rect: Rect) -> [u64; 4] {
    [rect.x0, rect.y0, rect.width(), rect.height()].map(f64::to_bits)
}

fn encloses_bounds(outer: Bounds, inner: Bounds) -> bool {
    outer.x[0] <= inner.x[0]
        && inner.x[1] <= outer.x[1]
        && outer.y[0] <= inner.y[0]
        && inner.y[1] <= outer.y[1]
}

fn inflate_bounds(bounds: Bounds, outset: f64) -> Bounds {
    Bounds {
        x: [bounds.x[0] - outset, bounds.x[1] + outset],
        y: [bounds.y[0] - outset, bounds.y[1] + outset],
    }
}

fn touches_bounds(a: Bounds, b: Bounds) -> bool {
    a.x[0] <= b.x[1] && b.x[0] <= a.x[1] && a.y[0] <= b.y[1] && b.y[0] <= a.y[1]
}

#[derive(Clone, Copy)]
struct OtherWall {
    rect: Rect,
    guide: bool,
    title_node: Option<u32>,
}

#[derive(Clone, Copy)]
struct BaseBvhItem {
    rect: Rect,
    is_node: bool,
    guide: bool,
    title_node: Option<u32>,
}

impl BaseBvhItem {
    fn bounds(self, node_outset: f64) -> Bounds {
        let rect = if self.is_node {
            self.rect.inflate(node_outset, node_outset)
        } else {
            self.rect
        };
        obstacle_bounds(obstacle_of(rect))
    }
}

/// Shared obstacle set derived once per `solve_requests` call from the invariant `walls`
/// and request marker footprints, then materialized linearly per batch and `node_outset`.
pub(super) struct BaseSpanObstacles {
    body_by_node: Vec<Option<Rect>>,
    base_bodies: Vec<Rect>,
    base_other_walls: Vec<OtherWall>,
    base_other_guides: usize,
    base_other_blockers: usize,
    has_composites: bool,
    base_bvh: Option<Bvh<BaseBvhItem>>,
}

impl BaseSpanObstacles {
    pub(super) fn new(
        walls: &[Wall],
        markers: &[Wall],
        min_nodes: usize,
        has_composites: bool,
        need_bvh: bool,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<Self> {
        let count = work.checked_add(walls.len(), markers.len())?;
        work.charge_adapter(work.checked_add(count, walls.len())?)?;
        let mut node_slots = min_nodes;
        let mut body_count = 0usize;
        for wall in walls {
            match wall.owner {
                ObstacleOwner::Node(node) => {
                    body_count += 1;
                    node_slots = node_slots.max(work.checked_add(node as usize, 1)?);
                }
                ObstacleOwner::GroupTitle(node) => {
                    node_slots = node_slots.max(work.checked_add(node as usize, 1)?);
                }
                _ => {}
            }
        }
        let mut body_by_node = work.try_filled(node_slots, None)?;
        let mut seen_bodies: HashMap<[u64; 4], ()> = work.try_hash_map(body_count)?;
        let mut base_bodies = work.try_vec_with_capacity(body_count)?;
        for wall in walls {
            if let ObstacleOwner::Node(node) = wall.owner {
                body_by_node[node as usize] = Some(wall.rect);
                if seen_bodies.insert(rect_key(wall.rect), ()).is_none() {
                    base_bodies.push(wall.rect);
                }
            }
        }
        let other_cap = count.saturating_sub(body_count);
        let mut seen_others: HashMap<[u64; 4], usize> = work.try_hash_map(other_cap)?;
        let mut base_other_walls: Vec<OtherWall> = work.try_vec_with_capacity(other_cap)?;
        for &wall in walls.iter().chain(markers) {
            if matches!(wall.owner, ObstacleOwner::Node(_)) {
                continue;
            }
            // A node and an enclosed caption give the same exclusion region as the node alone
            // for every non-negative node outset.
            if let ObstacleOwner::GroupTitle(node) = wall.owner
                && let Some(body) = body_by_node[node as usize]
                && encloses_bounds(
                    obstacle_bounds(obstacle_of(body)),
                    obstacle_bounds(obstacle_of(wall.rect)),
                )
            {
                continue;
            }
            let guide = !matches!(wall.owner, ObstacleOwner::Marker(..));
            let title_node = match wall.owner {
                ObstacleOwner::GroupTitle(node) => Some(node),
                _ => None,
            };
            let key = rect_key(wall.rect);
            match seen_others.entry(key) {
                std::collections::hash_map::Entry::Occupied(entry) => {
                    let existing = &mut base_other_walls[*entry.get()];
                    existing.guide |= guide;
                    if existing.title_node != title_node {
                        existing.title_node = None;
                    }
                }
                std::collections::hash_map::Entry::Vacant(entry) => {
                    entry.insert(base_other_walls.len());
                    base_other_walls.push(OtherWall {
                        rect: wall.rect,
                        guide,
                        title_node,
                    });
                }
            }
        }
        let mut base_other_guides = 0usize;
        let mut base_other_blockers = 0usize;
        for other in &base_other_walls {
            if other.guide {
                base_other_guides += 1;
            } else {
                base_other_blockers += 1;
            }
        }
        let base_bvh = if need_bvh {
            let bvh_cap = work.checked_add(base_bodies.len(), base_other_walls.len())?;
            work.charge_adapter(bvh_cap)?;
            let mut bvh_items = work.try_vec_with_capacity(bvh_cap)?;
            for &rect in &base_bodies {
                bvh_items.push(BaseBvhItem {
                    rect,
                    is_node: true,
                    guide: true,
                    title_node: None,
                });
            }
            // Keep zero-thickness guide shaft walls in `base_bvh` so marker blockers
            // that enclose them retain guide-promotion symmetry in `subsumes_guide`.
            for &other in &base_other_walls {
                bvh_items.push(BaseBvhItem {
                    rect: other.rect,
                    is_node: false,
                    guide: other.guide,
                    title_node: other.title_node,
                });
            }
            Some(
                Bvh::build_controlled(
                    bvh_items,
                    |item| obstacle_bounds(obstacle_of(item.rect)),
                    work,
                )
                .map_err(|error| work.map_shoal_error(error))?,
            )
        } else {
            None
        };
        Ok(Self {
            body_by_node,
            base_bodies,
            base_other_walls,
            base_other_guides,
            base_other_blockers,
            has_composites,
            base_bvh,
        })
    }

    fn body_for(&self, node: u32, exterior_walls: &[Wall]) -> Option<Rect> {
        self.body_by_node
            .get(node as usize)
            .copied()
            .flatten()
            .or_else(|| {
                exterior_walls
                    .iter()
                    .find(|wall| wall.owner == ObstacleOwner::Node(node))
                    .map(|wall| wall.rect)
            })
    }

    fn title_enclosed(
        &self,
        title_node: Option<u32>,
        rect: Rect,
        exterior_walls: &[Wall],
        node_outset: f64,
    ) -> bool {
        let Some(node) = title_node else {
            return false;
        };
        let Some(body) = self.body_for(node, exterior_walls) else {
            return false;
        };
        encloses_bounds(
            obstacle_bounds(obstacle_of(body.inflate(node_outset, node_outset))),
            obstacle_bounds(obstacle_of(rect)),
        )
    }

    pub(super) fn materialize(
        &self,
        exterior_walls: &[Wall],
        node_outset: f64,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<[Vec<Obstacle>; 2]> {
        let mut ext_rects = [Rect::ZERO; 2];
        let mut ext_len = 0usize;
        for wall in exterior_walls {
            let key = rect_key(wall.rect);
            if ext_rects[..ext_len]
                .iter()
                .all(|&existing| rect_key(existing) != key)
            {
                ext_rects[ext_len] = wall.rect;
                ext_len += 1;
            }
        }
        let guides_cap = work.checked_add(
            work.checked_add(self.base_bodies.len(), ext_len)?,
            self.base_other_guides,
        )?;
        let blockers_cap = self.base_other_blockers;
        work.charge_adapter(work.checked_add(guides_cap, blockers_cap)?)?;

        if !self.has_composites || node_outset <= 0.0 {
            let mut guides = work.try_vec_with_capacity(guides_cap)?;
            let mut blockers = work.try_vec_with_capacity(blockers_cap)?;
            for &rect in self.base_bodies.iter().chain(&ext_rects[..ext_len]) {
                guides.push(obstacle_of(rect.inflate(node_outset, node_outset)));
            }
            for &other in &self.base_other_walls {
                if self.title_enclosed(other.title_node, other.rect, exterior_walls, node_outset) {
                    continue;
                }
                let obstacle = obstacle_of(other.rect);
                if other.guide {
                    guides.push(obstacle);
                } else {
                    blockers.push(obstacle);
                }
            }
            return Ok([guides, blockers]);
        }

        let index = self
            .base_bvh
            .as_ref()
            .expect("base_bvh is built whenever composite subsumption runs");
        let ext_inflated = [
            if ext_len > 0 {
                obstacle_bounds(obstacle_of(ext_rects[0].inflate(node_outset, node_outset)))
            } else {
                Bounds {
                    x: [0.0, 0.0],
                    y: [0.0, 0.0],
                }
            },
            if ext_len > 1 {
                obstacle_bounds(obstacle_of(ext_rects[1].inflate(node_outset, node_outset)))
            } else {
                Bounds {
                    x: [0.0, 0.0],
                    y: [0.0, 0.0],
                }
            },
        ];
        let is_covered = |bounds: Bounds,
                          is_other_non_guide: bool,
                          work: &mut OperationLayoutWorkControl|
         -> Result<bool> {
            for &outer in &ext_inflated[..ext_len] {
                if (outer != bounds || is_other_non_guide) && encloses_bounds(outer, bounds) {
                    return Ok(true);
                }
            }
            let covered = index.visit(|entry| -> Result<_> {
                work.charge_adapter(1)?;
                Ok(match entry {
                    BvhEntry::Node(outer) => ControlFlow::Continue(encloses_bounds(
                        inflate_bounds(outer, node_outset),
                        bounds,
                    )),
                    BvhEntry::Item(item) => {
                        if self.title_enclosed(
                            item.title_node,
                            item.rect,
                            exterior_walls,
                            node_outset,
                        ) {
                            return Ok(ControlFlow::Continue(true));
                        }
                        let outer = item.bounds(node_outset);
                        let same_as_guide = is_other_non_guide && item.is_node && outer == bounds;
                        if (outer != bounds || same_as_guide) && encloses_bounds(outer, bounds) {
                            ControlFlow::Break(())
                        } else {
                            ControlFlow::Continue(true)
                        }
                    }
                })
            })?;
            Ok(covered.is_break())
        };
        let subsumes_guide =
            |bounds: Bounds, work: &mut OperationLayoutWorkControl| -> Result<bool> {
                for &inner in &ext_inflated[..ext_len] {
                    if encloses_bounds(bounds, inner) {
                        return Ok(true);
                    }
                }
                let found = index.visit(|entry| -> Result<_> {
                    work.charge_adapter(1)?;
                    Ok(match entry {
                        BvhEntry::Node(outer) => ControlFlow::Continue(touches_bounds(
                            bounds,
                            inflate_bounds(outer, node_outset),
                        )),
                        BvhEntry::Item(item) if item.guide => {
                            if self.title_enclosed(
                                item.title_node,
                                item.rect,
                                exterior_walls,
                                node_outset,
                            ) {
                                return Ok(ControlFlow::Continue(true));
                            }
                            if encloses_bounds(bounds, item.bounds(node_outset)) {
                                ControlFlow::Break(())
                            } else {
                                ControlFlow::Continue(true)
                            }
                        }
                        BvhEntry::Item(_) => ControlFlow::Continue(true),
                    })
                })?;
                Ok(found.is_break())
            };

        let mut guides = work.try_vec_with_capacity(work.checked_add(guides_cap, blockers_cap)?)?;
        let mut blockers = work.try_vec_with_capacity(blockers_cap)?;
        for &rect in self.base_bodies.iter().chain(&ext_rects[..ext_len]) {
            let obstacle = obstacle_of(rect.inflate(node_outset, node_outset));
            let bounds = obstacle_bounds(obstacle);
            if !is_covered(bounds, false, work)? {
                guides.push(obstacle);
            }
        }
        for &other in &self.base_other_walls {
            if self.title_enclosed(other.title_node, other.rect, exterior_walls, node_outset) {
                continue;
            }
            let obstacle = obstacle_of(other.rect);
            let bounds = obstacle_bounds(obstacle);
            if is_covered(bounds, !other.guide, work)? {
                continue;
            }
            let guide = other.guide || subsumes_guide(bounds, work)?;
            if guide {
                guides.push(obstacle);
            } else {
                blockers.push(obstacle);
            }
        }
        Ok([guides, blockers])
    }
}

#[cfg(test)]
pub(super) fn span_obstacles(
    walls: &[Wall],
    markers: &[Wall],
    node_outset: f64,
    work: &mut OperationLayoutWorkControl,
) -> Result<[Vec<Obstacle>; 2]> {
    let base = BaseSpanObstacles::new(walls, markers, 0, true, node_outset > 0.0, work)?;
    base.materialize(&[], node_outset, work)
}
