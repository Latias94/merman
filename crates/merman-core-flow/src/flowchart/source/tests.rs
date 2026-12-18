use super::*;
use crate::flowchart::{FlowchartLexer, parse_flowchart};
use merman_core_preprocess::grid_coordinate::{GridCoordinateField, GridCoordinateValue};
use merman_model::OperationCancelled;
use serde_json::json;

pub(super) fn parse_ast(source: &str) -> FlowchartAst {
    let control = OperationControl::new();
    let lexer = FlowchartLexer::new(source).with_control(&control);
    parse_flowchart(lexer, &control, 500, source.len())
        .expect("a private parse control cannot be cancelled")
        .expect("valid Flowchart test source")
}

#[test]
fn flowchart_style_directives_share_css_declaration_boundaries() {
    let model = parse_ast(
        r#"flowchart TD
A-->B
style A font-family: "Times, New Roman", fill: var(--ink, rgb(1, 2, 3)), stroke-dasharray:5\,3
classDef body font-family: 'Reader\'s, Large; Serif', fill: rgb(1, 2, 3), stroke-dasharray:5\,3
linkStyle 0 font-family: "Times, New Roman", font-variant:O'Reilly, stroke: rgb(4, 5, 6),,stroke-dasharray:5\,3, fill:blue
linkStyle default font-family: "Missing quote, stroke: rgb(1, 2, 3), stroke-width:2px
B[Following statement]
"#,
    )
    .into_model(
        "flowchart-v2",
        &MermaidConfig::empty_object(),
        None,
        None,
        &OperationControl::new(),
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        model.nodes[0].styles,
        [
            "font-family: \"Times, New Roman\"",
            "fill: var(--ink, rgb(1, 2, 3))",
            "stroke-dasharray:5,3",
        ]
    );
    assert_eq!(
        model.class_defs["body"],
        [
            "font-family: 'Reader\\'s, Large; Serif'",
            "fill: rgb(1, 2, 3)",
            "stroke-dasharray:5,3",
        ]
    );
    assert_eq!(
        model.edges[0].style,
        [
            "font-family: \"Times, New Roman\"",
            " font-variant:O'Reilly",
            " stroke: rgb(4, 5, 6)",
            "stroke-dasharray:5,3",
            " fill:blue",
            "fill:none",
        ]
    );
    assert_eq!(
        model.edge_defaults.unwrap().style,
        [
            "font-family: \"Missing quote",
            " stroke: rgb(1, 2, 3)",
            " stroke-width:2px",
        ]
    );
    assert_eq!(model.nodes[1].label.as_deref(), Some("Following statement"));
}

#[test]
fn flowchart_link_style_preserves_css_escaped_line_endings() {
    for line_ending in ["\n", "\r\n"] {
        let declaration = format!("d:path(\"M0,\\{line_ending}0H30\")");
        let source = format!(
            "flowchart TD\nA-->B\nlinkStyle 0 {declaration}, stroke:red; B[After semicolon]\n"
        );
        let model = parse_ast(&source)
            .into_model(
                "flowchart-v2",
                &MermaidConfig::empty_object(),
                None,
                None,
                &OperationControl::new(),
            )
            .unwrap()
            .unwrap();
        assert_eq!(
            model.edges[0].style,
            [declaration.as_str(), " stroke:red", "fill:none"]
        );
        assert_eq!(model.nodes.len(), 2);
        assert_eq!(model.nodes[1].label.as_deref(), Some("After semicolon"));
    }
}

#[test]
fn flowchart_link_style_stops_at_an_unescaped_line_ending() {
    for declaration in [r#"font-family:"Unclosed"#, r#"font-family:"Unclosed\\"#] {
        let source =
            format!("flowchart TD\nA-->B\nlinkStyle 0 {declaration}\nB[\"After newline\"]\n");
        let model = parse_ast(&source)
            .into_model(
                "flowchart-v2",
                &MermaidConfig::empty_object(),
                None,
                None,
                &OperationControl::new(),
            )
            .unwrap()
            .unwrap();
        assert_eq!(model.edges[0].style, [declaration, "fill:none"]);
        assert_eq!(model.nodes.len(), 2);
        assert_eq!(model.nodes[1].label.as_deref(), Some("After newline"));
    }
}

#[cfg(feature = "presentation")]
#[test]
fn grid_presentation_freezes_vertex_and_group_owners() {
    use merman_model::grid::{
        GridHorizontalAlign, GridInlinePlacements, GridPlacementOwner, GridVerticalAlign,
    };

    let source = concat!(
        "flowchart LR\n",
        "G@{ row: -9007199254740991, horizontalAlign: left }\n",
        "G@{ column: 0, verticalAlign: bottom }\n",
        "subgraph G\n  Child\nend\n",
        "G@{ row: 5, horizontalAlign: center, verticalAlign: top }\n",
        "G@{ horizontalAlign: Left }\n",
        "subgraph H\n  Hidden\nend\n",
        "H@{ view: collapsed, row: 9, horizontalAlign: right }\n",
        "Only@{ horizontalAlign: center, verticalAlign: bottom }\n",
    );
    let config = MermaidConfig::from_value(json!({"layout": "grid"}));
    let control = OperationControl::new();
    let build = |source| {
        parse_ast(source)
            .into_model_with_render_context_and_grid_coordinates(
                "flowchart-v2",
                &config,
                None,
                None,
                &control,
            )
            .unwrap()
            .unwrap()
    };
    let (mut model, mut context, replay) = build(source);
    let prior_bytes = context.retained_bytes_for_model(&model);
    let placements = replay
        .validate_placements_controlled(&control)
        .unwrap()
        .unwrap();
    let placement_bytes = placements.retained_bytes();
    context.set_grid_placements(placements);
    assert_eq!(
        context.retained_bytes_for_model(&model),
        prior_bytes + placement_bytes
    );
    assert_eq!(
        context.validate_for_model_controlled(&model, &control),
        Ok(Ok(()))
    );
    let [vertex, alignment_only, group] = context.grid_placements().entries() else {
        panic!("expected two vertices and the expanded group");
    };
    assert_eq!(vertex.owner, GridPlacementOwner::Vertex(0));
    assert_eq!(vertex.id, "G");
    let fields = vertex.placement;
    assert_eq!(fields.row.unwrap().get(), -9_007_199_254_740_991);
    assert_eq!(fields.column.unwrap().get(), 0);
    assert_eq!(fields.horizontal_align, Some(GridHorizontalAlign::Left));
    assert_eq!(fields.vertical_align, Some(GridVerticalAlign::Bottom));

    assert_eq!(alignment_only.id, "Only");
    assert_eq!(alignment_only.placement.row, None);
    assert_eq!(
        alignment_only.placement.horizontal_align,
        Some(GridHorizontalAlign::Center)
    );
    assert_eq!(
        alignment_only.placement.vertical_align,
        Some(GridVerticalAlign::Bottom)
    );

    assert_eq!(
        (group.owner, group.id.as_str()),
        (GridPlacementOwner::Subgraph(0), "G")
    );
    assert_eq!(group.placement.row.unwrap().get(), 5);
    assert_eq!(group.placement.horizontal_align, None);
    assert_eq!(group.placement.vertical_align, Some(GridVerticalAlign::Top));
    model.subgraphs[0].metadata.as_mut().unwrap()["row"] = json!(1234);
    assert_eq!(group.placement.row.unwrap().get(), 5);
    let mut mismatched = context.clone();
    let mut entries = context.grid_placements().entries().to_vec();
    entries[0].owner = GridPlacementOwner::Connector(0);
    mismatched.set_grid_placements(GridInlinePlacements::from_entries(entries));
    assert_eq!(
        mismatched.validate_for_model_controlled(&model, &control),
        Ok(Err("grid placement owner does not match its model slot"))
    );

    let invalid = source.replace("row: 9", "row: null");
    let (_, _, replay) = build(&invalid);
    let (error, _) = replay
        .validate_placements_controlled(&control)
        .unwrap()
        .unwrap_err();
    assert_eq!(error.placement_id, "H");
}

#[test]
fn inline_grid_uses_db_order_and_the_last_writer_of_each_field() {
    for (header, diagram_type) in [("flowchart", "flowchart-v2"), ("swimlane-beta", "swimlane")] {
        let input = format!(
            "{header} TD\nZ\nA@{{ row: 0.5 }}\nZ@{{ column: null, row: 7 }}\nZ@{{ row: 0.5 }}\n"
        );
        let config = MermaidConfig::from_value(json!({"layout": "grid"}));
        let control = OperationControl::new();
        #[cfg(feature = "presentation")]
        let (_, _, grid) = parse_ast(&input)
            .into_model_with_render_context_and_grid_coordinates(
                diagram_type,
                &config,
                None,
                None,
                &control,
            )
            .unwrap()
            .unwrap();
        #[cfg(not(feature = "presentation"))]
        let (_, grid) = parse_ast(&input)
            .into_model_with_grid_coordinates(diagram_type, &config, None, None, &control)
            .unwrap()
            .unwrap();
        let fields: Vec<_> = grid.iter().collect();
        assert_eq!(fields.len(), 3);
        let row = fields[0];
        assert_eq!(
            (row.id, row.field, row.value),
            (
                "Z",
                GridCoordinateField::Row,
                GridCoordinateValue::Number(0.5)
            )
        );
        assert_eq!(row.span.start, input.rfind("@{ row: 0.5 }").unwrap());
        let column = fields[1];
        assert_eq!(
            (column.id, column.field, column.value),
            ("Z", GridCoordinateField::Column, GridCoordinateValue::Null)
        );
        assert_eq!(
            &input[column.span.start..column.span.end],
            "@{ column: null, row: 7 }"
        );
        assert_eq!(fields[2].id, "A");

        let (error, span) = grid.validate_controlled(&control).unwrap().unwrap_err();
        assert_eq!(span, row.span);
        assert_eq!(
            error.to_string(),
            "GRID_INVALID_COORDINATE: Invalid row for placement \"Z\": expected a safe integer; received 0.5 (number)."
        );
        control.cancel_after_checkpoints(0);
        assert!(matches!(
            grid.validate_controlled(&control),
            Err(OperationCancelled { .. })
        ));
    }
}

#[test]
fn inline_grid_follows_vertex_edge_and_completed_subgraph_dispatch() {
    let input = concat!(
        "flowchart TD\n",
        "G@{ row: null } & G@{ row: -1 }\n",
        "subgraph G\n  A\nend\n",
        "A G@--> B\n",
        "B onlyEdge@--> C\n",
        "onlyEdge@{ row: false }\n",
        "G@{ column: true }\n",
    );
    let control = OperationControl::new();
    let config = MermaidConfig::from_value(json!({"layout": "grid"}));
    let (model, grid) = parse_ast(input)
        .into_model_with_grid_coordinates("flowchart-v2", &config, None, None, &control)
        .unwrap()
        .unwrap();
    assert_eq!(model.edges[0].id, "G");
    let fields: Vec<_> = grid.iter().collect();
    assert_eq!(fields.len(), 2);
    let vertex = fields[0];
    assert_eq!(
        (vertex.id, vertex.field, vertex.value),
        (
            "G",
            GridCoordinateField::Row,
            GridCoordinateValue::Number(-1.0)
        )
    );
    assert_eq!(&input[vertex.span.start..vertex.span.end], "@{ row: -1 }");
    let (error, span) = grid.validate_controlled(&control).unwrap().unwrap_err();
    assert_eq!(
        (error.placement_id, error.field, error.received),
        (
            "G",
            GridCoordinateField::Column,
            GridCoordinateValue::Boolean(true)
        )
    );
    assert_eq!(&input[span.start..span.end], "@{ column: true }");
}

#[test]
fn inline_grid_waits_for_replay_and_leaves_other_layout_metadata_uninterpreted() {
    let control = OperationControl::new();
    let grid = MermaidConfig::from_value(json!({"layout": "grid"}));
    let result = parse_ast("flowchart TD\nA@{ row: 0.5 }\nB@{ shape: Bad }\n")
        .into_model_with_grid_coordinates("flowchart-v2", &grid, None, None, &control)
        .unwrap();
    assert_eq!(
        result.unwrap_err(),
        "No such shape: Bad. Shape names should be lowercase."
    );

    let dagre = MermaidConfig::from_value(json!({"layout": "dagre"}));
    let (_, grid) = parse_ast("flowchart TD\nA@{ row: 0.5 }\n")
        .into_model_with_grid_coordinates("flowchart-v2", &dagre, None, None, &control)
        .unwrap()
        .unwrap();
    assert_eq!(grid.iter().count(), 0);
}

#[test]
fn inline_grid_nonfinite_preserves_type_and_the_last_token_after_shape_cache_reuse() {
    let config = MermaidConfig::from_value(json!({"layout": "grid"}));
    let control = OperationControl::new();
    for (metadata, received) in [
        ("row: .nan", "NaN (number)."),
        ("row: '.nan'", "\".nan\" (string)."),
        ("row: !!float '.NaN'", "NaN (number)."),
        ("row: !!str .nan", "\".nan\" (string)."),
        ("row: +.Inf", "Infinity (number)."),
        ("row: -1e999", "\"-1e999\" (string)."),
        ("note: &v .nan, row: *v", "NaN (number)."),
        ("note: &v '.nan', row: *v", "\".nan\" (string)."),
    ] {
        let token = format!("@{{ {metadata} }}");
        let source = format!("flowchart LR\nA[\"服务\"]\nA{token}\nA@{{ row: 3 }}\nA{token}\n");
        let (_, grid) = parse_ast(&source)
            .into_model_with_grid_coordinates("flowchart-v2", &config, None, None, &control)
            .unwrap()
            .unwrap();
        let (error, span) = grid
            .validate_placements_controlled(&control)
            .unwrap()
            .unwrap_err();
        assert_eq!(error.field, GridCoordinateField::Row);
        assert!(error.to_string().ends_with(received), "{error}");
        assert_eq!(span.start, source.rfind(&token).unwrap());
        assert_eq!(&source[span.start..span.end], token);
    }
}

#[test]
fn inline_grid_nonfinite_is_validated_after_duplicate_keys_and_db_replay() {
    let config = MermaidConfig::from_value(json!({"layout": "grid"}));
    let control = OperationControl::new();
    let parse = |source| {
        parse_ast(source)
            .into_model_with_grid_coordinates("swimlane", &config, None, None, &control)
            .unwrap()
    };
    let duplicate = parse("swimlane-beta LR\nA@{ row: .nan, 'row': 0 }\n").unwrap_err();
    assert!(duplicate.contains("duplicated mapping key"), "{duplicate}");
    let shape = parse("swimlane-beta LR\nA@{ row: .nan }\nB@{ shape: Bad }\n").unwrap_err();
    assert_eq!(
        shape,
        "No such shape: Bad. Shape names should be lowercase."
    );

    let (_, grid) = parse(concat!(
        "swimlane-beta LR\nA@{ row: .nan }\nA@{ row: 0 }\n",
        "A link@--> B\nlink@{ column: -.inf }\n",
    ))
    .unwrap();
    grid.validate_controlled(&control).unwrap().unwrap();
    let fields: Vec<_> = grid.iter().collect();
    let [row] = fields.as_slice() else {
        panic!("expected only the vertex row")
    };
    assert_eq!(row.id, "A");
    assert_eq!(row.field, GridCoordinateField::Row);
    assert_eq!(row.value, GridCoordinateValue::Number(0.0));
}

#[test]
fn semantic_flowchart_source_does_not_collect_render_only_sidecars() {
    let config = MermaidConfig::empty_object();
    let control = OperationControl::new();
    let ast =
        parse_ast("flowchart TD\nsubgraph G\nA[\"&nbsp;label&nbsp;\"]\nend\nG@{ view: collapsed }");
    let source = build_flowchart_source(&ast, None, None, &config, false, &control)
        .expect("a private parse control cannot be cancelled")
        .expect("semantic source");

    #[cfg(feature = "presentation")]
    {
        assert!(source.collapsed_subgraphs.is_none());
    }
    let model = source
        .into_model_parts_controlled("flowchart-v2", &config, false, &control)
        .expect("a private parse control cannot be cancelled")
        .expect("semantic projection")
        .model;
    assert_eq!(model.subgraphs[0].id, "G");
    assert!(model.contains_subgraph_vertex("G"));
}

#[test]
fn inline_class_before_shape_data_reduces_as_styled_vertex_with_shape() {
    // Upstream reduces `styledVertex: vertex ::: idString` before `withShape: node shapeData`.
    let ast = parse_ast(concat!(
        "flowchart TD\n",
        "classDef white fill:#fff\n",
        "I:::white@{ shape: fr-rect, label: \"Bare\" }\n",
        "J[Text]:::white@{ shape: fr-rect }\n",
        "K:::white@{ shape: fr-rect } --> L\n",
    ));
    let source = build_flowchart_source(
        &ast,
        None,
        None,
        &MermaidConfig::empty_object(),
        false,
        &OperationControl::new(),
    )
    .expect("a private parse control cannot be cancelled")
    .expect("class before shapeData should parse");

    for (id, label) in [("I", Some("Bare")), ("J", Some("Text")), ("K", None)] {
        let node = source
            .nodes
            .iter()
            .find(|node| node.id == id)
            .expect("authored node");
        assert_eq!(node.classes, ["white"], "{id} classes");
        assert_eq!(node.shape.as_deref(), Some("fr-rect"), "{id} shape");
        assert_eq!(node.label.as_deref(), label, "{id} label");
    }
}

#[test]
fn inline_class_after_shape_data_is_rejected() {
    // Upstream has no rule where STYLE_SEPARATOR follows shapeData.
    for statement in [
        "A@{ shape: rect }:::c",
        "A@{ shape: rect }:::c --> B",
        "A[Text]@{ shape: rect }:::c",
        "A --> B@{ shape: rect }:::c",
        "A:::c@{ shape: rect }:::d",
    ] {
        let source = format!("flowchart TD\n{statement}\n");
        let control = OperationControl::new();
        let lexer = FlowchartLexer::new(&source).with_control(&control);
        let result = parse_flowchart(lexer, &control, 500, source.len())
            .expect("a private parse control cannot be cancelled");
        assert!(result.is_err(), "{statement} should not parse");
    }
}

#[test]
fn same_id_shape_data_routes_to_subgraph_metadata_without_mutating_node() {
    let ast = parse_ast(concat!(
        "flowchart TD\n",
        "subgraph G\n",
        "  A\n",
        "end\n",
        "G --> A\n",
        "G@{ shape: stadium, label: \"Authored G\" }\n",
    ));
    let source = build_flowchart_source(
        &ast,
        None,
        None,
        &MermaidConfig::empty_object(),
        false,
        &OperationControl::new(),
    )
    .expect("a private parse control cannot be cancelled")
    .expect("same-id shapeData should parse");

    let subgraph = source
        .subgraphs
        .iter()
        .find(|subgraph| subgraph.id == "G")
        .expect("subgraph metadata target");
    assert_eq!(
        subgraph.metadata.as_ref().unwrap()["shape"],
        json!("stadium")
    );
    assert_eq!(
        subgraph.metadata.as_ref().unwrap()["label"],
        json!("Authored G")
    );

    let node = source
        .nodes
        .iter()
        .find(|node| node.id == "G")
        .expect("authored G node");
    assert_eq!(node.provenance, FlowNodeProvenance::Authored);
    assert_eq!(node.shape, None);
    assert_eq!(node.label, None);
}

#[test]
fn flowchart_source_strips_prototype_keys_from_subgraph_metadata() {
    let ast = parse_ast(concat!(
        "flowchart TD\n",
        "subgraph __group\n",
        "  A\n",
        "end\n",
        "__group@{\n",
        "  algorithm: elk.box\n",
        "  __proto__: ignored\n",
        "  details:\n",
        "    - constructor: ignored\n",
        "      prototype: ignored\n",
        "      note: kept\n",
        "}\n",
    ));
    let source = build_flowchart_source(
        &ast,
        None,
        None,
        &MermaidConfig::empty_object(),
        false,
        &OperationControl::new(),
    )
    .expect("a private parse control cannot be cancelled")
    .expect("subgraph metadata should parse");

    let group = &source.subgraphs[0];
    assert_eq!(group.id, "__group");
    assert_eq!(
        group.metadata.as_ref(),
        Some(&json!({"algorithm": "elk.box", "details": [{"note": "kept"}]}))
    );
}

#[test]
fn shape_data_free_collection_replays_statement_and_chain_checkpoints() {
    use merman_model::{CancelReason, OperationPhase};

    let targets = (0..127)
        .map(|index| format!("n{index}"))
        .collect::<Vec<_>>()
        .join(" & ");
    let grouped = format!(
        "swimlane-beta LR\nsubgraph lane\n{}A[\"literal @{{data}}\"] e@--> B --> {targets}\nB & C\nend\n",
        "P\n".repeat(125),
    );
    let cancelled = OperationCancelled {
        phase: OperationPhase::Semantic,
        reason: CancelReason::Requested,
    };
    // The grouped case has 129 walk events and chains of 129 and 2 nodes.
    let cases = [("flowchart TB\n", false, 1), (grouped.as_str(), true, 6)];
    for (source, use_grid, checkpoints) in cases {
        let ast = parse_ast(source);
        assert_eq!(ast.shape_data_free_checkpoint_count(), Some(checkpoints));
        for budget in 0..=checkpoints {
            let control = OperationControl::new().for_phase(OperationPhase::Semantic);
            control.cancel_after_checkpoints(budget);
            let result = prepare_flowchart_shape_data(&ast, use_grid, false, &control)
                .map(|documents| documents.len());
            let expected = if budget < checkpoints {
                Err(cancelled)
            } else {
                Ok(0)
            };
            assert_eq!(result, expected, "checkpoint budget {budget}");
            assert_eq!(control.checkpoint(), Err(cancelled));
        }
    }
}

#[test]
fn single_large_chain_observes_cancellation_in_post_parse_projections() {
    let nodes = (0..256)
        .map(|index| format!("n{index}"))
        .collect::<Vec<_>>()
        .join(" & ");
    let source = format!("flowchart TD\n{nodes}\n");
    let ast = parse_ast(&source);
    assert!(matches!(
        ast.walk().next(),
        Some(StatementEvent::Enter(Stmt::Chain { node_groups, .. }))
            if ast.node_groups(node_groups.clone()).map(<[_]>::len).sum::<usize>() == 256
    ));

    let shape_data_control = OperationControl::new();
    shape_data_control.cancel_after_checkpoints(2);
    assert!(matches!(
        prepare_flowchart_shape_data(&ast, false, false, &shape_data_control),
        Err(OperationCancelled { .. })
    ));

    let config = MermaidConfig::empty_object();
    let semantic_source =
        build_flowchart_source(&ast, None, None, &config, false, &OperationControl::new())
            .expect("a private parse control cannot be cancelled")
            .expect("large node group should build");
    let render_control = OperationControl::new();
    render_control.cancel_after_checkpoints(2);
    assert!(matches!(
        semantic_source.into_model_parts_controlled(
            "flowchart-v2",
            &config,
            false,
            &render_control
        ),
        Err(OperationCancelled { .. })
    ));
}

#[test]
fn single_large_subgraph_chain_observes_cancellation_in_membership_projection() {
    let nodes = (0..256)
        .map(|index| format!("n{index}"))
        .collect::<Vec<_>>()
        .join(" & ");
    let source = format!("flowchart TD\nsubgraph group\n{nodes}\nend\n");
    let ast = parse_ast(&source);
    let mut builder = SubgraphBuilder::new(false, ast.direction.clone());
    let control = OperationControl::new();
    control.cancel_after_checkpoints(2);

    assert!(matches!(
        builder.visit_statements(&ast, &control),
        Err(OperationCancelled { .. })
    ));
}

#[test]
fn flowchart_subgraphs_exist_matches_mermaid_flowdb_spec() {
    let subgraphs = vec![
        FlowSubGraph {
            id: "sg0".to_string(),
            nodes: vec![
                "a".to_string(),
                "b".to_string(),
                "c".to_string(),
                "e".to_string(),
            ],
            title: "".to_string(),
            classes: Vec::new(),
            styles: Vec::new(),
            dir: None,
            has_explicit_dir: false,
            label_type: "text".to_string(),
            metadata: None,
        },
        FlowSubGraph {
            id: "sg1".to_string(),
            nodes: vec!["f".to_string(), "g".to_string(), "h".to_string()],
            title: "".to_string(),
            classes: Vec::new(),
            styles: Vec::new(),
            dir: None,
            has_explicit_dir: false,
            label_type: "text".to_string(),
            metadata: None,
        },
        FlowSubGraph {
            id: "sg2".to_string(),
            nodes: vec!["i".to_string(), "j".to_string()],
            title: "".to_string(),
            classes: Vec::new(),
            styles: Vec::new(),
            dir: None,
            has_explicit_dir: false,
            label_type: "text".to_string(),
            metadata: None,
        },
        FlowSubGraph {
            id: "sg3".to_string(),
            nodes: vec!["k".to_string()],
            title: "".to_string(),
            classes: Vec::new(),
            styles: Vec::new(),
            dir: None,
            has_explicit_dir: false,
            label_type: "text".to_string(),
            metadata: None,
        },
    ];

    assert!(subgraph::subgraphs_exist(&subgraphs, "a"));
    assert!(subgraph::subgraphs_exist(&subgraphs, "h"));
    assert!(subgraph::subgraphs_exist(&subgraphs, "j"));
    assert!(subgraph::subgraphs_exist(&subgraphs, "k"));

    assert!(!subgraph::subgraphs_exist(&subgraphs, "a2"));
    assert!(!subgraph::subgraphs_exist(&subgraphs, "l"));
}

fn styles() -> FlowchartSubgraphStyles {
    let mut styles = FlowchartSubgraphStyles::default();
    styles.insert(
        "z".to_owned(),
        7,
        FlowSubgraphVertexStyle {
            classes: vec!["paint".to_owned(), "typography".to_owned()],
            styles: vec!["fill:red".to_owned(), "stroke:blue".to_owned()],
        },
    );
    styles.insert("a".to_owned(), 0, FlowSubgraphVertexStyle::default());
    styles
}

#[test]
fn subgraph_styles_remain_excluded_from_the_existing_typed_wire_and_complexity() {
    let mut model: FlowchartModel = serde_json::from_str(r#"{"nodes":[],"edges":[]}"#).unwrap();
    let wire = serde_json::to_string(&model).unwrap();
    let complexity = merman_model::resources::ModelComplexity::from_serializable(&model);
    model.subgraph_vertex_styles = styles();
    assert_eq!(serde_json::to_string(&model).unwrap(), wire);
    assert_eq!(
        merman_model::resources::ModelComplexity::from_serializable(&model),
        complexity
    );
}

#[test]
fn flowchart_mermaid_12_4_parser_parity_rejects_invalid_and_preserves_valid() {
    let parse_ok = |source: &str| -> bool {
        let control = OperationControl::new();
        let lexer = FlowchartLexer::new(source).with_control(&control);
        let Ok(Ok(ast)) = parse_flowchart(lexer, &control, 500, source.len()) else {
            return false;
        };
        ast.into_model(
            "flowchart-v2",
            &MermaidConfig::empty_object(),
            None,
            None,
            &control,
        )
        .unwrap()
        .is_ok()
    };

    for invalid in [
        "flowchart TD\nA((-x))\n",
        "flowchart LR\nA[ ~~~x]\n",
        "flowchart LR\nA(- ~~~x-)\n",
        "flowchart LR\nA[/ ~~~x/]\n",
        "flowchart LR\nA -->| ~~~x| B\n",
        "flowchart LR\nA(-x~~~y-)\n",
        "flowchart TD\nsubgraph click me;\nend\n",
        "flowchart LR\nA[] --> B[Done]\n",
        "flowchart LR\nA() --> B\n",
        "flowchart LR\nA{} --> B\n",
        "flowchart LR\nA[[]] --> B\n",
        "flowchart LR\nA -->|| B\n",
        "flowchart LR\nA [Start] --> B[Done]\n",
        "flowchart LR\nA --> B (Done)\n",
        "flowchart TD\nA[Dial] --> call\ncall --> B[Hang up]\n",
        "flowchart LR\nsubgraph\n  A --> B\nend\n",
        "flowchart LR\nsubgraph [Only Title]\n  A --> B\nend\n",
        "flowchart TD\nsubgraph cluster1[Group A\n  A --> B\nend\n",
        "swimlane-beta LR\nsubgraph sales [Sales team\n  lead[Qualify]\nend\n",
        "flowchart LR\nsubgraph Build, test\n  A --> B\nend\n",
        "flowchart LR\nsubgraph Client,\n  UI[Web app]\nend\n",
        "flowchart LR\nsubgraph One (two)\n  A --> B\nend\n",
        "flowchart LR\nsubgraph accDescr {}\n  A\nend\n",
        "flowchart LR\nsubgraph Phone call\n  A\nend\n",
        "flowchart LR\nsubgraph 123call\n  A\nend\n",
        "flowchart LR\nA --> B\nclassDef hot\n",
        "flowchart LR\nA --> B\nstyle A\n",
        "flowchart LR\nA --> B\nstyle A fill:#f96,stroke:#333,\n",
        "flowchart LR\nA --> B\nstyle A fill:default\n",
        "flowchart LR\nA --> B\nstyle A fill:x)\n",
        "flowchart LR\nA --> B\nstyle A fill:rgb(1,2\n",
        "flowchart LR\nA --> B\nclassDef hot fill:end\n",
        "flowchart LR\nA --> B\nlinkStyle default\n",
        "flowchart LR\nA --> B\nlinkStyle 00 stroke:red\n",
        "flowchart LR\nA --> B\nlinkStyle +0 stroke:red\n",
        "flowchart LR\nA --> B\nlinkStyle 0 interpolate default\n",
        "flowchart LR\nA --> B\nlinkStyle 0 stroke:ﬂ°f00¶ß\n",
        "flowchart LR\nA --> B\nclass A hot ;\n",
        "flowchart LR\nA --> B\nclass A hot \"x\n",
        "flowchart LR\nA --> B;class A hot \"x\n",
        "flowchart LR\nA --> B\nclass C ho(t)\n",
        "flowchart LR\nA --> B\nclick",
        "flowchart LR\nA --> B\nclick A call cb\nB --> C\n",
        "flowchart LR\nA --> B;click A call cb\nB --> C\n",
        "flowchart LR\nA --> B\nclick A \"https://example.com\" \"Open the docs\nB --> C\n",
        "flowchart LR\nA --> B\nclick A href \"\"\n",
        "flowchart LR\nA@{\nnull\n}\nA --> B\n",
    ] {
        assert!(
            !parse_ok(invalid),
            "expected Flowchart 12.4.1 parity rejection for:\n{invalid}"
        );
    }

    for valid in [
        "flowchart TD\nA(((-x)))\n",
        "flowchart TD\nA((x))\n",
        "flowchart TD\nA(-x-)\n",
        "flowchart LR\nA[\" ~~~x\"]\n",
        "flowchart LR\nA[x ~~~y]\n",
        "flowchart LR\nA -- ~~~x --> B\n",
        "flowchart LR\nA[ ] --> B\n",
        "flowchart LR\nA @{ shape: rect } --> B\n",
        "flowchart TD\nA[Dial] --> callback\ncall[Label] --> B\n",
        "flowchart TD\nsubgraph click me [Title]\n  A\nend\n",
        "flowchart TD\nsubgraph click me\n\n  A\nend\n",
        "flowchart TD\nsubgraph clicker\n  A\nend\n",
        "flowchart LR\nsubgraph s [One, two]\n  A --> B\nend\n",
        "flowchart LR\nsubgraph \"One, two\"\n  A --> B\nend\n",
        "flowchart LR\nsubgraph my-call\n  A\nend\n",
        "flowchart LR\nA --> B\nstyle A align-items:flex-end,font-style:italic\n",
        "flowchart LR\nA --> B\nlinkStyle 0 interpolate basis\n",
        "flowchart LR\nA --> B\nlinkStyle 0 stroke:red;\n",
        "flowchart LR\nA --> B\nclick A cb\n",
        "flowchart LR\nA --> B\nclick A call cb()\n",
        "flowchart LR\nA@{}\nA --> B\n",
        "flowchart LR\nA@{\n\n}\nA --> B\n",
        "flowchart LR\nA --> B\nstyle A fill:\\红\n",
        "flowchart LR\nA --> B\nclassDef hot fill:\\😀\n",
        "flowchart LR\nA --> B\nlinkStyle 0 stroke:\\\u{00a0}red\n",
        "flowchart LR\nsubgraph G[First\nSecond]\n  A --> B\nend\n",
        "flowchart LR\nA --> B\nclass A call;\n",
        "flowchart LR\nA --> B\nstyle A fill:call;\n",
        "flowchart LR\nA --> B\nclass A\u{00a0}hot\n",
        "flowchart LR\nA --> B\nstyle A\u{00a0}fill:red\n",
        "flowchart LR\nA --> B\nstyle A fill:red, ;\n",
        // Intentional documented Merman extension (FAMILY_NOTES.md)
        "flowchart LR\nsubgraph a\n  end; direction TB\n",
    ] {
        assert!(
            parse_ok(valid),
            "expected valid Flowchart input to stay accepted:\n{valid}"
        );
    }

    // Verify subgraph `<click>` emits only the CLICK target word as the subgraph ID.
    let click_model = parse_ast("flowchart TD\nsubgraph click me [Title]\n  A\nend\n")
        .into_model(
            "flowchart-v2",
            &MermaidConfig::empty_object(),
            None,
            None,
            &OperationControl::new(),
        )
        .unwrap()
        .unwrap();
    assert_eq!(click_model.subgraphs.len(), 1);
    assert_eq!(click_model.subgraphs[0].id, "me");
    assert_eq!(click_model.subgraphs[0].title, "Title");
}
