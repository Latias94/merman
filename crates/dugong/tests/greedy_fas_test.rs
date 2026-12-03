use dugong::graphlib::{Graph, GraphOptions, alg};
use dugong::greedy_fas;

fn check_fas(mut g: Graph<(), i64, ()>, fas: Vec<dugong::graphlib::EdgeKey>) {
    let n = g.node_count() as i64;
    let m = g.edge_count() as i64;
    for e in &fas {
        let _ = g.remove_edge_key(e);
    }
    assert_eq!(alg::find_cycles(&g), Vec::<Vec<String>>::new());
    let bound = (m / 2) - (n / 6);
    assert!(fas.len() as i64 <= bound);
}

#[test]
fn greedy_fas_returns_the_empty_set_for_empty_graphs() {
    let g: Graph<(), i64, ()> = Graph::new(GraphOptions {
        multigraph: false,
        compound: false,
        ..Default::default()
    });
    assert_eq!(greedy_fas::greedy_fas(&g), Vec::new());
}

#[test]
fn greedy_fas_returns_the_empty_set_for_single_node_graphs() {
    let mut g: Graph<(), i64, ()> = Graph::new(GraphOptions {
        multigraph: false,
        compound: false,
        ..Default::default()
    });
    g.set_node("a", ());
    assert_eq!(greedy_fas::greedy_fas(&g), Vec::new());
}

#[test]
fn greedy_fas_returns_an_empty_set_if_the_input_graph_is_acyclic() {
    let mut g: Graph<(), i64, ()> = Graph::new(GraphOptions {
        multigraph: false,
        compound: false,
        ..Default::default()
    });
    g.set_edge_with_label("a", "b", 1);
    g.set_edge_with_label("b", "c", 1);
    g.set_edge_with_label("b", "d", 1);
    g.set_edge_with_label("a", "e", 1);
    assert_eq!(greedy_fas::greedy_fas(&g), Vec::new());
}

#[test]
fn greedy_fas_returns_a_single_edge_with_a_simple_cycle() {
    let mut g: Graph<(), i64, ()> = Graph::new(GraphOptions {
        multigraph: false,
        compound: false,
        ..Default::default()
    });
    g.set_edge_with_label("a", "b", 1);
    g.set_edge_with_label("b", "a", 1);
    let fas = greedy_fas::greedy_fas(&g);
    check_fas(g, fas);
}

#[test]
fn greedy_fas_returns_a_single_edge_in_a_4_node_cycle() {
    let mut g: Graph<(), i64, ()> = Graph::new(GraphOptions {
        multigraph: false,
        compound: false,
        ..Default::default()
    });
    g.set_edge_with_label("n1", "n2", 1);
    g.set_path(&["n2", "n3", "n4", "n5", "n2"]);
    g.set_edge_with_label("n3", "n5", 1);
    g.set_edge_with_label("n4", "n2", 1);
    g.set_edge_with_label("n4", "n6", 1);
    let fas = greedy_fas::greedy_fas(&g);
    check_fas(g, fas);
}

#[test]
fn greedy_fas_returns_two_edges_for_two_4_node_cycles() {
    let mut g: Graph<(), i64, ()> = Graph::new(GraphOptions {
        multigraph: false,
        compound: false,
        ..Default::default()
    });
    g.set_edge_with_label("n1", "n2", 1);
    g.set_path(&["n2", "n3", "n4", "n5", "n2"]);
    g.set_edge_with_label("n3", "n5", 1);
    g.set_edge_with_label("n4", "n2", 1);
    g.set_edge_with_label("n4", "n6", 1);
    g.set_path(&["n6", "n7", "n8", "n9", "n6"]);
    g.set_edge_with_label("n7", "n9", 1);
    g.set_edge_with_label("n8", "n6", 1);
    g.set_edge_with_label("n8", "n10", 1);
    let fas = greedy_fas::greedy_fas(&g);
    check_fas(g, fas);
}

#[test]
fn greedy_fas_works_with_arbitrarily_weighted_edges() {
    let mut g1: Graph<(), i64, ()> = Graph::new(GraphOptions {
        multigraph: false,
        compound: false,
        ..Default::default()
    });
    g1.set_edge_with_label("n1", "n2", 2);
    g1.set_edge_with_label("n2", "n1", 1);
    let fas1 = greedy_fas::greedy_fas_with_weight(&g1, |w: &i64| *w);
    assert_eq!(
        fas1.iter()
            .map(|e| (e.v.clone(), e.w.clone(), e.name.clone()))
            .collect::<Vec<_>>(),
        vec![("n2".to_string(), "n1".to_string(), None)]
    );

    let mut g2: Graph<(), i64, ()> = Graph::new(GraphOptions {
        multigraph: false,
        compound: false,
        ..Default::default()
    });
    g2.set_edge_with_label("n1", "n2", 1);
    g2.set_edge_with_label("n2", "n1", 2);
    let fas2 = greedy_fas::greedy_fas_with_weight(&g2, |w: &i64| *w);
    assert_eq!(
        fas2.iter()
            .map(|e| (e.v.clone(), e.w.clone(), e.name.clone()))
            .collect::<Vec<_>>(),
        vec![("n1".to_string(), "n2".to_string(), None)]
    );
}

#[test]
fn greedy_fas_large_weights_do_not_allocate_weight_sized_buckets() {
    let mut g: Graph<(), i64, ()> = Graph::new(GraphOptions {
        multigraph: false,
        compound: false,
        ..Default::default()
    });
    g.set_edge_with_label("a", "b", i64::MAX);
    g.set_edge_with_label("b", "c", i64::MAX);
    g.set_edge_with_label("c", "a", 1);

    let fas = greedy_fas::greedy_fas_with_weight(&g, |weight: &i64| *weight);

    assert_eq!(fas.len(), 1);
    assert_eq!((fas[0].v.as_str(), fas[0].w.as_str()), ("c", "a"));
}

#[test]
fn greedy_fas_expands_a_bidirectional_star_in_pair_and_edge_order() {
    let mut graph: Graph<(), i64, ()> = Graph::new(GraphOptions {
        multigraph: true,
        ..Default::default()
    });
    let leaves: Vec<_> = (0..4_000).map(|index| format!("leaf-{index}")).collect();
    for leaf in &leaves {
        graph.set_edge_named("hub", leaf, Some("first"), Some(1));
        graph.set_edge_with_label(leaf, "hub", 3);
    }
    for leaf in leaves.iter().rev() {
        graph.set_edge_named("hub", leaf, Some("second"), Some(1));
    }

    let feedback = greedy_fas::greedy_fas_with_weight(&graph, |weight| *weight);

    assert_eq!(feedback.len(), 2 * leaves.len());
    let (pairs, remainder) = feedback.as_chunks::<2>();
    assert!(remainder.is_empty());
    for (leaf, edges) in leaves.iter().zip(pairs) {
        assert_eq!(
            (
                edges[0].v.as_str(),
                edges[0].w.as_str(),
                edges[0].name.as_deref()
            ),
            ("hub", leaf.as_str(), Some("first"))
        );
        assert_eq!(
            (
                edges[1].v.as_str(),
                edges[1].w.as_str(),
                edges[1].name.as_deref()
            ),
            ("hub", leaf.as_str(), Some("second"))
        );
    }
}

#[test]
fn greedy_fas_works_for_multigraphs() {
    let mut g: Graph<(), i64, ()> = Graph::new(GraphOptions {
        multigraph: true,
        compound: false,
        ..Default::default()
    });
    g.set_edge_named("a", "b", Some("foo"), Some(5));
    g.set_edge_named("b", "a", Some("bar"), Some(2));
    g.set_edge_named("b", "a", Some("baz"), Some(2));

    let mut fas = greedy_fas::greedy_fas_with_weight(&g, |w: &i64| *w);
    fas.sort_by_key(|e| e.name.clone().unwrap_or_default());
    assert_eq!(
        fas.iter()
            .map(|e| (e.v.clone(), e.w.clone(), e.name.clone()))
            .collect::<Vec<_>>(),
        vec![
            ("b".to_string(), "a".to_string(), Some("bar".to_string())),
            ("b".to_string(), "a".to_string(), Some("baz".to_string())),
        ]
    );
}
