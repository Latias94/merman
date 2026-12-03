use super::{
    ErDagreGraph, ErDagreLayout, GROUP_TITLE_INSET, layout, title_footprints::TitleFootprints,
};
use crate::er::{ErConfigView, ErPreparedLabels};
use dugong::graphlib::GraphOptions;
use dugong::{EdgeLabel, GraphLabel, NodeLabel};
use merman_core::{MermaidEngine, ParseOptions};
use merman_model::MermaidConfig;
use merman_model::families::er::{ErDiagramModel, ErEntity, ErRelationship, ErSubgraph};
use merman_model::presentation::RenderSemanticModel;
use merman_render_core::layout_work::OperationLayoutWorkControl;
use merman_render_core::resources::{OperationWorkMeter, RenderResourcePolicy};
use merman_render_core::text::DeterministicTextMeasurer;
use merman_render_core::{Error, Result};
use serde_json::Value;
use std::sync::Arc;

fn solve(model: &ErDiagramModel, config: &Value) -> Result<ErDagreLayout> {
    solve_metered(model, config).map(|(layout, _)| layout)
}

fn solve_metered(model: &ErDiagramModel, config: &Value) -> Result<(ErDagreLayout, usize)> {
    let settings = ErConfigView::new(config).layout_settings_for_test(&model.direction, false);
    let measurer = DeterministicTextMeasurer::default();
    let meter = Arc::new(OperationWorkMeter::new(
        RenderResourcePolicy::unbounded_for_trusted_input(),
    ));
    let config = MermaidConfig::from_value(config.clone());
    let labels =
        ErPreparedLabels::prepare_for_layout(model, &measurer, &settings, &config, false, &meter)?;
    let layout = OperationLayoutWorkControl::scope(Arc::clone(&meter), |work| {
        layout(model, &measurer, settings, &labels, work)
    })?;
    Ok((layout, meter.used()))
}

#[test]
fn er_duplicate_subgraph_ids_preserve_the_first_header_and_direction() {
    let model = ErDiagramModel {
        direction: "TB".to_owned(),
        subgraphs: vec![
            ErSubgraph {
                id: "shared".to_owned(),
                title: "First title".to_owned(),
                dir: Some("LR".to_owned()),
                ..Default::default()
            },
            ErSubgraph {
                id: "shared".to_owned(),
                title: "A much wider title that must not win".to_owned(),
                dir: Some("RL".to_owned()),
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    let actual = solve(&model, &Value::Null).unwrap();
    let mut first_only = model.clone();
    first_only.subgraphs.truncate(1);
    let expected = solve(&first_only, &Value::Null).unwrap();
    assert_eq!(actual.clusters.len(), 1);
    assert_eq!(actual.clusters[0].title, "First title");
    assert_eq!(actual.clusters[0].effective_dir, "LR");
    assert_eq!(
        serde_json::to_value(&actual.clusters).unwrap(),
        serde_json::to_value(&expected.clusters).unwrap()
    );
}

#[test]
fn er_sibling_subgraph_projection_scales_with_graph_size() {
    let run = |count: usize| {
        let model = ErDiagramModel {
            direction: "TB".to_owned(),
            subgraphs: (0..count)
                .rev()
                .map(|index| ErSubgraph {
                    id: format!("group{index:03}"),
                    title: format!("Sibling {index:03}"),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        let (layout, work) = solve_metered(&model, &Value::Null).unwrap();
        assert_eq!(layout.clusters.len(), count);
        for (index, cluster) in layout.clusters.iter().enumerate() {
            assert_eq!(cluster.id, format!("group{index:03}"));
            assert_eq!(cluster.title, format!("Sibling {index:03}"));
            assert!(cluster.width >= cluster.title_label.width + 16.0);
        }
        work
    };
    let small = run(256);
    let large = run(512);
    assert!(large <= small * 5 / 2, "work grew from {small} to {large}");
}

fn er_cyclic_compound_model() -> ErDiagramModel {
    ErDiagramModel {
        direction: "TB".to_string(),
        subgraphs: [("A", "B"), ("B", "A")]
            .into_iter()
            .map(|(id, child)| ErSubgraph {
                id: id.to_string(),
                title: "Repeated label".to_string(),
                nodes: vec![child.to_string()],
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    }
}

#[test]
fn er_direct_model_breaks_compound_cycles_and_rejects_helper_parent_cycles() {
    let layout = solve(&er_cyclic_compound_model(), &Value::Null)
        .expect("Mermaid 12.4.1 drops cycle-closing ER subgraph memberships");
    assert_eq!(layout.clusters.len(), 2);

    let helper_collision = ErDiagramModel {
        direction: "TB".to_string(),
        entities: [(
            "A".to_string(),
            ErEntity {
                id: "entity-A-0".to_string(),
                label: "A".to_string(),
                ..Default::default()
            },
        )]
        .into_iter()
        .collect(),
        subgraphs: vec![ErSubgraph {
            id: "entity-A-0---entity-A-0---1".to_string(),
            title: "Group".to_string(),
            nodes: vec!["A".to_string()],
            ..Default::default()
        }],
        relationships: vec![ErRelationship {
            entity_a: "entity-A-0".to_string(),
            entity_b: "entity-A-0".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let error = solve(&helper_collision, &Value::Null)
        .expect_err("self-loop helper parent cycle must return an error");
    let Error::InvalidModel { message } = error else {
        panic!("expected InvalidModel, got {error:?}");
    };
    assert!(message.contains("ER parent cycle"), "{message}");
}

#[test]
fn er_direct_model_claims_subgraph_members_before_breaking_cycles() {
    let model = ErDiagramModel {
        direction: "TB".to_string(),
        subgraphs: [("A", "B"), ("B", "C"), ("C", "B")]
            .into_iter()
            .map(|(id, child)| ErSubgraph {
                id: id.to_string(),
                title: id.to_string(),
                nodes: vec![child.to_string()],
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    };
    let layout = solve(&model, &serde_json::json!({"htmlLabels": false})).unwrap();
    let group = |id| layout.clusters.iter().find(|group| group.id == id).unwrap();
    for (parent, child) in [("A", "B"), ("B", "C")] {
        let (parent, child) = (group(parent), group(child));
        assert!(
            (child.x - parent.x).abs() + child.width / 2.0 <= parent.width / 2.0 + 1e-6,
            "{parent:?} must contain {child:?}"
        );
        assert!(
            (child.y - parent.y).abs() + child.height / 2.0 <= parent.height / 2.0 + 1e-6,
            "{parent:?} must contain {child:?}"
        );
    }
}

#[test]
fn er_direct_model_preserves_first_ownership_and_child_order() {
    let model = ErDiagramModel {
        direction: "TB".to_string(),
        entities: ["ONE", "TWO", "THREE"]
            .into_iter()
            .enumerate()
            .map(|(index, name)| {
                (
                    name.to_string(),
                    ErEntity {
                        id: format!("entity-{name}-{index}"),
                        label: "Repeated label".to_string(),
                        ..Default::default()
                    },
                )
            })
            .collect(),
        subgraphs: [
            ("Left", vec!["ONE", "TWO", "ONE", "THREE"]),
            ("Right", vec!["THREE"]),
        ]
        .into_iter()
        .map(|(id, nodes)| ErSubgraph {
            id: id.to_string(),
            title: "Repeated label".to_string(),
            nodes: nodes.into_iter().map(str::to_string).collect(),
            ..Default::default()
        })
        .collect(),
        ..Default::default()
    };
    let mut final_membership = model.clone();
    final_membership.subgraphs[0].nodes =
        vec!["TWO".to_string(), "ONE".to_string(), "THREE".to_string()];
    final_membership.subgraphs[1].nodes.clear();
    let project = |model| {
        let layout = solve(model, &Value::Null).expect("repeated ER memberships remain valid");
        serde_json::json!({
            "nodes": layout.nodes,
            "edges": layout.edges,
            "render_edges": layout.render_edges,
            "clusters": layout.clusters,
            "bounds": layout.bounds,
        })
    };
    assert_eq!(project(&model), project(&final_membership));
}

#[test]
fn er_dagre_html_group_title_with_enough_room_keeps_geometry_and_routes() {
    let graph = || {
        let mut graph = ErDagreGraph::new(GraphOptions {
            compound: true,
            directed: true,
            multigraph: true,
        });
        graph.set_graph(GraphLabel {
            ranksep: 120.0,
            ..Default::default()
        });
        graph.set_node("Group", NodeLabel::default());
        for id in ["Member", "External"] {
            graph.set_node(
                id,
                NodeLabel {
                    width: 100.0,
                    height: 40.0,
                    ..Default::default()
                },
            );
        }
        graph
            .try_set_unparented_parents_ix(&[(
                graph.node_ix("Member").unwrap(),
                graph.node_ix("Group").unwrap(),
            )])
            .unwrap();
        graph.set_edge_named(
            "External",
            "Member",
            Some("er-rel-0"),
            Some(EdgeLabel {
                width: 35.0,
                height: 14.0,
                weight: 1.0,
                ..Default::default()
            }),
        );
        graph
    };
    let meter = Arc::new(OperationWorkMeter::new(
        RenderResourcePolicy::unbounded_for_trusted_input(),
    ));
    let mut work = OperationLayoutWorkControl::new(meter);
    let mut baseline = graph();
    dugong::layout_controlled(&mut baseline, &mut work).unwrap();
    let title = (40.0, 17.0);
    let group = baseline.node("Group").unwrap();
    let member = baseline.node("Member").unwrap();
    let top = |node: &NodeLabel| node.y.unwrap() - node.height / 2.0;
    assert!(group.width >= title.0 + 2.0 * GROUP_TITLE_INSET);
    assert!(top(member) - top(group) >= title.1 + GROUP_TITLE_INSET);

    let mut with_title = graph();
    TitleFootprints::solve(
        &mut with_title,
        Some(&[("Group".to_string(), title)].into_iter().collect()),
        &mut work,
    )
    .unwrap();

    let geometry = |graph: &ErDagreGraph| {
        let nodes = graph
            .node_ids()
            .into_iter()
            .map(|id| {
                let node = graph.node(&id).unwrap();
                (id, node.x, node.y, node.width, node.height)
            })
            .collect::<Vec<_>>();
        let edges = graph
            .edges()
            .map(|key| {
                let edge = graph.edge_by_key(key).unwrap();
                let points = edge.points.iter().map(|point| (point.x, point.y));
                (edge.x, edge.y, points.collect::<Vec<_>>())
            })
            .collect::<Vec<_>>();
        (nodes, edges)
    };
    assert_eq!(geometry(&with_title), geometry(&baseline));
}

#[test]
fn er_dagre_recursive_relationship_keeps_internal_helper_ranks() {
    // Recursive ER fixture with the facade test's explicit Dagre selection.
    let source = r#"---
config:
  layout: dagre
  logLevel: 1.0
---

erDiagram
    CUSTOMER ||..o{ CUSTOMER : refers
    CUSTOMER ||--o{ ORDER : places
    ORDER ||--|{ LINE-ITEM : contains
"#;

    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::default())
        .expect("parse ok")
        .expect("diagram detected")
        .into_presentation();
    let RenderSemanticModel::Er(model) = parsed.model() else {
        panic!("expected ER model");
    };
    let layout =
        solve(model, parsed.metadata().effective_config.as_value()).expect("ER Dagre layout");
    let node = |id: &str| {
        layout
            .nodes
            .iter()
            .find(|node| node.id == id)
            .unwrap_or_else(|| panic!("missing ER layout node {id}"))
    };
    let customer = node("entity-CUSTOMER-0");
    let helper_1 = node("entity-CUSTOMER-0---entity-CUSTOMER-0---1");
    let helper_2 = node("entity-CUSTOMER-0---entity-CUSTOMER-0---2");
    let order = node("entity-ORDER-1");
    let line_item = node("entity-LINE-ITEM-2");

    assert!(customer.y < helper_1.y && helper_1.y < helper_2.y);
    assert!((helper_1.y - order.y).abs() < 1e-9);
    assert!((helper_2.y - line_item.y).abs() < 1e-9);

    let loop_middle = layout
        .edges
        .iter()
        .find(|edge| edge.id == "er-rel-0")
        .expect("recursive relationship middle segment");
    assert_eq!(
        layout
            .edges
            .iter()
            .filter(|edge| edge.id.starts_with("er-rel-0"))
            .count(),
        3,
    );
    assert_eq!(loop_middle.from, helper_1.id);
    assert_eq!(loop_middle.to, helper_2.id);
    assert!(loop_middle.label.is_some());
    assert!(customer.y < order.y && order.y < line_item.y);

    let [first, ..] = layout.render_edges.as_slice() else {
        panic!("missing merged visual self-loop");
    };
    assert_eq!(layout.render_edges.len(), model.relationships.len());
    assert_eq!(first.id, "er-rel-0");
    assert_eq!(first.from, customer.id);
    assert_eq!(first.to, customer.id);
    assert!(first.label.is_some());
}
