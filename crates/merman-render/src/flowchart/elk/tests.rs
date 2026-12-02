use super::projection::{align_degenerate_node_to_anchor, mermaid_elk_paint_order};
use super::*;
use crate::elk_options::layout_options as elk_layout_options;
use crate::flowchart::FlowchartSvgLabelOwner;
use crate::layout_backend::ElkRootAlgorithm;
use crate::model::{LayoutCluster, LayoutNode};
use crate::text::{TextStyle, WrapMode};
use indexmap::IndexMap;
use merman_core::{MermaidEngine, ParseOptions};
use merman_model::families::flowchart::{
    FlowEdge, FlowEdgeMarker, FlowEdgeStroke, FlowEdgeVisibility, FlowNode, FlowSubgraph,
};
use merman_render_core::elk_adapter::hierarchy::HierarchyIndex;
use merman_render_flow::elk::parent_by_id;
use serde_json::json;
use std::collections::{HashMap, HashSet};

const NON_LATTICE_COMPUTED_LENGTH_PX: f64 = 73.123_456_789;

#[test]
fn elk_subgraph_algorithm_metadata_survives_parse_and_measurement() {
    for (requested, expected) in [
        ("elk.box", Some(elk::Algorithm::Box)),
        ("elk.layered", Some(elk::Algorithm::Layered)),
        ("elk.radial", Some(elk::Algorithm::Radial)),
        ("ELK.BOX", None),
        ("box", None),
        ("elk.unknown", None),
    ] {
        let source = format!(
            "flowchart TB\nsubgraph G[Group]\nA --> B\nend\nG@{{algorithm: {requested}}}\n"
        );
        let parsed = MermaidEngine::new()
            .parse_diagram_for_render_model_sync(&source, ParseOptions::default())
            .expect("parse")
            .expect("diagram")
            .into_presentation();
        let graph =
            super::build_flowchart_elk_graph(&parsed, &NonLatticeComputedLengthMeasurer, None)
                .expect("measured graph");
        let group = graph.nodes.iter().find(|node| node.id == "G").unwrap();
        assert_eq!(group.container.algorithm, expected, "{requested}");
        assert_eq!(group.container.padding, 8.0);
    }
}

#[test]
fn elk_wide_group_titles_keep_fixed_padding_while_leaf_padding_is_configurable() {
    let measurer = crate::text::DeterministicTextMeasurer::default();
    for explicit in [false, true] {
        for direction in ["LR", "TD"] {
            let mut model = model(vec![node("A", Some("A"), None)], Vec::new());
            model.direction = Some(direction.to_owned());
            let mut group = subgraph("G".into(), vec!["A".into()]);
            group.title = "Wide unwrapped group title ".repeat(20);
            if explicit {
                group.metadata = Some(json!({"algorithm": "elk.layered"}));
            }
            model.subgraphs.push(group);
            let mut previous_leaf_size = None;
            for padding in [15.0, 40.0] {
                let config = crate::test_support::presentation_config(json!({
                    "htmlLabels": false,
                    "flowchart": {"htmlLabels": false, "padding": padding}
                }));
                let graph = build_flowchart_elk_graph(&model, &config, &measurer, None).unwrap();
                let group = graph.nodes.iter().find(|node| node.id == "G").unwrap();
                let leaf = graph.nodes.iter().find(|node| node.id == "A").unwrap();
                assert_eq!(group.container.padding, 8.0);
                if let Some((width, height)) = previous_leaf_size {
                    assert!(leaf.width > width && leaf.height > height);
                }
                previous_leaf_size = Some((leaf.width, leaf.height));
                let title = group.label.unwrap();
                assert!(title.width > leaf.width + 100.0);
                let output = elk::layout(&graph).unwrap();
                let frame = output.nodes.iter().find(|node| node.id == "G").unwrap();
                let source_derived_extra_width = if explicit { 16.0 } else { 10.0 };
                let title_extent = if explicit || direction == "LR" {
                    frame.width
                } else {
                    frame.height
                };
                assert!(
                    (title_extent - title.width - source_derived_extra_width).abs() < 1e-7,
                    "elkjs title floor/grid: explicit={explicit}, direction={direction}, padding={padding}, frame={frame:?}"
                );
            }
        }
    }
}

#[test]
fn elk_nested_subgraph_without_inherited_direction_uses_layered_default() {
    let parsed = MermaidEngine::new()
            .parse_diagram_for_render_model_sync(
                "---\nconfig:\n  flowchart:\n    inheritDir: false\n---\nflowchart TB\nsubgraph outer\ndirection BT\nsubgraph inner\na --> b\nend\nend\n",
                ParseOptions::default(),
            )
            .expect("parse")
            .expect("diagram")
            .into_presentation();
    let graph = super::build_flowchart_elk_graph(
        &parsed,
        &crate::text::DeterministicTextMeasurer::default(),
        None,
    )
    .expect("measured graph");
    let outer = graph.nodes.iter().find(|node| node.id == "outer").unwrap();
    let inner = graph.nodes.iter().find(|node| node.id == "inner").unwrap();
    assert_eq!(outer.direction, Some(elk::Direction::Up));
    assert_eq!(inner.direction, None);
    let output = elk::layout(&graph).unwrap();
    let source = output.nodes.iter().find(|node| node.id == "a").unwrap();
    let target = output.nodes.iter().find(|node| node.id == "b").unwrap();
    assert!(source.x < target.x);
    assert!((source.y - target.y).abs() < 1e-7);
}

struct NonLatticeComputedLengthMeasurer;

fn build_flowchart_elk_graph(
    model: &FlowchartModel,
    effective_config: &PresentationConfig,
    measurer: &dyn TextMeasurer,
    math_renderer: Option<&(dyn MathRenderer + Send + Sync)>,
) -> Result<elk::Graph> {
    build_flowchart_elk_graph_from_semantic(model, effective_config, measurer, math_renderer)
}

impl TextMeasurer for NonLatticeComputedLengthMeasurer {
    fn measure(&self, _text: &str, _style: &TextStyle) -> crate::text::TextMetrics {
        crate::text::TextMetrics {
            width: 40.0,
            height: 18.0,
            line_count: 1,
        }
    }

    fn measure_svg_text_computed_length_px(&self, _text: &str, _style: &TextStyle) -> f64 {
        NON_LATTICE_COMPUTED_LENGTH_PX
    }
}

#[derive(Debug)]
struct FixedPreparedMathRenderer;

impl MathRenderer for FixedPreparedMathRenderer {
    fn render_html_label(&self, _text: &str, _config: &PresentationConfig) -> Option<String> {
        Some("<svg><path d=\"M0 0h1\"/></svg>".to_owned())
    }

    fn measure_html_label(
        &self,
        _text: &str,
        _config: &PresentationConfig,
        _style: &TextStyle,
        _max_width_px: Option<f64>,
        _wrap_mode: WrapMode,
    ) -> Option<crate::text::TextMetrics> {
        Some(crate::text::TextMetrics {
            width: 31.5,
            height: 23.75,
            line_count: 1,
        })
    }
}

#[test]
fn elk_hidden_shape_labels_remain_paint_metadata_without_layout_margins() {
    let shapes = [
        "anchor",
        "small-circle",
        "framed-circle",
        "fork",
        "join",
        "lightning-bolt",
        "filled-circle",
        "crossed-circle",
        "hourglass",
    ];
    let nodes = shapes
        .iter()
        .enumerate()
        .map(|(index, shape)| {
            let mut item = node(
                &format!("n{index}"),
                Some("A long authored label ignored by this shape"),
                None,
            );
            item.layout_shape = Some((*shape).into());
            item
        })
        .collect();
    let edges = (0..shapes.len() - 1)
        .map(|index| {
            edge(
                &format!("e{index}"),
                &format!("n{index}"),
                &format!("n{}", index + 1),
                None,
            )
        })
        .collect();
    let mut model = model(nodes, edges);
    model.direction = Some("LR".into());
    let config = PresentationConfig::default();
    let measurer = crate::text::DeterministicTextMeasurer::default();
    let graph = build_flowchart_elk_graph(&model, &config, &measurer, None).unwrap();
    assert!(
        graph
            .nodes
            .iter()
            .all(|node| node.label.is_some_and(|label| label.width > node.width))
    );
    let actual = elk::layout(&graph).unwrap();
    let mut without_paint_metrics = graph.clone();
    for node in &mut without_paint_metrics.nodes {
        node.label = None;
    }
    assert_eq!(actual, elk::layout(&without_paint_metrics).unwrap());
    let rendered = flowchart_layout_from_elk(&model, &config, &graph, actual).unwrap();
    for node in rendered.nodes {
        let source = graph
            .nodes
            .iter()
            .find(|source| source.id == node.id)
            .unwrap();
        let label = source.label.unwrap();
        assert_eq!(node.label_width, Some(label.width));
        assert_eq!(node.label_height, Some(label.height));
    }
}

#[test]
fn elk_preserves_operation_computed_length_precision() {
    let parsed = MermaidEngine::new()
            .parse_diagram_for_render_model_sync(
                "%%{init: {\"htmlLabels\": false, \"flowchart\": {\"htmlLabels\": false, \"minNodeWidth\": 0}}}%%\nflowchart TB\nA[alpha]\n",
                ParseOptions::default(),
            )
            .expect("parse ok")
            .expect("diagram detected").into_presentation();
    let graph = super::build_flowchart_elk_graph(&parsed, &NonLatticeComputedLengthMeasurer, None)
        .expect("ELK graph");
    let label = graph
        .nodes
        .iter()
        .find(|node| node.id == "A")
        .and_then(|node| node.label)
        .expect("node A label");

    assert_eq!(label.width, NON_LATTICE_COMPUTED_LENGTH_PX);
}

#[test]
fn elk_cluster_title_keeps_complete_prepared_math_height() {
    let mut model = model(vec![node("A", Some("alpha"), None)], Vec::new());
    let mut group = subgraph("Group".to_owned(), vec!["A".to_owned()]);
    group.title = "$$x$$".to_owned();
    model.subgraphs.push(group);
    let config = crate::test_support::presentation_config(json!({
        "htmlLabels": true,
        "flowchart": {"htmlLabels": true, "wrappingWidth": 96}
    }));
    let session = crate::environment::RenderEnvironment::deterministic()
        .begin_session()
        .expect("deterministic session");
    let measurer = session.text_measurer(crate::environment::TextMeasurementPhase::Layout);
    let backend = crate::math::ConfiguredMathBackend::external(std::sync::Arc::new(
        FixedPreparedMathRenderer,
    ));
    let builder =
        FlowchartSvgLabelSidecarBuilder::default().with_math_backend(Some(&backend), &config);
    let edge_style_plan = crate::test_support::prepare_flowchart_edge_style_plan(
        &model,
        &config,
        false,
        session.work_meter().as_ref(),
    )
    .expect("prepare edge styles");

    let graph = build_flowchart_elk_graph_with_render_labels_and_work_control(
        &model,
        &FlowchartRenderContext::default(),
        &FlowchartClassDefinitions::new(&model.class_defs),
        &config,
        diagnostic_elk_algorithm(&config).algorithm(),
        &measurer,
        None,
        Some(&builder),
        &edge_style_plan,
        None,
    )
    .expect("build ELK graph");
    let label = graph
        .nodes
        .iter()
        .find(|node| node.id == "Group")
        .and_then(|node| node.label)
        .expect("prepared cluster title label");

    assert_eq!(label.height, 23.75);
    assert!(builder.has_prepared_math(FlowchartSvgLabelOwner::SubgraphTitle(0), "$$x$$"));
}

#[test]
fn elk_collapsed_projection_keeps_prepared_math_bound_to_original_owners() {
    let parsed = merman_core::MermaidEngine::new()
        .parse_diagram_for_render_model_sync(
            r#"flowchart TD
subgraph Hidden
A --> B
end
Hidden@{ view: collapsed }
C["$$x$$"] -->|"$$x$$"| D
A -->|boundary| D
"#,
            merman_core::ParseOptions::default(),
        )
        .unwrap()
        .unwrap()
        .into_presentation();
    let merman_model::presentation::RenderSemanticModel::Flowchart(model) = parsed.model() else {
        panic!("Flowchart model");
    };
    let node_index = model.nodes.iter().position(|node| node.id == "C").unwrap();
    let edge_index = model
        .edges
        .iter()
        .position(|edge| edge.from == "C" && edge.to == "D")
        .unwrap();
    let render_context = parsed.render_context().flowchart_render_context().unwrap();
    let mut projected_edges = FlowchartRenderModelRef::new(model, render_context).projected_edges();
    let (owner, unchanged) = projected_edges.next().expect("unchanged edge");
    let owner_index = owner.semantic_index();
    assert_eq!(owner_index, edge_index);
    assert!(matches!(
        unchanged.into_render_edge(),
        std::borrow::Cow::Borrowed(edge) if std::ptr::eq(edge, &model.edges[owner_index])
    ));
    let (owner, boundary) = projected_edges.next().expect("boundary edge");
    let owner_index = owner.semantic_index();
    let semantic = &model.edges[owner_index];
    assert_eq!((semantic.from.as_str(), semantic.to.as_str()), ("A", "D"));
    assert!(std::ptr::eq(boundary.semantic, semantic));
    assert_eq!((boundary.from, boundary.to), ("Hidden", "D"));
    assert!(matches!(
        boundary.into_render_edge(),
        std::borrow::Cow::Owned(edge) if edge.from == "Hidden" && edge.to == "D"
    ));
    assert!(projected_edges.next().is_none());
    let config = crate::test_support::presentation_config(
        json!({"htmlLabels":true, "flowchart":{"htmlLabels":true}}),
    );
    let session = crate::environment::RenderEnvironment::deterministic()
        .begin_session()
        .unwrap();
    let measurer = session.text_measurer(crate::environment::TextMeasurementPhase::Layout);
    let backend = crate::math::ConfiguredMathBackend::external(std::sync::Arc::new(
        FixedPreparedMathRenderer,
    ));
    let builder =
        FlowchartSvgLabelSidecarBuilder::default().with_math_backend(Some(&backend), &config);
    let edge_style_plan = crate::test_support::prepare_flowchart_edge_style_plan(
        model,
        &config,
        false,
        session.work_meter(),
    )
    .unwrap();
    let graph = build_flowchart_elk_graph_with_render_labels_and_work_control(
        model,
        render_context,
        &FlowchartClassDefinitions::new(&model.class_defs),
        &config,
        diagnostic_elk_algorithm(&config).algorithm(),
        &measurer,
        None,
        Some(&builder),
        &edge_style_plan,
        None,
    )
    .unwrap();
    assert!(
        !graph
            .nodes
            .iter()
            .any(|node| node.id == "A" || node.id == "B")
    );
    assert_eq!(graph.edges.len(), 2);
    assert!(
        graph
            .edges
            .iter()
            .any(|edge| edge.source == "Hidden" && edge.target == "D")
    );
    assert_eq!(
        graph
            .nodes
            .iter()
            .find(|node| node.id == "C")
            .and_then(|node| node.label)
            .unwrap()
            .height,
        23.75
    );
    assert_eq!(
        graph
            .edges
            .iter()
            .find(|edge| edge.source == "C" && edge.target == "D")
            .and_then(|edge| edge.label)
            .unwrap()
            .height,
        23.75
    );
    assert!(builder.has_prepared_math(FlowchartSvgLabelOwner::Node(node_index), "$$x$$"));
    assert!(builder.has_prepared_math(FlowchartSvgLabelOwner::Edge(edge_index), "$$x$$"));
    let sidecar = builder.finish();
    assert_eq!(
        sidecar.node_owner("C", false),
        Some(FlowchartSvgLabelOwner::Node(node_index))
    );
    assert_eq!(
        sidecar.edge_owner(&model.edges[edge_index].id, false),
        Some(FlowchartSvgLabelOwner::Edge(edge_index))
    );
}

#[test]
fn elk_adapter_binds_prepared_labels_to_original_semantic_indices() {
    let mut model = model(
        vec![
            node("Group", Some("shadowed cluster node"), None),
            node("A", Some("alpha node owner"), None),
            node("B", Some("beta node owner"), None),
        ],
        vec![
            edge("unlabeled", "A", "B", None),
            edge("e1", "A", "B", Some("first edge owner")),
            edge("e2", "A", "B", Some("second edge owner")),
        ],
    );
    model.subgraphs.push(subgraph(
        "Group".to_string(),
        vec!["A".to_string(), "B".to_string()],
    ));
    let config = crate::test_support::presentation_config(json!({
        "htmlLabels": false,
        "flowchart": {"htmlLabels": false, "wrappingWidth": 96}
    }));
    let environment = crate::environment::RenderEnvironment::deterministic();
    let session = environment.begin_session().expect("deterministic session");
    let measurer = session.text_measurer(crate::environment::TextMeasurementPhase::Layout);
    let builder = FlowchartSvgLabelSidecarBuilder::default();
    let edge_style_plan = crate::test_support::prepare_flowchart_edge_style_plan(
        &model,
        &config,
        false,
        session.work_meter().as_ref(),
    )
    .expect("prepare edge styles");

    let graph = build_flowchart_elk_graph_with_render_labels_and_work_control(
        &model,
        &FlowchartRenderContext::default(),
        &FlowchartClassDefinitions::new(&model.class_defs),
        &config,
        diagnostic_elk_algorithm(&config).algorithm(),
        &measurer,
        None,
        Some(&builder),
        &edge_style_plan,
        None,
    )
    .expect("build ELK graph");
    assert_eq!(graph.edges.len(), 3);

    let sidecar = builder.finish();
    // Group ids resolve to their prepared title, never the shadowed ordinary node label.
    assert_eq!(
        sidecar.node_owner("Group", false),
        Some(FlowchartSvgLabelOwner::SubgraphTitle(0))
    );
    assert_eq!(
        sidecar.node_owner("A", false),
        Some(FlowchartSvgLabelOwner::Node(1))
    );
    assert_eq!(
        sidecar.node_owner("B", false),
        Some(FlowchartSvgLabelOwner::Node(2))
    );
    assert_eq!(sidecar.edge_owner("unlabeled", false), None);
    assert_eq!(
        sidecar.edge_owner("e1", false),
        Some(FlowchartSvgLabelOwner::Edge(1))
    );
    assert_eq!(
        sidecar.edge_owner("e2", false),
        Some(FlowchartSvgLabelOwner::Edge(2))
    );
    assert_eq!(
        sidecar.subgraph_title_owner("Group"),
        Some(FlowchartSvgLabelOwner::SubgraphTitle(0)),
        "ELK must retain the source projection even though bounded layout metrics cannot be reused by unbounded SVG emission"
    );
}

#[test]
fn elk_duplicate_subgraphs_use_first_presentation_and_merge_membership() {
    fn contains(cluster: &LayoutCluster, node: &LayoutNode) -> bool {
        let epsilon = 1.0e-6;
        node.x - node.width / 2.0 >= cluster.x - cluster.width / 2.0 - epsilon
            && node.x + node.width / 2.0 <= cluster.x + cluster.width / 2.0 + epsilon
            && node.y - node.height / 2.0 >= cluster.y - cluster.height / 2.0 - epsilon
            && node.y + node.height / 2.0 <= cluster.y + cluster.height / 2.0 + epsilon
    }

    for (first_members, later_members) in [
        (vec!["A".to_string()], vec!["B".to_string()]),
        (Vec::new(), vec!["A".to_string(), "B".to_string()]),
        (vec!["A".to_string(), "B".to_string()], Vec::new()),
    ] {
        let mut model = model(
            vec![node("A", Some("A"), None), node("B", Some("B"), None)],
            vec![edge("L-A-B", "A", "B", None)],
        );
        model.subgraphs.push(FlowSubgraph {
            id: "X".to_string(),
            title: "First title".to_string(),
            dir: None,
            has_explicit_dir: false,
            label_type: Some("text".to_string()),
            classes: Vec::new(),
            styles: Vec::new(),
            nodes: first_members,
            metadata: Default::default(),
        });
        model.subgraphs.push(FlowSubgraph {
            id: "X".to_string(),
            title: "Second title".to_string(),
            dir: None,
            has_explicit_dir: false,
            label_type: Some("text".to_string()),
            classes: Vec::new(),
            styles: Vec::new(),
            nodes: later_members,
            metadata: Default::default(),
        });

        let layout = layout_flowchart_elk_typed(
            &model,
            &PresentationConfig::default(),
            &crate::text::DeterministicTextMeasurer::default(),
            None,
        )
        .expect("ELK duplicate-subgraph layout");
        let clusters = layout
            .clusters
            .iter()
            .filter(|cluster| cluster.id == "X")
            .collect::<Vec<_>>();
        assert_eq!(clusters.len(), 1, "{layout:?}");
        assert_eq!(clusters[0].title, "First title");
        for id in ["A", "B"] {
            let node = layout
                .nodes
                .iter()
                .find(|node| node.id == id)
                .unwrap_or_else(|| panic!("missing node {id}"));
            assert!(contains(clusters[0], node), "{id}: {layout:?}");
        }
    }
}

#[test]
fn elk_html_nbsp_only_edge_labels_respect_source_provenance() {
    let nbsp = '\u{00A0}';
    let source = format!(
        "flowchart LR\nA -- \"&nbsp;\" --> B\nC -- \"{nbsp}\" --> D\nE[\"&lt;Less&lt;\"]\n"
    );
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(&source, ParseOptions::default())
        .expect("parse ok")
        .expect("diagram detected")
        .into_presentation();
    let graph = super::build_flowchart_elk_graph(
        &parsed,
        &crate::text::DeterministicTextMeasurer::default(),
        None,
    )
    .expect("ELK graph ok");

    assert_eq!(graph.edges.len(), 2);
    let entity_label = graph
        .edges
        .iter()
        .find(|edge| edge.source == "A")
        .and_then(|edge| edge.label.as_ref())
        .expect("entity-authored NBSP label must reach ELK");
    assert!(entity_label.width > 0.0, "{entity_label:?}");
    assert!(entity_label.height > 0.0, "{entity_label:?}");

    let direct_label = graph
        .edges
        .iter()
        .find(|edge| edge.source == "C")
        .and_then(|edge| edge.label.as_ref());
    assert!(direct_label.is_none(), "{direct_label:?}");

    let escaped_angle_label = graph
        .nodes
        .iter()
        .find(|node| node.id == "E")
        .and_then(|node| node.label)
        .expect("entity-authored angle brackets must retain a visible ELK label");
    assert!(escaped_angle_label.width > 0.0, "{escaped_angle_label:?}");
    assert!(escaped_angle_label.height > 0.0, "{escaped_angle_label:?}");
}

fn node(id: &str, label: Option<&str>, label_type: Option<&str>) -> FlowNode {
    FlowNode {
        id: id.to_string(),
        provenance: Default::default(),
        label: label.map(str::to_string),
        label_type: label_type.map(str::to_string),
        layout_shape: Some("squareRect".to_string()),
        shape: None,
        icon: None,
        form: None,
        pos: None,
        img: None,
        constraint: None,
        asset_width: None,
        asset_height: None,
        classes: Vec::new(),
        styles: Vec::new(),
        link: None,
        link_target: None,
        have_callback: false,
    }
}

fn edge(id: &str, from: &str, to: &str, label: Option<&str>) -> FlowEdge {
    FlowEdge {
        id: id.to_string(),
        from: from.to_string(),
        to: to.to_string(),
        label: label.map(str::to_string),
        label_type: Some("text".to_string()),
        edge_type: Some("arrow_point".to_string()),
        arrow: "-->".to_string(),
        start_marker: FlowEdgeMarker::None,
        end_marker: FlowEdgeMarker::Point,
        is_user_defined_id: false,
        stroke: Some("normal".to_string()),
        stroke_kind: FlowEdgeStroke::Normal,
        visibility: FlowEdgeVisibility::Visible,
        interpolate: None,
        classes: Vec::new(),
        style: Vec::new(),
        animate: None,
        animation: None,
        step: None,
        length: 1,
    }
}

fn model(nodes: Vec<FlowNode>, edges: Vec<FlowEdge>) -> FlowchartModel {
    FlowchartModel {
        keyword: "graph".to_string(),
        acc_descr: None,
        acc_title: None,
        class_defs: IndexMap::new(),
        direction: Some("TD".to_string()),
        edge_defaults: None,
        vertex_calls: Vec::new(),
        nodes,
        edges,
        subgraphs: Vec::new(),
        dropped_subgraph_members: Vec::new(),
        subgraph_vertex_styles: Default::default(),
        label_sources: Default::default(),
        tooltips: Default::default(),
        warning_facts: Vec::new(),
    }
}

fn subgraph(id: String, nodes: Vec<String>) -> FlowSubgraph {
    FlowSubgraph {
        metadata: None,
        title: id.clone(),
        id,
        dir: None,
        has_explicit_dir: false,
        label_type: Some("text".to_string()),
        classes: Vec::new(),
        styles: Vec::new(),
        nodes,
    }
}

fn nested_model(depth: usize, target: Option<&str>) -> FlowchartModel {
    let mut nested = model(
        vec![
            node("leaf", Some("leaf"), None),
            node("sibling", Some("sibling"), None),
            node("outside", Some("outside"), None),
        ],
        target
            .map(|target| vec![edge("cross", "leaf", target, None)])
            .unwrap_or_default(),
    );
    if depth == 0 {
        return nested;
    }
    nested.subgraphs.push(subgraph(
        "group-0".to_string(),
        vec!["leaf".to_string(), "sibling".to_string()],
    ));
    for level in 1..depth {
        nested.subgraphs.push(subgraph(
            format!("group-{level}"),
            vec![format!("group-{}", level - 1)],
        ));
    }
    nested
}

fn nested_model_with_repeated_cross_edges(depth: usize, edge_count: usize) -> FlowchartModel {
    let mut nested = nested_model(depth, None);
    nested.edges = (0..edge_count)
        .map(|index| edge(&format!("cross-{index}"), "leaf", "outside", None))
        .collect();
    nested
}

fn projection_fixture() -> (FlowchartModel, elk::Graph, elk::LayoutResult) {
    let model = model(
        vec![
            node("A", Some("Alpha"), None),
            node("B", Some("Beta"), None),
        ],
        vec![edge("L-A-B", "A", "B", None)],
    );
    let graph = build_flowchart_elk_graph(
        &model,
        &PresentationConfig::default(),
        &crate::text::DeterministicTextMeasurer::default(),
        None,
    )
    .unwrap();
    let layout = elk::LayoutResult {
        nodes: vec![
            elk::NodeLayout {
                id: "A".to_string(),
                x: 0.0,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            },
            elk::NodeLayout {
                id: "B".to_string(),
                x: 20.0,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            },
        ],
        edges: vec![elk::EdgeLayout {
            id: "L-A-B".to_string(),
            points: vec![
                elk::Point { x: 5.0, y: 0.0 },
                elk::Point { x: 15.0, y: 0.0 },
            ],
            labels: Vec::new(),
        }],
    };
    (model, graph, layout)
}

#[test]
fn flowchart_elk_contracts_group_frames_without_moving_owned_routes() {
    let mut model = model(
        vec![node("A", Some("Alpha"), None)],
        vec![edge("loop", "A", "A", Some("route"))],
    );
    model
        .subgraphs
        .push(subgraph("G".to_string(), vec!["A".to_string()]));
    let graph = build_flowchart_elk_graph(
        &model,
        &PresentationConfig::default(),
        &crate::text::DeterministicTextMeasurer::default(),
        None,
    )
    .unwrap();
    let points = vec![
        elk::Point { x: 184.0, y: 86.0 },
        elk::Point { x: 184.0, y: 124.0 },
        elk::Point { x: 84.0, y: 124.0 },
        elk::Point { x: 84.0, y: 86.0 },
    ];
    let provider = elk::LayoutResult {
        nodes: vec![
            elk::NodeLayout {
                id: "G".into(),
                x: 150.0,
                y: 74.0,
                width: 300.0,
                height: 148.0,
            },
            elk::NodeLayout {
                id: "A".into(),
                x: 134.0,
                y: 86.0,
                width: 100.0,
                height: 76.0,
            },
        ],
        edges: vec![elk::EdgeLayout {
            id: "loop".into(),
            points: points.clone(),
            labels: vec![elk::EdgeLabelLayout {
                terminal: None,
                x: 110.0,
                y: 112.0,
                width: 30.0,
                height: 12.0,
            }],
        }],
    };
    // internalEdgePoints uses route sections, not edge-label boxes. A distant provider
    // label must preserve its absolute position without preventing frame contraction.
    for label_x in [110.0, 260.0] {
        let mut provider = provider.clone();
        provider.edges[0].labels[0].x = label_x;
        let projected =
            flowchart_layout_from_elk(&model, &PresentationConfig::default(), &graph, provider)
                .unwrap();
        let group = projected.nodes.iter().find(|node| node.id == "G").unwrap();
        let cluster = projected
            .clusters
            .iter()
            .find(|cluster| cluster.id == "G")
            .unwrap();
        assert_eq!(
            (group.x, group.y, group.width, group.height),
            (134.0, 74.0, 148.0, 148.0)
        );
        assert_eq!(
            (cluster.x, cluster.y, cluster.width, cluster.height),
            (134.0, 74.0, 148.0, 148.0)
        );
        assert_eq!(cluster.title_label.x, 134.0);
        for (actual, original) in projected.edges[0].points.iter().zip(&points) {
            assert_eq!((actual.x, actual.y), (original.x, original.y));
        }
        let label = projected.edges[0].label.as_ref().unwrap();
        assert_eq!(
            (label.x, label.y, label.width, label.height),
            (label_x + 15.0, 118.0, 30.0, 12.0)
        );
    }
}

#[test]
fn flowchart_elk_small_nodes_align_to_routes_before_projection() {
    for vertical in [false, true] {
        let (mut model, graph, mut layout) = projection_fixture();
        model.nodes[1].layout_shape = Some("anchor".to_string());
        let target = &mut layout.nodes[1];
        target.width = 2.0;
        target.height = 2.0;
        target.x = 205.0;
        target.y = 25.5;
        let anchor = if vertical {
            elk::Point { x: 214.0, y: 24.5 }
        } else {
            elk::Point { x: 204.0, y: 34.5 }
        };
        layout.edges[0].points[1] = anchor;
        layout.edges[0].labels.push(elk::EdgeLabelLayout {
            terminal: None,
            x: 80.0,
            y: 15.0,
            width: 20.0,
            height: 10.0,
        });
        let mut graph = graph;
        graph.edges[0].label = Some(elk::Label {
            width: 20.0,
            height: 10.0,
        });
        let original_route = layout.edges[0].points.clone();
        let projected =
            flowchart_layout_from_elk(&model, &PresentationConfig::default(), &graph, layout)
                .unwrap();
        let target = &projected.nodes[1];
        let expected = if vertical {
            (214.0, 25.5)
        } else {
            (205.0, 34.5)
        };
        assert_eq!((target.x, target.y), expected);
        assert_eq!((target.width, target.height), (2.0, 2.0));
        for (actual, original) in projected.edges[0].points.iter().zip(original_route) {
            assert_eq!((actual.x, actual.y), (original.x, original.y));
        }
        let label = projected.edges[0].label.as_ref().unwrap();
        assert_eq!((label.x, label.y), (90.0, 20.0));
    }
}

#[test]
fn flowchart_elk_small_node_alignment_preserves_first_anchor_even_for_small_delta() {
    for first_delta in [0.005, 3.0] {
        let (mut model, mut graph, mut layout) = projection_fixture();
        let mut semantic_edge = model.edges[0].clone();
        semantic_edge.id = "second".to_string();
        model.edges.push(semantic_edge);
        layout.edges[0].points[1].y = first_delta;
        let mut second_source = graph.edges[0].clone();
        second_source.id = "second".to_string();
        graph.edges.push(second_source);
        let mut second = layout.edges[0].clone();
        second.id = "second".to_string();
        second.points[1].y = 8.0;
        layout.edges.push(second);
        for reversed in [false, true] {
            let mut ordered_layout = layout.clone();
            if reversed {
                ordered_layout.edges.reverse();
            }
            let projected = flowchart_layout_from_elk(
                &model,
                &PresentationConfig::default(),
                &graph,
                ordered_layout,
            )
            .unwrap();
            let expected = if reversed {
                8.0
            } else if first_delta < 0.01 {
                0.0
            } else {
                first_delta
            };
            assert_eq!(projected.nodes[1].y, expected);
        }
    }
}

#[test]
fn flowchart_elk_small_node_alignment_skips_rect33_and_missing_sections() {
    for missing_section in [false, true] {
        let (mut model, graph, mut layout) = projection_fixture();
        if missing_section {
            layout.edges[0].points.clear();
        } else {
            model.nodes[1].layout_shape = Some("rect33".to_string());
            layout.edges[0].points[1].y = 8.0;
        }
        let projected =
            flowchart_layout_from_elk(&model, &PresentationConfig::default(), &graph, layout)
                .unwrap();
        assert_eq!((projected.nodes[1].x, projected.nodes[1].y), (20.0, 0.0));
    }
}

#[test]
fn flowchart_elk_small_node_alignment_uses_source_border_and_size_thresholds() {
    for (width, anchor_y, expected_x, expected_y, expected_aligned) in [
        (23.0, -9.5, 7.0, 0.0, true),
        (24.0, -9.5, 0.0, 0.0, false),
        (24.0, -9.499, 0.0, -9.499, true),
        (23.0, 10.5, 7.0, 0.0, true),
    ] {
        let mut node = LayoutNode {
            id: "tiny".to_string(),
            x: 0.0,
            y: 0.0,
            width,
            height: 20.0,
            is_cluster: false,
            label_width: None,
            label_height: None,
        };
        let mut aligned = false;
        align_degenerate_node_to_anchor(
            &mut node,
            &elk::Point {
                x: 7.0,
                y: anchor_y,
            },
            &mut aligned,
        );
        assert_eq!(
            (node.x, node.y, aligned),
            (expected_x, expected_y, expected_aligned)
        );
    }
}

fn adapter_graph_and_work(
    model: &FlowchartModel,
    config: &PresentationConfig,
) -> (elk::Graph, usize) {
    let meter = Arc::new(OperationWorkMeter::new(
        crate::resources::RenderResourcePolicy::unbounded_for_trusted_input(),
    ));
    let mut work_control = OperationLayoutWorkControl::new(meter);
    let graph = build_flowchart_elk_graph_with_work_control(
        model,
        config,
        &crate::text::DeterministicTextMeasurer::default(),
        None,
        Some(&mut work_control),
    )
    .unwrap();
    (graph, work_control.adapter_work())
}

fn operation_seed() -> elk::ElkOperationSeed {
    elk::ElkOperationSeed::from_operation_seed(
        std::num::NonZeroU64::new(0x656c_6b2d_776f_726b).expect("nonzero operation seed"),
    )
}

#[test]
fn flowchart_elk_feedback_orientation_restores_semantic_routes_and_labels() {
    for direction in ["TB", "LR"] {
        for enabled in [false, true] {
            let mut model = model(
                ["S", "A", "B", "C", "X"]
                    .into_iter()
                    .map(|id| node(id, Some(id), None))
                    .collect(),
                vec![
                    edge("entry", "S", "A", None),
                    edge("inner", "A", "B", None),
                    edge("out", "B", "X", None),
                    edge("feedback", "X", "C", Some("return")),
                ],
            );
            model.direction = Some(direction.to_owned());
            model.subgraphs.push(subgraph(
                "G".into(),
                vec!["A".into(), "B".into(), "C".into()],
            ));
            let config = crate::test_support::presentation_config(serde_json::json!({
                "elk": { "orientFeedbackEdges": enabled }
            }));
            let measurer = crate::text::DeterministicTextMeasurer::default();
            let graph = build_flowchart_elk_graph(&model, &config, &measurer, None).unwrap();
            let mut provider_graph = graph.clone();
            // The collapsed root-level G -> X -> G cycle reverses only X -> C.
            if enabled {
                provider_graph.edges[3].source = "C".into();
                provider_graph.edges[3].target = "X".into();
            }
            let mut provider = elk::layout(&provider_graph).unwrap();
            if enabled {
                provider
                    .edges
                    .iter_mut()
                    .find(|edge| edge.id == "feedback")
                    .unwrap()
                    .points
                    .reverse();
            }
            let expected = flowchart_layout_from_elk(&model, &config, &graph, provider).unwrap();
            let actual = layout_flowchart_elk_typed_with_operation_seed(
                &model,
                &config,
                &measurer,
                None,
                operation_seed(),
                Arc::new(OperationWorkMeter::new(
                    crate::RenderResourcePolicy::unbounded_for_trusted_input(),
                )),
            )
            .unwrap();
            assert_eq!(
                serde_json::to_value(&actual).unwrap(),
                serde_json::to_value(&expected).unwrap(),
                "{direction}, enabled={enabled}"
            );
            let feedback = actual
                .edges
                .iter()
                .find(|edge| edge.id == "feedback")
                .unwrap();
            assert_eq!((feedback.from.as_str(), feedback.to.as_str()), ("X", "C"));
            assert!(feedback.label.is_some());
            assert_eq!(
                (model.edges[3].from.as_str(), model.edges[3].to.as_str()),
                ("X", "C")
            );
        }
    }
}

#[test]
fn flowchart_elk_kernel_interruption_maps_to_layout_work_resource_error() {
    let model = model(
        vec![
            node("A", Some("Alpha"), None),
            node("B", Some("Beta"), None),
        ],
        vec![edge("L-A-B", "A", "B", None)],
    );
    let config = crate::test_support::presentation_config(serde_json::json!({
        "elk": { "orientFeedbackEdges": false }
    }));
    let (graph, graph_work) = adapter_graph_and_work(&model, &config);
    let style_meter =
        OperationWorkMeter::new(crate::RenderResourcePolicy::unbounded_for_trusted_input());
    crate::test_support::prepare_flowchart_edge_style_plan(&model, &config, false, &style_meter)
        .unwrap();
    let prepared_work = style_meter.used() + graph_work;
    // Even a flat graph with feedback reversal disabled pays the submission-order scan.
    let provider_boundary = prepared_work + graph.nodes.len() + graph.edges.len();

    for budget in [provider_boundary - 1, provider_boundary] {
        let meter = Arc::new(OperationWorkMeter::new(
            crate::RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(crate::ResourceLimitId::MaxLayoutWorkUnits, budget)
                .unwrap(),
        ));
        let render = || {
            layout_flowchart_elk_typed_with_operation_seed(
                &model,
                &config,
                &crate::text::DeterministicTextMeasurer::default(),
                None,
                operation_seed(),
                Arc::clone(&meter),
            )
        };
        #[cfg(feature = "benchmark-stages")]
        let result = {
            use merman_model::benchmark_stages::{Stage, capture};
            let (result, timing) = capture(false, render);
            assert_eq!(
                timing.stages[Stage::LayoutSolve as usize].calls,
                usize::from(budget == provider_boundary),
            );
            result
        };
        #[cfg(not(feature = "benchmark-stages"))]
        let result = render();
        let Error::ResourceLimitExceeded(limit) = result.unwrap_err() else {
            panic!("expected ResourceLimitExceeded");
        };
        assert_eq!(limit.limit, "max_layout_work_units");
        assert_eq!(limit.max, budget);
        assert!(limit.actual > limit.max);
        assert_eq!(
            meter.used(),
            if budget == provider_boundary {
                provider_boundary
            } else {
                prepared_work
            },
        );
    }
}

#[test]
fn flowchart_elk_checked_work_overflow_maps_to_the_resource_contract() {
    let work_control = OperationLayoutWorkControl::new(Arc::new(OperationWorkMeter::new(
        crate::resources::RenderResourcePolicy::unbounded_for_trusted_input(),
    )));
    let error = work_control.checked_mul(usize::MAX, 2).unwrap_err();
    let Error::ResourceLimitExceeded(limit) = error else {
        panic!("expected ResourceLimitExceeded");
    };
    assert_eq!(limit.limit, "max_layout_work_units");
}

#[test]
fn flowchart_elk_adapter_work_is_linear_for_deep_edgeless_hierarchies() {
    let config = PresentationConfig::default();
    let (_, work_16) = adapter_graph_and_work(&nested_model(16, None), &config);
    let (_, work_32) = adapter_graph_and_work(&nested_model(32, None), &config);
    let (_, work_48) = adapter_graph_and_work(&nested_model(48, None), &config);

    assert_eq!(work_32 - work_16, work_48 - work_32);
}

#[test]
fn flowchart_elk_first_cross_scope_edge_pays_linear_index_and_path_work() {
    let config = PresentationConfig::default();
    let (_, local_16) = adapter_graph_and_work(&nested_model(16, Some("sibling")), &config);
    let (_, cross_16) = adapter_graph_and_work(&nested_model(16, Some("outside")), &config);
    let (_, local_32) = adapter_graph_and_work(&nested_model(32, Some("sibling")), &config);
    let (_, cross_32) = adapter_graph_and_work(&nested_model(32, Some("outside")), &config);

    let ancestor_work_16 = cross_16 - local_16;
    let ancestor_work_32 = cross_32 - local_32;
    assert!(ancestor_work_16 > 0);
    assert!(ancestor_work_32 > ancestor_work_16);
    // Each added chain-level scope contributes nine HLD-index units, one DSU slot, and one
    // first-time path mark. The heavy-chain LCA query itself stays constant for this topology.
    assert_eq!(ancestor_work_32 - ancestor_work_16, (32 - 16) * 11);
}

#[test]
fn flowchart_elk_cross_scope_work_has_no_depth_times_repeated_edge_term() {
    let config = PresentationConfig::default();
    let work = |depth, edge_count| {
        adapter_graph_and_work(
            &nested_model_with_repeated_cross_edges(depth, edge_count),
            &config,
        )
        .1
    };

    let work_8_1 = work(8, 1);
    let work_8_16 = work(8, 16);
    let work_32_1 = work(32, 1);
    let work_32_16 = work(32, 16);

    assert_eq!(work_32_16 - work_8_16, work_32_1 - work_8_1);
    assert_eq!(work_32_16 - work_32_1, work_8_16 - work_8_1);
}

#[test]
fn flowchart_elk_projection_work_has_an_independent_exact_budget() {
    // 5 source-index rows + 2 projected nodes + 5 alignment units + 2 layout-index rows
    // + 7 edge units + 12 bounds units + 7 DOM-order units: two index/depth scans,
    // one root-map entry, and 2 * ceil(log2(2)) stable-sort work units.
    const EXPECTED_PROJECTION_WORK: usize = 5 + 2 + 5 + 2 + 7 + 12 + (2 * 2 + 1 + 2);

    let (model, graph, layout) = projection_fixture();
    let meter = Arc::new(OperationWorkMeter::new(
        crate::resources::RenderResourcePolicy::unbounded_for_trusted_input()
            .with_limit(
                crate::ResourceLimitId::MaxLayoutWorkUnits,
                EXPECTED_PROJECTION_WORK,
            )
            .unwrap(),
    ));
    let mut work_control = OperationLayoutWorkControl::new(meter);
    let measured = flowchart_layout_from_elk_with_work_control(
        &model,
        &PresentationConfig::default(),
        &graph,
        layout,
        Some(&mut work_control),
    )
    .unwrap();

    assert_eq!(work_control.adapter_work(), EXPECTED_PROJECTION_WORK);

    let (model, graph, layout) = projection_fixture();
    let unmetered =
        flowchart_layout_from_elk(&model, &PresentationConfig::default(), &graph, layout).unwrap();
    assert_eq!(
        serde_json::to_value(&measured).unwrap(),
        serde_json::to_value(&unmetered).unwrap()
    );
    assert_eq!(
        measured.dom_node_order_by_root,
        unmetered.dom_node_order_by_root
    );
}

#[test]
fn flowchart_elk_projection_rejection_does_not_advance_past_completed_work() {
    const WORK_BEFORE_DOM_ORDER: usize = 33;
    // The two-node index/depth work and sort must be admitted as one tranche.
    const DOM_ORDER_WORK: usize = 2 * 2 + 1 + 2;

    let (model, graph, layout) = projection_fixture();
    let meter = Arc::new(OperationWorkMeter::new(
        crate::resources::RenderResourcePolicy::unbounded_for_trusted_input()
            .with_limit(
                crate::ResourceLimitId::MaxLayoutWorkUnits,
                WORK_BEFORE_DOM_ORDER,
            )
            .unwrap(),
    ));
    let mut work_control = OperationLayoutWorkControl::new(meter);
    let error = flowchart_layout_from_elk_with_work_control(
        &model,
        &PresentationConfig::default(),
        &graph,
        layout,
        Some(&mut work_control),
    )
    .unwrap_err();

    let Error::ResourceLimitExceeded(limit) = error else {
        panic!("expected ResourceLimitExceeded");
    };
    assert_eq!(limit.max, WORK_BEFORE_DOM_ORDER);
    assert_eq!(limit.actual, WORK_BEFORE_DOM_ORDER + DOM_ORDER_WORK);
    assert_eq!(work_control.adapter_work(), WORK_BEFORE_DOM_ORDER);
    assert!(work_control.charge_adapter(1).is_err());
    assert_eq!(work_control.adapter_work(), WORK_BEFORE_DOM_ORDER);
}

#[test]
fn flowchart_elk_projection_rejects_the_complete_edge_tranche_atomically() {
    // 6 source-index rows + 2 projected nodes + 8 alignment units + 2 layout-index rows.
    // Two seven-unit edges must be accepted together before the output allocation starts.
    const WORK_BEFORE_EDGES: usize = 18;
    const ONE_EDGE_WORK: usize = 7;

    let (mut model, _, mut layout) = projection_fixture();
    let mut second_source = model.edges[0].clone();
    second_source.id = "L-A-B-2".to_string();
    model.edges.push(second_source);
    let graph = build_flowchart_elk_graph(
        &model,
        &PresentationConfig::default(),
        &crate::text::DeterministicTextMeasurer::default(),
        None,
    )
    .unwrap();
    let mut second_layout = layout.edges[0].clone();
    second_layout.id = "L-A-B-2".to_string();
    layout.edges.push(second_layout);

    let max_work = WORK_BEFORE_EDGES + 2 * ONE_EDGE_WORK - 1;
    let meter = Arc::new(OperationWorkMeter::new(
        crate::resources::RenderResourcePolicy::unbounded_for_trusted_input()
            .with_limit(crate::ResourceLimitId::MaxLayoutWorkUnits, max_work)
            .unwrap(),
    ));
    let mut work_control = OperationLayoutWorkControl::new(meter);
    let error = flowchart_layout_from_elk_with_work_control(
        &model,
        &PresentationConfig::default(),
        &graph,
        layout,
        Some(&mut work_control),
    )
    .unwrap_err();

    let Error::ResourceLimitExceeded(limit) = error else {
        panic!("expected ResourceLimitExceeded");
    };
    assert_eq!(limit.actual, WORK_BEFORE_EDGES + 2 * ONE_EDGE_WORK);
    assert_eq!(work_control.adapter_work(), WORK_BEFORE_EDGES);
}

#[test]
fn flowchart_elk_lca_matches_mermaid_endpoint_inclusive_semantics() {
    fn mermaid_common_ancestor(
        left: &str,
        right: &str,
        parent_by_id: &HashMap<String, String>,
    ) -> Option<String> {
        if left == right {
            return parent_by_id.get(left).cloned();
        }
        let mut visited = HashSet::new();
        let mut current = Some(left);
        while let Some(id) = current {
            visited.insert(id);
            if id == right {
                return Some(id.to_string());
            }
            current = parent_by_id.get(id).map(String::as_str);
        }
        current = Some(right);
        while let Some(id) = current {
            if visited.contains(id) {
                return Some(id.to_string());
            }
            current = parent_by_id.get(id).map(String::as_str);
        }
        None
    }

    let mut model = nested_model(3, None);
    model.subgraphs.push(subgraph(
        "other-root".to_string(),
        vec!["outside".to_string()],
    ));
    let mut no_work_control = None;
    let parent_by_id = parent_by_id(&model, &mut no_work_control).unwrap();
    let hierarchy = HierarchyIndex::build(
        model
            .nodes
            .iter()
            .map(|node| node.id.as_str())
            .chain(model.subgraphs.iter().map(|subgraph| subgraph.id.as_str()))
            .map(|id| (id, parent_by_id.get(id).map(String::as_str))),
        model.nodes.len() + model.subgraphs.len(),
        &mut no_work_control,
    )
    .unwrap();
    let ids = [
        "leaf",
        "sibling",
        "outside",
        "group-0",
        "group-1",
        "group-2",
        "other-root",
    ];

    for left in ids {
        for right in ids {
            assert_eq!(
                hierarchy
                    .common_ancestor_id(left, right, &mut no_work_control)
                    .unwrap()
                    .map(str::to_string),
                mermaid_common_ancestor(left, right, &parent_by_id),
                "left={left} right={right}"
            );
        }
    }
}

#[test]
fn flowchart_elk_adapter_budget_gates_are_exact_and_rejections_do_not_advance() {
    let model = nested_model(8, Some("outside"));
    let config = PresentationConfig::default();
    let (expected, exact_work) = adapter_graph_and_work(&model, &config);
    let policy = |limit| {
        crate::resources::RenderResourcePolicy::unbounded_for_trusted_input()
            .with_limit(crate::ResourceLimitId::MaxLayoutWorkUnits, limit)
            .unwrap()
    };

    for limit in [exact_work, exact_work + 1] {
        let mut work_control =
            OperationLayoutWorkControl::new(Arc::new(OperationWorkMeter::new(policy(limit))));
        let actual = build_flowchart_elk_graph_with_work_control(
            &model,
            &config,
            &crate::text::DeterministicTextMeasurer::default(),
            None,
            Some(&mut work_control),
        )
        .unwrap();
        assert_eq!(work_control.adapter_work(), exact_work);
        assert_eq!(actual.nodes.len(), expected.nodes.len());
        assert_eq!(actual.edges.len(), expected.edges.len());
    }

    let mut below =
        OperationLayoutWorkControl::new(Arc::new(OperationWorkMeter::new(policy(exact_work - 1))));
    let error = build_flowchart_elk_graph_with_work_control(
        &model,
        &config,
        &crate::text::DeterministicTextMeasurer::default(),
        None,
        Some(&mut below),
    )
    .unwrap_err();
    let Error::ResourceLimitExceeded(limit) = error else {
        panic!("expected ResourceLimitExceeded");
    };
    assert_eq!(limit.max, exact_work - 1);
    let charged_before_retry = below.adapter_work();
    assert!(charged_before_retry < exact_work);
    assert!(below.charge_adapter(1).is_err());
    assert_eq!(below.adapter_work(), charged_before_retry);
}

#[test]
fn flowchart_elk_adapter_rejects_before_graph_mutation_or_label_measurement() {
    struct CountingMeasurer(std::cell::Cell<usize>);

    impl TextMeasurer for CountingMeasurer {
        fn measure(&self, _text: &str, _style: &TextStyle) -> crate::text::TextMetrics {
            self.0.set(self.0.get() + 1);
            crate::text::TextMetrics {
                width: 1.0,
                height: 1.0,
                line_count: 1,
            }
        }
    }

    let model = nested_model(1, None);
    let config = PresentationConfig::default();
    let measurer = CountingMeasurer(std::cell::Cell::new(0));
    let policy = crate::resources::RenderResourcePolicy::unbounded_for_trusted_input()
        .with_limit(crate::ResourceLimitId::MaxLayoutWorkUnits, 1)
        .unwrap();
    let mut work_control =
        OperationLayoutWorkControl::new(Arc::new(OperationWorkMeter::new(policy)));

    let error = build_flowchart_elk_graph_with_work_control(
        &model,
        &config,
        &measurer,
        None,
        Some(&mut work_control),
    )
    .unwrap_err();

    assert!(matches!(error, Error::ResourceLimitExceeded(_)));
    assert_eq!(work_control.adapter_work(), 0);
    assert_eq!(measurer.0.get(), 0);
}

#[test]
fn flowchart_elk_graph_adapter_preserves_basic_nodes_and_edges() {
    let model = model(
        vec![
            node("A", Some("Alpha"), None),
            node("B", Some("Beta"), None),
        ],
        vec![edge("L-A-B", "A", "B", Some("go"))],
    );
    let graph = build_flowchart_elk_graph(
        &model,
        &PresentationConfig::default(),
        &crate::text::DeterministicTextMeasurer::default(),
        None,
    )
    .unwrap();

    assert_eq!(graph.id, "root");
    assert_eq!(graph.direction, elk::Direction::Down);
    assert_eq!(graph.nodes.len(), 2);
    assert_eq!(graph.edges.len(), 1);
    assert!(graph.nodes.iter().all(|n| n.kind == elk::NodeKind::Leaf));
    assert!(graph.nodes.iter().all(|n| n.width > 0.0 && n.height > 0.0));
    assert_eq!(graph.edges[0].source, "A");
    assert_eq!(graph.edges[0].target, "B");
    assert!(graph.edges[0].label.is_some());
}

#[test]
fn flowchart_elk_graph_adapter_preserves_subgraph_parent_mapping() {
    let mut model = model(
        vec![
            node("A", Some("Alpha"), None),
            node("B", Some("Beta"), None),
        ],
        vec![edge("L-A-B", "A", "B", None)],
    );
    model.subgraphs.push(FlowSubgraph {
        metadata: None,
        id: "cluster".to_string(),
        title: "Cluster".to_string(),
        dir: Some("LR".to_string()),
        has_explicit_dir: true,
        label_type: Some("text".to_string()),
        classes: Vec::new(),
        styles: Vec::new(),
        nodes: vec!["A".to_string()],
    });

    let graph = build_flowchart_elk_graph(
        &model,
        &PresentationConfig::default(),
        &crate::text::DeterministicTextMeasurer::default(),
        None,
    )
    .unwrap();

    let cluster = graph.nodes.iter().find(|n| n.id == "cluster").unwrap();
    let child = graph.nodes.iter().find(|n| n.id == "A").unwrap();
    let outside = graph.nodes.iter().find(|n| n.id == "B").unwrap();

    assert_eq!(cluster.kind, elk::NodeKind::Group);
    assert_eq!(cluster.direction, Some(elk::Direction::Right));
    assert_eq!(child.parent.as_deref(), Some("cluster"));
    assert_eq!(outside.parent, None);
}

#[test]
fn flowchart_elk_parent_validation_drops_cycle_closing_assignments() {
    let mut model = model(Vec::new(), Vec::new());
    model.subgraphs = [("A", "B"), ("B", "A"), ("C", "D"), ("D", "C")]
        .into_iter()
        .map(|(parent, child)| subgraph(parent.to_string(), vec![child.to_string()]))
        .collect();

    let graph = build_flowchart_elk_graph(
        &model,
        &PresentationConfig::default(),
        &crate::text::DeterministicTextMeasurer::default(),
        None,
    )
    .expect("Mermaid 12.4.1 drops cycle-closing subgraph memberships");

    let parent_of = |id: &str| {
        graph
            .nodes
            .iter()
            .find(|node| node.id == id)
            .and_then(|node| node.parent.as_deref())
    };
    assert_eq!(parent_of("A"), Some("B"));
    assert_eq!(parent_of("B"), None);
    assert_eq!(parent_of("C"), Some("D"));
    assert_eq!(parent_of("D"), None);
}

#[test]
fn flowchart_elk_adapter_keeps_empty_subgraphs_as_groups() {
    let mut model = model(
        vec![node("a", Some("a"), None), node("b", Some("b"), None)],
        vec![edge("L-a-b", "a", "b", None)],
    );
    model.direction = Some("LR".to_string());
    model.subgraphs.push(FlowSubgraph {
        metadata: None,
        id: "A".to_string(),
        title: "A".to_string(),
        dir: None,
        has_explicit_dir: false,
        label_type: Some("text".to_string()),
        classes: Vec::new(),
        styles: Vec::new(),
        nodes: vec!["a".to_string(), "b".to_string()],
    });
    model.subgraphs.push(FlowSubgraph {
        metadata: None,
        id: "B".to_string(),
        title: "B".to_string(),
        dir: None,
        has_explicit_dir: false,
        label_type: Some("text".to_string()),
        classes: Vec::new(),
        styles: Vec::new(),
        nodes: Vec::new(),
    });

    let graph = build_flowchart_elk_graph(
        &model,
        &PresentationConfig::default(),
        &crate::text::DeterministicTextMeasurer::default(),
        None,
    )
    .unwrap();

    let empty = graph.nodes.iter().find(|node| node.id == "B").unwrap();

    assert_eq!(empty.kind, elk::NodeKind::Group);
    assert_eq!(empty.label.map(|label| label.height), Some(22.0));
}

#[test]
fn flowchart_elk_graph_adapter_matches_mermaid_get_data_node_order() {
    let mut model = model(
        vec![
            node("root-a", Some("root-a"), None),
            node("cluster", Some("cluster"), None),
            node("cluster-a", Some("cluster-a"), None),
            node("cluster-b", Some("cluster-b"), None),
            node("later-cluster", Some("later-cluster"), None),
            node("later-a", Some("later-a"), None),
            node("root-b", Some("root-b"), None),
        ],
        vec![],
    );
    model.subgraphs.push(FlowSubgraph {
        metadata: None,
        id: "cluster".to_string(),
        title: "Cluster".to_string(),
        dir: None,
        has_explicit_dir: false,
        label_type: Some("text".to_string()),
        classes: Vec::new(),
        styles: Vec::new(),
        nodes: vec!["cluster-a".to_string(), "cluster-b".to_string()],
    });
    model.subgraphs.push(FlowSubgraph {
        metadata: None,
        id: "later-cluster".to_string(),
        title: "Later Cluster".to_string(),
        dir: None,
        has_explicit_dir: false,
        label_type: Some("text".to_string()),
        classes: Vec::new(),
        styles: Vec::new(),
        nodes: vec!["later-a".to_string()],
    });

    let graph = build_flowchart_elk_graph(
        &model,
        &PresentationConfig::default(),
        &crate::text::DeterministicTextMeasurer::default(),
        None,
    )
    .unwrap();

    let ids: Vec<&str> = graph.nodes.iter().map(|node| node.id.as_str()).collect();
    assert_eq!(
        ids,
        vec![
            "later-cluster",
            "cluster",
            "root-a",
            "cluster-a",
            "cluster-b",
            "later-a",
            "root-b"
        ]
    );
}

#[test]
fn flowchart_elk_dom_order_keeps_flat_leaf_input_order() {
    let mut model = model(
        vec![
            node("A", Some("A"), None),
            node("B", Some("B"), None),
            node("C", Some("C"), None),
            node("D", Some("D"), None),
            node("E", Some("E"), None),
            node("F", Some("F"), None),
            node("G", Some("G"), None),
        ],
        vec![],
    );
    model.subgraphs.push(FlowSubgraph {
        metadata: None,
        id: "foo".to_string(),
        title: "Foo SubGraph".to_string(),
        dir: None,
        has_explicit_dir: false,
        label_type: Some("text".to_string()),
        classes: Vec::new(),
        styles: Vec::new(),
        nodes: vec!["C".to_string(), "D".to_string()],
    });
    model.subgraphs.push(FlowSubgraph {
        metadata: None,
        id: "bar".to_string(),
        title: "Bar SubGraph".to_string(),
        dir: None,
        has_explicit_dir: false,
        label_type: Some("text".to_string()),
        classes: Vec::new(),
        styles: Vec::new(),
        nodes: vec!["E".to_string(), "F".to_string()],
    });

    let graph = build_flowchart_elk_graph(
        &model,
        &PresentationConfig::default(),
        &crate::text::DeterministicTextMeasurer::default(),
        None,
    )
    .unwrap();

    let ids = mermaid_elk_paint_order(&graph);
    let actual: Vec<&str> = ids.iter().map(String::as_str).collect();
    assert_eq!(
        actual,
        vec!["bar", "foo", "A", "B", "C", "D", "E", "F", "G"]
    );
}

#[test]
fn flowchart_elk_dom_order_sorts_group_depth_without_reordering_leaves() {
    let node = |id: &str, kind: elk::NodeKind, parent: Option<&str>| elk::Node {
        id: id.to_string(),
        kind,
        width: 0.0,
        height: 0.0,
        parent: parent.map(str::to_owned),
        direction: None,
        hierarchy_handling: None,
        layer_constraint: None,
        container: Default::default(),
        label_text: None,
        port_alignment: None,
        label: None,
    };
    let graph = elk::Graph {
        nodes: vec![
            node("leaf-before", elk::NodeKind::Leaf, None),
            node("outer", elk::NodeKind::Group, None),
            node("sibling", elk::NodeKind::Group, None),
            node("inner", elk::NodeKind::Group, Some("outer")),
            node("outer-leaf", elk::NodeKind::Leaf, Some("outer")),
            node("inner-leaf", elk::NodeKind::Leaf, Some("inner")),
            node("leaf-after", elk::NodeKind::Leaf, None),
        ],
        ..Default::default()
    };

    assert_eq!(
        mermaid_elk_paint_order(&graph),
        vec![
            "outer",
            "sibling",
            "inner",
            "leaf-before",
            "outer-leaf",
            "inner-leaf",
            "leaf-after",
        ]
    );
}

#[test]
fn flowchart_elk_paint_order_keeps_collapsed_groups_in_leaf_input_order() {
    let node = |id: &str, kind: elk::NodeKind| elk::Node {
        id: id.to_string(),
        kind,
        width: 0.0,
        height: 0.0,
        parent: None,
        direction: None,
        hierarchy_handling: None,
        layer_constraint: None,
        container: Default::default(),
        label_text: None,
        port_alignment: None,
        label: None,
    };
    // Mermaid represents a collapsed subgraph as a synthetic leaf. Its hidden descendants do
    // not enter this flat ELK list, so the visible collapsed node follows ordinary leaf order.
    let graph = elk::Graph {
        nodes: vec![
            node("before", elk::NodeKind::Leaf),
            node("expanded", elk::NodeKind::Group),
            node("collapsed", elk::NodeKind::Leaf),
            node("after", elk::NodeKind::Leaf),
        ],
        ..Default::default()
    };

    assert_eq!(
        mermaid_elk_paint_order(&graph),
        vec!["expanded", "before", "collapsed", "after"]
    );
}

#[test]
fn flowchart_elk_paint_order_cycle_guard_is_bounded() {
    let node = |id: &str, parent: &str| elk::Node {
        id: id.to_string(),
        kind: elk::NodeKind::Group,
        parent: Some(parent.to_string()),
        width: 0.0,
        height: 0.0,
        direction: None,
        hierarchy_handling: None,
        layer_constraint: None,
        container: Default::default(),
        label_text: None,
        port_alignment: None,
        label: None,
    };
    let graph = elk::Graph {
        nodes: vec![
            node("first", "second"),
            elk::Node {
                id: "leaf".to_string(),
                kind: elk::NodeKind::Leaf,
                width: 0.0,
                height: 0.0,
                parent: None,
                direction: None,
                hierarchy_handling: None,
                layer_constraint: None,
                container: Default::default(),
                label_text: None,
                port_alignment: None,
                label: None,
            },
            node("second", "first"),
        ],
        ..Default::default()
    };

    assert_eq!(
        mermaid_elk_paint_order(&graph),
        vec!["first", "second", "leaf"]
    );
}

#[test]
fn flowchart_elk_graph_adapter_maps_elk_layout_options() {
    let model = model(
        vec![
            node("A", Some("Alpha"), None),
            node("B", Some("Beta"), None),
        ],
        vec![edge("L-A-B", "A", "B", None)],
    );
    let config = crate::test_support::presentation_config(json!({
        "elk": {
            "mergeEdges": true,
            "layeringStrategy": "COFFMAN_GRAHAM",
            "layeringLayerBound": 2,
            "nodePlacementStrategy": "LINEAR_SEGMENTS",
            "nodePlacementAlignment": "RIGHTDOWN",
            "forceNodeModelOrder": true,
            "considerModelOrder": "PREFER_EDGES",
            "cycleBreakingStrategy": "GREEDY_MODEL_ORDER",
            "layered": {
                "edgeRouting": {
                    "selfLoopOrdering": "SEQUENCED"
                }
            },
            "insideSelfLoops": {
                "activate": true
            }
        }
    }));

    let graph = build_flowchart_elk_graph(
        &model,
        &config,
        &crate::text::DeterministicTextMeasurer::default(),
        None,
    )
    .unwrap();

    assert_eq!(
        graph.options.layered.layering,
        elk::LayeringStrategy::CoffmanGraham
    );
    assert_eq!(graph.options.layered.layering_layer_bound, 2);
    assert!(graph.options.layered.merge_edges);
    assert!(graph.options.layered.force_node_model_order);
    assert!(graph.options.layered.consider_model_order);
    assert_eq!(
        graph.options.layered.model_order,
        elk::ModelOrderStrategy::PreferEdges
    );
    assert_eq!(
        graph.options.layered.cycle_breaking,
        elk::CycleBreakingStrategy::GreedyModelOrder
    );
    assert_eq!(
        graph.options.layered.node_placement,
        elk::NodePlacementStrategy::LinearSegments
    );
    assert_eq!(
        graph.options.layered.node_placement_alignment,
        elk::NodePlacementAlignment::RightDown
    );
    assert!(graph.options.layered.inside_self_loops_activate);
    assert!(graph.options.layered.unnecessary_bendpoints);
    assert!(graph.options.layered.merge_hierarchy_edges);
    assert_eq!(
        graph.options.layered.self_loop_distribution,
        elk::SelfLoopDistributionStrategy::North
    );
    assert_eq!(
        graph.options.layered.self_loop_ordering,
        elk::SelfLoopOrderingStrategy::Sequenced
    );
}

#[test]
fn flowchart_elk_keeps_the_source_default_nonzero_seed() {
    assert_eq!(
        elk_layout_options(&serde_json::Value::Null, ElkRootAlgorithm::Layered)
            .layered
            .random_seed,
        1
    );
}

#[test]
fn flowchart_elk_zero_seed_adapter_graph_requires_an_operation_seed() {
    use std::num::NonZeroU64;

    let model = model(
        vec![
            node("A", Some("Alpha"), None),
            node("B", Some("Beta"), None),
        ],
        vec![edge("L-A-B", "A", "B", Some("go"))],
    );
    let mut graph = build_flowchart_elk_graph(
        &model,
        &PresentationConfig::default(),
        &crate::text::DeterministicTextMeasurer::default(),
        None,
    )
    .unwrap();
    graph.options.layered.random_seed = 0;

    assert!(elk::layout(&graph).is_err());

    let operation_seed = elk::ElkOperationSeed::from_operation_seed(
        NonZeroU64::new(0x666c_6f77_6368_6172).expect("nonzero operation seed"),
    );
    let first =
        elk::layout_with_operation_seed(&graph, operation_seed).expect("seeded Flowchart layout");
    let replayed = elk::layout_with_operation_seed(&graph, operation_seed)
        .expect("replayed seeded Flowchart layout");

    assert_eq!(first, replayed);
}

#[test]
fn flowchart_elk_graph_adapter_defaults_inside_self_loop_edges_to_false() {
    let model = model(
        vec![node("A", Some("Alpha"), None)],
        vec![edge("A-A", "A", "A", None)],
    );

    let graph = build_flowchart_elk_graph(
        &model,
        &PresentationConfig::default(),
        &crate::text::DeterministicTextMeasurer::default(),
        None,
    )
    .unwrap();

    assert!(!graph.edges[0].inside_self_loops_yo);
}

#[test]
fn flowchart_elk_graph_adapter_maps_disabled_model_order() {
    let model = model(
        vec![
            node("A", Some("Alpha"), None),
            node("B", Some("Beta"), None),
        ],
        vec![edge("L-A-B", "A", "B", None)],
    );
    let config = crate::test_support::presentation_config(json!({
        "elk": {
            "considerModelOrder": "NONE",
            "cycleBreakingStrategy": "MODEL_ORDER",
            "nodePlacementStrategy": "NETWORK_SIMPLEX"
        }
    }));

    let graph = build_flowchart_elk_graph(
        &model,
        &config,
        &crate::text::DeterministicTextMeasurer::default(),
        None,
    )
    .unwrap();

    assert!(!graph.options.layered.consider_model_order);
    assert_eq!(
        graph.options.layered.model_order,
        elk::ModelOrderStrategy::None
    );
    assert_eq!(
        graph.options.layered.cycle_breaking,
        elk::CycleBreakingStrategy::ModelOrder
    );
    assert_eq!(
        graph.options.layered.node_placement,
        elk::NodePlacementStrategy::NetworkSimplex
    );
}

#[test]
fn flowchart_elk_graph_adapter_marks_cyclic_entry_node_on_top() {
    let model = model(
        vec![
            node("A", Some("Alpha"), None),
            node("B", Some("Beta"), None),
            node("C", Some("Gamma"), None),
        ],
        vec![
            edge("L-A-B", "A", "B", None),
            edge("L-B-C", "B", "C", None),
            edge("L-C-A", "C", "A", None),
        ],
    );
    let config = crate::test_support::presentation_config(json!({
        "elk": {
            "keepEntryNodeOnTop": true
        }
    }));

    let graph = build_flowchart_elk_graph(
        &model,
        &config,
        &crate::text::DeterministicTextMeasurer::default(),
        None,
    )
    .unwrap();

    let a = graph.nodes.iter().find(|node| node.id == "A").unwrap();
    let b = graph.nodes.iter().find(|node| node.id == "B").unwrap();
    assert_eq!(a.layer_constraint, Some(elk::LayerConstraint::First));
    assert_eq!(b.layer_constraint, None);
}

#[test]
fn flowchart_elk_cyclic_entry_follows_forward_edges_independently_of_node_order() {
    for declared in [["A", "B", "C"], ["C", "B", "A"]] {
        for first_edge in [0, 1] {
            for nested in [false, true] {
                for enabled in [false, true] {
                    let mut edges = vec![
                        edge("a-b", "A", "B", None),
                        edge("b-c", "B", "C", None),
                        edge("c-a", "C", "A", None),
                    ];
                    edges.rotate_left(first_edge);
                    let entry = edges[0].from.clone();
                    let mut model = model(
                        declared.iter().map(|id| node(id, Some(id), None)).collect(),
                        edges,
                    );
                    if nested {
                        model.subgraphs.push(subgraph(
                            "G".to_string(),
                            declared.iter().map(|id| (*id).to_owned()).collect(),
                        ));
                    }
                    let config = crate::test_support::presentation_config(json!({
                        "elk": { "keepEntryNodeOnTop": enabled }
                    }));
                    let graph = build_flowchart_elk_graph(
                        &model,
                        &config,
                        &crate::text::DeterministicTextMeasurer::default(),
                        None,
                    )
                    .unwrap();
                    let entries = graph
                        .nodes
                        .iter()
                        .filter(|node| node.layer_constraint == Some(elk::LayerConstraint::First))
                        .map(|node| node.id.as_str())
                        .collect::<Vec<_>>();
                    let expected = if enabled {
                        vec![entry.as_str()]
                    } else {
                        Vec::new()
                    };
                    assert_eq!(
                        entries, expected,
                        "declared={declared:?}, first_edge={first_edge}, nested={nested}, enabled={enabled}"
                    );
                }
            }
        }
    }
}

#[test]
fn flowchart_elk_cyclic_group_entry_follows_edge_declaration_order() {
    for group_first in [false, true] {
        let mut model = model(
            vec![node("A", Some("Alpha"), None)],
            vec![
                edge("group-to-a", "group", "A", None),
                edge("a-to-group", "A", "group", None),
            ],
        );
        if !group_first {
            model.edges.reverse();
        }
        model
            .subgraphs
            .push(subgraph("group".to_string(), Vec::new()));
        let config = crate::test_support::presentation_config(json!({
            "elk": { "keepEntryNodeOnTop": true }
        }));
        let graph = build_flowchart_elk_graph(
            &model,
            &config,
            &crate::text::DeterministicTextMeasurer::default(),
            None,
        )
        .unwrap();
        let entries = graph
            .nodes
            .iter()
            .filter(|node| node.layer_constraint == Some(elk::LayerConstraint::First))
            .map(|node| node.id.as_str())
            .collect::<Vec<_>>();
        assert_eq!(entries, vec![if group_first { "group" } else { "A" }]);
    }
}

#[test]
fn flowchart_elk_missing_endpoint_does_not_override_separate_children() {
    let mut model = model(
        vec![node("A", Some("Alpha"), None)],
        vec![edge("missing-target", "A", "missing", None)],
    );
    let mut group = subgraph("group".to_string(), vec!["A".to_string()]);
    group.dir = Some("LR".to_string());
    group.has_explicit_dir = true;
    model.subgraphs.push(group);

    let graph = build_flowchart_elk_graph(
        &model,
        &PresentationConfig::default(),
        &crate::text::DeterministicTextMeasurer::default(),
        None,
    )
    .unwrap();
    let group = graph.nodes.iter().find(|node| node.id == "group").unwrap();
    assert_eq!(
        group.hierarchy_handling,
        Some(elk::HierarchyHandling::SeparateChildren)
    );
}

#[test]
fn flowchart_elk_graph_adapter_measures_markdown_and_html_labels() {
    let model = model(
        vec![
            node("A", Some("**bold** label"), Some("markdown")),
            node("B", Some("<span>html</span>"), Some("html")),
        ],
        vec![edge("L-A-B", "A", "B", Some("edge"))],
    );
    let graph = build_flowchart_elk_graph(
        &model,
        &PresentationConfig::default(),
        &crate::text::DeterministicTextMeasurer::default(),
        None,
    )
    .unwrap();

    for node in &graph.nodes {
        let label = node.label.expect("node should carry measured label bounds");
        assert!(label.width > 0.0, "label width for {}", node.id);
        assert!(label.height > 0.0, "label height for {}", node.id);
        assert!(node.width >= label.width, "node width for {}", node.id);
        assert!(node.height >= label.height, "node height for {}", node.id);
    }
}

#[test]
fn flowchart_elk_layout_produces_nodes_edges_and_bounds() {
    let model = model(
        vec![
            node("A", Some("Alpha"), None),
            node("B", Some("Beta"), None),
        ],
        vec![edge("L-A-B", "A", "B", Some("go"))],
    );
    let layout = layout_flowchart_elk_typed(
        &model,
        &PresentationConfig::default(),
        &crate::text::DeterministicTextMeasurer::default(),
        None,
    )
    .unwrap();

    let a = layout.nodes.iter().find(|node| node.id == "A").unwrap();
    let b = layout.nodes.iter().find(|node| node.id == "B").unwrap();
    assert!(b.y > a.y);
    assert_eq!(layout.edges.len(), 1);
    assert!(layout.edges[0].points.len() >= 2);
    assert!(layout.edges[0].label.is_some());
    assert!(layout.bounds.is_some());
}

#[test]
fn flowchart_elk_compound_sweep_preserves_upstream_crossing_routes() {
    let source = include_str!(
        "../../../../../fixtures/flowchart/stress_flowchart_cluster_dense_children_021.mmd"
    );
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::default())
        .expect("parse")
        .expect("diagram")
        .into_presentation();
    let graph = super::build_flowchart_elk_graph(
        &parsed,
        &crate::text::DeterministicTextMeasurer::default(),
        None,
    )
    .expect("graph");
    let layout = elk::layout(&graph).expect("layout");
    // Mermaid 12's committed SVG data-points retain the source router's choice of
    // which crossing edge to split. Both edges share the same endpoint coordinates.
    for (id, expected) in [
        (
            "L_b2_c3_0",
            vec![
                (415.0, 269.0),
                (415.0, 311.0),
                (652.8, 311.0),
                (652.8, 353.0),
            ],
        ),
        (
            "L_c2_a3_0",
            vec![
                (652.8, 269.0),
                (652.8, 299.0),
                (533.9, 299.0),
                (533.9, 323.0),
                (415.0, 323.0),
                (415.0, 353.0),
            ],
        ),
    ] {
        let actual = &layout
            .edges
            .iter()
            .find(|edge| edge.id == id)
            .unwrap()
            .points;
        assert_eq!(actual.len(), expected.len(), "{id}: {actual:?}");
        for (point, (x, y)) in actual.iter().zip(expected) {
            assert!((point.x - x).abs() < 1e-9, "{id}: {point:?}");
            assert!((point.y - y).abs() < 1e-9, "{id}: {point:?}");
        }
    }
}

#[test]
#[cfg(feature = "layout-elk")]
fn flowchart_source_backed_elk_uses_exported_edge_label_position() {
    let model = model(
        vec![
            node("A", Some("Alpha"), None),
            node("B", Some("Beta"), None),
            node("C", Some("Gamma"), None),
        ],
        vec![
            edge("L-A-B", "A", "B", None),
            edge("L-B-C", "B", "C", None),
            edge("L-A-C", "A", "C", Some("choice")),
        ],
    );
    let graph = build_flowchart_elk_graph(
        &model,
        &PresentationConfig::default(),
        &crate::text::DeterministicTextMeasurer::default(),
        None,
    )
    .unwrap();
    let raw_layout = elk::layout(&graph).unwrap();
    let raw_edge = raw_layout
        .edges
        .iter()
        .find(|edge| edge.id == "L-A-C")
        .unwrap();
    let raw_label = raw_edge.labels.first().unwrap();

    let layout = layout_flowchart_elk_typed(
        &model,
        &PresentationConfig::default(),
        &crate::text::DeterministicTextMeasurer::default(),
        None,
    )
    .unwrap();

    let edge = layout.edges.iter().find(|edge| edge.id == "L-A-C").unwrap();
    let label = edge.label.as_ref().unwrap();
    assert_eq!(label.x, raw_label.x + raw_label.width / 2.0);
    assert_eq!(label.y, raw_label.y + raw_label.height / 2.0);
    assert_eq!(label.width, raw_label.width);
    assert_eq!(label.height, raw_label.height);
}

#[test]
#[cfg(feature = "layout-elk")]
fn flowchart_source_backed_elk_recursively_lays_out_directed_subgraphs() {
    let mut model = model(
        vec![
            node("A", Some("A"), None),
            node("B", Some("B"), None),
            node("i1", Some("i1"), None),
            node("f1", Some("f1"), None),
            node("i2", Some("i2"), None),
            node("f2", Some("f2"), None),
        ],
        vec![
            edge("L-i1-f1", "i1", "f1", None),
            edge("L-i2-f2", "i2", "f2", None),
            edge("L-A-TOP", "A", "TOP", None),
            edge("L-TOP-B", "TOP", "B", None),
            edge("L-B1-B2", "B1", "B2", None),
        ],
    );
    model.direction = Some("LR".to_string());
    model.subgraphs.push(FlowSubgraph {
        metadata: None,
        id: "TOP".to_string(),
        title: "TOP".to_string(),
        dir: Some("TB".to_string()),
        has_explicit_dir: true,
        label_type: Some("text".to_string()),
        classes: Vec::new(),
        styles: Vec::new(),
        nodes: vec!["B1".to_string(), "B2".to_string()],
    });
    model.subgraphs.push(FlowSubgraph {
        metadata: None,
        id: "B1".to_string(),
        title: "B1".to_string(),
        dir: Some("RL".to_string()),
        has_explicit_dir: true,
        label_type: Some("text".to_string()),
        classes: Vec::new(),
        styles: Vec::new(),
        nodes: vec!["i1".to_string(), "f1".to_string()],
    });
    model.subgraphs.push(FlowSubgraph {
        metadata: None,
        id: "B2".to_string(),
        title: "B2".to_string(),
        dir: Some("BT".to_string()),
        has_explicit_dir: true,
        label_type: Some("text".to_string()),
        classes: Vec::new(),
        styles: Vec::new(),
        nodes: vec!["i2".to_string(), "f2".to_string()],
    });

    let layout = layout_flowchart_elk_typed(
        &model,
        &PresentationConfig::default(),
        &crate::text::DeterministicTextMeasurer::default(),
        None,
    )
    .unwrap();

    assert_eq!(layout.clusters.len(), 3);
    for id in ["TOP", "B1", "B2"] {
        assert!(layout.clusters.iter().any(|cluster| cluster.id == id));
    }
    let top = layout
        .clusters
        .iter()
        .find(|cluster| cluster.id == "TOP")
        .unwrap();
    let b1 = layout
        .clusters
        .iter()
        .find(|cluster| cluster.id == "B1")
        .unwrap();
    let b2 = layout
        .clusters
        .iter()
        .find(|cluster| cluster.id == "B2")
        .unwrap();
    let i1 = layout.nodes.iter().find(|node| node.id == "i1").unwrap();
    let f1 = layout.nodes.iter().find(|node| node.id == "f1").unwrap();
    let i2 = layout.nodes.iter().find(|node| node.id == "i2").unwrap();
    let f2 = layout.nodes.iter().find(|node| node.id == "f2").unwrap();
    let a = layout.nodes.iter().find(|node| node.id == "A").unwrap();
    let b = layout.nodes.iter().find(|node| node.id == "B").unwrap();

    assert!(a.x < top.x);
    assert!(b.x > top.x);
    assert!(b2.y > b1.y);
    assert!(f1.x < i1.x);
    assert!(f2.y < i2.y);
}
