use super::super::measured::{MeasuredEdge, MeasuredGraph, MeasuredNode};
use super::{
    ClassLayoutGraph, EdgeTerminalMetrics, OperationLayoutWorkControl, class_cluster_candidates,
    extract_cluster_graph, layout_prepared, prepare_graph, project_debug_graph,
    project_layout_graph,
};
use dugong::graphlib::{Graph, GraphOptions};
use dugong::{EdgeLabel, GraphLabel, NodeLabel};
use indexmap::IndexMap;
use merman_render_core::graph_layout::Direction;
use merman_render_core::resources::{OperationWorkMeter, RenderResourcePolicy};
use std::collections::HashMap;
use std::sync::Arc;

#[test]
fn forward_namespace_parents_do_not_reorder_declared_children() {
    let mut measured = MeasuredGraph {
        direction: Direction::Down,
        nodesep: 50.0,
        ranksep: 50.0,
        nodes: IndexMap::new(),
        parents: IndexMap::new(),
        edges: IndexMap::new(),
    };
    for (child, parent) in [("Child", "Parent"), ("Sibling", "Root"), ("Parent", "Root")] {
        measured.set_node(
            child.into(),
            MeasuredNode {
                is_namespace: true,
                ..Default::default()
            },
        );
        measured.set_parent(child.into(), parent.into());
    }
    measured.set_node(
        "Root".into(),
        MeasuredNode {
            is_namespace: true,
            ..Default::default()
        },
    );

    let graph = project_debug_graph(measured).unwrap();
    assert_eq!(graph.node_ids(), ["Child", "Parent", "Sibling", "Root"]);
    assert_eq!(graph.children("Root"), ["Sibling", "Parent"]);
    assert_eq!(graph.parent("Child"), Some("Parent"));
    assert_eq!(graph.parent("Parent"), Some("Root"));
}

#[test]
fn class_dagre_preserves_typed_terminals_through_extraction_and_keeps_debug_extras() {
    let input = || {
        let mut measured = MeasuredGraph {
            direction: Direction::Down,
            nodesep: 50.0,
            ranksep: 50.0,
            nodes: IndexMap::new(),
            parents: IndexMap::new(),
            edges: IndexMap::new(),
        };
        for id in ["Start", "End"] {
            measured.set_node(
                id.into(),
                MeasuredNode {
                    width: 40.0,
                    height: 20.0,
                    ..Default::default()
                },
            );
            measured.set_parent(id.into(), "Namespace".into());
        }
        measured.set_edge(
            "Start".into(),
            "End".into(),
            "relation".into(),
            MeasuredEdge {
                width: 0.0,
                height: 0.0,
                terminals: Some(EdgeTerminalMetrics {
                    start_left: Some((12.0, 8.0)),
                    start_right: Some((f64::INFINITY, 10.0)),
                    end_left: Some((0.0, 7.0)),
                    end_right: None,
                    start_marker: f64::NAN,
                    end_marker: 8.0,
                    #[cfg(feature = "layout-elk")]
                    start_arrow_type: None,
                    #[cfg(feature = "layout-elk")]
                    end_arrow_type: None,
                }),
            },
        );
        measured
    };
    let debug = project_debug_graph(input()).unwrap();
    let diagnostic = debug.edge("Start", "End", Some("relation")).unwrap();
    assert_eq!(diagnostic.owner_index, None);
    assert_eq!(diagnostic.extras["startLeft"]["width"].as_f64(), Some(12.0));
    assert!(diagnostic.extras["startRight"]["width"].is_null());
    assert!(diagnostic.extras["startMarker"].is_null());

    let mut work = OperationLayoutWorkControl::new(Arc::new(OperationWorkMeter::new(
        RenderResourcePolicy::unbounded_for_trusted_input(),
    )));
    let mut metrics = Vec::new();
    let layout = project_layout_graph(input(), &mut metrics, &work).unwrap();
    let edge = layout.edge("Start", "End", Some("relation")).unwrap();
    assert_eq!(edge.owner_index, Some(0));
    assert_eq!(metrics.len(), 1);
    assert_eq!(metrics[0].start_left, Some((12.0, 8.0)));
    assert_eq!(metrics[0].start_right, None);
    assert_eq!(metrics[0].end_left, None);
    assert_eq!(metrics[0].start_marker, 0.0);
    assert_eq!(metrics[0].end_marker, 8.0);

    let mut prepared = prepare_graph(Box::new(layout), &mut work).unwrap();
    assert!(prepared.graphs.len() > 1);
    let mut roots = Vec::new();
    let (fragments, _) =
        layout_prepared(&mut prepared, &HashMap::new(), &mut roots, &mut work).unwrap();
    assert_eq!(fragments.edges.len(), 1);
    assert_eq!(fragments.edges[0].0.id, "relation");
    assert_eq!(fragments.edges[0].1, Some(0));
}

fn class_candidate_test_graph(edges: &[(&str, &str)]) -> ClassLayoutGraph {
    let mut graph = Graph::new(GraphOptions {
        directed: true,
        multigraph: true,
        compound: true,
    });
    graph.set_graph(GraphLabel::default());
    for id in [
        "root",
        "a",
        "b",
        "leaf",
        "sibling",
        "outside",
        "outside_child",
    ] {
        graph.set_node(id, NodeLabel::default());
    }
    for (child, parent) in [
        ("a", "root"),
        ("b", "a"),
        ("leaf", "b"),
        ("sibling", "root"),
        ("outside_child", "outside"),
    ] {
        graph.set_parent(child, parent);
    }
    for (index, (from, to)) in edges.iter().copied().enumerate() {
        graph.set_edge_named(
            from,
            to,
            Some(index.to_string()),
            Some(EdgeLabel::default()),
        );
    }
    graph
}

#[test]
fn dagre_charges_for_the_edges_actually_scanned_by_namespace_extraction() {
    use merman_render_core::resources::ResourceLimitId;

    for max in [2, 3] {
        let mut graph = class_candidate_test_graph(&[
            ("leaf", "sibling"),
            ("leaf", "b"),
            ("outside", "outside_child"),
        ]);
        let meter = Arc::new(OperationWorkMeter::new(
            RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(ResourceLimitId::MaxLayoutWorkUnits, max)
                .unwrap(),
        ));
        let result = OperationLayoutWorkControl::scope(Arc::clone(&meter), |work| {
            extract_cluster_graph("root", &mut graph, work)
        });
        if max == 3 {
            assert_eq!(result.unwrap().0.edge_count(), 2);
            assert_eq!(meter.used(), 3);
        } else {
            let Some(merman_render_core::Error::ResourceLimitExceeded(limit)) = result.err() else {
                panic!("expected Dagre to charge the full edge scan");
            };
            assert_eq!((limit.actual, limit.max), (3, 2));
            assert_eq!(graph.edge_count(), 3);
        }
    }
}

fn reference_class_cluster_candidates(graph: &ClassLayoutGraph) -> Vec<String> {
    let is_strict_descendant = |node: &str, ancestor: &str| {
        let mut parent = graph.parent(node);
        while let Some(id) = parent {
            if id == ancestor {
                return true;
            }
            parent = graph.parent(id);
        }
        false
    };
    graph
        .nodes()
        .filter(|id| graph.children_iter(id).next().is_some())
        .filter(|id| {
            graph.edges().all(|edge| {
                edge.v == *id
                    || edge.w == *id
                    || is_strict_descendant(&edge.v, id) == is_strict_descendant(&edge.w, id)
            })
        })
        .map(str::to_string)
        .collect()
}

#[test]
fn class_cluster_boundary_index_matches_mermaid_descendant_semantics() {
    let ids = [
        "root",
        "a",
        "b",
        "leaf",
        "sibling",
        "outside",
        "outside_child",
    ];
    let mut edge_sets = vec![Vec::new()];
    for from in ids {
        for to in ids {
            edge_sets.push(vec![(from, to)]);
        }
    }
    edge_sets.push(vec![
        ("leaf", "sibling"),
        ("a", "leaf"),
        ("outside_child", "b"),
    ]);

    for edges in edge_sets {
        let graph = class_candidate_test_graph(&edges);
        assert_eq!(
            class_cluster_candidates(&graph),
            reference_class_cluster_candidates(&graph),
            "edges={edges:?}"
        );
    }
}

#[test]
fn class_cluster_boundary_index_handles_max_size_namespace_chain() {
    const NODE_COUNT: usize = 4_000;
    let mut graph = Graph::new(GraphOptions {
        directed: true,
        multigraph: true,
        compound: true,
    });
    graph.set_graph(GraphLabel::default());
    for index in 0..NODE_COUNT {
        graph.set_node(format!("n{index}"), NodeLabel::default());
    }
    for index in (1..NODE_COUNT).rev() {
        graph.set_parent(format!("n{index}"), format!("n{}", index - 1));
    }

    let candidates = class_cluster_candidates(&graph);

    assert_eq!(candidates.len(), NODE_COUNT - 1);
    assert_eq!(candidates.first().map(String::as_str), Some("n0"));
    let expected_last = format!("n{}", NODE_COUNT - 2);
    assert_eq!(
        candidates.last().map(String::as_str),
        Some(expected_last.as_str())
    );
}
