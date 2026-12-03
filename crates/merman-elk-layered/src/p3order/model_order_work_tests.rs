use super::*;
use crate::graph::{LNode, LPoint, LayeredEdge, PortType};
use crate::options::LayeredOptions;
use crate::random::JavaRandom;
use crate::work::NoopWorkControl;

struct ScoringWork {
    remaining: usize,
    charges: Vec<usize>,
    interrupt_after: Option<usize>,
}

impl ScoringWork {
    fn new(remaining: usize) -> Self {
        Self {
            remaining,
            charges: Vec::new(),
            interrupt_after: None,
        }
    }
}

impl WorkControl for ScoringWork {
    fn check(&mut self, units: usize) -> Result<(), WorkError> {
        if units > self.remaining
            || self
                .interrupt_after
                .is_some_and(|limit| self.charges.len() >= limit)
        {
            Err(WorkError::Interrupted)
        } else {
            Ok(())
        }
    }

    fn charge(&mut self, units: usize) -> Result<(), WorkError> {
        self.check(units)?;
        self.remaining -= units;
        self.charges.push(units);
        Ok(())
    }
}

#[derive(Clone, Copy, Debug)]
enum ScoringOwner {
    Nodes,
    Ports,
}

fn count_changes(
    owner: ScoringOwner,
    graph: &LGraph,
    work: &mut dyn WorkControl,
) -> Result<usize, WorkError> {
    let layers = graph
        .layers
        .iter()
        .map(|layer| layer.nodes.clone())
        .collect::<Vec<_>>();
    match owner {
        ScoringOwner::Nodes => {
            count_model_order_node_changes(graph, &layers, OrderingStrategy::NodesAndEdges, work)
        }
        ScoringOwner::Ports => count_model_order_port_changes(graph, &layers, work),
    }
}

fn fan_in_graph(width: usize) -> LGraph {
    let mut graph = LGraph::new(
        "scoring-fan-in",
        LayeredOptions {
            consider_model_order_strategy: OrderingStrategy::NodesAndEdges,
            consider_model_order_crossing_counter_node_influence: 1.0,
            consider_model_order_crossing_counter_port_influence: 1.0,
            thoroughness: 3,
            random_seed: 31,
            ..LayeredOptions::default()
        },
    );
    graph.random = JavaRandom::new(31);
    for index in 0..width {
        graph.layerless_nodes.push(LNode::new(
            format!("leaf-{index}"),
            10.0,
            10.0,
            Some(width - index),
        ));
        graph.set_node_layer(index, 0);
    }
    graph
        .layerless_nodes
        .push(LNode::new("sink", 10.0, 10.0, Some(0)));
    graph.set_node_layer(width, 1);
    for index in 0..width {
        let source = graph
            .add_port(index, PortType::Output, PortSide::East, LPoint::default())
            .unwrap();
        let target = graph
            .add_port(width, PortType::Input, PortSide::West, LPoint::default())
            .unwrap();
        graph
            .add_edge(LayeredEdge {
                id: format!("edge-{index}"),
                source,
                target,
                source_node_id: format!("leaf-{index}"),
                target_node_id: "sink".into(),
                labels: Vec::new(),
                minlen: 1,
                reversed: false,
                bend_points: Vec::new(),
                model_order: Some(index),
                priority_direction: 0,
                priority_shortness: 0,
                priority_straightness: 0,
                thickness: 1.0,
                original_opposite_port: None,
                compound_segment: None,
            })
            .unwrap();
    }
    graph
}

fn shared_port_fan_out_graph(reference_width: usize, sink_count: usize) -> LGraph {
    assert!(reference_width >= 2);
    let mut graph = LGraph::new(
        "scoring-shared-ports",
        LayeredOptions {
            consider_model_order_strategy: OrderingStrategy::NodesAndEdges,
            consider_model_order_crossing_counter_node_influence: 1.0,
            consider_model_order_crossing_counter_port_influence: 1.0,
            ..LayeredOptions::default()
        },
    );
    for index in 0..reference_width {
        graph
            .layerless_nodes
            .push(LNode::new(format!("reference-{index}"), 10.0, 10.0, None));
        graph.set_node_layer(index, 0);
    }
    let sources = [reference_width - 2, reference_width - 1].map(|node| {
        graph
            .add_port(node, PortType::Output, PortSide::East, LPoint::default())
            .unwrap()
    });
    for index in 0..sink_count {
        let sink = graph.layerless_nodes.len();
        graph
            .layerless_nodes
            .push(LNode::new(format!("sink-{index}"), 10.0, 10.0, None));
        graph.set_node_layer(sink, 1);
        for source in sources {
            let target = graph
                .add_port(sink, PortType::Input, PortSide::West, LPoint::default())
                .unwrap();
            graph
                .add_edge(LayeredEdge {
                    id: format!("edge-{}-{sink}", source.node),
                    source,
                    target,
                    source_node_id: graph.layerless_nodes[source.node].id.clone(),
                    target_node_id: graph.layerless_nodes[sink].id.clone(),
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
                })
                .unwrap();
        }
    }
    graph
}

#[test]
fn node_scoring_accounts_each_comparison_and_relation_update() {
    let graph = fan_in_graph(3);
    let before = graph.clone();
    let mut work = ScoringWork::new(29);

    assert_eq!(count_changes(ScoringOwner::Nodes, &graph, &mut work), Ok(3));
    assert_eq!(work.charges, vec![6, 2, 6, 2, 6, 7]);
    assert_eq!(work.remaining, 0);
    assert_eq!(graph, before);
}

#[test]
fn port_scoring_accounts_current_relation_sets_in_source_pair_order() {
    let graph = fan_in_graph(3);
    let before = graph.clone();
    let mut work = ScoringWork::new(30);

    assert_eq!(count_changes(ScoringOwner::Ports, &graph, &mut work), Ok(3));
    assert_eq!(work.charges, vec![3, 2, 1, 9, 2, 10, 2, 1]);
    assert_eq!(work.remaining, 0);
    assert_eq!(graph, before);
}

#[test]
fn port_scoring_indexes_the_shared_source_prefix_once() {
    let reference_width = 129;
    let sink_count = 8;
    let graph = shared_port_fan_out_graph(reference_width, sink_count);
    let before = graph.clone();
    let mut nodes = ScoringWork::new(0);
    assert_eq!(
        count_changes(ScoringOwner::Nodes, &graph, &mut nodes),
        Ok(0)
    );
    assert!(nodes.charges.is_empty());

    let mut relation_only = ScoringWork::new(3 * sink_count);
    assert_eq!(
        count_changes(ScoringOwner::Ports, &graph, &mut relation_only),
        Err(WorkError::Interrupted)
    );
    assert_eq!(relation_only.remaining, 0);

    let required = sink_count * 5 + reference_width - 1;
    let mut exact = ScoringWork::new(required);
    assert_eq!(
        count_changes(ScoringOwner::Ports, &graph, &mut exact),
        Ok(sink_count)
    );
    assert_eq!(exact.remaining, 0);
    let mut expected = vec![3, 2];
    expected.extend(vec![1; reference_width - 1]);
    expected.extend([3, 2].repeat(sink_count - 1));
    assert_eq!(exact.charges, expected);

    let mut limited = ScoringWork::new(required - 1);
    assert_eq!(
        count_changes(ScoringOwner::Ports, &graph, &mut limited),
        Err(WorkError::Interrupted)
    );
    assert_eq!(graph, before);
}

#[test]
fn port_scoring_and_sorting_only_charge_the_visited_reference_prefix() {
    let reference_width = 1_024;
    let sink_count = 8;
    let mut graph = shared_port_fan_out_graph(reference_width, sink_count);
    graph.layers[0].nodes.rotate_right(2);
    let before = graph.clone();
    let mut exact = ScoringWork::new(5 * sink_count + 1);
    assert_eq!(
        count_changes(ScoringOwner::Ports, &graph, &mut exact),
        Ok(sink_count)
    );
    assert_eq!(exact.remaining, 0);
    assert_eq!(
        exact.charges,
        [[3, 2, 1].to_vec(), [3, 2].repeat(sink_count - 1)].concat()
    );

    let mut sorting = ScoringWork::new(6);
    assert_eq!(
        sorted_ports_by_model_order(
            &graph,
            reference_width,
            &graph.layers[0].nodes,
            &HashMap::new(),
            PortRanks::default(),
            &mut PortReferenceOrders::default(),
            &mut sorting,
        ),
        Ok(vec![1, 0])
    );
    assert_eq!(sorting.remaining, 0);
    assert_eq!(sorting.charges, vec![3, 2, 1]);
    assert_eq!(graph, before);
}

#[test]
fn port_comparison_rejects_before_resolving_an_unadmitted_reference() {
    let reference_width = 129;
    let graph = shared_port_fan_out_graph(reference_width, 1);
    let orders = HashMap::new();
    for admitted_prefix in [0, reference_width - 2] {
        let mut comparator = ModelOrderPortComparator::new(
            &graph,
            reference_width,
            &graph.layers[0].nodes,
            OrderingStrategy::NodesAndEdges,
            &orders,
            false,
        );
        let mut work = ScoringWork::new(5 + admitted_prefix);
        assert_eq!(
            comparator.compare_with_work(0, 1, &mut PortReferenceOrders::default(), &mut work),
            Err(WorkError::Interrupted)
        );
        assert_eq!(work.remaining, 0);
        assert_eq!(work.charges[..2], [3, 2]);
        assert_eq!(work.charges[2..], vec![1; admitted_prefix]);
        assert!(comparator.relations.is_clear());
    }
}

#[test]
fn cached_port_comparison_does_not_charge_a_second_reference_scan() {
    let reference_width = 129;
    let graph = shared_port_fan_out_graph(reference_width, 1);
    let orders = HashMap::new();
    let mut comparator = ModelOrderPortComparator::new(
        &graph,
        reference_width,
        &graph.layers[0].nodes,
        OrderingStrategy::NodesAndEdges,
        &orders,
        false,
    );
    let mut references = PortReferenceOrders::default();
    let mut first = ScoringWork::new(5 + reference_width - 1);
    assert_eq!(
        comparator.compare_with_work(0, 1, &mut references, &mut first),
        Ok(Ordering::Greater)
    );
    assert_eq!(first.remaining, 0);
    let mut cached = ScoringWork::new(1);
    assert_eq!(
        comparator.compare_with_work(1, 0, &mut references, &mut cached),
        Ok(Ordering::Less)
    );
    assert_eq!(cached.remaining, 0);
    assert_eq!(cached.charges, vec![1]);
}

#[test]
fn port_comparison_precharges_both_directions_at_the_exact_limit_then_uses_cache() {
    for port_orders in [[0, 1], [1, 0]] {
        let mut graph = LGraph::new("snapshot-port-max", LayeredOptions::default());
        graph
            .layerless_nodes
            .push(LNode::new("owner", 10.0, 10.0, None));
        for order in port_orders {
            let port = graph
                .add_port(0, PortType::Output, PortSide::East, LPoint::default())
                .unwrap();
            graph.layerless_nodes[0].ports[port.port].model_order = Some(order);
        }
        let before = graph.clone();
        let orders = HashMap::new();
        for (first, second) in [(0, 1), (1, 0)] {
            let mut comparator = ModelOrderPortComparator::new(
                &graph,
                0,
                &[],
                OrderingStrategy::NodesAndEdges,
                &orders,
                false,
            );
            comparator.relations = ModelOrderRelations::from_test_rows(
                &HashMap::from([(1, HashSet::from([2, 3]))]),
                &HashMap::from([(0, HashSet::from([4, 5, 6]))]),
            );
            let before = comparator.relations.facts();
            let mut references = PortReferenceOrders::default();
            assert_eq!(
                comparator.relations.update_work(0, 1, &mut NoopWorkControl),
                Ok(16)
            );
            assert_eq!(
                comparator.relations.update_work(1, 0, &mut NoopWorkControl),
                Ok(2)
            );
            assert_eq!(
                comparator
                    .relations
                    .comparison_work(first, second, &mut NoopWorkControl),
                Ok((17, None)),
            );

            let mut limited = ScoringWork::new(16);
            assert_eq!(
                comparator.compare_with_work(first, second, &mut references, &mut limited),
                Err(WorkError::Interrupted),
            );
            assert!(limited.charges.is_empty());
            assert_eq!(limited.remaining, 16);
            assert_eq!(comparator.relations.facts(), before);

            let expected = port_orders[first].cmp(&port_orders[second]);
            let mut exact = ScoringWork::new(17);
            assert_eq!(
                comparator.compare_with_work(first, second, &mut references, &mut exact),
                Ok(expected),
            );
            assert_eq!(exact.charges, [17]);
            assert_eq!(exact.remaining, 0);
            let after = comparator.relations.facts();

            let mut cached_limited = ScoringWork::new(0);
            assert_eq!(
                comparator.compare_with_work(second, first, &mut references, &mut cached_limited),
                Err(WorkError::Interrupted),
            );
            assert!(cached_limited.charges.is_empty());
            let mut cached = ScoringWork::new(1);
            assert_eq!(
                comparator.compare_with_work(second, first, &mut references, &mut cached),
                Ok(expected.reverse()),
            );
            assert_eq!(cached.charges, [1]);
            assert_eq!(cached.remaining, 0);
            assert_eq!(comparator.relations.facts(), after);
        }
        assert_eq!(graph, before);
    }
}

#[test]
fn port_scoring_admits_the_actual_same_layer_long_edge_reference_prefix() {
    let reference_width = 129;
    let mut graph = shared_port_fan_out_graph(reference_width, 1);
    for node in 0..reference_width {
        graph.set_node_layer(node, 1);
    }
    graph.layers[1].nodes.rotate_left(1);
    for source in [reference_width - 2, reference_width - 1] {
        graph.layerless_nodes[source].kind = LNodeKind::LongEdge;
    }
    let previous = graph.layerless_nodes.len();
    graph
        .layerless_nodes
        .push(LNode::new("previous-layer", 10.0, 10.0, None));
    graph.set_node_layer(previous, 0);
    let before = graph.clone();
    assert_eq!(graph.layers[0].nodes.len(), 1);

    let mut previous_layer_bound = ScoringWork::new(3 + graph.layers[0].nodes.len());
    assert_eq!(
        count_changes(ScoringOwner::Ports, &graph, &mut previous_layer_bound),
        Err(WorkError::Interrupted)
    );
    let mut exact = ScoringWork::new(5 + reference_width - 1);
    assert_eq!(
        count_changes(ScoringOwner::Ports, &graph, &mut exact),
        Ok(1)
    );
    assert_eq!(exact.remaining, 0);
    assert_eq!(exact.charges[..2], [3, 2]);
    assert_eq!(exact.charges[2..], vec![1; reference_width - 1]);
    assert_eq!(graph, before);
}

#[test]
fn indexed_reference_order_matches_the_first_hit_scan() {
    for layer in [vec![], vec![2, 1, 2, 4], vec![4, 4, 3, 1, 3, 2]] {
        let mut index = LayerPositionIndex::default();
        let mut work = ScoringWork::new(usize::MAX);
        for first in 0..=5 {
            for second in (0..=5).rev() {
                let expected = layer.iter().find_map(|&node| {
                    if node == first {
                        Some(Ordering::Less)
                    } else if node == second {
                        Some(Ordering::Greater)
                    } else {
                        None
                    }
                });
                assert_eq!(index.order(&layer, first, second, &mut work), Ok(expected));
            }
        }
        assert_eq!(
            work.charges.iter().filter(|&&units| units == 1).count(),
            layer.len()
        );
        assert_eq!(
            work.charges.iter().filter(|&&units| units == 2).count(),
            if layer.is_empty() { 0 } else { 36 }
        );
    }
}

#[test]
fn same_layer_port_order_uses_graph_membership_not_the_sweep_snapshot() {
    let mut graph = shared_port_fan_out_graph(2, 1);
    for source in 0..2 {
        graph.set_node_layer(source, 1);
        graph.layerless_nodes[source].kind = LNodeKind::LongEdge;
    }
    graph.layers[1].nodes = vec![0, 1, 2];
    let previous_snapshot = vec![1, 0];
    let targets = HashMap::new();
    for (side, expected) in [
        (PortSide::East, Ordering::Greater),
        (PortSide::West, Ordering::Greater),
    ] {
        for port in &mut graph.layerless_nodes[2].ports {
            port.side = side;
        }
        let mut comparator = ModelOrderPortComparator::new(
            &graph,
            2,
            &previous_snapshot,
            OrderingStrategy::NodesAndEdges,
            &targets,
            false,
        );
        assert_eq!(
            comparator.compare_with_work(
                0,
                1,
                &mut PortReferenceOrders::default(),
                &mut NoopWorkControl
            ),
            Ok(expected)
        );
    }
    graph.layers[1].nodes = vec![2];
    let mut comparator = ModelOrderPortComparator::new(
        &graph,
        2,
        &previous_snapshot,
        OrderingStrategy::NodesAndEdges,
        &targets,
        false,
    );
    assert_eq!(
        comparator.compare_with_work(
            0,
            1,
            &mut PortReferenceOrders::default(),
            &mut NoopWorkControl
        ),
        Ok(Ordering::Less)
    );
}
#[test]
fn node_scoring_excludes_unordered_nodes_before_pair_enumeration() {
    let mut graph = fan_in_graph(256);
    for node in &mut graph.layerless_nodes {
        node.model_order = None;
    }
    let mut work = ScoringWork::new(0);
    assert_eq!(count_changes(ScoringOwner::Nodes, &graph, &mut work), Ok(0));
    assert!(work.charges.is_empty());

    graph.layerless_nodes[0].model_order = Some(3);
    graph.layerless_nodes[128].model_order = Some(2);
    graph.layerless_nodes[255].model_order = Some(1);
    let before = graph.clone();
    let mut work = ScoringWork::new(usize::MAX);
    assert_eq!(count_changes(ScoringOwner::Nodes, &graph, &mut work), Ok(3));
    assert_eq!(work.charges.len(), 6);
    assert_eq!(graph, before);
}

#[test]
fn node_and_port_scoring_enforce_budget_boundaries_and_retry_with_fresh_control() {
    let width = 24;
    let graph = fan_in_graph(width);
    let before = graph.clone();
    let expected = width * (width - 1) / 2;

    for owner in [ScoringOwner::Nodes, ScoringOwner::Ports] {
        assert_eq!(
            count_changes(owner, &graph, &mut NoopWorkControl),
            Ok(expected)
        );
        let mut measured = ScoringWork::new(usize::MAX);
        assert_eq!(count_changes(owner, &graph, &mut measured), Ok(expected));
        let required = usize::MAX - measured.remaining;
        assert!(required > width * width, "{owner:?}: {required}");

        for budget in [0, required / 2, required - 1] {
            let mut limited = ScoringWork::new(budget);
            assert_eq!(
                count_changes(owner, &graph, &mut limited),
                Err(WorkError::Interrupted),
                "{owner:?}, budget {budget}"
            );
            assert_eq!(graph, before);
        }

        let mut fresh = ScoringWork::new(required);
        assert_eq!(count_changes(owner, &graph, &mut fresh), Ok(expected));
        assert_eq!(fresh.remaining, 0);
        assert_eq!(fresh.charges, measured.charges);
        assert_eq!(graph, before);
    }
}

#[test]
fn node_and_port_scoring_observe_mid_count_interrupts_and_allow_fresh_retry() {
    let graph = fan_in_graph(24);
    let before = graph.clone();
    for owner in [ScoringOwner::Nodes, ScoringOwner::Ports] {
        let mut interrupted = ScoringWork::new(usize::MAX);
        interrupted.interrupt_after = Some(3);
        assert_eq!(
            count_changes(owner, &graph, &mut interrupted),
            Err(WorkError::Interrupted),
            "{owner:?}"
        );
        assert_eq!(interrupted.charges.len(), 3);
        assert!(interrupted.remaining > usize::MAX / 2);
        assert_eq!(graph, before);

        let mut fresh = ScoringWork::new(usize::MAX);
        assert_eq!(count_changes(owner, &graph, &mut fresh), Ok(276));
        assert!(fresh.charges.len() > interrupted.charges.len());
        assert_eq!(graph, before);
    }
}

#[test]
fn scoring_checks_interruption_before_accessing_a_layer_owner() {
    let graph = LGraph::new("interrupted", LayeredOptions::default());
    let layers = vec![vec![usize::MAX, usize::MAX]];
    let mut nodes = ScoringWork::new(usize::MAX);
    nodes.interrupt_after = Some(0);
    assert_eq!(
        count_model_order_node_changes(
            &graph,
            &layers,
            OrderingStrategy::NodesAndEdges,
            &mut nodes,
        ),
        Err(WorkError::Interrupted)
    );
    let mut ports = ScoringWork::new(usize::MAX);
    ports.interrupt_after = Some(0);
    assert_eq!(
        count_model_order_port_changes(&graph, &layers, &mut ports),
        Err(WorkError::Interrupted)
    );
}

#[test]
fn hierarchy_scoring_preserves_graph_state_and_random_streams_with_work_control() {
    use super::sweep::{
        CrossMinType, minimize_crossings_layer_sweep_hierarchical_with_type,
        minimize_crossings_layer_sweep_hierarchical_with_work_control,
    };

    for nested in [false, true] {
        let mut graph = fan_in_graph(12);
        if nested {
            let mut child = fan_in_graph(8);
            child.random = JavaRandom::new(17);
            child.parent_node_id = Some("holder".into());
            let holder_index = graph.layerless_nodes.len();
            let mut holder = LNode::new("holder", 10.0, 10.0, Some(holder_index));
            holder.compound = true;
            holder.nested_graph = Some(Box::new(child));
            graph.layerless_nodes.push(holder);
            graph.set_node_layer(holder_index, 0);
        }
        let mut expected = graph.clone();
        let expected_changed = minimize_crossings_layer_sweep_hierarchical_with_type(
            &mut expected,
            CrossMinType::Barycenter,
        );
        let mut measured = ScoringWork::new(usize::MAX);
        let mut actual = graph.clone();
        assert_eq!(
            minimize_crossings_layer_sweep_hierarchical_with_work_control(
                &mut actual,
                CrossMinType::Barycenter,
                &mut measured,
            ),
            Ok(expected_changed)
        );
        assert_eq!(actual, expected, "nested: {nested}");
        let required = usize::MAX - measured.remaining;
        assert!(required > 0);

        let mut limited = ScoringWork::new(0);
        assert_eq!(
            minimize_crossings_layer_sweep_hierarchical_with_work_control(
                &mut graph.clone(),
                CrossMinType::Barycenter,
                &mut limited,
            ),
            Err(WorkError::Interrupted)
        );
        let mut interrupted = ScoringWork::new(usize::MAX);
        interrupted.interrupt_after = Some(3);
        assert_eq!(
            minimize_crossings_layer_sweep_hierarchical_with_work_control(
                &mut graph.clone(),
                CrossMinType::Barycenter,
                &mut interrupted,
            ),
            Err(WorkError::Interrupted)
        );

        let mut fresh = ScoringWork::new(required);
        assert_eq!(
            minimize_crossings_layer_sweep_hierarchical_with_work_control(
                &mut graph,
                CrossMinType::Barycenter,
                &mut fresh,
            ),
            Ok(expected_changed)
        );
        assert_eq!(fresh.remaining, 0);
        assert_eq!(fresh.charges, measured.charges);
        assert_eq!(graph, expected, "nested: {nested}");
    }
}

#[test]
fn scalar_port_sort_matches_relation_comparator_across_sides_and_strategies() {
    let sides = [
        PortSide::North,
        PortSide::East,
        PortSide::South,
        PortSide::West,
    ];
    for strategy in [
        OrderingStrategy::NodesAndEdges,
        OrderingStrategy::PreferNodes,
    ] {
        for port_model_order in [false, true] {
            for side in sides {
                let options = LayeredOptions {
                    consider_model_order_strategy: strategy,
                    consider_model_order_port_model_order: port_model_order,
                    ..LayeredOptions::default()
                };
                let mut graph = LGraph::new("scalar-port-diff", options);

                for i in 0..6usize {
                    graph
                        .layerless_nodes
                        .push(LNode::new(format!("src_{i}"), 10.0, 10.0, Some(i)));
                    graph
                        .add_port(i, PortType::Output, PortSide::East, LPoint::default())
                        .unwrap();
                    graph
                        .add_port(i, PortType::Output, PortSide::East, LPoint::default())
                        .unwrap();
                }
                let hub_idx = graph.layerless_nodes.len();
                graph
                    .layerless_nodes
                    .push(LNode::new("hub", 20.0, 20.0, Some(10)));
                let target_base = graph.layerless_nodes.len();
                for i in 0..4usize {
                    graph.layerless_nodes.push(LNode::new(
                        format!("dst_{i}"),
                        10.0,
                        10.0,
                        Some(100 - i * 7),
                    ));
                    graph
                        .add_port(
                            target_base + i,
                            PortType::Input,
                            PortSide::West,
                            LPoint::default(),
                        )
                        .unwrap();
                }

                for &src in &[4usize, 1, 5, 0, 3, 2] {
                    graph.set_node_layer(src, 0);
                }
                graph.set_node_layer(hub_idx, 1);
                for i in 0..4usize {
                    graph.set_node_layer(target_base + i, 2);
                }

                let mut target_orders = HashMap::new();
                for (k, &(src, src_port)) in [(0, 0), (1, 1), (2, 0), (1, 0), (5, 0), (3, 0)]
                    .iter()
                    .enumerate()
                {
                    let target = graph
                        .add_port(hub_idx, PortType::Input, side, LPoint::default())
                        .unwrap();
                    if port_model_order {
                        graph.layerless_nodes[hub_idx].ports[target.port].model_order =
                            Some(30 - k);
                    }
                    graph
                        .add_edge(LayeredEdge {
                            id: format!("e_in_{k}"),
                            source: crate::graph::PortRef {
                                node: src,
                                port: src_port,
                            },
                            target,
                            source_node_id: format!("src_{src}"),
                            target_node_id: "hub".into(),
                            labels: Vec::new(),
                            minlen: 1,
                            reversed: false,
                            bend_points: Vec::new(),
                            model_order: Some(k),
                            priority_direction: 0,
                            priority_shortness: 0,
                            priority_straightness: 0,
                            thickness: 1.0,
                            original_opposite_port: None,
                            compound_segment: None,
                        })
                        .unwrap();
                }
                for k in 0..4usize {
                    let target_node = target_base + ((k * 3 + 1) % 4);
                    let out_side = if k % 2 == 0 { side } else { PortSide::East };
                    let source = graph
                        .add_port(hub_idx, PortType::Output, out_side, LPoint::default())
                        .unwrap();
                    let hub_port = &mut graph.layerless_nodes[hub_idx].ports[source.port];
                    hub_port.long_edge_target_node = Some(target_node);
                    if port_model_order {
                        hub_port.model_order = Some(20 - k * 3);
                    }
                    graph
                        .add_edge(LayeredEdge {
                            id: format!("e_out_{k}"),
                            source,
                            target: crate::graph::PortRef {
                                node: target_node,
                                port: 0,
                            },
                            source_node_id: "hub".into(),
                            target_node_id: format!("dst_{k}"),
                            labels: Vec::new(),
                            minlen: 1,
                            reversed: false,
                            bend_points: Vec::new(),
                            model_order: Some(50 - k * 5),
                            priority_direction: 0,
                            priority_shortness: 0,
                            priority_straightness: 0,
                            thickness: 1.0,
                            original_opposite_port: None,
                            compound_segment: None,
                        })
                        .unwrap();
                    target_orders.insert(target_node, 10 + (3 - k) * 4);
                }

                let prev = graph.layers[0].nodes.clone();
                let mut scalar_work = ScoringWork::new(usize::MAX);
                let scalar = sorted_ports_by_model_order(
                    &graph,
                    hub_idx,
                    &prev,
                    &target_orders,
                    PortRanks::default(),
                    &mut PortReferenceOrders::default(),
                    &mut scalar_work,
                )
                .unwrap();
                let mut ref_work = ScoringWork::new(usize::MAX);
                let reference = sorted_ports_with_relation_state(
                    &graph,
                    hub_idx,
                    &prev,
                    &target_orders,
                    PortRanks::default(),
                    &mut PortReferenceOrders::default(),
                    &mut ref_work,
                )
                .unwrap();
                assert_eq!(
                    scalar, reference,
                    "strategy={strategy:?}, port_model_order={port_model_order}, side={side:?}"
                );
            }
        }
    }
}

#[test]
fn scalar_port_sort_bounds_500_port_west_fan_in_work() {
    const LEAVES: usize = 499;
    let graph = fan_in_graph(LEAVES);
    let hub = LEAVES;
    let prev = graph.layers[0].nodes.clone();
    let empty = HashMap::new();
    let mut scalar_work = ScoringWork::new(40_000);
    let actual = sorted_ports_by_model_order(
        &graph,
        hub,
        &prev,
        &empty,
        PortRanks::default(),
        &mut PortReferenceOrders::default(),
        &mut scalar_work,
    )
    .expect("500-port West fan-in should sort well within 40,000 units");
    let expected: Vec<usize> = (0..LEAVES).rev().collect();
    assert_eq!(actual, expected);
    assert!(40_000 - scalar_work.remaining < 40_000);
}
