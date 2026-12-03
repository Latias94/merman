use super::MeasuredState;
use crate::Result;
use crate::graph_layout::ir::{Direction, Endpoint, Rect, Side, SolvedEdge, SolvedGraph};
use crate::layout_work::OperationLayoutWorkControl;
use kurbo::Rect as Box2;

#[derive(Default)]
struct Level {
    children: Vec<Endpoint>,
    routes: Vec<usize>,
    has_regions: bool,
}

impl Level {
    fn record_route(&mut self, edge: usize, work: &OperationLayoutWorkControl) -> Result<bool> {
        if self.has_regions && self.routes.last() != Some(&edge) {
            work.try_reserve_vec(&mut self.routes, 1)?;
            self.routes.push(edge);
        }
        Ok(self.has_regions)
    }
}

pub(super) fn stretch(
    input: &MeasuredState<'_>,
    solved: &mut SolvedGraph,
    work: &mut OperationLayoutWorkControl,
) -> Result<()> {
    let is_region = |group: u32| input.groups[group as usize].node.shape == "divider";
    work.charge_adapter(input.groups.len())?;
    if !input
        .groups
        .iter()
        .any(|group| group.node.shape == "divider")
    {
        return Ok(());
    }
    let root = solved.groups.len();
    let level_count = work.checked_add(root, 1)?;
    let owner = |parent: Option<u32>| parent.map_or(root, |id| id as usize);
    work.charge_adapter(work.checked_add(
        work.checked_mul(level_count, 4)?,
        work.checked_add(solved.nodes.len(), solved.edges.len())?,
    )?)?;
    let mut levels = work.try_vec_with_capacity(level_count)?;
    levels.resize_with(level_count, Level::default);
    for (node, measured) in input.graph.nodes.iter().enumerate() {
        let children = &mut levels[owner(measured.parent)].children;
        work.try_reserve_vec(children, 1)?;
        children.push(Endpoint::Node(node as u32));
    }
    for (group, placed) in solved.groups.iter().enumerate() {
        let level = &mut levels[owner(placed.parent)];
        let group = group as u32;
        work.try_reserve_vec(&mut level.children, 1)?;
        level.children.push(Endpoint::Group(group));
        level.has_regions |= is_region(group);
    }

    work.charge_adapter(solved.border_stitches.len())?;
    let mut stitches = solved.border_stitches.iter().peekable();
    let mut attached = work.try_filled(root, [false; 4])?;
    let mut route_boxes = work.try_filled(solved.edges.len(), Box2::ZERO)?;
    for (index, edge) in solved.edges.iter().enumerate() {
        work.charge_adapter(0)?;
        let terminals = [(edge.source, edge.ports.0), (edge.target, edge.ports.1)];
        let crossings = std::iter::from_fn(|| {
            stitches
                .next_if(|stitch| stitch.edge == index)
                .map(|stitch| (Endpoint::Group(stitch.group), stitch.side))
        });
        let mut needed = false;
        for (endpoint, side) in terminals.into_iter().chain(crossings) {
            let parent = match endpoint {
                Endpoint::Node(node) => input.graph.nodes[node as usize].parent,
                Endpoint::Group(group) => {
                    let group = group as usize;
                    attached[group][side as usize] = true;
                    needed |= levels[group].record_route(index, work)?;
                    solved.groups[group].parent
                }
            };
            needed |= levels[owner(parent)].record_route(index, work)?;
        }
        if needed {
            work.charge_adapter(edge.points.len())?;
            route_boxes[index] = route_bounds(edge);
        }
    }

    let mut pending = work.try_vec_with_capacity(level_count)?;
    pending.push(root);
    let mut obstacles = Vec::new();
    while let Some(container) = pending.pop() {
        let level = &levels[container];
        work.charge_adapter(level.children.len().max(1))?;
        pending.extend(level.children.iter().filter_map(|child| match child {
            Endpoint::Group(group) => Some(*group as usize),
            Endpoint::Node(_) => None,
        }));
        if !level.has_regions {
            continue;
        }
        let (interior, direction) = if container == root {
            (
                Box2::new(0.0, 0.0, solved.bounds.width, solved.bounds.height),
                solved.direction,
            )
        } else {
            let placed = &solved.groups[container];
            let padding = placed.padding;
            let outer = rect_bounds(placed.rect);
            let top = placed
                .title
                .as_ref()
                .map_or(outer.y0 + padding.y0, |title| {
                    (title.y + title.height / 2.0 + padding.y1).max(outer.y0 + padding.y0)
                });
            (
                Box2::new(
                    outer.x0 + padding.x0,
                    top,
                    outer.x1 - padding.x1,
                    outer.y1 - padding.y1,
                ),
                placed.direction,
            )
        };
        let horizontal = matches!(direction, Direction::Left | Direction::Right);
        let (near_face, far_face) = if horizontal {
            (Side::Left, Side::Right)
        } else {
            (Side::Top, Side::Bottom)
        };
        obstacles.clear();
        let count = work.checked_add(level.children.len(), level.routes.len())?;
        let sort_steps = (usize::BITS - count.leading_zeros()) as usize;
        work.charge_adapter(work.checked_mul(count, 1 + 4 * sort_steps)?)?;
        work.try_reserve_vec(&mut obstacles, count)?;
        obstacles.extend(level.children.iter().map(|&child| {
            let rect = match child {
                Endpoint::Node(node) => solved.nodes[node as usize],
                Endpoint::Group(group) => solved.groups[group as usize].rect,
            };
            Obstacle::new(Some(child), rect_bounds(rect), horizontal)
        }));
        obstacles.extend(
            level
                .routes
                .iter()
                .map(|&edge| Obstacle::new(None, route_boxes[edge], horizontal)),
        );
        obstacles.sort_unstable_by(|left, right| left.cross[0].total_cmp(&right.cross[0]));
        index_cross_ends(&mut obstacles);
        for &child in &level.children {
            work.charge_adapter(1)?;
            let Endpoint::Group(group) = child else {
                continue;
            };
            if !is_region(group) {
                continue;
            }
            let group = group as usize;
            let rect = rect_bounds(solved.groups[group].rect);
            let [start, end] = span(rect, horizontal);
            let [mut near, mut far] = span(interior, horizontal);
            near = if attached[group][near_face as usize] {
                start
            } else {
                near.min(start)
            };
            far = if attached[group][far_face as usize] {
                end
            } else {
                far.max(end)
            };
            if near == start && far == end {
                continue;
            }
            let mut limits = [near, far];
            constrain_stretch(
                &obstacles,
                child,
                span(rect, !horizontal),
                [start, end],
                &mut limits,
                work,
            )?;
            let [near, far] = limits;
            let placed = &mut solved.groups[group].rect;
            if horizontal {
                placed.x = near;
                placed.width = far - near;
            } else {
                placed.y = near;
                placed.height = far - near;
            }
        }
    }
    Ok(())
}

fn rect_bounds(rect: Rect) -> Box2 {
    Box2::new(rect.x, rect.y, rect.x + rect.width, rect.y + rect.height)
}

fn route_bounds(edge: &SolvedEdge) -> Box2 {
    let Some(first) = edge.points.first() else {
        return Box2::ZERO;
    };
    let mut bounds = Box2::new(first.x, first.y, first.x, first.y);
    for point in &edge.points[1..] {
        let (x, y) = (point.x, point.y);
        bounds = Box2::new(
            bounds.x0.min(x),
            bounds.y0.min(y),
            bounds.x1.max(x),
            bounds.y1.max(y),
        );
    }
    if let Some(label) = &edge.label {
        bounds = bounds.union(Box2::from_center_size(
            (label.x, label.y),
            (label.width, label.height),
        ));
    }
    bounds
}

fn span(bounds: Box2, horizontal: bool) -> [f64; 2] {
    if horizontal {
        [bounds.x0, bounds.x1]
    } else {
        [bounds.y0, bounds.y1]
    }
}

struct Obstacle {
    sibling: Option<Endpoint>,
    along: [f64; 2],
    cross: [f64; 2],
    max_cross_end: f64,
}

impl Obstacle {
    fn new(sibling: Option<Endpoint>, bounds: Box2, horizontal: bool) -> Self {
        let cross = span(bounds, !horizontal);
        Self {
            sibling,
            along: span(bounds, horizontal),
            cross,
            max_cross_end: cross[1],
        }
    }
}

fn index_cross_ends(rows: &mut [Obstacle]) -> f64 {
    let (left, rest) = rows.split_at_mut(rows.len() / 2);
    let Some((median, right)) = rest.split_first_mut() else {
        return f64::NEG_INFINITY;
    };
    median.max_cross_end = median.cross[1]
        .max(index_cross_ends(left))
        .max(index_cross_ends(right));
    median.max_cross_end
}

fn constrain_stretch(
    rows: &[Obstacle],
    region: Endpoint,
    cross: [f64; 2],
    [start, end]: [f64; 2],
    limits: &mut [f64; 2],
    work: &mut OperationLayoutWorkControl,
) -> Result<()> {
    let (left, rest) = rows.split_at(rows.len() / 2);
    let Some((median, right)) = rest.split_first() else {
        return Ok(());
    };
    work.charge_adapter(1)?;
    if median.max_cross_end <= cross[0] || rows[0].cross[0] >= cross[1] {
        return Ok(());
    }
    constrain_stretch(left, region, cross, [start, end], limits, work)?;
    if median.cross[0] >= cross[1] {
        return Ok(());
    }
    if median.sibling != Some(region) && cross[0] < median.cross[1] {
        let [before, after] = median.along;
        if before < start {
            let limit = after.min(start);
            limits[0] = limits[0].max(if median.sibling.is_some() {
                start.midpoint(limit)
            } else {
                limit
            });
        }
        if after > end {
            let limit = before.max(end);
            limits[1] = limits[1].min(if median.sibling.is_some() {
                end.midpoint(limit)
            } else {
                limit
            });
        }
    }
    constrain_stretch(right, region, cross, [start, end], limits, work)
}
