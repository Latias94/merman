//! Adjacent-node greedy switching and its local crossing counters.
//!
//! Source references:
//! - https://github.com/eclipse-elk/elk/blob/62d5909f96fad541bc101ad52dabaece6b7eab7e/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/greedyswitch/GreedySwitchHeuristic.java
//! - https://github.com/eclipse-elk/elk/blob/62d5909f96fad541bc101ad52dabaece6b7eab7e/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/greedyswitch/SwitchDecider.java
//! - https://github.com/eclipse-elk/elk/blob/62d5909f96fad541bc101ad52dabaece6b7eab7e/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/greedyswitch/BetweenLayerEdgeTwoNodeCrossingsCounter.java
//! - https://github.com/eclipse-elk/elk/blob/62d5909f96fad541bc101ad52dabaece6b7eab7e/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/greedyswitch/NorthSouthEdgeNeighbouringNodeCrossingsCounter.java

use crate::graph::{LGraph, LNodeKind, PortRef, PortSide};
use crate::p3order::counting::{
    CrossingScan, PortOffsets, PortPositions, ports_in_north_south_east_west_order,
};

use super::{CrossMinType, connected_edges, first_index, is_north_south_node, other_end_of_edge};

#[derive(Debug)]
struct Adjacency {
    position: usize,
    cardinality: usize,
}

#[derive(Debug, Default)]
struct AdjacencyList {
    entries: Vec<Adjacency>,
    size: usize,
}

impl AdjacencyList {
    fn build(
        &mut self,
        graph: &LGraph,
        node: usize,
        side: PortSide,
        offsets: &PortOffsets,
        positions: &PortPositions,
    ) {
        for port in ports_in_north_south_east_west_order(graph, node, side) {
            let port = &graph.layerless_nodes[port.node].ports[port.port];
            let edges = if side == PortSide::West {
                &port.incoming_edges
            } else {
                &port.outgoing_edges
            };
            for &edge in edges {
                if !is_edge_self_loop(graph, edge) && !is_in_layer_edge(graph, edge) {
                    let adjacent_port = adjacent_port_of_side(graph, edge, side);
                    if let Some(position) = positions.get(offsets, adjacent_port) {
                        self.entries.push(Adjacency {
                            position,
                            cardinality: 1,
                        });
                    }
                }
            }
        }

        self.size = self.entries.len();
        self.entries
            .sort_unstable_by_key(|adjacency| adjacency.position);
        self.entries.dedup_by(|later, earlier| {
            if later.position != earlier.position {
                return false;
            }
            earlier.cardinality += later.cardinality;
            true
        });
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.size = 0;
    }
}

struct AdjacencyCursor<'a> {
    entries: &'a [Adjacency],
    remaining: usize,
    current_cardinality: usize,
}

impl<'a> AdjacencyCursor<'a> {
    fn new(list: &'a AdjacencyList) -> Self {
        Self {
            entries: &list.entries,
            remaining: list.size,
            current_cardinality: list.entries.first().map_or(0, |entry| entry.cardinality),
        }
    }

    fn count_adjacencies_below_node_of_first_port(&self) -> usize {
        self.remaining - self.current_cardinality
    }

    fn remove_first(&mut self) {
        if self.is_empty() {
            return;
        }

        if self.current_cardinality == 1 {
            self.entries = &self.entries[1..];
            self.current_cardinality = self.entries.first().map_or(0, |entry| entry.cardinality);
        } else {
            self.current_cardinality -= 1;
        }

        self.remaining -= 1;
    }

    fn is_empty(&self) -> bool {
        self.remaining == 0
    }

    fn first(&self) -> usize {
        self.entries[0].position
    }
}

#[derive(Debug, Default)]
struct LayerAdjacencies {
    ready: bool,
    lists: Vec<AdjacencyList>,
}

#[derive(Debug, Default)]
struct BetweenLayerEdgeTwoNodeCrossingsCounter {
    eastern: LayerAdjacencies,
    western: LayerAdjacencies,
    node_slots: Vec<usize>,
    positions: PortPositions,
}

impl BetweenLayerEdgeTwoNodeCrossingsCounter {
    fn reset(&mut self, graph: &LGraph, free_layer: &[usize]) {
        self.invalidate();
        self.node_slots.resize(graph.layerless_nodes.len(), 0);
        for (slot, &node) in free_layer.iter().enumerate() {
            self.node_slots[node] = slot;
        }
    }

    fn invalidate(&mut self) {
        self.eastern.ready = false;
        self.western.ready = false;
    }

    fn count_crossings_in_both_orders(
        &mut self,
        graph: &LGraph,
        current_node_order: &[Vec<usize>],
        free_layer_index: usize,
        [upper_node, lower_node]: [usize; 2],
        sides: &[PortSide],
        offsets: &PortOffsets,
    ) -> (usize, usize) {
        if upper_node == lower_node {
            return (0, 0);
        }

        let upper_slot = self.node_slots[upper_node];
        let lower_slot = self.node_slots[lower_node];
        let mut upper_lower = 0;
        let mut lower_upper = 0;
        for &side in sides {
            if !neighboring_layer_exists(current_node_order, free_layer_index, side) {
                continue;
            }
            let lists =
                self.adjacencies(graph, current_node_order, free_layer_index, side, offsets);
            let (before, after) = Self::count_crossings_by_merging_adjacency_lists(
                AdjacencyCursor::new(&lists[upper_slot]),
                AdjacencyCursor::new(&lists[lower_slot]),
            );
            upper_lower += before;
            lower_upper += after;
        }
        (upper_lower, lower_upper)
    }

    fn adjacencies(
        &mut self,
        graph: &LGraph,
        current_node_order: &[Vec<usize>],
        free_layer_index: usize,
        side: PortSide,
        offsets: &PortOffsets,
    ) -> &[AdjacencyList] {
        let cache = if side == PortSide::East {
            &mut self.eastern
        } else {
            &mut self.western
        };
        if !cache.ready {
            let free_layer = &current_node_order[free_layer_index];
            cache.lists.resize_with(
                cache.lists.len().max(free_layer.len()),
                AdjacencyList::default,
            );
            let mut previous_neighbor = None;
            for &node in free_layer {
                let list = &mut cache.lists[self.node_slots[node]];
                list.clear();
                let Some(neighbor) = neighboring_layer(graph, current_node_order, node, side)
                else {
                    continue;
                };
                if previous_neighbor != Some(neighbor) {
                    self.positions.reset(offsets);
                    let ports = current_node_order[neighbor].iter().flat_map(|&node| {
                        ports_in_north_south_east_west_order(graph, node, side.opposed())
                    });
                    for (position, port) in ports.enumerate() {
                        self.positions.insert(offsets, port, position);
                    }
                    previous_neighbor = Some(neighbor);
                }
                list.build(graph, node, side, offsets, &self.positions);
            }
            cache.ready = true;
        }
        &cache.lists
    }

    fn count_crossings_by_merging_adjacency_lists(
        mut upper_adjacencies: AdjacencyCursor<'_>,
        mut lower_adjacencies: AdjacencyCursor<'_>,
    ) -> (usize, usize) {
        let mut upper_lower_crossings = 0;
        let mut lower_upper_crossings = 0;
        while !upper_adjacencies.is_empty() && !lower_adjacencies.is_empty() {
            if is_below(upper_adjacencies.first(), lower_adjacencies.first()) {
                upper_lower_crossings += upper_adjacencies.remaining;
                lower_adjacencies.remove_first();
            } else if is_below(lower_adjacencies.first(), upper_adjacencies.first()) {
                lower_upper_crossings += lower_adjacencies.remaining;
                upper_adjacencies.remove_first();
            } else {
                upper_lower_crossings +=
                    upper_adjacencies.count_adjacencies_below_node_of_first_port();
                lower_upper_crossings +=
                    lower_adjacencies.count_adjacencies_below_node_of_first_port();
                upper_adjacencies.remove_first();
                lower_adjacencies.remove_first();
            }
        }
        (upper_lower_crossings, lower_upper_crossings)
    }
}

#[derive(Debug)]
struct InLayerCrossingCounter {
    port_positions: PortPositions,
    node_cardinalities: Vec<usize>,
    side: PortSide,
}

#[derive(Debug, Default)]
struct InLayerScratch {
    ports: Vec<PortRef>,
    seen: Vec<bool>,
    scan: CrossingScan,
}

impl InLayerScratch {
    fn include_port(&mut self, offsets: &PortOffsets, port: PortRef) {
        if let Some(index) = offsets.index(port)
            && !self.seen[index]
        {
            self.seen[index] = true;
            self.ports.push(port);
        }
    }
}

impl InLayerCrossingCounter {
    fn new(side: PortSide) -> Self {
        Self {
            port_positions: PortPositions::default(),
            node_cardinalities: Vec::new(),
            side,
        }
    }

    fn reset(&mut self, graph: &LGraph, free_layer: &[usize], offsets: &PortOffsets) {
        self.port_positions.reset(offsets);
        self.node_cardinalities
            .resize(graph.layerless_nodes.len(), 0);
        let mut position = 0;
        for &node in free_layer {
            let start = position;
            for port in ports_in_north_south_east_west_order(graph, node, self.side) {
                self.port_positions.insert(offsets, port, position);
                position += 1;
            }
            self.node_cardinalities[node] = position - start;
        }
    }

    fn count_in_layer_crossings_between_nodes_in_both_orders(
        &mut self,
        graph: &LGraph,
        upper_node: usize,
        lower_node: usize,
        offsets: &PortOffsets,
        scratch: &mut InLayerScratch,
    ) -> (usize, usize) {
        for node in [upper_node, lower_node] {
            for port in ports_in_north_south_east_west_order(graph, node, self.side) {
                for edge in connected_edges(graph, port) {
                    if is_edge_self_loop(graph, edge) {
                        continue;
                    }
                    scratch.include_port(offsets, port);
                    if is_in_layer_edge(graph, edge)
                        && let Some(other) = other_end_of_edge(graph, edge, port)
                    {
                        scratch.include_port(offsets, other);
                    }
                }
            }
        }

        let upper_lower_crossings = self.count_in_layer_crossings(graph, offsets, scratch);
        self.switch_nodes(graph, upper_node, lower_node, offsets);
        let lower_upper_crossings = self.count_in_layer_crossings(graph, offsets, scratch);
        self.switch_nodes(graph, lower_node, upper_node, offsets);
        for port in scratch.ports.drain(..) {
            if let Some(index) = offsets.index(port) {
                scratch.seen[index] = false;
            }
        }
        (upper_lower_crossings, lower_upper_crossings)
    }

    fn switch_nodes(
        &mut self,
        graph: &LGraph,
        was_upper_node: usize,
        was_lower_node: usize,
        offsets: &PortOffsets,
    ) {
        let lower_cardinality = self.node_cardinalities[was_lower_node];
        for port in ports_in_north_south_east_west_order(graph, was_upper_node, self.side) {
            if let Some(position) = self.port_positions.get_mut(offsets, port) {
                *position += lower_cardinality;
            }
        }

        let upper_cardinality = self.node_cardinalities[was_upper_node];
        for port in ports_in_north_south_east_west_order(graph, was_lower_node, self.side) {
            if let Some(position) = self.port_positions.get_mut(offsets, port) {
                *position = position.saturating_sub(upper_cardinality);
            }
        }
    }

    fn count_in_layer_crossings(
        &self,
        graph: &LGraph,
        offsets: &PortOffsets,
        scratch: &mut InLayerScratch,
    ) -> usize {
        scratch.ports.sort_unstable_by_key(|&port| {
            self.port_positions.get(offsets, port).unwrap_or(usize::MAX)
        });
        scratch.scan.count(
            graph,
            &scratch.ports,
            offsets,
            &self.port_positions,
            self.port_positions.len(),
            true,
        )
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct NorthSouthEdgeNeighbouringNodeCrossingsCounter {
    upper_lower_crossings: usize,
    lower_upper_crossings: usize,
}

impl NorthSouthEdgeNeighbouringNodeCrossingsCounter {
    fn new() -> Self {
        Self::default()
    }

    fn count_crossings(&mut self, graph: &LGraph, upper_node: usize, lower_node: usize) {
        self.upper_lower_crossings = 0;
        self.lower_upper_crossings = 0;
        self.process_if_north_south_long_edge_dummy_crossing(graph, upper_node, lower_node);
        self.process_if_normal_node_with_ns_ports_and_long_edge_dummy(
            graph, upper_node, lower_node,
        );
    }

    fn process_if_north_south_long_edge_dummy_crossing(
        &mut self,
        graph: &LGraph,
        upper_node: usize,
        lower_node: usize,
    ) {
        if is_north_south_node(graph, upper_node) && is_long_edge_dummy(graph, lower_node) {
            if north_south_dummy_is_north_of_normal_node(graph, upper_node) {
                self.upper_lower_crossings = 1;
            } else {
                self.lower_upper_crossings = 1;
            }
        } else if is_north_south_node(graph, lower_node) && is_long_edge_dummy(graph, upper_node) {
            if north_south_dummy_is_north_of_normal_node(graph, lower_node) {
                self.lower_upper_crossings = 1;
            } else {
                self.upper_lower_crossings = 1;
            }
        }
    }

    fn process_if_normal_node_with_ns_ports_and_long_edge_dummy(
        &mut self,
        graph: &LGraph,
        upper_node: usize,
        lower_node: usize,
    ) {
        if graph.layerless_nodes[upper_node].kind == LNodeKind::Normal
            && is_long_edge_dummy(graph, lower_node)
        {
            self.upper_lower_crossings =
                number_of_north_south_edges(graph, upper_node, PortSide::South);
            self.lower_upper_crossings =
                number_of_north_south_edges(graph, upper_node, PortSide::North);
        }
        if graph.layerless_nodes[lower_node].kind == LNodeKind::Normal
            && is_long_edge_dummy(graph, upper_node)
        {
            self.upper_lower_crossings =
                number_of_north_south_edges(graph, lower_node, PortSide::North);
            self.lower_upper_crossings =
                number_of_north_south_edges(graph, lower_node, PortSide::South);
        }
    }
}

#[derive(Debug)]
struct SwitchDecider {
    free_layer_index: usize,
    between_layer_sides: &'static [PortSide],
    reuse_between_layer_adjacencies: bool,
    between_layer_counter: BetweenLayerEdgeTwoNodeCrossingsCounter,
    left_in_layer_counter: InLayerCrossingCounter,
    right_in_layer_counter: InLayerCrossingCounter,
    in_layer_scratch: InLayerScratch,
    north_south_counter: NorthSouthEdgeNeighbouringNodeCrossingsCounter,
}

impl SwitchDecider {
    fn new() -> Self {
        Self {
            free_layer_index: 0,
            between_layer_sides: &[],
            reuse_between_layer_adjacencies: false,
            between_layer_counter: BetweenLayerEdgeTwoNodeCrossingsCounter::default(),
            left_in_layer_counter: InLayerCrossingCounter::new(PortSide::West),
            right_in_layer_counter: InLayerCrossingCounter::new(PortSide::East),
            in_layer_scratch: InLayerScratch::default(),
            north_south_counter: NorthSouthEdgeNeighbouringNodeCrossingsCounter::new(),
        }
    }

    fn reset(
        &mut self,
        graph: &LGraph,
        free_layer: &[usize],
        free_layer_index: usize,
        between_layer_sides: &'static [PortSide],
        offsets: &PortOffsets,
    ) {
        self.free_layer_index = free_layer_index;
        self.between_layer_sides = between_layer_sides;
        // A misplaced node can read the free row as its physical neighbor.
        self.reuse_between_layer_adjacencies = free_layer
            .iter()
            .all(|&node| graph.layerless_nodes[node].layer_index == Some(free_layer_index));
        self.between_layer_counter.reset(graph, free_layer);
        self.left_in_layer_counter.reset(graph, free_layer, offsets);
        self.right_in_layer_counter
            .reset(graph, free_layer, offsets);
        self.in_layer_scratch.seen.resize(offsets.len(), false);
    }

    fn notify_of_switch(
        &mut self,
        graph: &LGraph,
        upper_node: usize,
        lower_node: usize,
        offsets: &PortOffsets,
    ) {
        self.left_in_layer_counter
            .switch_nodes(graph, upper_node, lower_node, offsets);
        self.right_in_layer_counter
            .switch_nodes(graph, upper_node, lower_node, offsets);
        if !self.reuse_between_layer_adjacencies {
            self.between_layer_counter.invalidate();
        }
    }

    fn does_switch_reduce_crossings(
        &mut self,
        graph: &LGraph,
        current_node_order: &[Vec<usize>],
        upper_node_index: usize,
        lower_node_index: usize,
        offsets: &PortOffsets,
    ) -> bool {
        if self.constraints_prevent_switch(
            graph,
            &current_node_order[self.free_layer_index],
            upper_node_index,
            lower_node_index,
        ) {
            return false;
        }

        let free_layer = &current_node_order[self.free_layer_index];
        let upper_node = free_layer[upper_node_index];
        let lower_node = free_layer[lower_node_index];

        let left_in_layer = self
            .left_in_layer_counter
            .count_in_layer_crossings_between_nodes_in_both_orders(
                graph,
                upper_node,
                lower_node,
                offsets,
                &mut self.in_layer_scratch,
            );
        let right_in_layer = self
            .right_in_layer_counter
            .count_in_layer_crossings_between_nodes_in_both_orders(
                graph,
                upper_node,
                lower_node,
                offsets,
                &mut self.in_layer_scratch,
            );
        self.north_south_counter
            .count_crossings(graph, upper_node, lower_node);

        let between_layers = self.between_layer_counter.count_crossings_in_both_orders(
            graph,
            current_node_order,
            self.free_layer_index,
            [upper_node, lower_node],
            self.between_layer_sides,
            offsets,
        );
        let upper_lower_crossings = between_layers.0
            + left_in_layer.0
            + right_in_layer.0
            + self.north_south_counter.upper_lower_crossings;
        let lower_upper_crossings = between_layers.1
            + left_in_layer.1
            + right_in_layer.1
            + self.north_south_counter.lower_upper_crossings;

        upper_lower_crossings > lower_upper_crossings
    }

    fn constraints_prevent_switch(
        &self,
        graph: &LGraph,
        free_layer: &[usize],
        upper_node_index: usize,
        lower_node_index: usize,
    ) -> bool {
        let upper_node = free_layer[upper_node_index];
        let lower_node = free_layer[lower_node_index];
        are_normal_and_north_south_port_dummy(graph, upper_node, lower_node)
            || have_north_south_layout_unit_guard(graph, upper_node, lower_node)
    }
}

#[derive(Debug)]
pub(super) struct GreedySwitchHeuristic {
    greedy_switch_type: CrossMinType,
    offsets: PortOffsets,
    switch_decider: SwitchDecider,
}

impl GreedySwitchHeuristic {
    pub(super) fn new(graph: &LGraph, greedy_switch_type: CrossMinType) -> Self {
        let mut offsets = PortOffsets::default();
        offsets.reset(graph);
        Self {
            greedy_switch_type,
            offsets,
            switch_decider: SwitchDecider::new(),
        }
    }

    pub(super) fn minimize_crossings(
        &mut self,
        graph: &LGraph,
        order: &mut [Vec<usize>],
        free_layer_index: usize,
        forward: bool,
    ) -> bool {
        self.set_up_and_switch(graph, order, free_layer_index, forward, true)
    }

    pub(super) fn set_first_layer_order(
        &mut self,
        graph: &LGraph,
        order: &mut [Vec<usize>],
        forward: bool,
    ) -> bool {
        let start_index = first_index(forward, order.len());
        self.set_up_and_switch(graph, order, start_index, forward, false)
    }

    fn set_up_and_switch(
        &mut self,
        graph: &LGraph,
        order: &mut [Vec<usize>],
        free_layer_index: usize,
        forward: bool,
        repeat_until_stable: bool,
    ) -> bool {
        if order[free_layer_index].len() < 2 {
            return false;
        }
        let between_layer_sides: &'static [PortSide] = match (self.greedy_switch_type, forward) {
            (CrossMinType::OneSidedGreedySwitch, true) => &[PortSide::West],
            (CrossMinType::OneSidedGreedySwitch, false) => &[PortSide::East],
            _ => &[PortSide::West, PortSide::East],
        };
        self.switch_decider.reset(
            graph,
            &order[free_layer_index],
            free_layer_index,
            between_layer_sides,
            &self.offsets,
        );
        let mut improved = false;
        loop {
            let continue_switching = self.sweep_downward_in_layer(graph, order, free_layer_index);
            improved |= continue_switching;
            if !repeat_until_stable || !continue_switching {
                return improved;
            }
        }
    }

    fn sweep_downward_in_layer(
        &mut self,
        graph: &LGraph,
        order: &mut [Vec<usize>],
        layer_index: usize,
    ) -> bool {
        let mut continue_switching = false;
        let length_of_free_layer = order[layer_index].len();
        for upper_node_index in 0..length_of_free_layer.saturating_sub(1) {
            let lower_node_index = upper_node_index + 1;
            if self.switch_decider.does_switch_reduce_crossings(
                graph,
                order,
                upper_node_index,
                lower_node_index,
                &self.offsets,
            ) {
                let upper_node = order[layer_index][upper_node_index];
                let lower_node = order[layer_index][lower_node_index];
                self.switch_decider
                    .notify_of_switch(graph, upper_node, lower_node, &self.offsets);
                order[layer_index].swap(upper_node_index, lower_node_index);
                continue_switching = true;
            }
        }
        continue_switching
    }
}

fn neighboring_layer(
    graph: &LGraph,
    current_node_order: &[Vec<usize>],
    node: usize,
    side: PortSide,
) -> Option<usize> {
    let layer_index = graph.layerless_nodes[node].layer_index?;
    match side {
        PortSide::West if layer_index > 0 => Some(layer_index - 1),
        PortSide::East if layer_index + 1 < current_node_order.len() => Some(layer_index + 1),
        _ => None,
    }
}

fn neighboring_layer_exists(
    current_node_order: &[Vec<usize>],
    free_layer_index: usize,
    side: PortSide,
) -> bool {
    match side {
        PortSide::West => free_layer_index > 0,
        PortSide::East => free_layer_index + 1 < current_node_order.len(),
        _ => false,
    }
}

fn adjacent_port_of_side(graph: &LGraph, edge: usize, side: PortSide) -> PortRef {
    if side == PortSide::West {
        graph.edges[edge].source
    } else {
        graph.edges[edge].target
    }
}

fn is_below(first_port: usize, second_port: usize) -> bool {
    first_port > second_port
}

fn is_edge_self_loop(graph: &LGraph, edge: usize) -> bool {
    graph
        .edges
        .get(edge)
        .is_some_and(|edge| edge.source.node == edge.target.node)
}

fn is_in_layer_edge(graph: &LGraph, edge: usize) -> bool {
    let Some(edge) = graph.edges.get(edge) else {
        return false;
    };
    graph.layerless_nodes[edge.source.node].layer_index
        == graph.layerless_nodes[edge.target.node].layer_index
}

fn are_normal_and_north_south_port_dummy(
    graph: &LGraph,
    upper_node: usize,
    lower_node: usize,
) -> bool {
    (is_north_south_node(graph, upper_node)
        && graph.layerless_nodes[lower_node].kind == LNodeKind::Normal)
        || (is_north_south_node(graph, lower_node)
            && graph.layerless_nodes[upper_node].kind == LNodeKind::Normal)
}

fn have_north_south_layout_unit_guard(
    graph: &LGraph,
    upper_node: usize,
    lower_node: usize,
) -> bool {
    if graph.layerless_nodes[upper_node].kind == LNodeKind::LongEdge
        || graph.layerless_nodes[lower_node].kind == LNodeKind::LongEdge
    {
        return false;
    }

    has_edges_on_side(graph, upper_node, PortSide::North)
        || has_edges_on_side(graph, lower_node, PortSide::South)
}

fn has_edges_on_side(graph: &LGraph, node: usize, side: PortSide) -> bool {
    ports_in_north_south_east_west_order(graph, node, side)
        .any(|port| connected_edges(graph, port).next().is_some())
}

fn is_long_edge_dummy(graph: &LGraph, node: usize) -> bool {
    graph.layerless_nodes[node].kind == LNodeKind::LongEdge
}

fn north_south_dummy_is_north_of_normal_node(graph: &LGraph, node: usize) -> bool {
    graph.layerless_nodes[node]
        .ports
        .first()
        .is_some_and(|port| port.side == PortSide::North)
}

fn number_of_north_south_edges(graph: &LGraph, node: usize, side: PortSide) -> usize {
    ports_in_north_south_east_west_order(graph, node, side)
        .filter(|port| connected_edges(graph, *port).next().is_some())
        .count()
}
