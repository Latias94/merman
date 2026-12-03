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
) -> LayoutResult<(Vec<Side>, Option<Vec<bool>>)> {
    work.charge(hierarchy.borders.len())?;
    let mut sides = filled(hierarchy.borders.len(), Side::Top)?;
    let mut root_returns = None;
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
                    node.solver.group_proxy = true;
                    if let Some(hint) = hierarchy.group_order_hint(id, level.direction) {
                        node.order_hint = Some(hint);
                        node.order_hint_direction = Some(level.direction);
                        node.solver.cross_only_order_hint = true;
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
            node.solver.boundary = if sides[port] == start {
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
        links.extend(legs.clone().map(|leg| {
            let (min_rank_span, weight) = leg.rank_span_and_weight(graph);
            flat::RankEdge {
                from: index(leg.source),
                to: index(leg.target),
                weight,
                min_rank_span,
            }
        }));
        let spans = flat::rank_edge_spans_with_constraints(
            &nodes,
            &links,
            &level.constraints,
            options,
            work,
        )?;
        // The forward proxy can drop return edges and caption ranks when each root
        // contact stitches directly to its tier. With nested seams, their order also
        // depends on routes and captions inside the intervening frames.
        if level_id == graph.groups.len()
            && hierarchy.lanes.is_none()
            && graph.rank_constraints.is_empty()
            && hierarchy.depth == 1
            && options.cycle_policy == crate::CyclePolicy::HybridAdaptive
            && level.items.len() >= 3
            && serial_groups(
                hierarchy,
                level,
                legs.clone().zip(spans.iter().copied()),
                work,
            )?
        {
            work.charge(graph.edges.len())?;
            let mut returns = filled(graph.edges.len(), false)?;
            for (leg, &span) in legs.clone().zip(&spans) {
                work.visit(1)?;
                returns[leg.edge] = span < 0;
            }
            root_returns = Some(returns);
        }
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
    Ok((sides, root_returns))
}

fn serial_groups<'a>(
    hierarchy: &Hierarchy,
    level: &super::hierarchy::Level,
    spans: impl Iterator<Item = (&'a super::hierarchy::Leg, i64)>,
    work: &mut Work<'_>,
) -> LayoutResult<bool> {
    use Terminal::Item;

    work.charge(level.items.len())?;
    let mut peers = filled(level.items.len(), [None; 2])?;
    let mut gaps = 0;
    for (leg, span) in spans {
        work.visit(1)?;
        let (Item(from @ Endpoint::Group(_), Some(_)), Item(to @ Endpoint::Group(_), Some(_))) =
            (leg.source, leg.target)
        else {
            return Ok(false);
        };
        if span < 0 {
            continue;
        }
        if span != 1 {
            return Ok(false);
        }
        let (from, to) = (hierarchy.item_slot(from), hierarchy.item_slot(to));
        if peers[from][0].is_some_and(|next| next != to)
            || peers[to][1].is_some_and(|previous| previous != from)
        {
            return Ok(false);
        }
        if peers[from][0].is_none() {
            gaps += 1;
            peers[from][0] = Some(to);
            peers[to][1] = Some(from);
        }
    }
    Ok(gaps + 1 == level.items.len())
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
            let (sides, _) = assign(&graph, &hierarchy, &options, &mut work).unwrap();
            assert_eq!(sides, [expected; 2], "{root:?} through {outer:?}");
        }
    }

    #[test]
    fn nested_seams_keep_the_measured_proxy_order() {
        let mut graph = Graph {
            groups: (0..3).map(GroupSpec::new).collect(),
            nodes: (0..3)
                .map(|index| {
                    let mut node = NodeSpec::new(Size::default(), index);
                    node.parent = Some(GroupId(index));
                    node
                })
                .collect(),
            edges: [(0, 1), (1, 2), (2, 0)]
                .map(|(from, to)| EdgeSpec::new(NodeId(from).into(), NodeId(to).into()))
                .to_vec(),
            ..Default::default()
        };
        let options = Options::default();
        let returns = |graph: &Graph| {
            let mut control = NoopWorkControl;
            let mut work = Work::new(&mut control);
            let hierarchy = super::super::hierarchy::build(graph, &options, &mut work).unwrap();
            assign(graph, &hierarchy, &options, &mut work).unwrap().1
        };
        assert!(returns(&graph).is_some_and(|edges| edges.into_iter().any(|long| long)));
        let mut nested = GroupSpec::new(3);
        nested.parent = Some(GroupId(1));
        graph.groups.push(nested);
        graph.nodes[1].parent = Some(GroupId(3));
        assert_eq!(returns(&graph), None);
    }

    #[test]
    fn a_short_return_does_not_invalidate_an_ordered_forward_chain() {
        let graph = Graph {
            groups: (0..3).map(GroupSpec::new).collect(),
            nodes: (0..6)
                .map(|index| {
                    let mut node = NodeSpec::new(Size::default(), index);
                    node.parent = Some(GroupId(index / 2));
                    node
                })
                .collect(),
            edges: [(0, 2), (1, 3), (2, 4), (3, 5), (3, 1)]
                .map(|(from, to)| EdgeSpec::new(NodeId(from).into(), NodeId(to).into()))
                .to_vec(),
            ..Default::default()
        };
        let options = Options::default();
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let hierarchy = super::super::hierarchy::build(&graph, &options, &mut work).unwrap();
        let (_, returns) = assign(&graph, &hierarchy, &options, &mut work).unwrap();
        assert_eq!(returns.unwrap(), [false, false, false, false, true]);
    }
}
