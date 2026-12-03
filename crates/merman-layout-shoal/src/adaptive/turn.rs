//! Stage and validate direction changes before publishing them to callers.

use crate::compound;
use crate::flat;
use crate::validate;
use crate::work::{LayoutResult, Work, reserved};
use crate::{
    Axis, Direction, Endpoint, Graph, GroupId, Insets, LayoutError, Options, PortSideHint,
};

pub(super) fn validate_original_edges(graph: &Graph, work: &mut Work<'_>) -> LayoutResult<bool> {
    let missing = LayoutError::InvalidInput("edge endpoint is outside its input array");
    let mut fixed_group_ports = false;
    for edge in &graph.edges {
        work.visit(1)?;
        validate::edge(edge)?;
        for (endpoint, port) in [
            (edge.source, edge.source_port),
            (edge.target, edge.target_port),
        ] {
            match endpoint {
                Endpoint::Node(id) => {
                    let node = graph.nodes.get(id.0 as usize).ok_or(missing)?;
                    validate::port(node.size, port)?;
                }
                Endpoint::Group(id) => {
                    graph.groups.get(id.0 as usize).ok_or(missing)?;
                    if let PortSideHint::FixedOffset { offset, .. } = port {
                        if !offset.is_finite() {
                            return Err(LayoutError::InvalidInput("non-finite group port offset"));
                        }
                        fixed_group_ports = true;
                    }
                }
            }
        }
    }
    Ok(fixed_group_ports)
}

pub(crate) fn copy_graph(graph: &Graph, work: &mut Work<'_>) -> LayoutResult<Graph> {
    fn copy<T: Copy>(items: &[T], work: &mut Work<'_>) -> LayoutResult<Vec<T>> {
        work.charge(items.len())?;
        let mut result = reserved(items.len())?;
        for chunk in items.chunks(128) {
            work.check()?;
            result.extend_from_slice(chunk);
        }
        Ok(result)
    }
    Ok(Graph {
        direction: graph.direction,
        nodes: copy(&graph.nodes, work)?,
        groups: copy(&graph.groups, work)?,
        edges: copy(&graph.edges, work)?,
        rank_constraints: if graph.rank_constraints.is_empty() {
            Vec::new()
        } else {
            copy(&graph.rank_constraints, work)?
        },
        lane_order: copy(&graph.lane_order, work)?,
        fit_width_node_outsets: copy(&graph.fit_width_node_outsets, work)?,
    })
}

fn opposite_direction(direction: Direction) -> Direction {
    match direction {
        Direction::Down => Direction::Up,
        Direction::Up => Direction::Down,
        Direction::Right => Direction::Left,
        Direction::Left => Direction::Right,
    }
}

fn lane_padding_sides(direction: Direction) -> [crate::Side; 4] {
    match direction {
        Direction::Down => [
            crate::Side::Top,
            crate::Side::Bottom,
            crate::Side::Left,
            crate::Side::Right,
        ],
        Direction::Up => [
            crate::Side::Bottom,
            crate::Side::Top,
            crate::Side::Left,
            crate::Side::Right,
        ],
        Direction::Right => [
            crate::Side::Left,
            crate::Side::Right,
            crate::Side::Top,
            crate::Side::Bottom,
        ],
        Direction::Left => [
            crate::Side::Right,
            crate::Side::Left,
            crate::Side::Top,
            crate::Side::Bottom,
        ],
    }
}

fn turn_lane_insets(insets: Insets, original: Direction, target: Direction) -> Insets {
    let values = [insets.top, insets.right, insets.bottom, insets.left];
    let src = lane_padding_sides(original);
    let dst = lane_padding_sides(target);
    let mut rotated = [0.0; 4];
    for (s, d) in src.into_iter().zip(dst) {
        rotated[d as usize] = values[s as usize];
    }
    Insets {
        top: rotated[crate::Side::Top as usize],
        right: rotated[crate::Side::Right as usize],
        bottom: rotated[crate::Side::Bottom as usize],
        left: rotated[crate::Side::Left as usize],
    }
}

pub(crate) fn stage_turn(
    graph: &Graph,
    mut options: Options,
    target: Direction,
    work: &mut Work<'_>,
) -> LayoutResult<(Graph, Options)> {
    validate::options(&options)?;
    validate::graph(graph, work)?;
    validate_original_edges(graph, work)?;
    let mut turned = copy_graph(graph, work)?;
    turn_graph_to_direction(&mut turned, &mut options, target, work)?;
    for node in &turned.nodes {
        work.visit(1)?;
        validate::node(node)?;
        if node
            .parent
            .is_some_and(|id| id.0 as usize >= turned.groups.len())
        {
            return Err(LayoutError::InvalidInput(
                "parent is outside the group array",
            ));
        }
    }
    for group in &turned.groups {
        work.visit(1)?;
        if !validate::measured_group(group)
            || group
                .parent
                .is_some_and(|id| id.0 as usize >= turned.groups.len())
        {
            return Err(LayoutError::InvalidInput(
                "invalid group measurements or parent",
            ));
        }
    }
    for constraint in &turned.rank_constraints {
        work.visit(1)?;
        for endpoint in [constraint.source, constraint.target] {
            if match endpoint {
                Endpoint::Node(id) => id.0 as usize >= turned.nodes.len(),
                Endpoint::Group(id) => id.0 as usize >= turned.groups.len(),
            } {
                return Err(LayoutError::InvalidInput(
                    "rank constraint endpoint is outside its input array",
                ));
            }
        }
    }
    if !turned.lane_order.is_empty() {
        compound::validate_lane_order(&turned, work)?;
    }
    validate_original_edges(&turned, work)?;
    Ok((turned, options))
}

// The adaptive solver owns its candidate, so it can transform it in place.
pub(super) fn turn_graph_to_direction(
    graph: &mut Graph,
    options: &mut Options,
    target: Direction,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    let original = graph.direction;
    if target == original {
        return Ok(());
    }
    let original_axis = original.axis();
    let target_axis = target.axis();
    if original_axis == target_axis {
        graph.direction = target;
        return Ok(());
    }
    options.group_policy.inherit_crossed_direction = false;
    let flat = graph.groups.is_empty();
    let lanes = !graph.lane_order.is_empty();
    let lane_shell = |id: GroupId| {
        lanes
            && graph
                .groups
                .get(id.0 as usize)
                .is_some_and(|group| group.parent.is_none())
    };
    let levels = if flat {
        None
    } else {
        Some(crate::compound::authored_directions(graph, work)?)
    };
    for node in &graph.nodes {
        work.visit(1)?;
        if let Some(parent) = node.parent
            && (parent.0 as usize) >= graph.groups.len()
        {
            return Err(LayoutError::InvalidInput(
                "parent is outside the group array",
            ));
        }
    }
    let node_axis = |node: &crate::NodeSpec| {
        levels
            .as_ref()
            .map_or(original_axis, |levels| levels.axis(node.parent))
    };
    graph.direction = target;
    let turn_port = |endpoint, opposite, hint, work: &mut Work<'_>| -> LayoutResult<_> {
        if matches!(endpoint, Endpoint::Group(id) if lane_shell(id)) {
            return Ok(flat::turn_port(original, target, hint));
        }
        let side = match hint {
            PortSideHint::Auto => return Ok(hint),
            PortSideHint::Side(side) | PortSideHint::FixedOffset { side, .. } => side,
        };
        let (node, axis) = match endpoint {
            Endpoint::Node(id) => {
                let node = *graph
                    .nodes
                    .get(id.0 as usize)
                    .ok_or(LayoutError::InvalidInput(
                        "edge endpoint is outside its input array",
                    ))?;
                validate::port(node.size, hint)?;
                (Some(node), node_axis(&node))
            }
            Endpoint::Group(id) => {
                let levels = levels.as_ref().ok_or(LayoutError::InvalidInput(
                    "group port is outside the group array",
                ))?;
                if matches!(hint, PortSideHint::FixedOffset { offset, .. } if !offset.is_finite()) {
                    return Err(LayoutError::InvalidInput("non-finite group port offset"));
                }
                (
                    None,
                    levels.group_port_axis(id, opposite, &graph.nodes, work)?,
                )
            }
        };
        if axis == target_axis {
            return Ok(hint);
        }
        // An upright box keeps its authored perpendicular contacts. A flow-relative contour
        // turns with its level, so the perpendicular contacts turn with the contour as well.
        let rotates_contour = node.is_some_and(|node| node.flow_relative_axis == Some(axis));
        if side.axis() == target_axis && !lanes && !rotates_contour {
            return Ok(hint);
        }
        let turned = flat::turn_port(original, target, hint);
        if let (Some(mut node), PortSideHint::FixedOffset { side, .. }) = (node, turned) {
            let measured = node.size;
            node.align_flow(target);
            if (!flat && validate::port(measured, turned).is_err())
                || validate::port(node.size, turned).is_err()
            {
                return Ok(PortSideHint::Side(side));
            }
        }
        Ok(turned)
    };
    for edge in &mut graph.edges {
        work.visit(1)?;
        edge.source_port = turn_port(edge.source, edge.target, edge.source_port, work)?;
        edge.target_port = turn_port(edge.target, edge.source, edge.target_port, work)?;
    }
    for node in &mut graph.nodes {
        work.visit(1)?;
        let primary = node.port_span;
        node.port_span = node.perpendicular_port_span.or(primary);
        node.perpendicular_port_span = primary.or_else(|| {
            // A level already aligned to `target_axis` reads the perpendicular span as its
            // primary span. Keep its secondary span inheriting that same value after turning.
            node.port_span
                .filter(|_| node_axis(node) == original_axis)
                .map(|_| {
                    let extent = match target_axis {
                        Axis::Vertical => node.size.height,
                        Axis::Horizontal => node.size.width,
                    };
                    (extent - 2.0 * options.spacing.corner_clearance).max(0.0)
                })
        });
        if flat {
            node.align_flow(target);
        }
    }
    let opposite = opposite_direction(target);
    for group in &mut graph.groups {
        work.visit(1)?;
        if lanes && group.parent.is_none() {
            if let Some(title) = &mut group.title {
                std::mem::swap(&mut title.width, &mut title.height);
            }
            std::mem::swap(&mut group.min_size.width, &mut group.min_size.height);
            group.padding = turn_lane_insets(group.padding, original, target);
            group.direction = Some(target);
            continue;
        }
        if let Some(direction) = group.width_turn_direction {
            group.direction = Some(direction);
        } else if let Some(direction) = group.direction
            && direction.axis() == original_axis
        {
            group.direction = Some(if direction == original {
                target
            } else {
                opposite
            });
        }
    }
    Ok(())
}

pub(super) fn turn_down(
    graph: &mut Graph,
    options: &Options,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    let mut turned_options = *options;
    turn_graph_to_direction(graph, &mut turned_options, Direction::Down, work)
}

pub(super) fn turned_options(mut options: Options) -> Options {
    options.group_policy.inherit_crossed_direction = false;
    if let crate::WidthPolicy::FitWidth(fit) = options.width_policy
        && let Some(rank) = fit.turned_vertical_rank_spacing
    {
        options.spacing.rank = rank;
        options.spacing.component = options.spacing.component.max(rank);
    }
    options
}
