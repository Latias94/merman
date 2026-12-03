use super::members::{GroupPlacementMember, group_bounds_for_placements, group_member_indices};
use super::{layout_work_allocation_failed, node_bounds};
use crate::Result;
use crate::graph::layout::charge_sort_work;
use crate::graph::topology::{GraphEndpointIndex, GraphGroupTopology};
use crate::graph::{
    AsciiGraph, GraphDirection, GraphNodeSemantics, GraphNodeSide, GraphNodeSideConstraint,
};
use crate::options::GraphLayoutPolicy;
use crate::resource::{AsciiResourceLimitId, ResourceContext};
use crate::safe_text::try_clone_layout_text;
use rustc_hash::FxHashMap as HashMap;

#[derive(Default)]
pub(super) struct SideConstraintIndex {
    followers: HashMap<usize, Vec<usize>>,
    fixed_left: Vec<(usize, Vec<usize>)>,
}

impl SideConstraintIndex {
    pub(super) fn try_new(
        graph: &AsciiGraph,
        topology: &GraphGroupTopology<'_>,
        resources: &mut ResourceContext,
    ) -> Result<Self> {
        let mut index = Self::default();
        if graph.groups.is_empty() {
            return Ok(index);
        }
        let top_down = graph.direction.canonical() == GraphDirection::TopDown;
        let mut fixed_left = HashMap::default();
        resources.charge_layout_work(graph.nodes.len())?;
        for (node_index, node) in graph.nodes.iter().enumerate() {
            resources.checkpoint()?;
            let Some(constraint) = node.semantics.side_constraint.as_ref() else {
                continue;
            };
            let mut groups =
                topology.groups_containing_endpoint(constraint.anchor_id(), resources)?;
            for &group in &groups {
                push_group_node(&mut index.followers, group, node_index, resources)?;
            }
            if top_down && constraint.side() == GraphNodeSide::Left {
                if let Some(group) = topology.group_index(constraint.anchor_id()) {
                    groups
                        .try_reserve(1)
                        .map_err(|_| layout_work_allocation_failed())?;
                    groups.insert(group);
                }
                for group in groups {
                    push_group_node(&mut fixed_left, group, node_index, resources)?;
                }
            }
        }
        charge_sort_work(fixed_left.len(), resources)?;
        index
            .fixed_left
            .try_reserve_exact(fixed_left.len())
            .map_err(|_| layout_work_allocation_failed())?;
        for entry in fixed_left {
            resources.checkpoint()?;
            index.fixed_left.push(entry);
        }
        index.fixed_left.sort_unstable_by_key(|(group, _)| *group);
        resources.checkpoint()?;
        Ok(index)
    }

    pub(super) fn followers(&self, group: usize) -> &[usize] {
        self.followers.get(&group).map_or(&[], Vec::as_slice)
    }
}

fn push_group_node(
    groups: &mut HashMap<usize, Vec<usize>>,
    group: usize,
    node: usize,
    resources: &ResourceContext,
) -> Result<()> {
    resources.charge_layout_work(1)?;
    groups
        .try_reserve(1)
        .map_err(|_| layout_work_allocation_failed())?;
    let members = groups.entry(group).or_default();
    members
        .try_reserve(1)
        .map_err(|_| layout_work_allocation_failed())?;
    members.push(node);
    Ok(())
}

pub(super) fn reserve_group_left_constraint_space(
    graph: &AsciiGraph,
    placements: &mut [super::GridCoord],
    topology: &GraphGroupTopology<'_>,
    policy: &GraphLayoutPolicy,
    constraints: &SideConstraintIndex,
    resources: &mut ResourceContext,
) -> Result<()> {
    resources.charge_layout_work(constraints.fixed_left.len())?;
    for (group_index, fixed_left_nodes) in &constraints.fixed_left {
        resources.checkpoint()?;
        resources.charge_layout_work(fixed_left_nodes.len())?;
        let mut furthest_left_note_right = None::<isize>;
        for &node_index in fixed_left_nodes {
            resources.checkpoint()?;
            let Some(placement) = placements.get(node_index).copied() else {
                continue;
            };
            let note_right = node_bounds(placement, resources)?.right;
            furthest_left_note_right = Some(
                furthest_left_note_right.map_or(note_right, |current| current.max(note_right)),
            );
        }
        let Some(furthest_left_note_right) = furthest_left_note_right else {
            continue;
        };

        let member_indices = group_member_indices(topology, *group_index, resources)?;
        let Some(group_bounds) = group_bounds_for_placements(
            graph,
            *group_index,
            &member_indices,
            placements,
            policy,
            resources,
        )?
        else {
            continue;
        };
        if furthest_left_note_right < group_bounds.x {
            continue;
        }
        let shift = furthest_left_note_right
            .checked_sub(group_bounds.x)
            .and_then(|distance| distance.checked_add(1))
            .and_then(|distance| usize::try_from(distance).ok())
            .ok_or_else(|| {
                resources
                    .policy()
                    .overflow(AsciiResourceLimitId::MaxGridCells)
            })?;
        resources.charge_layout_work(placements.len())?;
        let mut fixed = fixed_left_nodes.iter().copied().peekable();
        for (node_index, placement) in placements.iter_mut().enumerate() {
            resources.checkpoint()?;
            if fixed.peek() == Some(&node_index) {
                fixed.next();
                continue;
            }
            placement.x = resources.checked_grid_add(placement.x, shift)?;
        }
    }
    Ok(())
}

pub(super) fn override_member_semantics(
    graph: &AsciiGraph,
    topology: &GraphGroupTopology<'_>,
    members: &[GroupPlacementMember],
    endpoint_to_member: &HashMap<GraphEndpointIndex, usize>,
    member: &GroupPlacementMember,
    resources: &ResourceContext,
) -> Result<GraphNodeSemantics> {
    let GraphEndpointIndex::Node(node_index) = member.endpoint else {
        return Ok(GraphNodeSemantics::default());
    };
    let Some(constraint) = graph
        .nodes
        .get(node_index)
        .and_then(|node| node.semantics.side_constraint.as_ref())
    else {
        return Ok(GraphNodeSemantics::default());
    };
    let Some(anchor_endpoint) = topology.endpoint_index(constraint.anchor_id()) else {
        return Ok(GraphNodeSemantics::default());
    };
    let Some(anchor_member_index) = endpoint_to_member.get(&anchor_endpoint).copied() else {
        return Ok(GraphNodeSemantics::default());
    };
    let Some(member_index) = endpoint_to_member.get(&member.endpoint).copied() else {
        return Ok(GraphNodeSemantics::default());
    };
    if anchor_member_index == member_index {
        return Ok(GraphNodeSemantics::default());
    }
    let Some(anchor_member) = members.get(anchor_member_index) else {
        return Ok(GraphNodeSemantics::default());
    };
    Ok(GraphNodeSemantics {
        side_constraint: Some(GraphNodeSideConstraint::new(
            try_clone_layout_text(&anchor_member.id, resources)?,
            constraint.side(),
        )),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AsciiRenderOptions;
    use crate::graph::layout::GridCoord;
    use crate::graph::model::{GraphGroupStyle, GraphNodeShape, GraphNodeStyle};
    use crate::resource::AsciiResourcePolicy;

    #[test]
    fn left_constraints_keep_the_indexed_nodes_fixed_for_each_anchor_scope() {
        let mut graph = AsciiGraph::new(GraphDirection::TopDown);
        graph.add_node("anchor", "A");
        graph.add_node("outside", "X");
        for (id, anchor, side) in [
            ("member_note", "anchor", GraphNodeSide::Left),
            ("group_note", "inner", GraphNodeSide::Left),
            ("right_note", "inner", GraphNodeSide::Right),
        ] {
            graph.add_node_with_semantics(
                id,
                id,
                GraphNodeShape::Rect,
                GraphNodeStyle::default(),
                GraphNodeSemantics {
                    side_constraint: Some(GraphNodeSideConstraint::new(anchor, side)),
                },
            );
        }
        graph.add_group_with_style(
            "inner",
            "I",
            None,
            vec!["anchor".into()],
            GraphGroupStyle::default(),
        );
        graph.add_group_with_style(
            "outer",
            "O",
            None,
            vec!["inner".into()],
            GraphGroupStyle::default(),
        );
        let mut resources = ResourceContext::new(AsciiResourcePolicy::unbounded());
        let topology = GraphGroupTopology::try_new(&graph, &mut resources).unwrap();
        let index = SideConstraintIndex::try_new(&graph, &topology, &mut resources).unwrap();
        assert_eq!(index.followers(0), &[2]);
        assert_eq!(index.followers(1), &[2, 3, 4]);
        assert_eq!(index.fixed_left, [(0, vec![2, 3]), (1, vec![2, 3])]);
        let mut policy = AsciiRenderOptions::ascii()
            .flowchart_layout()
            .graph_policy();
        policy.group_padding_x = 2;
        let mut placements = [4, 20, 1, 3, 9].map(|x| GridCoord { x, y: 0 });
        reserve_group_left_constraint_space(
            &graph,
            &mut placements,
            &topology,
            &policy,
            &index,
            &mut resources,
        )
        .unwrap();
        assert_eq!(placements.map(|coord| coord.x), [8, 24, 1, 3, 13]);

        graph.direction = GraphDirection::RightLeft;
        let topology = GraphGroupTopology::try_new(&graph, &mut resources).unwrap();
        let index = SideConstraintIndex::try_new(&graph, &topology, &mut resources).unwrap();
        assert!(index.fixed_left.is_empty());
        assert_eq!(index.followers(0), &[2]);
        assert_eq!(index.followers(1), &[2, 3, 4]);
    }
}
