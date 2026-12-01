use super::hierarchy::{Hierarchy, Terminal};
use super::sides::flow_sides;
use crate::flat::{self, Expanded};
use crate::work::{LayoutResult, Work, filled, reserved};
use crate::{
    Endpoint, Graph, GroupId, LayoutError, Options, PortSideHint, RankPolicy, Side, WorkError,
};

#[derive(Debug, PartialEq)]
pub(super) struct Hints {
    pub(super) items: Vec<Option<f64>>,
    pub(super) ports: Vec<Option<f64>>,
    pub(super) flat_crossings: u64,
}

/// Each tier of a serial hierarchy can already order its members along an authored path.
pub(super) fn has_member_paths(
    graph: &Graph,
    hierarchy: &Hierarchy,
    work: &mut Work<'_>,
) -> LayoutResult<bool> {
    for level in &hierarchy.levels[..graph.groups.len()] {
        work.visit(level.items.len() + level.legs.len() + 1)?;
        if level.direction != graph.direction || level.items.len() < 2 {
            return Ok(false);
        }
        for &item in &level.items {
            let Endpoint::Node(id) = item else {
                return Ok(false);
            };
            let node = &graph.nodes[id.0 as usize];
            if node.effective_cross_key().is_some() || node.position_hint.is_some() {
                return Ok(false);
            }
        }
        work.charge(level.items.len())?;
        let mut path = filled(level.items.len(), (None, false))?;
        let mut links = 0;
        for leg in &level.legs {
            let (Terminal::Item(from, None), Terminal::Item(to, None)) = (leg.source, leg.target)
            else {
                continue;
            };
            let (from, to) = (hierarchy.item_slot(from), hierarchy.item_slot(to));
            if from == to || path[from].0.is_some() || path[to].1 {
                return Ok(false);
            }
            path[from].0 = Some(to);
            path[to].1 = true;
            links += 1;
        }
        if links + 1 != path.len() {
            return Ok(false);
        }
        work.visit(path.len())?;
        let mut next = path.iter().position(|&(_, incoming)| !incoming);
        let mut visited = 0;
        while let Some(item) = next {
            work.visit(1)?;
            visited += 1;
            next = path[item].0;
        }
        if visited != path.len() {
            return Ok(false);
        }
    }
    Ok(true)
}

#[derive(Clone, Copy, Default)]
struct Leaves {
    count: usize,
    mean: f64,
    first_rank: u32,
    last_rank: u32,
}

impl Leaves {
    fn include(&mut self, other: Self) {
        if other.count == 0 {
            return;
        }
        if self.count == 0 {
            *self = other;
            return;
        }
        let total = self.count + other.count;
        let fraction = other.count as f64 / total as f64;
        self.mean = if self.mean.is_sign_positive() == other.mean.is_sign_positive() {
            self.mean + (other.mean - self.mean) * fraction
        } else {
            self.mean * (1.0 - fraction) + other.mean * fraction
        };
        self.first_rank = self.first_rank.min(other.first_rank);
        self.last_rank = self.last_rank.max(other.last_rank);
        self.count = total;
    }
}

fn flow_hint(
    chain: &[u32],
    ranks: &[u32],
    across: &[f64],
    boundary_rank: u32,
    first_face: bool,
    near: usize,
    work: &mut Work<'_>,
) -> LayoutResult<Option<f64>> {
    work.visit(chain.len().max(1).ilog2() as usize + 2)?;
    let at = chain.partition_point(|&vertex| ranks[vertex as usize] < boundary_rank);
    let on_face = chain
        .get(at)
        .filter(|&&v| ranks[v as usize] == boundary_rank);
    let inside = on_face.map_or(across[near], |&v| across[v as usize]);
    let (outside, outside_rank) = if first_face {
        (at.checked_sub(1), boundary_rank.checked_sub(1))
    } else {
        (
            Some(at + usize::from(on_face.is_some())),
            boundary_rank.checked_add(1),
        )
    };
    if let Some(&vertex) = outside.and_then(|index| chain.get(index))
        && Some(ranks[vertex as usize]) == outside_rank
    {
        return Ok(flow_key(inside, across[vertex as usize]));
    }
    Ok(None)
}

fn flow_key(near: f64, far: f64) -> Option<f64> {
    let key = near + far * 1e-6;
    key.is_finite().then_some(key)
}

#[derive(Clone, Copy, Default)]
struct ForwardNeighbors {
    incoming: bool,
    targets: Option<ForwardTargets>,
}

#[derive(Clone, Copy)]
struct ForwardTargets {
    first: usize,
    last: usize,
    count: usize,
}

/// `returns` comes from the direct group chain verified in `sides::assign`.
/// With unit spans, full member coverage, and unique edges, each group is one tight rank.
/// Ordered target intervals make each DFS visit on the next rank extend a prefix of its
/// declaration order. Shared target ports are ties, so the initial proxy order has zero crossings.
fn forward_hints(
    graph: &Graph,
    hierarchy: &Hierarchy,
    sides: &[Side],
    returns: &[bool],
    work: &mut Work<'_>,
) -> LayoutResult<Option<Hints>> {
    let nodes = graph.nodes.len();
    let groups = graph.groups.len();
    if nodes > graph.edges.len().saturating_mul(2) {
        // Full coverage needs at least one forward incidence per member.
        return Ok(None);
    }
    work.charge(nodes)?;
    let mut neighbors = filled(nodes, ForwardNeighbors::default())?;
    for (edge, &returning) in graph.edges.iter().zip(returns) {
        work.visit(1)?;
        if returning {
            continue;
        }
        let (Endpoint::Node(from), Endpoint::Node(to)) = (edge.source, edge.target) else {
            return Ok(None);
        };
        let (from, to) = (from.0 as usize, to.0 as usize);
        if graph.nodes[from].parent == graph.nodes[to].parent
            || edge.min_rank_span > 1
            || edge.source_port != PortSideHint::Auto
            || edge.target_port != PortSideHint::Auto
        {
            return Ok(None);
        }
        let target = hierarchy.node_slots[to];
        neighbors[to].incoming = true;
        let targets = neighbors[from].targets.get_or_insert(ForwardTargets {
            first: target,
            last: target,
            count: 0,
        });
        targets.first = targets.first.min(target);
        targets.last = targets.last.max(target);
        targets.count += 1;
    }

    let items = nodes
        .checked_add(groups)
        .ok_or(WorkError::ArithmeticOverflow)?;
    work.charge(items)?;
    let mut keys = filled(items, None)?;
    for (group, level) in hierarchy.levels[..groups].iter().enumerate() {
        work.visit(1)?;
        let Some(&Endpoint::Node(first)) = level.items.first() else {
            return Ok(None);
        };
        let first = neighbors[first.0 as usize];
        let mut previous_target = None;
        let mut leaves = Leaves::default();
        let middle = (level.items.len() - 1) as f64 * 0.5;
        for (slot, &item) in level.items.iter().enumerate() {
            work.visit(1)?;
            let Endpoint::Node(node) = item else {
                return Ok(None);
            };
            let id = node.0 as usize;
            let member = neighbors[id];
            let spec = &graph.nodes[id];
            // Every tier has a forward contact on each available side of the chain.
            // Check that every member participates on those same sides.
            if member.incoming != first.incoming
                || member.targets.is_some() != first.targets.is_some()
                || spec.effective_cross_key().is_some()
                || spec.boundary.is_some()
                || spec.pin != 0
                || spec.group_proxy
            {
                return Ok(None);
            }
            if let Some(targets) = member.targets {
                // Coverage and ordered intervals force every interior slot to belong to this
                // source. Extra occurrences are parallel edges, which insert a proxy rank.
                if previous_target.is_some_and(|previous| previous > targets.first)
                    || targets.count != targets.last - targets.first + 1
                {
                    return Ok(None);
                }
                previous_target = Some(targets.last);
            }
            let mean = slot as f64 - middle;
            keys[id] = Some(mean);
            leaves.include(Leaves {
                count: 1,
                mean,
                ..Leaves::default()
            });
        }
        keys[nodes + group] = Some(leaves.mean);
    }

    work.charge(hierarchy.borders.len())?;
    let mut ports = reserved(hierarchy.borders.len())?;
    let (start, end) = flow_sides(graph.direction);
    for (border, &side) in hierarchy.borders.iter().zip(sides) {
        work.visit(1)?;
        let edge = graph.edges[border.edge];
        let (Endpoint::Node(from), Endpoint::Node(to)) = (edge.source, edge.target) else {
            return Ok(None);
        };
        let (near, far) = if border.outgoing {
            (from, to)
        } else {
            (to, from)
        };
        let far = keys[far.0 as usize];
        let forward_face = if border.outgoing { end } else { start };
        let hint = if !returns[border.edge] && side == forward_face {
            keys[near.0 as usize]
                .zip(far)
                .and_then(|(near, far)| flow_key(near, far))
                .or(far)
        } else {
            far
        };
        ports.push(hint);
    }
    work.finish()?;
    Ok(Some(Hints {
        items: keys,
        ports,
        flat_crossings: 0,
    }))
}

pub(super) fn ordered(
    graph: &Graph,
    hierarchy: &Hierarchy,
    options: &Options,
    (sides, root_returns): (&[Side], Option<&[bool]>),
    expanded: &mut Expanded,
    work: &mut Work<'_>,
) -> LayoutResult<Option<Hints>> {
    work.check()?;
    if graph.nodes.is_empty()
        || hierarchy.borders.len() < 2
        || hierarchy.borders.len() > options.caps.max_ordered_compound_ports
        || graph.edges.len() > options.caps.max_ordered_compound_edges
    {
        return Ok(None);
    }
    if sides.len() != hierarchy.borders.len() {
        return Err(LayoutError::InvalidInput("missing compound border sides"));
    }
    for level in &hierarchy.levels {
        work.visit(1)?;
        if level.direction != graph.direction && !level.ports.is_empty() {
            return Ok(None);
        }
    }
    if options.rank_policy == RankPolicy::TightenedLongestPath
        && let Some(returns) = root_returns
        && let Some(hints) = forward_hints(graph, hierarchy, sides, returns, work)?
    {
        return Ok(Some(hints));
    }
    proxy_hints(
        graph,
        hierarchy,
        options,
        (sides, root_returns),
        expanded,
        work,
    )
}

fn proxy_hints(
    graph: &Graph,
    hierarchy: &Hierarchy,
    options: &Options,
    (sides, root_returns): (&[Side], Option<&[bool]>),
    expanded: &mut Expanded,
    work: &mut Work<'_>,
) -> LayoutResult<Option<Hints>> {
    let nodes = graph.nodes.len();
    let root = graph.groups.len();
    let items = nodes
        .checked_add(root)
        .ok_or(WorkError::ArithmeticOverflow)?;
    work.charge(items)?;
    let mut parents = filled(root, None)?;
    work.charge(hierarchy.levels.len())?;
    let mut same_scope = filled(hierarchy.levels.len(), false)?;
    same_scope[root] = true;
    for &parent in &hierarchy.order {
        work.visit(1)?;
        for &item in &hierarchy.levels[parent].items {
            work.visit(1)?;
            if let Endpoint::Group(id) = item {
                let id = id.0 as usize;
                parents[id] = (parent != root).then_some(GroupId(parent as u32));
                same_scope[id] =
                    same_scope[parent] && hierarchy.levels[id].direction == graph.direction;
            }
        }
    }
    work.charge(nodes.checked_mul(2).ok_or(WorkError::ArithmeticOverflow)?)?;
    let mut groups = reserved(nodes)?;
    let mut proxy_node = reserved(nodes)?;
    let mut proxy = Graph {
        direction: graph.direction,
        nodes: reserved(nodes)?,
        ..Default::default()
    };
    for &original in &graph.nodes {
        work.visit(1)?;
        let level = original.parent.map_or(root, |id| id.0 as usize);
        if !same_scope[level] {
            proxy_node.push(None);
            continue;
        }
        proxy_node.push(Some(crate::NodeId(proxy.nodes.len() as u32)));
        groups.push(original.parent);
        let mut node = crate::NodeSpec {
            parent: None,
            // This proxy has different ranks and component origins than its member levels.
            order_hint: original.order_hint_in(graph.direction),
            cross_only_order_hint: true,
            position_hint: None,
            ..original
        };
        node.align_flow(graph.direction);
        proxy.nodes.push(node);
    }
    if proxy.nodes.is_empty() {
        return Ok(None);
    }
    work.charge(
        graph
            .edges
            .len()
            .checked_mul(2)
            .ok_or(WorkError::ArithmeticOverflow)?,
    )?;
    proxy.edges = reserved(graph.edges.len())?;
    let mut proxy_edge = reserved(graph.edges.len())?;
    for (index, &original) in graph.edges.iter().enumerate() {
        work.visit(1)?;
        if !root_returns.is_some_and(|returns| returns[index])
            && let (Endpoint::Node(from), Endpoint::Node(to)) = (original.source, original.target)
            && from != to
            && let (Some(from), Some(to)) = (proxy_node[from.0 as usize], proxy_node[to.0 as usize])
        {
            proxy_edge.push(Some(proxy.edges.len()));
            let mut edge = original;
            edge.source = from.into();
            edge.target = to.into();
            if root_returns.is_some() {
                // The forward corridor owns the order. Captions are seated by its main legs.
                edge.label = None;
            }
            proxy.edges.push(edge);
        } else {
            proxy_edge.push(None);
        }
    }
    if !graph.rank_constraints.is_empty() {
        work.charge(graph.rank_constraints.len())?;
        proxy.rank_constraints = reserved(graph.rank_constraints.len())?;
        for &constraint in &graph.rank_constraints {
            work.visit(1)?;
            if let (Endpoint::Node(from), Endpoint::Node(to)) =
                (constraint.source, constraint.target)
                && let (Some(from), Some(to)) =
                    (proxy_node[from.0 as usize], proxy_node[to.0 as usize])
            {
                proxy.rank_constraints.push(crate::RankConstraint::new(
                    from.into(),
                    to.into(),
                    constraint.min_rank_span,
                ));
            }
        }
    }
    let (across, flat_crossings) = flat::compound_order(
        &proxy,
        &groups,
        &parents,
        options,
        root_returns.is_some(),
        expanded,
        work,
    )?;
    let ranks = expanded.order_ranks();
    let chains = expanded.order_chains();
    work.charge(items)?;
    let mut keys = filled(items, None)?;
    work.charge(hierarchy.levels.len())?;
    let mut leaves = filled(hierarchy.levels.len(), Leaves::default())?;
    for &level in hierarchy.order.iter().rev() {
        work.visit(1)?;
        if !same_scope[level] {
            continue;
        }
        let mut group = Leaves::default();
        for &item in &hierarchy.levels[level].items {
            work.visit(1)?;
            let child = match item {
                Endpoint::Node(id) => {
                    let index = id.0 as usize;
                    let Some(proxy) = proxy_node[index] else {
                        continue;
                    };
                    let proxy = proxy.0 as usize;
                    let mean = across[proxy];
                    if !mean.is_finite() {
                        return Err(LayoutError::InvalidInput(
                            "non-finite leaf order coordinate",
                        ));
                    }
                    keys[index] = Some(mean);
                    Leaves {
                        count: 1,
                        mean,
                        first_rank: ranks[proxy],
                        last_rank: ranks[proxy],
                    }
                }
                Endpoint::Group(id) => leaves[id.0 as usize],
            };
            group.include(child);
        }
        leaves[level] = group;
        if level != root && group.count != 0 {
            keys[nodes + level] = Some(group.mean);
        }
    }
    work.charge(hierarchy.borders.len())?;
    let mut ports = reserved(hierarchy.borders.len())?;
    for (border, &side) in hierarchy.borders.iter().zip(sides) {
        work.visit(1)?;
        let edge = graph.edges[border.edge];
        let (near, far) = if border.outgoing {
            (edge.source, edge.target)
        } else {
            (edge.target, edge.source)
        };
        let peer = if far == Endpoint::Group(GroupId(border.level as u32)) {
            near
        } else {
            far
        };
        let mut hint = keys[super::item_index(graph, peer)];
        let (first, last) = flow_sides(hierarchy.levels[border.level].direction);
        if (side == first || side == last)
            && let (Some(index), Endpoint::Node(near)) = (proxy_edge[border.edge], near)
            && let Some(near) = proxy_node[near.0 as usize]
        {
            let first_face = side == first;
            let group = leaves[border.level];
            hint = flow_hint(
                &chains[index],
                ranks,
                &across,
                if first_face {
                    group.first_rank
                } else {
                    group.last_rank
                },
                first_face,
                near.0 as usize,
                work,
            )?
            .or(hint);
        }
        ports.push(hint);
    }
    work.finish()?;
    Ok(Some(Hints {
        items: keys,
        ports,
        flat_crossings,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compound::hierarchy::build;
    use crate::compound::sides;
    use crate::{
        Axis, Direction, EdgeSpec, GroupSpec, NodeId, NodeSpec, NoopWorkControl, PortSideHint,
        Size, WorkControl,
    };

    fn serial_chain() -> Graph {
        let mut graph = Graph {
            groups: (0..3).map(GroupSpec::new).collect(),
            ..Graph::default()
        };
        for tier in 0..3 {
            for declaration in [2, 0, 1] {
                let mut node = NodeSpec::new(Size::default(), 3 * tier + declaration);
                node.parent = Some(GroupId(2 - tier));
                graph.nodes.push(node);
            }
        }
        for (from, to) in [
            (0, 3),
            (1, 4),
            (2, 5),
            (3, 6),
            (4, 7),
            (5, 8),
            (1, 5),
            (8, 2),
        ] {
            graph
                .edges
                .push(EdgeSpec::new(NodeId(from).into(), NodeId(to).into()));
        }
        graph
    }

    fn serial_inputs(graph: &Graph, options: &Options) -> (Hierarchy, Vec<Side>, Vec<bool>) {
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let hierarchy = build(graph, options, &mut work).unwrap();
        let (sides, returns) = sides::assign(graph, &hierarchy, options, &mut work).unwrap();
        let returns = returns.expect("direct group chain");
        assert!(returns.last().is_some_and(|&returning| returning));
        (hierarchy, sides, returns)
    }

    struct Budget(usize);

    impl WorkControl for Budget {
        fn check(&mut self) -> Result<(), WorkError> {
            Ok(())
        }

        fn charge(&mut self, units: usize) -> Result<(), WorkError> {
            self.0 = self.0.checked_sub(units).ok_or(WorkError::Interrupted)?;
            Ok(())
        }
    }

    #[test]
    fn serial_preorder_matches_proxy_under_a_tighter_budget() {
        for direction in [
            Direction::Down,
            Direction::Up,
            Direction::Right,
            Direction::Left,
        ] {
            let graph = Graph {
                direction,
                ..serial_chain()
            };
            let options = Options::default();
            let (hierarchy, sides, returns) = serial_inputs(&graph, &options);
            let ports = (&sides[..], Some(&returns[..]));
            let mut expanded = Expanded::default();
            let mut run = |budget: &mut Budget| {
                ordered(
                    &graph,
                    &hierarchy,
                    &options,
                    ports,
                    &mut expanded,
                    &mut Work::new(budget),
                )
            };

            let mut budget = Budget(usize::MAX);
            let actual = run(&mut budget).unwrap().unwrap();
            let units = usize::MAX - budget.0;
            assert_eq!(run(&mut Budget(units)).unwrap().unwrap(), actual);
            assert_eq!(
                run(&mut Budget(units - 1)),
                Err(WorkError::Interrupted.into())
            );
            let mut reference = |work: &mut Work<'_>| {
                proxy_hints(&graph, &hierarchy, &options, ports, &mut expanded, work)
            };
            assert_eq!(
                reference(&mut Work::new(&mut Budget(units))),
                Err(WorkError::Interrupted.into())
            );
            assert_eq!(
                reference(&mut Work::new(&mut NoopWorkControl))
                    .unwrap()
                    .unwrap(),
                actual
            );
        }
    }

    #[test]
    fn serial_preorder_falls_back_for_uncovered_members_inversions_and_parallel_edges() {
        let mut uncovered = serial_chain();
        uncovered.edges.remove(0);
        let mut inverted = serial_chain();
        inverted
            .edges
            .insert(0, EdgeSpec::new(NodeId(0).into(), NodeId(4).into()));
        let mut parallel = serial_chain();
        parallel.edges.insert(0, parallel.edges[0]);
        let options = Options::default();
        for graph in [uncovered, inverted, parallel] {
            let (hierarchy, sides, returns) = serial_inputs(&graph, &options);
            assert_eq!(
                forward_hints(
                    &graph,
                    &hierarchy,
                    &sides,
                    &returns,
                    &mut Work::new(&mut NoopWorkControl)
                )
                .unwrap(),
                None
            );
        }
    }

    fn fan() -> Graph {
        let mut graph = Graph {
            groups: (0..5).map(GroupSpec::new).collect(),
            ..Default::default()
        };
        graph.groups[1].parent = Some(GroupId(0));
        graph.groups[2].parent = Some(GroupId(0));
        for (index, group) in [
            Some(1),
            Some(3),
            Some(2),
            Some(1),
            Some(3),
            Some(2),
            None,
            None,
            Some(1),
        ]
        .into_iter()
        .enumerate()
        {
            let size = Size {
                width: 24.0 + index as f64,
                height: 18.0,
            };
            let mut node = NodeSpec::new(size, index as u32);
            node.parent = group.map(GroupId);
            graph.nodes.push(node);
        }
        graph
            .edges
            .push(EdgeSpec::new(GroupId(0).into(), NodeId(0).into()));
        graph
            .edges
            .push(EdgeSpec::new(NodeId(0).into(), NodeId(0).into()));
        for node in 0..6 {
            graph
                .edges
                .push(EdgeSpec::new(NodeId(6).into(), NodeId(node).into()));
            graph
                .edges
                .push(EdgeSpec::new(NodeId(node).into(), NodeId(7).into()));
        }
        graph
    }

    fn hints(graph: &Graph, options: &Options, expanded: &mut Expanded) -> Option<Hints> {
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let h = build(graph, options, &mut work).unwrap();
        let (sides, root_returns) = sides::assign(graph, &h, options, &mut work).unwrap();
        ordered(
            graph,
            &h,
            options,
            (&sides, root_returns.as_deref()),
            expanded,
            &mut work,
        )
        .unwrap()
    }

    #[test]
    fn all_leaves_contribute_to_weighted_group_means_and_nested_blocks_stay_contiguous() {
        for direction in [Direction::Down, Direction::Right] {
            let mut graph = fan();
            graph.direction = direction;
            let mut expanded = Expanded::default();
            let hints = hints(&graph, &Options::default(), &mut expanded).unwrap();
            let ranks = expanded.order_ranks();
            assert!(ranks[..6].iter().all(|&rank| rank == ranks[0]));
            assert!(hints.items[..graph.nodes.len()].iter().all(Option::is_some));
            let key = |id: usize| hints.items[id].unwrap();
            let mut row: Vec<_> = (0..6).collect();
            row.sort_by(|&left, &right| key(left).total_cmp(&key(right)));
            for members in [&[0, 2, 3, 5][..], &[0, 3], &[2, 5], &[1, 4]] {
                let places: Vec<_> = row
                    .iter()
                    .enumerate()
                    .filter(|(_, id)| members.contains(id))
                    .map(|(at, _)| at)
                    .collect();
                assert_eq!(
                    places.last().unwrap() - places.first().unwrap() + 1,
                    members.len(),
                    "{row:?}"
                );
            }
            for (group, members) in [&[0, 2, 3, 5, 8][..], &[0, 3, 8], &[2, 5], &[1, 4]]
                .into_iter()
                .enumerate()
            {
                let expected = members.iter().copied().map(key).sum::<f64>() / members.len() as f64;
                assert!((key(graph.nodes.len() + group) - expected).abs() < 1e-8);
            }
            assert_eq!(hints.items[graph.nodes.len() + 4], None);
        }
    }

    #[test]
    fn order_proxy_uses_the_repaired_forest() {
        let mut graph = fan();
        let options = Options::default();
        let mut expanded = Expanded::default();
        let expected = hints(&graph, &options, &mut expanded).unwrap();
        graph.groups[0].parent = Some(GroupId(1));
        let actual = hints(&graph, &options, &mut expanded).unwrap();
        assert_eq!(actual.items, expected.items);
        assert_eq!(actual.ports, expected.ports);
        assert_eq!(actual.flat_crossings, expected.flat_crossings);
        assert_eq!(graph.groups[0].parent, Some(GroupId(1)));
    }

    #[test]
    fn an_isolated_rotated_leaf_does_not_disable_same_axis_port_ordering() {
        let mut graph = fan();
        let isolated = GroupId(4);
        graph.groups[isolated.0 as usize].parent = Some(GroupId(0));
        graph.groups[isolated.0 as usize].direction = Some(Direction::Right);
        let first = graph.nodes.len();
        let mut options = Options::default();
        options.group_policy.inherit_crossed_direction = false;
        let mut expanded = Expanded::default();
        let before = hints(&graph, &options, &mut expanded).unwrap();
        for seq in first..first + 2 {
            let mut node = NodeSpec::new(
                Size {
                    width: 20.0,
                    height: 100.0,
                },
                seq as u32,
            );
            node.parent = Some(isolated);
            node.flow_relative_axis = Some(Axis::Horizontal);
            graph.nodes.push(node);
        }
        let mut local_edge =
            EdgeSpec::new(NodeId(first as u32).into(), NodeId(first as u32 + 1).into());
        local_edge.source_port = PortSideHint::FixedOffset {
            side: Side::Right,
            offset: 20.0,
        };
        graph.edges.push(local_edge);
        let ordered = hints(&graph, &options, &mut expanded).unwrap();
        assert!(ordered.items[..first].iter().all(Option::is_some));
        assert_eq!(ordered.items[first..first + 2], [None, None]);
        assert_eq!(ordered.items[first + 2..], before.items[first..]);
        assert_eq!(ordered.ports, before.ports);
        assert!(ordered.ports.iter().all(Option::is_some));
        let layout = crate::layout(&graph, &options).unwrap();
        let source = layout.nodes[first];
        let contact = layout.edges.last().unwrap().points[0];
        assert!((contact.x - source.x - source.width).abs() < 1e-9);
        assert!((contact.y - source.center().y - 20.0).abs() < 1e-9);

        graph
            .edges
            .push(EdgeSpec::new(NodeId(6).into(), NodeId(first as u32).into()));
        assert!(hints(&graph, &options, &mut expanded).is_none());
    }

    #[test]
    fn flow_face_hints_use_each_proxy_edge_at_the_groups_boundary_rank() {
        let mut graph = Graph {
            groups: vec![GroupSpec::new(0)],
            ..Default::default()
        };
        for id in 0..4 {
            let mut node = NodeSpec::new(
                Size {
                    width: 50.0,
                    height: 24.0,
                },
                id,
            );
            node.parent = (id < 2).then_some(GroupId(0));
            graph.nodes.push(node);
        }
        graph
            .edges
            .push(EdgeSpec::new(GroupId(0).into(), NodeId(0).into()));
        graph
            .edges
            .push(EdgeSpec::new(NodeId(1).into(), NodeId(1).into()));
        for (from, to) in [(0, 1), (1, 2), (2, 3), (0, 3), (0, 3)] {
            graph
                .edges
                .push(EdgeSpec::new(NodeId(from).into(), NodeId(to).into()));
        }
        let options = Options::default();
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let h = build(&graph, &options, &mut work).unwrap();
        let (mut sides, root_returns) = sides::assign(&graph, &h, &options, &mut work).unwrap();
        let mut expanded = Expanded::default();
        let result = ordered(
            &graph,
            &h,
            &options,
            (&sides, root_returns.as_deref()),
            &mut expanded,
            &mut work,
        )
        .unwrap()
        .unwrap();
        let groups: Vec<_> = graph.nodes.iter().map(|node| node.parent).collect();
        let mut proxy = graph.clone();
        for node in &mut proxy.nodes {
            node.parent = None;
        }
        proxy.groups.clear();
        proxy.edges.drain(..2);
        let (across, crossings) = flat::compound_order(
            &proxy,
            &groups,
            &[None],
            &options,
            false,
            &mut expanded,
            &mut work,
        )
        .unwrap();
        assert_eq!(crossings, result.flat_crossings);
        let ranks = expanded.order_ranks();
        let last = ranks[0].max(ranks[1]);
        let mut distinct = Vec::new();
        for edge in [5, 6] {
            let chain = &expanded.order_chains()[edge - 2];
            let vertex_at = |rank| {
                chain
                    .iter()
                    .map(|&id| id as usize)
                    .find(|&id| ranks[id] == rank)
                    .unwrap()
            };
            let inside = vertex_at(last);
            assert!(inside >= graph.nodes.len());
            let expected = across[inside] + across[vertex_at(last + 1)] * 1e-6;
            let border = h
                .borders
                .iter()
                .position(|border| border.edge == edge && border.outgoing)
                .unwrap();
            assert_eq!(result.ports[border], Some(expected));
            distinct.push(expected);
        }
        assert_ne!(distinct[0], distinct[1]);
        let border = h
            .borders
            .iter()
            .position(|border| border.edge == 6 && border.outgoing)
            .unwrap();
        assert_eq!(sides[border], Side::Bottom);
        sides[border] = Side::Top;
        let changed = ordered(
            &graph,
            &h,
            &options,
            (&sides, root_returns.as_deref()),
            &mut expanded,
            &mut work,
        )
        .unwrap()
        .unwrap();
        assert_eq!(changed.ports[border], result.items[3]);
        assert_ne!(changed.ports[border], result.ports[border]);
    }

    #[test]
    fn incoming_parallel_chains_use_the_first_rank_and_the_preceding_rank() {
        let mut graph = Graph {
            groups: vec![GroupSpec::new(0)],
            ..Default::default()
        };
        for index in 0..4 {
            let mut node = NodeSpec::new(
                Size {
                    width: 50.,
                    height: 24.,
                },
                index,
            );
            node.parent = matches!(index, 1 | 2).then_some(GroupId(0));
            graph.nodes.push(node);
        }
        for (source, target) in [(0, 1), (1, 2), (2, 3), (0, 2), (0, 2)] {
            graph
                .edges
                .push(EdgeSpec::new(NodeId(source).into(), NodeId(target).into()));
        }
        let options = Options::default();
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let hierarchy = build(&graph, &options, &mut work).unwrap();
        let (sides, root_returns) = sides::assign(&graph, &hierarchy, &options, &mut work).unwrap();
        let mut expanded = Expanded::default();
        let hints = ordered(
            &graph,
            &hierarchy,
            &options,
            (&sides, root_returns.as_deref()),
            &mut expanded,
            &mut work,
        )
        .unwrap()
        .unwrap();
        let groups: Vec<_> = graph.nodes.iter().map(|node| node.parent).collect();
        let mut proxy = graph.clone();
        proxy.groups.clear();
        for node in &mut proxy.nodes {
            node.parent = None;
        }
        let (across, _) = flat::compound_order(
            &proxy,
            &groups,
            &[None],
            &options,
            false,
            &mut expanded,
            &mut work,
        )
        .unwrap();
        let ranks = expanded.order_ranks();
        let first = ranks[1];
        assert_eq!(ranks[0] + 1, first);
        let mut keys = Vec::new();
        for edge in [3, 4] {
            let (id, _) = hierarchy
                .borders
                .iter()
                .enumerate()
                .find(|(_, port)| port.edge == edge)
                .unwrap();
            assert_eq!(sides[id], Side::Top);
            let chain = &expanded.order_chains()[edge];
            let inner = chain
                .iter()
                .map(|&vertex| vertex as usize)
                .find(|&vertex| ranks[vertex] == first)
                .unwrap();
            assert!(inner >= graph.nodes.len());
            let key = across[inner] + across[0] * 1e-6;
            assert_eq!(hints.ports[id], Some(key));
            keys.push(key);
        }
        assert_ne!(keys[0], keys[1]);
    }

    #[test]
    fn exact_caps_admit_the_pass_and_mixed_direction_uses_independent_levels() {
        let mut graph = fan();
        let mut opts = Options::default();
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let h = build(&graph, &opts, &mut work).unwrap();
        let (sides, root_returns) = sides::assign(&graph, &h, &opts, &mut work).unwrap();
        let mut expanded = Expanded::default();
        opts.caps.max_ordered_compound_ports = h.borders.len();
        opts.caps.max_ordered_compound_edges = graph.edges.len();
        assert!(
            ordered(
                &graph,
                &h,
                &opts,
                (&sides, root_returns.as_deref()),
                &mut expanded,
                &mut work
            )
            .unwrap()
            .is_some()
        );
        opts.caps.max_ordered_compound_edges -= 1;
        assert!(
            ordered(
                &graph,
                &h,
                &opts,
                (&sides, root_returns.as_deref()),
                &mut expanded,
                &mut work
            )
            .unwrap()
            .is_none()
        );
        opts.caps.max_ordered_compound_edges += 1;
        opts.caps.max_ordered_compound_ports -= 1;
        assert!(
            ordered(
                &graph,
                &h,
                &opts,
                (&sides, root_returns.as_deref()),
                &mut expanded,
                &mut work
            )
            .unwrap()
            .is_none()
        );
        opts.caps.max_ordered_compound_ports += 1;
        opts.group_policy.inherit_crossed_direction = false;
        graph.groups[1].direction = Some(Direction::Left);
        assert!(hints(&graph, &opts, &mut expanded).is_none());
        graph.edges.truncate(1);
        graph.groups[1].direction = None;
        graph.edges[0].source = GroupId(1).into();
        assert!(hints(&graph, &opts, &mut expanded).is_none());
    }

    #[test]
    fn failed_ordering_can_retry_with_the_same_expansion_storage() {
        #[derive(Default)]
        struct Gate {
            checks: usize,
            stop: Option<usize>,
        }
        impl WorkControl for Gate {
            fn charge(&mut self, _: usize) -> Result<(), WorkError> {
                Ok(())
            }
            fn check(&mut self) -> Result<(), WorkError> {
                self.checks += 1;
                if self.stop == Some(self.checks) {
                    Err(WorkError::Interrupted)
                } else {
                    Ok(())
                }
            }
        }
        let graph = fan();
        let opts = Options::default();
        let h = build(&graph, &opts, &mut Work::new(&mut NoopWorkControl)).unwrap();
        let (sides, root_returns) =
            sides::assign(&graph, &h, &opts, &mut Work::new(&mut NoopWorkControl)).unwrap();
        let mut expanded = Expanded::default();
        let mut meter = Gate::default();
        let expected = ordered(
            &graph,
            &h,
            &opts,
            (&sides, root_returns.as_deref()),
            &mut expanded,
            &mut Work::new(&mut meter),
        )
        .unwrap()
        .unwrap();
        for stop in [1, meter.checks / 2, meter.checks] {
            let mut gate = Gate {
                checks: 0,
                stop: Some(stop),
            };
            assert!(matches!(
                ordered(
                    &graph,
                    &h,
                    &opts,
                    (&sides, root_returns.as_deref()),
                    &mut expanded,
                    &mut Work::new(&mut gate)
                ),
                Err(LayoutError::Work(WorkError::Interrupted))
            ));
            let retry = ordered(
                &graph,
                &h,
                &opts,
                (&sides, root_returns.as_deref()),
                &mut expanded,
                &mut Work::new(&mut NoopWorkControl),
            )
            .unwrap()
            .unwrap();
            assert_eq!(retry.items, expected.items);
            assert_eq!(retry.ports, expected.ports);
            assert_eq!(retry.flat_crossings, expected.flat_crossings);
        }
    }
}
