//! Phase 3 crossing counters.
//!
//! Source references:
//! - https://github.com/eclipse-elk/elk/blob/62d5909f96fad541bc101ad52dabaece6b7eab7e/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p3order/counting/BinaryIndexedTree.java
//! - https://github.com/eclipse-elk/elk/blob/62d5909f96fad541bc101ad52dabaece6b7eab7e/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p3order/counting/CrossingsCounter.java
//! - https://github.com/eclipse-elk/elk/blob/62d5909f96fad541bc101ad52dabaece6b7eab7e/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p3order/counting/AllCrossingsCounter.java

use crate::graph::{LGraph, PortRef, PortSide};

#[derive(Debug, Default)]
pub struct BinaryIndexedTree {
    binary_sums: Vec<usize>,
    nums_per_index: Vec<usize>,
    size: usize,
}

impl BinaryIndexedTree {
    #[cfg(test)]
    pub fn new(max_num: usize) -> Self {
        let mut tree = Self::default();
        tree.reset(max_num);
        tree
    }

    fn reset(&mut self, max_num: usize) {
        self.binary_sums.clear();
        self.binary_sums.resize(max_num + 1, 0);
        self.nums_per_index.clear();
        self.nums_per_index.resize(max_num, 0);
        self.size = 0;
    }

    pub fn add(&mut self, index: usize) -> bool {
        if index >= self.nums_per_index.len() {
            return false;
        }

        self.size += 1;
        self.nums_per_index[index] += 1;
        let mut i = index + 1;
        while i < self.binary_sums.len() {
            self.binary_sums[i] += 1;
            i += i & i.wrapping_neg();
        }
        true
    }

    pub fn rank(&self, index: usize) -> usize {
        let mut i = index.min(self.binary_sums.len().saturating_sub(1));
        let mut sum = 0usize;
        while i > 0 {
            sum += self.binary_sums[i];
            i -= i & i.wrapping_neg();
        }
        sum
    }

    pub fn size(&self) -> usize {
        self.size
    }

    pub fn remove_all(&mut self, index: usize) -> bool {
        let Some(num_entries) = self.nums_per_index.get_mut(index) else {
            return false;
        };
        let num_entries = *num_entries;
        if num_entries == 0 {
            return true;
        }

        self.nums_per_index[index] = 0;
        self.size -= num_entries;
        let mut i = index + 1;
        while i < self.binary_sums.len() {
            self.binary_sums[i] -= num_entries;
            i += i & i.wrapping_neg();
        }
        true
    }
}

#[derive(Debug, Default)]
pub(super) struct PortOffsets(Vec<usize>);

impl PortOffsets {
    pub(super) fn reset(&mut self, graph: &LGraph) {
        self.0.clear();
        self.0.reserve(graph.layerless_nodes.len() + 1);
        self.0.push(0);
        let mut end = 0;
        for node in &graph.layerless_nodes {
            end += node.ports.len();
            self.0.push(end);
        }
    }

    pub(super) fn len(&self) -> usize {
        self.0.last().copied().unwrap_or(0)
    }

    pub(super) fn index(&self, port: PortRef) -> Option<usize> {
        let [start, end, ..] = self.0.get(port.node..)? else {
            return None;
        };
        (port.port < end - start).then(|| start + port.port)
    }
}

#[derive(Debug, Default)]
pub(super) struct PortPositions {
    positions: Vec<usize>,
    touched: Vec<usize>,
}

impl PortPositions {
    pub(super) fn reset(&mut self, offsets: &PortOffsets) {
        for index in self.touched.drain(..) {
            self.positions[index] = usize::MAX;
        }
        self.positions.resize(offsets.len(), usize::MAX);
    }

    pub(super) fn insert(&mut self, offsets: &PortOffsets, port: PortRef, position: usize) {
        let index = offsets
            .index(port)
            .expect("positioned port is in the graph");
        if self.positions[index] == usize::MAX {
            self.touched.push(index);
        }
        self.positions[index] = position;
    }

    pub(super) fn len(&self) -> usize {
        self.touched.len()
    }

    pub(super) fn get(&self, offsets: &PortOffsets, port: PortRef) -> Option<usize> {
        let position = self.positions[offsets.index(port)?];
        (position != usize::MAX).then_some(position)
    }

    pub(super) fn get_mut(&mut self, offsets: &PortOffsets, port: PortRef) -> Option<&mut usize> {
        let position = &mut self.positions[offsets.index(port)?];
        (*position != usize::MAX).then_some(position)
    }
}

#[derive(Debug, Default)]
pub struct CrossingsCounter {
    offsets: PortOffsets,
    positions: PortPositions,
    ports: Vec<PortRef>,
    scan: CrossingScan,
}

impl CrossingsCounter {
    pub fn new() -> Self {
        Self::default()
    }

    #[cfg(test)]
    pub fn count_crossings_between_layers(
        &mut self,
        graph: &LGraph,
        left_layer_nodes: &[usize],
        right_layer_nodes: &[usize],
    ) -> usize {
        self.offsets.reset(graph);
        self.count_between_layers(graph, left_layer_nodes, right_layer_nodes)
    }

    #[cfg(test)]
    pub fn count_all_crossings(&mut self, graph: &LGraph) -> usize {
        let current_order = graph
            .layers
            .iter()
            .map(|layer| layer.nodes.clone())
            .collect::<Vec<_>>();
        self.count_all_crossings_in_order(graph, &current_order)
    }

    pub fn count_all_crossings_in_order(
        &mut self,
        graph: &LGraph,
        current_order: &[Vec<usize>],
    ) -> usize {
        if current_order.is_empty() {
            return 0;
        }
        self.offsets.reset(graph);

        let mut crossings =
            self.count_in_layer_crossings_on_side(graph, &current_order[0], PortSide::West);
        if current_order.len() > 1 {
            crossings += self.count_in_layer_crossings_on_side(
                graph,
                &current_order[current_order.len() - 1],
                PortSide::East,
            );
        }
        for layer_index in 0..current_order.len().saturating_sub(1) {
            crossings += self.count_between_layers(
                graph,
                &current_order[layer_index],
                &current_order[layer_index + 1],
            );
        }
        crossings
    }

    fn count_in_layer_crossings_on_side(
        &mut self,
        graph: &LGraph,
        nodes: &[usize],
        side: PortSide,
    ) -> usize {
        self.ports.clear();
        self.positions.reset(&self.offsets);
        for &node in nodes {
            for port in ports_in_north_south_east_west_order(graph, node, side) {
                self.push_port(port);
            }
        }
        self.scan.count(
            graph,
            &self.ports,
            &self.offsets,
            &self.positions,
            self.ports.len(),
            true,
        )
    }

    fn count_between_layers(
        &mut self,
        graph: &LGraph,
        left_layer_nodes: &[usize],
        right_layer_nodes: &[usize],
    ) -> usize {
        self.init_port_positions_counter_clockwise(graph, left_layer_nodes, right_layer_nodes);
        // An inversion between layers needs four distinct positions: two starts followed
        // by two ends. Shared endpoints cannot contribute to the strict rank count.
        if self.ports.len() < 4 {
            return 0;
        }
        self.scan.count(
            graph,
            &self.ports,
            &self.offsets,
            &self.positions,
            self.ports.len(),
            false,
        )
    }

    fn init_port_positions_counter_clockwise(
        &mut self,
        graph: &LGraph,
        left_layer_nodes: &[usize],
        right_layer_nodes: &[usize],
    ) {
        self.ports.clear();
        self.positions.reset(&self.offsets);
        self.init_positions(graph, left_layer_nodes, PortSide::East, true);
        self.init_positions(graph, right_layer_nodes, PortSide::West, false);
    }

    fn init_positions(&mut self, graph: &LGraph, nodes: &[usize], side: PortSide, top_down: bool) {
        for node in in_direction(nodes.iter().copied(), top_down) {
            for port in ports_for_side(graph, node, side, top_down) {
                self.push_port(port);
            }
        }
    }

    fn push_port(&mut self, port: PortRef) {
        self.positions.insert(&self.offsets, port, self.ports.len());
        self.ports.push(port);
    }
}

#[derive(Debug, Default)]
pub(super) struct CrossingScan {
    index_tree: BinaryIndexedTree,
    ends: Vec<usize>,
}

impl CrossingScan {
    pub(super) fn count(
        &mut self,
        graph: &LGraph,
        ports: &[PortRef],
        offsets: &PortOffsets,
        positions: &PortPositions,
        port_count: usize,
        in_layer: bool,
    ) -> usize {
        let mut crossings = 0usize;
        self.index_tree.reset(port_count);
        self.ends.clear();

        for &port in ports {
            let Some(port_position) = positions.get(offsets, port) else {
                continue;
            };
            self.index_tree.remove_all(port_position);
            let mut num_between_layer_edges = 0usize;

            for edge in connected_edges(graph, port) {
                if in_layer && !is_in_layer_edge(graph, edge) {
                    num_between_layer_edges += 1;
                    continue;
                }
                let Some(other_end) = other_end_of(graph, edge, port) else {
                    continue;
                };
                let Some(end_position) = positions.get(offsets, other_end) else {
                    continue;
                };
                if end_position > port_position {
                    crossings += self.index_tree.rank(end_position);
                    self.ends.push(end_position);
                }
            }

            crossings += self.index_tree.size() * num_between_layer_edges;
            while let Some(end) = self.ends.pop() {
                self.index_tree.add(end);
            }
        }

        crossings
    }
}

pub fn ports_in_north_south_east_west_order(
    graph: &LGraph,
    node: usize,
    side: PortSide,
) -> impl Iterator<Item = PortRef> + '_ {
    let forward = !matches!(side, PortSide::South | PortSide::West);
    ordered_side_ports(graph, node, side, forward)
}

fn ports_for_side(
    graph: &LGraph,
    node: usize,
    side: PortSide,
    top_down: bool,
) -> impl Iterator<Item = PortRef> + '_ {
    let forward = (side == PortSide::East && top_down) || (side == PortSide::West && !top_down);
    ordered_side_ports(graph, node, side, forward)
}

fn ordered_side_ports(
    graph: &LGraph,
    node: usize,
    side: PortSide,
    forward: bool,
) -> impl Iterator<Item = PortRef> + '_ {
    let ports = graph.layerless_nodes[node]
        .ports
        .iter()
        .enumerate()
        .filter_map(move |(port_index, port)| {
            (port.side == side).then_some(PortRef {
                node,
                port: port_index,
            })
        });
    in_direction(ports, forward)
}

fn in_direction<I: DoubleEndedIterator>(
    mut iter: I,
    forward: bool,
) -> impl Iterator<Item = I::Item> {
    std::iter::from_fn(move || {
        if forward {
            iter.next()
        } else {
            iter.next_back()
        }
    })
}

fn is_in_layer_edge(graph: &LGraph, edge: usize) -> bool {
    let Some(edge) = graph.edges.get(edge) else {
        return false;
    };
    graph.layerless_nodes[edge.source.node].layer_index
        == graph.layerless_nodes[edge.target.node].layer_index
}

fn connected_edges(graph: &LGraph, port: PortRef) -> impl Iterator<Item = usize> + '_ {
    graph.layerless_nodes[port.node].ports[port.port]
        .incoming_edges
        .iter()
        .chain(
            graph.layerless_nodes[port.node].ports[port.port]
                .outgoing_edges
                .iter(),
        )
        .copied()
}

fn other_end_of(graph: &LGraph, edge: usize, port: PortRef) -> Option<PortRef> {
    let edge = graph.edges.get(edge)?;
    if edge.source == port {
        Some(edge.target)
    } else if edge.target == port {
        Some(edge.source)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::{LGraph, LNode, LPoint, LPort, LayeredEdge, PortType};
    use crate::importer::{ElkInputEdge, ElkInputGraph, ElkInputNode, import_graph};
    use crate::options::{ElkDirection, LayeredOptions};
    use crate::p2layers::layer_network_simplex;
    use crate::p3order::{process_port_sides, sort_port_lists};

    fn node(id: &str) -> ElkInputNode {
        ElkInputNode {
            id: id.to_string(),
            width: 80.0,
            height: 40.0,
            parent: None,
            direction: None,
            hierarchy_handling: None,
            layer_constraint: None,
            port_alignment: None,
            port_constraints: None,
            node_label_placement: crate::options::NodeLabelPlacement::Fixed,
            node_flexibility: crate::options::NodeFlexibility::None,
            ports_surrounding: None,
            nested_options: None,
            label: None,
        }
    }

    fn edge(id: &str, source: &str, target: &str) -> ElkInputEdge {
        ElkInputEdge {
            id: id.to_string(),
            source: source.to_string(),
            target: target.to_string(),
            labels: Vec::new(),
            minlen: 1,
            inside_self_loops_yo: false,
            model_order: None,
            priority_direction: 0,
            priority_shortness: 0,
            priority_straightness: 0,
        }
    }

    fn graph(nodes: Vec<ElkInputNode>, edges: Vec<ElkInputEdge>) -> LGraph {
        let mut graph = import_graph(&ElkInputGraph {
            id: "root".to_string(),
            options: LayeredOptions::mermaid_flowchart_defaults(ElkDirection::Down),
            nodes,
            edges,
        })
        .unwrap();
        layer_network_simplex(&mut graph).unwrap();
        process_port_sides(&mut graph);
        sort_port_lists(&mut graph);
        graph
    }

    fn layered_edge(id: &str, source: PortRef, target: PortRef) -> LayeredEdge {
        LayeredEdge {
            id: id.to_string(),
            source,
            target,
            source_node_id: String::new(),
            target_node_id: String::new(),
            labels: Vec::new(),
            minlen: 1,
            reversed: false,
            bend_points: Vec::new(),
            model_order: None,
            priority_direction: 0,
            priority_shortness: 0,
            priority_straightness: 0,
            thickness: 1.0,
            original_opposite_port: None,
            compound_segment: None,
        }
    }

    #[test]
    fn binary_indexed_tree_counts_entries_before_index() {
        let mut tree = BinaryIndexedTree::new(5);
        tree.add(3);
        tree.add(1);
        tree.add(3);

        assert_eq!(tree.rank(3), 1);
        assert_eq!(tree.rank(4), 3);
        assert_eq!(tree.size(), 3);

        tree.remove_all(3);

        assert_eq!(tree.rank(4), 1);
        assert_eq!(tree.size(), 1);
    }

    #[test]
    fn side_port_order_uses_raw_slots_and_requested_direction() {
        use PortSide::{East, North, South, Undefined, West};

        let mut graph = LGraph::new("root", LayeredOptions::default());
        let mut node = LNode::new("mixed", 10.0, 10.0, None);
        for side in [
            Undefined, West, East, South, North, West, North, South, East, Undefined,
        ] {
            let mut port = LPort::new("duplicate", usize::MAX, PortType::Output);
            port.side = side;
            port.port_index = Some(-1);
            node.ports.push(port);
        }
        graph.layerless_nodes.push(node);

        let port_ref = |port| PortRef { node: 0, port };
        for (side, side_order, top_down, bottom_up) in [
            (Undefined, [0, 9], [9, 0], [9, 0]),
            (West, [5, 1], [5, 1], [1, 5]),
            (East, [2, 8], [2, 8], [8, 2]),
            (South, [7, 3], [7, 3], [7, 3]),
            (North, [4, 6], [6, 4], [6, 4]),
        ] {
            assert!(
                ports_in_north_south_east_west_order(&graph, 0, side).eq(side_order.map(port_ref)),
                "{side:?} side order"
            );
            assert!(
                ports_for_side(&graph, 0, side, true).eq(top_down.map(port_ref)),
                "{side:?} top-down order"
            );
            assert!(
                ports_for_side(&graph, 0, side, false).eq(bottom_up.map(port_ref)),
                "{side:?} bottom-up order"
            );
        }
    }

    #[test]
    fn counter_clockwise_positions_preserve_repeated_row_entries() {
        let mut graph = LGraph::new("root", LayeredOptions::default());
        graph.layerless_nodes.extend([
            LNode::new("first", 10.0, 10.0, None),
            LNode::new("second", 10.0, 10.0, None),
        ]);
        for node in [0, 0, 1] {
            for side in [PortSide::West, PortSide::East] {
                graph
                    .add_port(node, PortType::Output, side, LPoint::default())
                    .unwrap();
            }
        }

        let mut counter = CrossingsCounter::new();
        let row = [0, 0, 1];
        counter.offsets.reset(&graph);
        counter.init_port_positions_counter_clockwise(&graph, &row, &row);

        let expected = [
            (0, 1),
            (0, 3),
            (0, 1),
            (0, 3),
            (1, 1),
            (1, 0),
            (0, 0),
            (0, 2),
            (0, 0),
            (0, 2),
        ]
        .map(|(node, port)| PortRef { node, port });
        assert_eq!(counter.ports, expected);
        assert_eq!(
            counter.positions.get(&counter.offsets, expected[0]),
            Some(2)
        );
        assert_eq!(
            counter.positions.get(&counter.offsets, expected[6]),
            Some(8)
        );
    }

    #[test]
    fn crossing_counter_keeps_last_position_for_shared_endpoints() {
        let mut graph = LGraph::new("root", LayeredOptions::default());
        graph.layerless_nodes.extend([
            LNode::new("source", 10.0, 10.0, None),
            LNode::new("target", 10.0, 10.0, None),
        ]);
        let source = graph
            .add_port(0, PortType::Output, PortSide::East, LPoint::default())
            .unwrap();
        let target = graph
            .add_port(1, PortType::Input, PortSide::West, LPoint::default())
            .unwrap();
        for id in ["first", "parallel"] {
            graph.add_edge(layered_edge(id, source, target)).unwrap();
        }

        let mut counter = CrossingsCounter::new();
        assert_eq!(
            counter.count_crossings_between_layers(&graph, &[0, 0], &[1]),
            0
        );
        assert_eq!(counter.positions.get(&counter.offsets, source), Some(1));
        assert_eq!(counter.positions.get(&counter.offsets, target), Some(2));
    }

    #[test]
    fn crossing_counter_counts_between_layer_inversions() {
        let mut graph = graph(
            vec![node("Top"), node("Bottom"), node("Left"), node("Right")],
            vec![
                edge("Top-Right", "Top", "Right"),
                edge("Bottom-Left", "Bottom", "Left"),
            ],
        );
        let top = graph
            .layerless_nodes
            .iter()
            .position(|node| node.id == "Top")
            .unwrap();
        let bottom = graph
            .layerless_nodes
            .iter()
            .position(|node| node.id == "Bottom")
            .unwrap();
        let left = graph
            .layerless_nodes
            .iter()
            .position(|node| node.id == "Left")
            .unwrap();
        let right = graph
            .layerless_nodes
            .iter()
            .position(|node| node.id == "Right")
            .unwrap();
        graph.layers[0].nodes = vec![top, bottom];
        graph.layers[1].nodes = vec![left, right];

        let crossings = CrossingsCounter::new().count_all_crossings(&graph);

        assert_eq!(crossings, 1);
    }

    #[test]
    fn crossing_counter_reports_zero_for_non_crossing_between_layer_edges() {
        let mut graph = graph(
            vec![node("Top"), node("Bottom"), node("Left"), node("Right")],
            vec![
                edge("Top-Left", "Top", "Left"),
                edge("Bottom-Right", "Bottom", "Right"),
            ],
        );
        let top = graph
            .layerless_nodes
            .iter()
            .position(|node| node.id == "Top")
            .unwrap();
        let bottom = graph
            .layerless_nodes
            .iter()
            .position(|node| node.id == "Bottom")
            .unwrap();
        let left = graph
            .layerless_nodes
            .iter()
            .position(|node| node.id == "Left")
            .unwrap();
        let right = graph
            .layerless_nodes
            .iter()
            .position(|node| node.id == "Right")
            .unwrap();
        graph.layers[0].nodes = vec![top, bottom];
        graph.layers[1].nodes = vec![left, right];

        let crossings = CrossingsCounter::new().count_all_crossings(&graph);

        assert_eq!(crossings, 0);
    }

    #[test]
    fn crossing_counter_detects_target_layer_order_improvement() {
        let mut graph = graph(
            vec![node("Top"), node("Bottom"), node("Left"), node("Right")],
            vec![
                edge("Top-Right", "Top", "Right"),
                edge("Bottom-Left", "Bottom", "Left"),
            ],
        );
        let top = graph
            .layerless_nodes
            .iter()
            .position(|node| node.id == "Top")
            .unwrap();
        let bottom = graph
            .layerless_nodes
            .iter()
            .position(|node| node.id == "Bottom")
            .unwrap();
        let left = graph
            .layerless_nodes
            .iter()
            .position(|node| node.id == "Left")
            .unwrap();
        let right = graph
            .layerless_nodes
            .iter()
            .position(|node| node.id == "Right")
            .unwrap();
        graph.layers[0].nodes = vec![top, bottom];
        graph.layers[1].nodes = vec![left, right];

        let crossing_order = CrossingsCounter::new().count_all_crossings(&graph);
        graph.layers[1].nodes = vec![right, left];
        let improved_order = CrossingsCounter::new().count_all_crossings(&graph);

        assert_eq!(crossing_order, 1);
        assert_eq!(improved_order, 0);
    }

    #[test]
    fn crossing_counter_reuses_buffers_between_orders_and_graph_shapes() {
        let smaller = graph(
            vec![node("Start"), node("End")],
            vec![edge("Start-End", "Start", "End")],
        );
        let graph = graph(
            vec![node("Top"), node("Bottom"), node("Left"), node("Right")],
            vec![
                edge("Top-Right", "Top", "Right"),
                edge("Bottom-Left", "Bottom", "Left"),
            ],
        );
        let top = graph
            .layerless_nodes
            .iter()
            .position(|node| node.id == "Top")
            .unwrap();
        let bottom = graph
            .layerless_nodes
            .iter()
            .position(|node| node.id == "Bottom")
            .unwrap();
        let left = graph
            .layerless_nodes
            .iter()
            .position(|node| node.id == "Left")
            .unwrap();
        let right = graph
            .layerless_nodes
            .iter()
            .position(|node| node.id == "Right")
            .unwrap();
        let crossing_order = vec![vec![top, bottom], vec![left, right]];
        let non_crossing_order = vec![vec![top, bottom], vec![right, left]];

        let mut reused = CrossingsCounter::new();
        assert_eq!(
            reused.count_all_crossings_in_order(&graph, &crossing_order),
            1
        );
        assert_eq!(reused.count_all_crossings(&smaller), 0);
        assert_eq!(
            reused.count_all_crossings_in_order(&graph, &non_crossing_order),
            0
        );

        let reused_result = reused.count_all_crossings_in_order(&graph, &crossing_order);
        let fresh_result =
            CrossingsCounter::new().count_all_crossings_in_order(&graph, &crossing_order);
        assert_eq!(reused_result, fresh_result);
    }

    #[test]
    fn crossing_counter_counts_crossing_ports_between_same_two_nodes() {
        let mut graph = LGraph::new("root", LayeredOptions::default());
        graph
            .layerless_nodes
            .push(LNode::new("source", 10.0, 10.0, None));
        graph
            .layerless_nodes
            .push(LNode::new("target", 10.0, 10.0, None));
        graph.set_node_layer(0, 0);
        graph.set_node_layer(1, 1);

        let source_top = graph
            .add_port(0, PortType::Output, PortSide::East, LPoint::default())
            .unwrap();
        let source_bottom = graph
            .add_port(0, PortType::Output, PortSide::East, LPoint::default())
            .unwrap();
        let target_bottom = graph
            .add_port(1, PortType::Input, PortSide::West, LPoint::default())
            .unwrap();
        let target_top = graph
            .add_port(1, PortType::Input, PortSide::West, LPoint::default())
            .unwrap();

        graph.add_edge(layered_edge("top-to-bottom", source_top, target_bottom));
        graph.add_edge(layered_edge("bottom-to-top", source_bottom, target_top));

        let crossings = CrossingsCounter::new().count_all_crossings(&graph);

        assert_eq!(crossings, 1);
    }
}
