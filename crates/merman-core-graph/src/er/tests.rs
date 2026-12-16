use super::*;
use std::fmt::Write as _;

#[test]
fn er_streaming_omit_matches_bulk_render_topology() {
    let source = concat!(
        "erDiagram\r\n",
        "accTitle: Commandes\r\n",
        "subgraph G [Première]\r\nA { int id PK }\r\nend\r\n",
        "G ||--|| B : first\r\n",
        "subgraph G [Seconde]\r\nC\r\nend\r\n",
        "G ||--|| B : second\r\nG[Later]\r\n",
        "style G fill:red\r\n",
    );
    let control = OperationControl::new();
    let bulk = ErSyntax::lex(source, &control)
        .unwrap()
        .into_model_with_render_topology(&control)
        .unwrap()
        .unwrap();
    let streamed = parse_omitting_editor_facts(source, true, &control)
        .unwrap()
        .unwrap();
    let topology = streamed.1.as_ref().unwrap();
    assert_eq!(
        topology.relationship_groups,
        [[Some(0), None], [Some(1), None]]
    );
    assert_eq!(format!("{streamed:?}"), format!("{bulk:?}"));
}

#[test]
fn er_bare_members_resolve_without_rebinding_explicit_entities_or_nested_occurrences() {
    let source = r#"erDiagram
subgraph Outer
  Shared
  Shared["Explicit entity"]
  Local
  subgraph Shared["Nested occurrence"]
    First
  end
end
subgraph Shared["Later occurrence"]
  Last
end
"#;
    let control = OperationControl::new();
    let (model, topology) = parse_omitting_editor_facts(source, true, &control)
        .unwrap()
        .unwrap();
    let topology = topology.unwrap();
    assert_eq!(
        model
            .subgraphs
            .iter()
            .map(|group| group.id.as_str())
            .collect::<Vec<_>>(),
        ["Shared", "Outer", "Shared"]
    );
    let shared = model.entities.get_index_of("Shared").unwrap();
    let local = model.entities.get_index_of("Local").unwrap();
    assert!(topology.declared_entities[shared]);
    assert_eq!(
        topology.group_members[1],
        [
            ErGroupMember::Subgraph(2),
            ErGroupMember::Entity(shared),
            ErGroupMember::Entity(local),
            ErGroupMember::Subgraph(0),
        ]
    );
    let classic = ErSyntax::lex(source, &control)
        .unwrap()
        .into_model(&control)
        .unwrap()
        .unwrap();
    assert_eq!(format!("{model:?}"), format!("{classic:?}"));
}

#[test]
fn er_streaming_omit_preserves_first_error_with_a_lexical_suffix() {
    let source = format!(
        "erDiagram\r\n]\r\nA {{{}!}}\r\nAFTER\r\n",
        "``".repeat(1024)
    );
    let control = OperationControl::new();
    let syntax = ErSyntax::lex(&source, &control).unwrap();
    let suffix = source.find('!').unwrap();
    assert!(syntax.events.iter().any(|event| matches!(event, Err(error)
        if error.span == SourceSpan::new(suffix, suffix + 1))));
    let bulk = syntax.into_model(&control).unwrap().unwrap_err();
    let streamed = parse_omitting_editor_facts(&source, false, &control)
        .unwrap()
        .unwrap_err();
    let first = source.find(']').unwrap();
    assert!(matches!(streamed, ErSyntaxDiagnostic::UnexpectedToken {
        token: ErToken::SquareStop, span, ..
    } if span == SourceSpan::new(first, first + 1)));
    assert_eq!(format!("{streamed:?}"), format!("{bulk:?}"));

    let source = "erDiagram\r\n注文\r\n@\r\n]\r\n";
    let expected = source.find('@').unwrap();
    let Err(ErSyntaxDiagnostic::Lexical(error)) =
        parse_omitting_editor_facts(source, false, &control).unwrap()
    else {
        panic!("the parser must report the first lexical error it reaches");
    };
    assert_eq!(error.span, SourceSpan::new(expected, expected + 1));
    assert_eq!(error.message, format!("Unexpected character at {expected}"));
}

#[test]
fn er_streaming_omit_retains_cancellation_during_the_drain() {
    use merman_model::{CancelReason, OperationPhase};

    for source in [
        format!("erDiagram\n]\nA {{{}!}}\n", "``".repeat(4096)),
        format!("erDiagram\n]\nA\nstyle A {}x\n", "x \n".repeat(1024)),
    ] {
        let bulk_control = OperationControl::new().for_phase(OperationPhase::Parse);
        bulk_control.cancel_after_checkpoints(8);
        let bulk = ErSyntax::lex(&source, &bulk_control)
            .err()
            .expect("the bulk lexical scan observes the suffix cancellation");

        let control = OperationControl::new().for_phase(OperationPhase::Parse);
        control.cancel_after_checkpoints(8);
        let stream = lexer::ControlledLexicalEvents::new(&source, &control);
        let mut drained = false;
        let streamed = parser::parse(stream, &control, |events| {
            assert!(
                !control.is_cancelled(),
                "the parser aborted before cancellation"
            );
            drained = true;
            events.finish()
        })
        .unwrap_err();
        assert!(drained);
        assert_eq!(streamed, bulk);
        assert_eq!(streamed.phase, OperationPhase::Parse);
        assert_eq!(streamed.reason, CancelReason::Requested);
        assert_eq!(control.checkpoint(), Err(streamed));

        let control = OperationControl::new().for_phase(OperationPhase::Parse);
        control.cancel_after_checkpoints(8);
        assert_eq!(
            parse_omitting_editor_facts(&source, false, &control).unwrap_err(),
            bulk
        );
    }
}

#[test]
fn er_parser_keeps_large_attribute_blocks_in_source_order() {
    let count = 4096;
    let mut source = String::from("erDiagram\nA {\n");
    for index in 0..count {
        writeln!(source, "int field_{index:04}").unwrap();
    }
    source.push_str("}\n");

    let control = OperationControl::new();
    let model = ErSyntax::lex(&source, &control)
        .unwrap()
        .into_model(&control)
        .unwrap()
        .unwrap();
    let attributes = &model.entities["A"].attributes;
    assert_eq!(attributes.len(), count);
    for (index, attribute) in attributes.iter().enumerate() {
        assert_eq!(attribute.name, format!("field_{index:04}"));
    }
}

fn nested_subgraphs(depth: usize) -> String {
    let mut source = String::from("erDiagram\n");
    for index in 0..depth {
        source.push_str(&format!("subgraph G{index}\n"));
    }
    source.push_str("LEAF\n");
    for _ in 0..depth {
        source.push_str("end\n");
    }
    source
}

#[test]
fn er_flat_action_storage_and_membership_work_grow_with_records() {
    for depth in [32, 128, 512] {
        let source = nested_subgraphs(depth);
        let control = OperationControl::new();
        let syntax = ErSyntax::lex(&source, &control).unwrap();
        let parsed = syntax.into_actions(&control).unwrap();
        let (arena, actions) = parsed.unwrap();
        assert_eq!(arena.records.len(), depth + 1);
        assert_eq!(actions.first, actions.last, "one top-level subgraph");

        let mut db = ErDb::new();
        db.replay(arena, actions, &control, STYLE_REPLAY_LIMIT)
            .unwrap();
        assert_eq!(db.subgraphs.len(), depth);
        assert_eq!(db.membership_candidates, depth);
        assert_eq!(db.completed_members.len(), depth);
        assert_eq!(db.subgraphs[0].nodes, ["LEAF"]);
        assert_eq!(db.subgraphs[depth - 1].nodes, ["G1"]);
    }
}

#[test]
fn er_cancellation_during_one_deep_action_preserves_completed_inner_subgraphs() {
    let depth = 1024;
    let source = nested_subgraphs(depth);
    let parsing = OperationControl::new();
    let syntax = ErSyntax::lex(&source, &parsing).unwrap();
    let parsed = syntax.into_actions(&parsing).unwrap();
    let (arena, actions) = parsed.unwrap();
    assert_eq!(actions.first, actions.last, "one top-level action");

    let control = OperationControl::new();
    control.cancel_after_checkpoints(12);
    let mut db = ErDb::new();
    let Err(ErFailure::Cancelled(cancelled)) =
        db.replay(arena, actions, &control, STYLE_REPLAY_LIMIT)
    else {
        panic!("subgraph completion observes cancellation");
    };
    assert_eq!(control.checkpoint(), Err(cancelled));
    assert!(
        !db.subgraphs.is_empty(),
        "inner completion started before cancellation"
    );
    assert!(
        db.subgraphs.len() < depth,
        "the outer action was interrupted"
    );
    assert_eq!(db.subgraphs[0].id, "G1023");
    assert_eq!(db.subgraphs[0].nodes, ["LEAF"]);
    drop(db);
    let after = OperationControl::new();
    assert!(
        ErSyntax::lex("erDiagram\nAFTER\n", &after)
            .unwrap()
            .into_model(&after)
            .unwrap()
            .is_ok()
    );
}

#[test]
fn er_cancellation_during_token_delivery_retains_the_terminal_outcome() {
    let source = nested_subgraphs(64);
    let control = OperationControl::new();
    let syntax = ErSyntax::lex(&source, &control).unwrap();
    // The pre-parse check and first token batch succeed before token delivery is interrupted.
    control.cancel_after_checkpoints(2);
    let Err(cancelled) = syntax.into_model(&control) else {
        panic!("token delivery observes cancellation");
    };
    assert_eq!(control.checkpoint(), Err(cancelled));
}

fn replay_styles_with_control(
    source: &str,
    control: &OperationControl,
    limit: StyleReplayCost,
) -> (ErDb, Result<(), ErFailure>) {
    let parsing = OperationControl::new();
    let (arena, actions) = ErSyntax::lex(source, &parsing)
        .unwrap()
        .into_actions(&parsing)
        .unwrap()
        .unwrap();
    let mut db = ErDb::new();
    let result = db.replay(arena, actions, control, limit);
    (db, result)
}

#[test]
fn er_style_replay_charges_exact_cumulative_copies_and_utf8_bytes() {
    let source = concat!(
        "erDiagram\n",
        "style FUTURE color:orange\n",
        "class FUTURE early\n",
        "subgraph SHARED\n",
        "INNER\n",
        "end\n",
        "SHARED\n",
        "FUTURE\n",
        "style SHARED,SHARED,MISSING fill:é,stroke:blue\n",
        "class SHARED,SHARED,MISSING hot,冷\n",
        "classDef hot,cold,hot fillcolor:fill,stroke:blue\n",
        "classDef hot fill:blue\n",
    );
    let exact = StyleReplayCost {
        string_entries: 22,
        text_bytes: 238,
    };
    let control = OperationControl::new();
    let (db, result) = replay_styles_with_control(source, &control, exact);
    result.unwrap();
    let styles = ["fill:é", "stroke:blue", "fill:é", "stroke:blue"];
    assert_eq!(db.entities["SHARED"].css_styles, styles);
    assert_eq!(db.entities["SHARED"].css_classes, "default hot 冷 hot 冷");
    assert_eq!(db.subgraphs[0].css_styles, styles);
    assert_eq!(db.subgraphs[0].classes, ["hot", "冷", "hot", "冷"]);
    assert_eq!(db.entities["FUTURE"].css_classes, "default");
    assert!(db.entities["FUTURE"].css_styles.is_empty());
    assert!(!db.entities.contains_key("MISSING"));
    assert_eq!(
        db.classes.keys().map(String::as_str).collect::<Vec<_>>(),
        ["hot", "cold"]
    );
    assert_eq!(
        db.classes["hot"].styles,
        [
            "fillcolor:fill",
            "stroke:blue",
            "fillcolor:fill",
            "stroke:blue",
            "fill:blue"
        ]
    );
    assert_eq!(
        db.classes["hot"].text_styles,
        ["bgFillcolor:bgFill", "bgFillcolor:bgFill"]
    );
    assert_eq!(db.classes["cold"].styles, ["fillcolor:fill", "stroke:blue"]);

    for (limit, expected_unit, expected_actual) in [
        (
            StyleReplayCost {
                string_entries: exact.string_entries - 1,
                ..exact
            },
            "string entries",
            exact.string_entries,
        ),
        (
            StyleReplayCost {
                text_bytes: exact.text_bytes - 1,
                ..exact
            },
            "UTF-8 bytes",
            exact.text_bytes,
        ),
    ] {
        let (db, result) = replay_styles_with_control(source, &control, limit);
        let Err(ErFailure::Syntax(ErSyntaxDiagnostic::StyleExpansionLimit {
            span,
            unit,
            actual,
            maximum,
        })) = result
        else {
            panic!("expected an ER style construction limit");
        };
        let keyword = source.rfind("classDef").unwrap();
        assert_eq!(span, SourceSpan::new(keyword, keyword + "classDef".len()));
        assert_eq!(unit, expected_unit);
        assert_eq!(actual, expected_actual);
        assert_eq!(maximum, expected_actual - 1);
        assert_eq!(db.classes["hot"].styles.len(), 4);
    }
}

#[test]
fn er_style_replay_refuses_a_whole_directive_before_copying() {
    let source = "erDiagram\nA\nB\nstyle A,B fill:red,color:blue\n";
    let limit = StyleReplayCost {
        string_entries: 3,
        text_bytes: 36,
    };
    let (db, result) = replay_styles_with_control(source, &OperationControl::new(), limit);
    assert!(matches!(
        result,
        Err(ErFailure::Syntax(ErSyntaxDiagnostic::StyleExpansionLimit {
            unit: "string entries",
            actual: 4,
            maximum: 3,
            ..
        }))
    ));
    assert!(
        db.entities
            .values()
            .all(|entity| entity.css_styles.is_empty())
    );

    let control = OperationControl::new();
    control.cancel_after_checkpoints(3);
    let (db, result) = replay_styles_with_control(source, &control, limit);
    let Err(ErFailure::Cancelled(cancelled)) = result else {
        panic!("cancellation at admission precedes a construction limit");
    };
    assert_eq!(control.checkpoint(), Err(cancelled));
    assert!(
        db.entities
            .values()
            .all(|entity| entity.css_styles.is_empty())
    );
}

#[test]
fn er_style_replay_poll_interrupts_a_single_directive_between_copies() {
    let source = "erDiagram\nA\nB\nstyle A,B fill:red,color:blue\n";
    let control = OperationControl::new();
    control.cancel_after_checkpoints(6);
    let (db, result) = replay_styles_with_control(source, &control, STYLE_REPLAY_LIMIT);
    let Err(ErFailure::Cancelled(cancelled)) = result else {
        panic!("style copy loop observes cancellation");
    };
    assert_eq!(control.checkpoint(), Err(cancelled));
    assert_eq!(db.entities["A"].css_styles, ["fill:red", "color:blue"]);
    assert!(db.entities["B"].css_styles.is_empty());
}

#[test]
fn er_mermaid_12_4_parser_parity_rejects_invalid_and_preserves_valid() {
    let control = OperationControl::new();
    for invalid in [
        "erDiagram\nA:::c, ||--o{ B : x",
        "erDiagram\nA\nclass 12 a",
        "erDiagram\nA:::12",
        "erDiagram\nsubgraph S [\"T\n1\"]\nA\nend",
        "erDiagram\nA {\n string a \"a~b~c\"\n}",
        "erDiagram\nCUSTOMER ||--o{ ORDER : 12\n",
        "erDiagram\nCUSTOMER ||--o{ ORDER : 1-n\n",
        "erDiagram\nCUSTOMER\nclassDef a.b fill:red\n",
        "erDiagram\nCUSTOMER\nstyle A.B fill:red\n",
    ] {
        assert!(
            parse_omitting_editor_facts(invalid, false, &control)
                .unwrap()
                .is_err(),
            "expected ER parser to reject: {invalid:?}"
        );
    }

    for valid in [
        "erDiagram\nA:::c1,c2 ||--o{ B : x",
        "erDiagram\nA\nclass A c1,c2",
        "erDiagram\nA\nclass a.b c1",
        "erDiagram\n12 ||--o{ 34 : \"12\"",
        "erDiagram\nA[12]\n",
        "erDiagram\nsubgraph S [\"T 1\"]\nA\nend",
        "erDiagram\nA {\n string a \"a~b\"\n}",
        "erDiagram\nA {\n string a \"prefix a~b~c\"\n}",
        "erDiagram\nA\nclassDef 12 fill:red\n",
    ] {
        assert!(
            parse_omitting_editor_facts(valid, false, &control)
                .unwrap()
                .is_ok(),
            "expected ER parser to accept: {valid:?}"
        );
    }
}
