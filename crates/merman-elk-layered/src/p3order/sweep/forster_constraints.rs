//! Forster in-layer successor and layout-unit constraints.
//!
//! Source reference:
//! - https://github.com/eclipse-elk/elk/blob/62d5909f96fad541bc101ad52dabaece6b7eab7e/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p3order/ForsterConstraintResolver.java

use std::collections::VecDeque;
use std::mem;

use crate::graph::{LGraph, LNodeKind};

use super::BarycenterState;

#[derive(Debug, Default)]
pub(super) struct ConstraintGroup {
    first_node: usize,
    followers: Vec<usize>,
    outgoing: Vec<usize>,
    incoming: Vec<usize>,
    incoming_count: usize,
    summed_weight: f64,
    degree: usize,
}

impl ConstraintGroup {
    pub(super) fn new(node: usize) -> Self {
        Self {
            first_node: node,
            ..Self::default()
        }
    }

    fn nodes(&self) -> impl Iterator<Item = usize> + '_ {
        std::iter::once(self.first_node).chain(self.followers.iter().copied())
    }

    pub(super) fn barycenter(&self, states: &[BarycenterState]) -> Option<f64> {
        states[self.first_node].barycenter
    }

    fn set_barycenter(&self, states: &mut [BarycenterState], value: f64) {
        for node in self.nodes() {
            states[node].barycenter = Some(value);
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct ForsterConstraints {
    groups: Vec<ConstraintGroup>,
    next_groups: Vec<ConstraintGroup>,
    group_by_node: Vec<usize>,
    layout_units: Vec<Vec<usize>>,
    active_groups: VecDeque<usize>,
    old_to_new: Vec<usize>,
    seen_successors: Vec<usize>,
}

impl ForsterConstraints {
    pub(super) fn resolve(
        &mut self,
        graph: &LGraph,
        layer: &mut [usize],
        states: &mut [BarycenterState],
    ) {
        if graph.in_layer_successor_constraints_between_non_dummies {
            self.process(graph, layer, states, true);
        }
        self.process(graph, layer, states, false);
    }

    fn process(
        &mut self,
        graph: &LGraph,
        layer: &mut [usize],
        states: &mut [BarycenterState],
        only_between_normal_nodes: bool,
    ) {
        self.build(graph, layer, only_between_normal_nodes);
        while let Some((predecessor, successor)) =
            find_violated_forster_constraint(states, &mut self.groups, &mut self.active_groups)
        {
            self.merge(states, predecessor, successor);
        }

        let mut ordered_nodes = layer.iter_mut();
        for group in &self.groups {
            let barycenter = group.barycenter(states);
            for node in group.nodes() {
                if let Some(slot) = ordered_nodes.next() {
                    *slot = node;
                }
                if let Some(barycenter) = barycenter {
                    states[node].barycenter = Some(barycenter);
                }
            }
        }
    }

    fn build(&mut self, graph: &LGraph, layer: &[usize], only_between_normal_nodes: bool) {
        self.groups.clear();
        self.groups
            .extend(layer.iter().copied().map(ConstraintGroup::new));
        self.group_by_node
            .resize(graph.layerless_nodes.len(), usize::MAX);
        for (group_index, &node) in layer.iter().enumerate() {
            self.group_by_node[node] = group_index;
        }

        if !only_between_normal_nodes {
            self.layout_units
                .resize_with(self.layout_units.len().max(layer.len()), Vec::new);
            for members in &mut self.layout_units[..layer.len()] {
                members.clear();
            }
            for &node in layer {
                if let Some(unit) = graph.layerless_nodes[node].in_layer_layout_unit
                    && let Some(group_index) = self.group_of(unit)
                {
                    self.layout_units[group_index].push(self.group_by_node[node]);
                }
            }
        }

        let mut previous_normal: Option<usize> = None;
        for (group_index, &node) in layer.iter().enumerate() {
            let node_data = &graph.layerless_nodes[node];
            if only_between_normal_nodes && node_data.kind != LNodeKind::Normal {
                continue;
            }

            for &successor in &node_data.in_layer_successor_constraints {
                if only_between_normal_nodes
                    && graph.layerless_nodes[successor].kind != LNodeKind::Normal
                {
                    continue;
                }
                if let Some(successor_group) = self.group_of(successor) {
                    add_forster_constraint(&mut self.groups, group_index, successor_group);
                }
            }

            if !only_between_normal_nodes && node_data.kind == LNodeKind::Normal {
                let unit_index = self.group_by_node[node];
                if let Some(previous) = previous_normal {
                    for &left in &self.layout_units[previous] {
                        for &right in &self.layout_units[unit_index] {
                            add_forster_constraint(&mut self.groups, left, right);
                        }
                    }
                }
                previous_normal = Some(unit_index);
            }
        }

        for &node in layer {
            self.group_by_node[node] = usize::MAX;
        }
    }

    fn group_of(&self, node: usize) -> Option<usize> {
        let index = *self.group_by_node.get(node)?;
        (index != usize::MAX).then_some(index)
    }

    fn merge(&mut self, states: &mut [BarycenterState], first_group: usize, second_group: usize) {
        let first = mem::take(&mut self.groups[first_group]);
        let second = mem::take(&mut self.groups[second_group]);
        let mut merged = Some(merge_constraint_groups(states, first, second));
        let merged_barycenter = merged.as_ref().and_then(|group| group.barycenter(states));
        self.old_to_new.resize(self.groups.len(), usize::MAX);
        let mut merged_index = None;

        for (index, group) in self.groups.drain(..).enumerate() {
            if index == first_group || index == second_group {
                continue;
            }
            if let (Some(group_barycenter), Some(merged_barycenter)) =
                (group.barycenter(states), merged_barycenter)
                && group_barycenter > merged_barycenter
                && let Some(merged) = merged.take()
            {
                merged_index = Some(self.next_groups.len());
                self.next_groups.push(merged);
            }
            self.old_to_new[index] = self.next_groups.len();
            self.next_groups.push(group);
        }

        if let Some(merged) = merged {
            merged_index = Some(self.next_groups.len());
            self.next_groups.push(merged);
        }
        let merged_index = merged_index.expect("merged group should be inserted");
        self.old_to_new[first_group] = merged_index;
        self.old_to_new[second_group] = merged_index;
        remap_forster_constraints(
            &mut self.next_groups,
            &self.old_to_new,
            &mut self.seen_successors,
        );
        mem::swap(&mut self.groups, &mut self.next_groups);
    }
}

fn add_forster_constraint(groups: &mut [ConstraintGroup], from: usize, to: usize) {
    if from != to && !groups[from].outgoing.contains(&to) {
        groups[from].outgoing.push(to);
        groups[to].incoming_count += 1;
    }
}

fn find_violated_forster_constraint(
    states: &[BarycenterState],
    groups: &mut [ConstraintGroup],
    active_groups: &mut VecDeque<usize>,
) -> Option<(usize, usize)> {
    active_groups.clear();
    for (index, group) in groups.iter_mut().enumerate() {
        group.incoming.clear();
        if !group.outgoing.is_empty() && group.incoming_count == 0 {
            active_groups.push_back(index);
        }
    }

    while let Some(group_index) = active_groups.pop_front() {
        for &predecessor in &groups[group_index].incoming {
            let predecessor_barycenter = groups[predecessor].barycenter(states).unwrap_or(0.0);
            let group_barycenter = groups[group_index].barycenter(states).unwrap_or(0.0);
            if predecessor_barycenter as f32 == group_barycenter as f32 {
                if predecessor > group_index {
                    return Some((predecessor, group_index));
                }
            } else if predecessor_barycenter > group_barycenter {
                return Some((predecessor, group_index));
            }
        }

        for edge_index in 0..groups[group_index].outgoing.len() {
            let successor = groups[group_index].outgoing[edge_index];
            groups[successor].incoming.insert(0, group_index);
            if groups[successor].incoming_count == groups[successor].incoming.len() {
                active_groups.push_back(successor);
            }
        }
    }

    None
}

pub(super) fn merge_constraint_groups(
    states: &mut [BarycenterState],
    mut first: ConstraintGroup,
    second: ConstraintGroup,
) -> ConstraintGroup {
    first.summed_weight += second.summed_weight;
    first.degree += second.degree;
    let barycenter = if first.degree > 0 {
        Some(first.summed_weight / first.degree as f64)
    } else {
        match (first.barycenter(states), second.barycenter(states)) {
            (Some(first), Some(second)) => Some((first + second) / 2.0),
            (Some(first), None) => Some(first),
            (None, Some(second)) => Some(second),
            (None, None) => None,
        }
    };

    first.followers.extend(second.nodes());
    first.outgoing.extend(second.outgoing);
    first.incoming.clear();
    first.incoming_count = 0;
    if let Some(barycenter) = barycenter {
        first.set_barycenter(states, barycenter);
    }
    first
}

fn remap_forster_constraints(
    groups: &mut [ConstraintGroup],
    old_to_new: &[usize],
    seen: &mut Vec<usize>,
) {
    seen.clear();
    seen.resize(groups.len(), usize::MAX);
    for (group_index, group) in groups.iter_mut().enumerate() {
        group.outgoing.retain_mut(|successor| {
            let new_index = old_to_new[*successor];
            if new_index == group_index || seen[new_index] == group_index {
                return false;
            }
            seen[new_index] = group_index;
            *successor = new_index;
            true
        });
        group.incoming.clear();
        group.incoming_count = 0;
    }

    for from in 0..groups.len() {
        for edge_index in 0..groups[from].outgoing.len() {
            let to = groups[from].outgoing[edge_index];
            groups[to].incoming_count += 1;
        }
    }
}
