use super::hierarchy::{Hierarchy, Terminal};
use crate::flat::{self, BoundaryRank};
use crate::work::{LayoutResult, Work, filled, reserved};
use crate::{Direction, Endpoint, Graph, NodeSpec, Options, PortSideHint, Side, Size, WorkError};

pub(super) fn flow_sides(direction: Direction) -> (Side, Side) {
    match direction {
        Direction::Down => (Side::Top, Side::Bottom),
        Direction::Up => (Side::Bottom, Side::Top),
        Direction::Right => (Side::Left, Side::Right),
        Direction::Left => (Side::Right, Side::Left),
    }
}

fn explicit(hint: PortSideHint) -> Option<Side> {
    match hint {
        PortSideHint::Auto => None,
        PortSideHint::Side(side) | PortSideHint::FixedOffset { side, .. } => Some(side),
    }
}

pub(super) fn assign(
    graph: &Graph,
    hierarchy: &Hierarchy,
    options: &Options,
    work: &mut Work<'_>,
) -> LayoutResult<Vec<Side>> {
    work.charge(hierarchy.borders.len())?;
    let mut sides = filled(hierarchy.borders.len(), Side::Top)?;
    for (index, border) in hierarchy.borders.iter().enumerate() {
        let (start, end) = flow_sides(hierarchy.levels[border.level].direction);
        let edge = graph.edges[border.edge];
        let owner = Endpoint::Group(crate::GroupId(border.level as u32));
        sides[index] = if border.outgoing && edge.target == owner {
            explicit(edge.target_port).unwrap_or(end)
        } else if !border.outgoing && edge.source == owner {
            explicit(edge.source_port).unwrap_or(start)
        } else if border.outgoing {
            end
        } else {
            start
        };
    }
    for &level_id in &hierarchy.order {
        let level = &hierarchy.levels[level_id];
        work.visit(level.legs.len() + 1)?;
        if !level.legs.iter().any(|leg| {
            [leg.source, leg.target]
                .iter()
                .any(|t| matches!(t, Terminal::Item(_, Some(_))))
        }) {
            continue;
        }
        let count = level
            .items
            .len()
            .checked_add(level.ports.len())
            .ok_or(WorkError::ArithmeticOverflow)?;
        work.charge(count)?;
        let mut nodes = reserved(count)?;
        let (start, end) = flow_sides(level.direction);
        for (slot, &item) in level.items.iter().enumerate() {
            let mut node = NodeSpec::new(
                Size::default(),
                u32::try_from(slot).map_err(|_| WorkError::ArithmeticOverflow)?,
            );
            match item {
                Endpoint::Node(id) => {
                    node.order_hint = graph.nodes[id.0 as usize].order_hint_in(level.direction);
                }
                Endpoint::Group(id) => {
                    node.group_proxy = true;
                    if let Some(hint) = hierarchy.group_order_hint(id, level.direction) {
                        node.order_hint = Some(hint);
                        node.order_hint_direction = Some(level.direction);
                        node.cross_only_order_hint = true;
                    }
                }
            }
            nodes.push(node);
        }
        for &port in &level.ports {
            let mut node = NodeSpec::new(
                Size::default(),
                u32::try_from(nodes.len()).map_err(|_| WorkError::ArithmeticOverflow)?,
            );
            node.boundary = if sides[port] == start {
                Some(BoundaryRank::Start)
            } else if sides[port] == end {
                Some(BoundaryRank::End)
            } else {
                None
            };
            nodes.push(node);
        }
        let index = |terminal| match terminal {
            Terminal::Item(item, _) => hierarchy.item_slot(item),
            Terminal::Boundary(port) => level.items.len() + hierarchy.borders[port].slot,
        };
        let ranked = |terminal| match terminal {
            Terminal::Item(item, _) => hierarchy.lane_shell(graph, item).is_none(),
            Terminal::Boundary(_) => true,
        };
        let legs = level
            .legs
            .iter()
            .filter(|leg| ranked(leg.source) && ranked(leg.target));
        work.charge(level.legs.len())?;
        let mut links = reserved(level.legs.len())?;
        links.extend(
            legs.clone()
                .map(|leg| (index(leg.source), index(leg.target))),
        );
        let spans =
            flat::rank_spans_with_constraints(&nodes, &links, &level.constraints, options, work)?;
        for (leg, span) in legs.zip(spans) {
            let (outgoing, incoming) = if span < 0 { (start, end) } else { (end, start) };
            for (terminal, other, side) in [
                (leg.source, leg.target, outgoing),
                (leg.target, leg.source, incoming),
            ] {
                if let Terminal::Item(_, Some(port)) = terminal {
                    // An orthogonal transit keeps the normal it acquired on entry to the enclosing
                    // frame. Its local rank has no say over that outer face.
                    let transit = if !options.group_policy.inherit_crossed_direction
                        && !leg.main
                        && let Terminal::Boundary(boundary) = other
                        && sides[boundary].axis() != level.direction.axis()
                    {
                        Some(sides[boundary])
                    } else {
                        None
                    };
                    sides[port] = transit.unwrap_or(side);
                }
            }
        }
    }
    Ok(sides)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EdgeSpec, GroupId, GroupSpec, NodeId, NoopWorkControl};

    #[test]
    fn explicit_orthogonal_scope_keeps_the_transit_normal_into_its_child() {
        for (root, outer, expected) in [
            (Direction::Down, Direction::Right, Side::Top),
            (Direction::Up, Direction::Left, Side::Bottom),
            (Direction::Right, Direction::Down, Side::Left),
            (Direction::Left, Direction::Up, Side::Right),
        ] {
            let mut frame = GroupSpec::new(0);
            frame.direction = Some(outer);
            let mut nested = GroupSpec::new(1);
            nested.parent = Some(GroupId(0));
            nested.direction = Some(root);
            let source = NodeSpec::new(
                Size {
                    width: 20.0,
                    height: 20.0,
                },
                0,
            );
            let mut target = NodeSpec::new(source.size, 1);
            target.parent = Some(GroupId(1));
            let graph = Graph {
                direction: root,
                nodes: vec![source, target],
                groups: vec![frame, nested],
                edges: vec![EdgeSpec::new(NodeId(0).into(), NodeId(1).into())],
                ..Default::default()
            };
            let mut options = Options::default();
            options.group_policy.inherit_crossed_direction = false;
            let mut control = NoopWorkControl;
            let mut work = Work::new(&mut control);
            let hierarchy = super::super::hierarchy::build(&graph, &options, &mut work).unwrap();
            let sides = assign(&graph, &hierarchy, &options, &mut work).unwrap();
            assert_eq!(sides, [expected; 2], "{root:?} through {outer:?}");
        }
    }
}
