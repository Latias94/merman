use manatee::algo::fcose::{self, IndexedEdge, IndexedFcoseOptions, IndexedGraph, IndexedNode};
use manatee::{
    Algorithm, BoundsExtras, Edge, Error, FcoseOptions, FcoseRandomPolicy, FcoseRandomSource,
    Graph, Node,
};

#[test]
fn cose_bilkent_algorithm_has_no_phantom_options() {
    let algorithm = Algorithm::CoseBilkent;

    assert!(matches!(algorithm, Algorithm::CoseBilkent));
}

#[test]
fn fcose_entrypoints_agree_on_finite_geometry_and_default_springs() {
    let node = IndexedNode {
        parent: None,
        width: 10.0,
        height: 10.0,
        x: 0.0,
        y: 0.0,
        bounds_extras: BoundsExtras::default(),
    };
    let edge = IndexedEdge {
        source: 0,
        target: 1,
        label_width: None,
        label_height: None,
        source_anchor: None,
        target_anchor: None,
        curve_style_segments: false,
        ideal_length: 0.0,
        elasticity: 0.0,
    };
    for (node, edge, expected_error) in [
        (node, edge, None),
        (
            node,
            IndexedEdge {
                ideal_length: f64::NAN,
                ..edge
            },
            Some("edge geometry"),
        ),
        (
            node,
            IndexedEdge {
                elasticity: f64::INFINITY,
                ..edge
            },
            Some("edge geometry"),
        ),
        (
            node,
            IndexedEdge {
                label_height: Some(f64::NAN),
                ..edge
            },
            Some("edge geometry"),
        ),
        (
            IndexedNode {
                x: f64::INFINITY,
                ..node
            },
            edge,
            Some("node position"),
        ),
    ] {
        let indexed = IndexedGraph {
            nodes: vec![node; 2],
            edges: vec![edge],
            compounds: Vec::new(),
        };
        let graph = Graph {
            nodes: ["a", "b"]
                .into_iter()
                .map(|id| Node {
                    id: id.into(),
                    parent: None,
                    width: node.width,
                    height: node.height,
                    x: node.x,
                    y: node.y,
                    bounds_extras: node.bounds_extras,
                })
                .collect(),
            edges: vec![Edge {
                id: "edge".into(),
                source: "a".into(),
                target: "b".into(),
                label_width: edge.label_width,
                label_height: edge.label_height,
                source_anchor: None,
                target_anchor: None,
                ideal_length: edge.ideal_length,
                elasticity: edge.elasticity,
            }],
            compounds: Vec::new(),
        };
        let named_result = fcose::layout(&graph, &FcoseOptions::default());
        let indexed_result = fcose::layout_indexed(&indexed, &IndexedFcoseOptions::default());
        if let Some(expected) = expected_error {
            assert!(
                matches!(named_result, Err(Error::NonFiniteInput { field }) if field == expected)
            );
            assert!(
                matches!(indexed_result, Err(Error::NonFiniteInput { field }) if field == expected)
            );
        } else {
            let named_result = named_result.unwrap();
            let indexed_result = indexed_result.unwrap();
            for (id, indexed_position) in ["a", "b"].into_iter().zip(indexed_result.node_positions)
            {
                let named_position = named_result.positions[id];
                assert_eq!(
                    (named_position.x, named_position.y),
                    (indexed_position.x, indexed_position.y)
                );
            }
        }
    }
}

#[test]
fn fcose_option_struct_literals_remain_source_compatible() {
    let _graph_options = FcoseOptions {
        random_seed: 1,
        random_seed_offset: None,
        rerun: false,
        randomize: true,
        node_separation: None,
        num_iter: None,
        default_edge_length: None,
        alignment_constraint: None,
        relative_placement_constraint: Vec::new(),
        compound_padding: None,
        relocate_center: None,
    };
    let _indexed_options = IndexedFcoseOptions {
        random_seed: 1,
        random_seed_offset: None,
        rerun: false,
        randomize: true,
        node_separation: None,
        num_iter: None,
        default_edge_length: None,
        alignment_constraint: None,
        relative_placement_constraint: Vec::new(),
        compound_padding: None,
        relocate_center: None,
    };

    let policy = FcoseRandomPolicy::seeded(FcoseRandomSource::Mulberry32, 1)
        .with_seed_offset(0)
        .with_reset_seed_each_run(true);
    let seed: u64 = policy.seed();
    assert_eq!(seed, 1);
}
