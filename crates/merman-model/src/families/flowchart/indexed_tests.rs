use super::*;
use crate::families::flowchart::FlowchartGraphView;
use serde_json::json;

fn assert_render_projection(graph: &IndexedFlowchart, model: &FlowchartModel) {
    let frozen = graph
        .clone()
        .into_render_graph(&OperationControl::new())
        .unwrap();
    assert_eq!(
        serde_json::to_vec(model).unwrap(),
        serde_json::to_vec(&frozen).unwrap()
    );
    let projected: FlowchartModel = frozen.into();
    assert_eq!(
        serde_json::to_vec(model).unwrap(),
        serde_json::to_vec(&projected).unwrap()
    );
    assert_eq!(
        serde_json::to_value(&model.label_sources).unwrap(),
        serde_json::to_value(&projected.label_sources).unwrap()
    );
    assert_eq!(
        serde_json::to_value(&model.subgraph_vertex_styles).unwrap(),
        serde_json::to_value(&projected.subgraph_vertex_styles).unwrap()
    );
}

#[test]
fn arena_captures_input_spans_and_preserves_derived_refs() {
    let input = String::from("flowchart 東京 &amp;");
    let source: Arc<str> = Arc::from(input.as_str());
    let mut arena = TextArena::new(source.clone());

    let keyword = arena.capture(&source, &source[..9]);
    let unicode = arena.capture(&input, &input[10..16]);
    let entity = arena.capture(&input, &input[17..]);
    let decoded = arena.capture(&input, "&");
    let unrelated = "uvwxyz 東京 &amp;";
    let misplaced = arena.capture(unrelated, &unrelated[7..13]);
    let empty = arena.capture(&input, "");
    arena.push(&"x".repeat(512));

    assert!(arena.transformed.starts_with("&東京"));
    assert_eq!(arena.get(keyword).as_ptr(), source.as_ptr());
    assert_eq!(arena.get(unicode).as_ptr(), source[10..].as_ptr());
    assert_eq!(arena.get(entity), "&amp;");
    assert_eq!(arena.get(decoded), "&");
    assert_eq!(arena.get(misplaced), "東京");
    assert_eq!(arena.get(empty), "");
    assert!(keyword.is_plain_ascii());
    assert!(entity.is_plain_ascii());
    assert!(!unicode.is_plain_ascii());
}

fn node(id: TextRef, first_dom_ordinal: u32) -> IndexedFlowNode {
    IndexedFlowNode {
        id,
        provenance: FlowNodeProvenance::Authored,
        pin: None,
        label: None,
        label_type: Some(FlowLabelKind::Text),
        layout_shape: None,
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
        link: IndexedFlowNodeLink::None,
        label_sources: IndexedFlowLabelSources::default(),
        first_dom_ordinal,
    }
}

fn chart() -> IndexedFlowchart {
    let mut text = TextArena::new(Arc::from("flowchart"));
    let keyword = text.capture("flowchart", "flowchart");
    IndexedFlowchart::new(text, keyword)
}

fn edge_fixture() -> IndexedFlowchart {
    let mut graph = chart();
    for (id, ordinal) in [("a_b", 0), ("c", 1), ("a", 3), ("b_c", 4)] {
        graph.nodes.push(node(graph.text.push(id), ordinal));
    }
    let dangling = graph.text.push("e");
    graph.dangling_endpoints.push(dangling);
    graph.vertex_calls = vec![NodeId(0), NodeId(1), NodeId(0), NodeId(2), NodeId(3)];
    let arrow = graph.text.push("-->");
    let invisible_arrow = graph.text.push("~~~");
    let edge_type = graph.text.push("arrow_point");
    let invisible_type = graph.text.push("arrow_open");
    let first_label_source = graph.text.push("original");
    let duplicate_svg_source = graph.text.push("literal &lt;br&gt;");
    for (ordinal, (id, from, to, first_dom_ordinal)) in [
        (IndexedFlowEdgeName::Generated(0), 0, 1, 0),
        (IndexedFlowEdgeName::Generated(0), 2, 3, 0),
        (IndexedFlowEdgeName::Generated(2), 0, 1, 2),
        (IndexedFlowEdgeName::Authored(dangling), 0, 1, 3),
        (IndexedFlowEdgeName::Generated(0), 4, 1, 4),
    ]
    .into_iter()
    .enumerate()
    {
        let invisible = ordinal == 4;
        graph.edges.push(IndexedFlowEdge {
            id,
            from: NodeId(from),
            to: NodeId(to),
            label: None,
            label_type: Some(FlowLabelKind::Text),
            label_sources: IndexedFlowLabelSources {
                render: (ordinal == 0).then_some(first_label_source),
                svg: (ordinal == 1).then_some(duplicate_svg_source),
            },
            edge_type: Some(if invisible { invisible_type } else { edge_type }),
            arrow: if invisible { invisible_arrow } else { arrow },
            start_marker: FlowEdgeMarker::None,
            end_marker: if invisible {
                FlowEdgeMarker::None
            } else {
                FlowEdgeMarker::Point
            },
            stroke_kind: FlowEdgeStroke::Normal,
            visibility: if invisible {
                FlowEdgeVisibility::Invisible
            } else {
                FlowEdgeVisibility::Visible
            },
            interpolate: None,
            classes: Vec::new(),
            style: Vec::new(),
            animate: None,
            animation: None,
            step: None,
            length: 1,
            semantic_edge_ordinal: EdgeId(ordinal as u32),
            first_dom_ordinal,
        });
    }

    graph
}

#[test]
fn generated_names_reject_oversized_arenas_before_allocation() {
    let mut graph = edge_fixture();
    // A small arena can produce over 4 GiB of expanded edge names.
    graph.nodes[0].id = graph.text.push(&"x".repeat(1 << 20));
    graph.edges = vec![graph.edges[0].clone(); 4096];
    assert!(matches!(
        graph.into_render_graph(&OperationControl::new()),
        Err(OperationLedgerError::ArithmeticOverflow {
            id: "max_model_text_bytes",
            ..
        })
    ));
}

#[test]
fn generated_names_respect_the_text_limit_and_cancellation_during_emission() {
    let policy = crate::resources::InputResourcePolicy::default()
        .with_limit(InputResourceLimitId::MaxModelTextBytes, 1)
        .unwrap();
    let control = OperationControl::new().with_input_resource_policy(policy);
    assert!(matches!(edge_fixture().into_render_graph(&control),
        Err(OperationLedgerError::ResourceLimitExceeded(error)) if error.limit == 1 && error.requested == 34));
    let graph = edge_fixture();
    let control = OperationControl::new();
    control.cancel_after_checkpoints(graph.edges.len() + 1);
    assert!(matches!(
        graph.into_render_graph(&control),
        Err(OperationLedgerError::Cancelled(_))
    ));
}

#[test]
fn projection_preserves_generated_collisions_dangling_names_and_replay() {
    let graph = edge_fixture();
    let model = graph.to_flowchart_model();
    assert_render_projection(&graph, &model);
    assert_eq!(model.nodes.len(), 4);
    assert_eq!(model.vertex_calls, ["a_b", "c", "a_b", "a", "b_c"]);
    assert_eq!(
        model.edges.iter().map(|edge| &edge.id).collect::<Vec<_>>(),
        ["L_a_b_c_0", "L_a_b_c_0", "L_a_b_c_2", "e", "L_e_c_0"],
    );
    assert!(model.edges[3].is_user_defined_id);
    assert_eq!(model.edges[4].from, "e");
    assert_eq!(model.edges[4].stroke.as_deref(), Some("invisible"));
    assert_eq!(model.label_sources.edge_source(0), Some("original"));
    assert_eq!(model.label_sources.edge_source(1), None);
    assert_eq!(
        model
            .label_sources
            .svg_text_source(FlowchartLabelSourceOwner::Edge(1)),
        Some("literal &lt;br&gt;"),
    );
    let indexed = FlowchartGraphView::from(&graph);
    let legacy = FlowchartGraphView::from(&model);
    assert_eq!(
        indexed.vertex_calls().collect::<Vec<_>>(),
        model.vertex_calls
    );
    assert_eq!(indexed.node(2).unwrap().first_dom_ordinal(), Some(3));
    assert_eq!(indexed.edge(1).unwrap().first_dom_ordinal(), Some(0));
    assert_eq!(
        indexed.edge(4).unwrap().indexed_endpoints(),
        Some((NodeId(4), NodeId(1)))
    );
    assert!(matches!(
        indexed.edge(1).unwrap().name(),
        FlowchartEdgeName::Generated {
            from: "a",
            to: "b_c",
            suffix: 0
        }
    ));
    for (indexed, legacy) in indexed.edges().zip(legacy.edges()) {
        assert_eq!(indexed.name().to_string(), legacy.name().to_string());
        assert_eq!(indexed.endpoints(), legacy.endpoints());
        assert_eq!(
            indexed.semantic_edge_ordinal(),
            legacy.semantic_edge_ordinal()
        );
        assert_eq!(indexed.render_label_source(), legacy.render_label_source());
        assert_eq!(indexed.svg_text_source(), legacy.svg_text_source());
    }
}

#[test]
fn projection_keeps_subgraph_overlays_and_nonserialized_label_facts() {
    let mut graph = chart();
    let id = graph.text.push("same");
    let group_title = graph.text.push("group");
    let render = graph.text.push("render spelling");
    let svg = graph.text.push("svg spelling");
    let group_css = graph.text.push("group-css");
    let vertex_css = graph.text.push("vertex-css");
    let style = graph.text.push("stroke:blue");
    let target = graph.text.push("_blank");
    let dir = graph.text.push("LR");
    let omitted = graph.text.push("not-a-vertex");
    let metadata = json!({"algorithm": "elk"});
    let mut anchor = node(id, u32::MAX);
    anchor.label = Some(group_title);
    anchor.label_sources = IndexedFlowLabelSources {
        render: Some(render),
        svg: Some(svg),
    };
    anchor.link = IndexedFlowNodeLink::TargetOnly {
        target,
        have_callback: true,
    };
    graph.nodes.push(anchor);
    for ordinal in [SubgraphId(0), SubgraphId(1)] {
        graph.subgraphs.push(IndexedFlowSubgraph {
            declaration_ordinal: ordinal,
            id,
            title: group_title,
            dir: Some(dir),
            has_explicit_dir: true,
            label_type: Some(FlowLabelKind::String),
            label_sources: IndexedFlowLabelSources {
                render: (ordinal == SubgraphId(0)).then_some(render),
                svg: (ordinal == SubgraphId(1)).then_some(svg),
            },
            classes: vec![group_css],
            styles: Vec::new(),
            nodes: vec![id, omitted],
            metadata: Some(metadata.clone()),
        });
    }
    graph.subgraph_vertex_styles.push((
        SubgraphId(1),
        IndexedFlowSubgraphVertexStyle {
            classes: vec![vertex_css],
            styles: vec![style],
        },
    ));
    graph
        .dropped_subgraph_members
        .push(IndexedFlowDroppedSubgraphMember {
            node: omitted,
            kept_by: id,
            dropped_from: group_title,
        });
    graph.subgraph_declaration_owners = vec![SubgraphId(0), SubgraphId(1), SubgraphId(1)];
    graph.class_defs.push((vertex_css, vec![style]));
    graph.edge_defaults = Some(IndexedFlowEdgeDefaults {
        interpolate: None,
        style: vec![style],
    });
    graph.tooltips.push((id, render));

    let model = graph.to_flowchart_model();
    assert_render_projection(&graph, &model);
    assert_eq!(model.nodes[0].link, None);
    assert_eq!(model.nodes[0].link_target.as_deref(), Some("_blank"));
    assert!(model.nodes[0].have_callback);
    assert_eq!(model.subgraphs[1].nodes, ["same", "not-a-vertex"]);
    assert_eq!(model.subgraphs[1].metadata.as_ref(), Some(&metadata));
    assert!(model.subgraphs[1].has_explicit_dir);
    assert_eq!(model.dropped_subgraph_members[0].node, "not-a-vertex");
    assert_eq!(
        model.effective_subgraph_css(0, &model.subgraphs[0]).0,
        ["group-css"]
    );
    assert_eq!(
        model.effective_subgraph_css(1, &model.subgraphs[1]).0,
        ["vertex-css"]
    );

    let indexed = FlowchartGraphView::from(&graph);
    assert_eq!(indexed.node(0).unwrap().first_dom_ordinal(), None);
    assert_eq!(
        indexed.subgraph_declaration_owners().unwrap(),
        [SubgraphId(0), SubgraphId(1), SubgraphId(1)]
    );
    for view in [indexed, FlowchartGraphView::from(&model)] {
        let node = view.node(0).unwrap();
        assert_eq!(node.label_for_render(), Some("render spelling"));
        assert_eq!(node.svg_text_source(), Some("svg spelling"));
        assert_eq!(node.link(), (None, Some("_blank"), true));
        assert_eq!(
            view.subgraph(0).unwrap().title_for_render(),
            "render spelling"
        );
        assert_eq!(view.subgraph(0).unwrap().svg_text_source(), None);
        assert_eq!(view.subgraph(1).unwrap().title_for_render(), "group");
        assert_eq!(
            view.subgraph(1).unwrap().svg_text_source(),
            Some("svg spelling")
        );
        let (ordinal, id, classes, styles) = view.subgraph_vertex_styles().next().unwrap();
        assert_eq!((ordinal, id), (1, "same"));
        assert_eq!(classes.iter().collect::<Vec<_>>(), ["vertex-css"]);
        assert_eq!(styles.iter().collect::<Vec<_>>(), ["stroke:blue"]);
        assert_eq!(view.class_defs().next().unwrap().0, "vertex-css");
        assert_eq!(view.edge_defaults().unwrap().1.get(0), Some("stroke:blue"));
        assert_eq!(view.tooltips().next(), Some(("same", "render spelling")));
        assert_eq!(
            view.dropped_subgraph_members().next(),
            Some(("not-a-vertex", "same", "group"))
        );
    }
}
