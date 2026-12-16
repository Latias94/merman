use super::*;
use merman_model::{CancelReason, OperationPhase};

#[test]
fn macro_arguments_must_immediately_follow_the_keyword() {
    let prefix = "C4Context\n  Person(a, \"A\")\n  System(b, \"B\")\n";
    for call in [
        "Rel (a, b, \"Uses\")",
        "Person\t(c, \"C\")",
        "Container  (c, \"C\")",
        "Component (c, \"C\")",
        "Boundary (c, \"C\") {\nPerson(d, \"D\")\n}",
        "UpdateLayoutConfig (2, 1)",
    ] {
        let (_, errors) = recovered_model_and_errors(&format!("{prefix}  {call}\n"));
        assert!(!errors.is_empty(), "{call}");
    }
    let (_, errors) = recovered_model_and_errors(&format!("{prefix}  Rel(a, b, \"Uses\")\n"));
    assert!(errors.is_empty(), "{errors:?}");
}

#[test]
fn title_and_legacy_description_stop_at_hash_or_semicolon() {
    for directive in [
        "title Context;",
        "title Diagram #1",
        "accDescription A;B",
        "accDescription #1",
    ] {
        let (_, errors) =
            recovered_model_and_errors(&format!("C4Context\n{directive}\nPerson(p, \"P\")\n"));
        assert!(!errors.is_empty(), "{directive}");
    }
    let (_, errors) = recovered_model_and_errors(
        "C4Context\ntitle Context\naccDescription Legacy\naccTitle: A; #1\naccDescr: B; #2\nPerson(p, \"P; #3\")\n",
    );
    assert!(errors.is_empty(), "{errors:?}");
}

#[test]
fn replay_uses_first_matching_slot_after_key_rewrites() {
    let (model, errors) = recovered_model_and_errors(
        r#"C4Context
Person(first, "First")
Person(shared, "Second")
Boundary(shared, "Boundary") {
    System(nested, "Nested")
}
UpdateElementStyle(first, $alias="shared")
Person(shared, "First overwritten", $alias="moved")
UpdateElementStyle(shared, "second fill", $alias="global")
UpdateElementStyle(shared, "boundary fill", $alias="rewritten")
Boundary(other, "Other", $alias="rewritten") {
    System(nestedOther, "Nested other")
}
Boundary(rewritten, "First boundary overwritten", $alias="final") {
    System(nestedFinal, "Nested final")
}
UpdateElementStyle(rewritten, "other fill")
UpdateElementStyle(global, "shape before root")
Rel(a, b, "First relation")
Rel(c, d, "Second relation")
UpdateRelStyle(a, b, $from="c", $to="d")
Rel(c, d, "First relation overwritten", $to="moved")
UpdateRelStyle(c, d, "second text", $from="new")
Rel(c, d, "New relation")
UpdateRelStyle(new, d, "new key text")
"#,
    );
    assert!(errors.is_empty(), "{errors:?}");
    let shapes: Vec<_> = model
        .shapes
        .iter()
        .map(|shape| {
            (
                shape.alias.as_str(),
                shape.label.as_str(),
                shape.bg_color.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        shapes,
        [
            ("moved", "First overwritten", None),
            ("global", "Second", Some("shape before root")),
            ("nested", "Nested", None),
            ("nestedOther", "Nested other", None),
            ("nestedFinal", "Nested final", None),
        ]
    );
    let boundaries: Vec<_> = model
        .boundaries
        .iter()
        .map(|boundary| {
            (
                boundary.alias.as_str(),
                boundary.label.as_str(),
                boundary.bg_color.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        boundaries,
        [
            ("global", "global", None),
            ("final", "First boundary overwritten", Some("boundary fill")),
            ("rewritten", "Other", Some("other fill")),
        ]
    );
    let rels: Vec<_> = model
        .rels
        .iter()
        .map(|rel| {
            (
                rel.from_alias.as_str(),
                rel.to_alias.as_str(),
                rel.label.as_str(),
                rel.text_color.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        rels,
        [
            ("c", "moved", "First relation overwritten", None),
            ("new", "d", "Second relation", Some("new key text")),
            ("c", "d", "New relation", None),
        ]
    );
}

#[test]
fn replay_scales_with_distinct_people_boundaries_and_relations() {
    use std::{
        fmt::Write,
        time::{Duration, Instant},
    };

    let elapsed = |count| {
        let mut source = String::from("C4Context\nPerson(target, Target)\n");
        for index in 0..count {
            writeln!(
                source,
                "Boundary(b{index}, B) {{\nPerson(p{index}, P)\n}}\nRel(p{index}, target, R)"
            )
            .unwrap();
        }
        (0..3)
            .map(|_| {
                let start = Instant::now();
                let (model, errors) = recovered_model_and_errors(&source);
                let duration = start.elapsed();
                assert!(errors.is_empty(), "{errors:?}");
                assert_eq!(model.shapes.len(), count + 1);
                assert_eq!(model.boundaries.len(), count + 1);
                assert_eq!(model.rels.len(), count);
                duration
            })
            .min()
            .unwrap()
    };
    let small = elapsed(2_048);
    let large = elapsed(16_384);
    assert!(
        large < small * 24 + Duration::from_millis(50),
        "{small:?} -> {large:?}"
    );
}

fn recovered_model_and_errors(code: &str) -> (C4DiagramModel, Vec<String>) {
    let outcome = construct_c4_source_controlled(
        code,
        &MermaidConfig::empty_object(),
        #[cfg(feature = "editor-facts")]
        false,
        #[cfg(feature = "editor-facts")]
        None,
        &OperationControl::new(),
    )
    .unwrap();
    let errors = outcome
        .issues
        .into_iter()
        .map(|issue| issue.diagnostic.message)
        .collect();
    (outcome.db.into_model().unwrap(), errors)
}

#[cfg(feature = "editor-facts")]
fn collect_symbol_name(names: &mut Vec<String>, observation: C4Observation<'_>) {
    if let C4Observation::Entity { text, .. } | C4Observation::Payload { text, .. } = observation
        && !text.is_empty()
    {
        names.push(text.to_string());
    }
}

fn boundary_chain(depth: usize) -> String {
    let mut source = String::from("C4Context\n");
    for level in 0..depth {
        source.push_str(&format!("Boundary(b{level}, \"B{level}\") {{\n"));
    }
    source.push_str("System(leaf, \"Leaf\")\n");
    for _ in 0..depth {
        source.push_str("}\n");
    }
    source
}

#[test]
fn leading_whitespace_len_tracks_utf8_width() {
    assert_eq!(leading_whitespace_len(" \t\u{3000}root"), 5);
}

#[test]
fn c4_quoted_trim_matches_javascript_and_keeps_the_authored_body_range() {
    for (body, expected) in [
        (" \t\u{feff}Alice\nSmith\u{feff}\t ", "Alice\nSmith"),
        ("\u{0085}Alice\u{0085}", "\u{0085}Alice\u{0085}"),
        (" \t\n\u{feff}", ""),
    ] {
        for prefix in ["", "$tags="] {
            let input = format!("{prefix}\"{body}\"");
            let arg = parse_arg_spanned(&input, 10).unwrap();
            let value = C4Arg::from_spanned(&arg);
            assert_eq!(value.value(), expected);
            let start = 10 + prefix.len() + 1;
            assert_eq!(arg.span(), SourceSpan::new(start, start + body.len()));
        }
    }
}

#[test]
fn c4_unterminated_quoted_macro_lookahead_keeps_later_safe_statements() {
    let source = concat!(
        "C4Context\r\n",
        "Person(broken, \"Unclosed\r\n",
        "System(after, \"Later\")\r\n",
        "Rel(after, )\r\n",
        "Person(next, \"Next\r\nLine\")\r\n",
    );
    reset_c4_syntax_construction_count();
    #[cfg(feature = "editor-facts")]
    let mut names = Vec::new();
    let outcome = construct_c4_source_controlled(
        source,
        &MermaidConfig::empty_object(),
        #[cfg(feature = "editor-facts")]
        true,
        #[cfg(feature = "editor-facts")]
        Some(&mut |event| collect_symbol_name(&mut names, event)),
        &OperationControl::new(),
    )
    .unwrap();
    assert_eq!(c4_syntax_construction_count(), 1);
    assert_eq!(outcome.issues.len(), 2);
    assert!(
        outcome.issues[0]
            .diagnostic
            .message
            .contains("unterminated macro call")
    );
    assert_eq!(
        outcome.issues[0].recovery_span,
        SourceSpan::new("C4Context\r\n".len(), source.find("\r\nSystem").unwrap())
    );
    assert!(
        outcome.issues[1]
            .diagnostic
            .message
            .contains("missing relation target")
    );
    let model = outcome.db.into_model().unwrap();
    assert_eq!(model.shapes.len(), 2);
    assert_eq!(model.shapes[0].alias, "after");
    assert_eq!(model.shapes[1].label.as_str(), "Next\r\nLine");
    #[cfg(feature = "editor-facts")]
    {
        for name in ["after", "Later", "next", "Next\r\nLine"] {
            assert!(names.iter().any(|symbol| symbol == name));
        }
        assert!(!names.iter().any(|symbol| symbol == "broken"));
    }
}

#[test]
fn c4_macro_scanning_observes_cancellation_inside_long_quoted_tokens() {
    for body in ["row\n".repeat(32), "x".repeat(16 * 1024)] {
        let source = format!("Person(a, \"{body}\")\n");
        let control = OperationControl::new().for_phase(OperationPhase::Parse);
        control.cancel_after_checkpoints(1);
        let cancelled = c4_macro_statement_source(&source, 0, &control).unwrap_err();
        assert_eq!(cancelled.reason, CancelReason::Requested);
        assert_eq!(cancelled.phase, OperationPhase::Parse);
    }
}

#[test]
fn c4_cancellation_during_boundary_closure_releases_partial_fragments() {
    std::thread::Builder::new()
        .name("c4-deep-closure-cancellation".into())
        .stack_size(2 * 1024 * 1024)
        .spawn(|| {
            const DEPTH: usize = 15_000;
            let source = boundary_chain(DEPTH);
            let control = OperationControl::new().for_phase(OperationPhase::Parse);
            // Construction entry/header use three checkpoints; each macro uses two. Cancel
            // halfway through the closers, after completed inner boundaries belong to an
            // open frame. Nextest isolates this named unit in its own OS subprocess.
            control.cancel_after_checkpoints(3 + 2 * (DEPTH + 1) + DEPTH / 2);

            let cancelled = match parse_c4_model_controlled(
                &source,
                &MermaidConfig::empty_object(),
                &control,
            ) {
                Ok(_) => panic!("closure construction must observe cancellation"),
                Err(cancelled) => cancelled,
            };
            assert_eq!(cancelled.reason, CancelReason::Requested);
            assert_eq!(cancelled.phase, OperationPhase::Parse);
            assert_eq!(control.checkpoint().unwrap_err(), cancelled);
            assert!(
                parse_c4_model_controlled(
                    "C4Context\nSystem(after, \"After\")\n",
                    &MermaidConfig::empty_object(),
                    &OperationControl::new()
                )
                .unwrap()
                .is_ok()
            );
            println!(
                "depth={DEPTH} worker_stack_bytes=2097152 phase=after-small-operation status=done"
            );
        })
        .expect("spawn 2 MiB C4 closure-cancellation worker")
        .join()
        .expect("C4 closure cancellation releases completed inner frames");
}

#[test]
fn c4_cancellation_during_boundary_replay_releases_partial_fragments() {
    std::thread::Builder::new()
        .name("c4-deep-replay-cancellation".into())
        .stack_size(2 * 1024 * 1024)
        .spawn(|| {
            const DEPTH: usize = 15_000;
            let source = boundary_chain(DEPTH);
            let control = OperationControl::new().for_phase(OperationPhase::Parse);
            // Consume construction and all closers, then enter half the nested replay
            // frames. Nextest isolates this named unit in its own OS subprocess.
            control.cancel_after_checkpoints(3 + 2 * (DEPTH + 1) + DEPTH + DEPTH / 2);

            let cancelled = match parse_c4_model_controlled(
                &source,
                &MermaidConfig::empty_object(),
                &control,
            ) {
                Ok(_) => panic!("boundary replay must observe cancellation"),
                Err(cancelled) => cancelled,
            };
            assert_eq!(cancelled.reason, CancelReason::Requested);
            assert_eq!(cancelled.phase, OperationPhase::Parse);
            assert_eq!(control.checkpoint().unwrap_err(), cancelled);
            assert!(
                parse_c4_model_controlled(
                    "C4Context\nSystem(after, \"After\")\n",
                    &MermaidConfig::empty_object(),
                    &OperationControl::new()
                )
                .unwrap()
                .is_ok()
            );
            println!(
                "depth={DEPTH} worker_stack_bytes=2097152 phase=after-small-operation status=done"
            );
        })
        .expect("spawn 2 MiB C4 replay-cancellation worker")
        .join()
        .expect("C4 replay cancellation releases completed boundary records");
}

#[test]
fn c4_completed_inner_boundary_is_discarded_with_unclosed_outer() {
    let source = r#"C4Context
title Root title
System(before, "Before")
Boundary(open, "Open") {
  Boundary(completed, "Completed") {
    System(inside, "Inside")
  }
  title Unfinished title
"#;
    #[cfg(feature = "editor-facts")]
    let mut names = Vec::new();
    let outcome = construct_c4_source_controlled(
        source,
        &MermaidConfig::empty_object(),
        #[cfg(feature = "editor-facts")]
        true,
        #[cfg(feature = "editor-facts")]
        Some(&mut |event| collect_symbol_name(&mut names, event)),
        &OperationControl::new(),
    )
    .unwrap();
    assert_eq!(outcome.issues.len(), 1);
    assert_eq!(
        outcome.issues[0].recovery_span,
        SourceSpan::new(source.len(), source.len())
    );
    assert!(
        outcome.issues[0]
            .diagnostic
            .message
            .contains("expected '}' before end")
    );
    let model = outcome.db.into_model().expect("safe recovered model");
    assert_eq!(model.boundaries.len(), 1);
    assert_eq!(model.shapes.len(), 1);
    assert_eq!(model.shapes[0].alias, "before");
    assert_eq!(model.title.as_deref(), Some("Root title"));
    #[cfg(feature = "editor-facts")]
    assert!(names.iter().any(|symbol| symbol == "inside"));
}

#[test]
fn c4_empty_nested_boundary_does_not_publish_or_change_sibling_context() {
    let (model, errors) = recovered_model_and_errors(
        r#"C4Context
Boundary(outer, "Outer") {
  System(before, "Before")
  Boundary(empty, "Empty") {
  }
  Boundary(sibling, "Sibling") {
    System(inside, "Inside")
  }
  System(after, "After")
}
System(root_after, "Root After")
"#,
    );
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("boundary must contain"));
    assert_eq!(model.boundaries.len(), 3);
    assert_eq!(model.boundaries[2].alias, "sibling");
    assert_eq!(model.boundaries[2].parent_boundary, "outer");
    for (index, parent) in ["outer", "sibling", "outer", "global"].iter().enumerate() {
        assert_eq!(model.shapes[index].parent_boundary, *parent);
    }
}

#[test]
fn authored_global_boundary_does_not_claim_the_implicit_root() {
    let (model, errors) = recovered_model_and_errors(
        r##"C4Context
System("merman-c4-root", "Caller")
Boundary(global, "Named global") {
  System(service, "Service")
  Boundary(nested, "Nested") {
    System(inner, "Inner")
  }
}
System(after, "After")
UpdateElementStyle(global, $bgColor="#abcdef")
Rel(after, global, "Enters")
"##,
    );
    assert!(errors.is_empty(), "{errors:?}");
    let [root, authored, nested] = model.boundaries.as_slice() else {
        panic!("expected the root and two authored boundaries");
    };
    assert_eq!(model.root_boundary(), Some(root));
    assert_ne!(root.alias, "global");
    assert_ne!(root.alias, "merman-c4-root");
    assert_eq!(authored.alias, "global");
    assert_eq!(authored.parent_boundary, root.alias);
    assert_eq!(authored.bg_color.as_deref(), Some("#abcdef"));
    assert_eq!(nested.parent_boundary, "global");
    let parents: Vec<_> = model
        .shapes
        .iter()
        .map(|shape| shape.parent_boundary.as_str())
        .collect();
    assert_eq!(
        parents,
        [root.alias.as_str(), "global", "nested", root.alias.as_str()]
    );
    assert_eq!(model.rels[0].to_alias, "global");
}

#[test]
fn c4_non_boundary_macro_with_brace_is_excluded_from_replay() {
    let source = r#"C4Context
Person(p, "P") {
"#;
    let (model, errors) = recovered_model_and_errors(source);

    assert!(model.shapes.is_empty());
    assert!(
        errors
            .iter()
            .any(|error| error.contains("unexpected '{' after non-boundary"))
    );
}

#[test]
fn c4_boundary_must_start_with_a_diagram_statement() {
    let (model, errors) = recovered_model_and_errors(
        r#"C4Context
Boundary(b, "B") {
  title Invalid inside boundary
  Person(p, "P")
}
"#,
    );

    assert_eq!(model.boundaries.len(), 1);
    assert!(model.shapes.is_empty());
    assert!(model.title.is_none());
    assert!(
        errors
            .iter()
            .any(|error| error.contains("must start with a diagram statement"))
    );
}

#[test]
fn c4_boundary_without_validated_brace_does_not_mutate_db_or_parent() {
    let (model, errors) = recovered_model_and_errors(
        r#"C4Context
Boundary(bank, "Bank")
Person(after, "After")
"#,
    );

    assert!(
        errors
            .iter()
            .any(|error| error.contains("expected '{' after boundary"))
    );
    assert_eq!(model.boundaries.len(), 1);
    assert_eq!(model.shapes[0].alias, "after");
    assert_eq!(model.shapes[0].parent_boundary, "global");
}

#[test]
fn c4_empty_boundary_is_rejected_and_rolled_back() {
    let (model, errors) = recovered_model_and_errors(
        r#"C4Context
Boundary(empty, "Empty") {
}
"#,
    );

    assert!(
        errors
            .iter()
            .any(|error| error.contains("boundary must contain"))
    );
    assert_eq!(model.boundaries.len(), 1);
}

#[test]
fn c4_unclosed_boundary_is_rejected_and_rolled_back_at_eof() {
    let source = r#"C4Context
Boundary(open, "Open") {
  Person(inside, "Inside")
"#;
    let (model, errors) = recovered_model_and_errors(source);

    assert!(
        errors
            .iter()
            .any(|error| error.contains("expected '}' before end"))
    );
    assert_eq!(model.boundaries.len(), 1);
    assert!(model.shapes.is_empty());
}

#[test]
fn c4_unmatched_closing_brace_does_not_change_safe_sibling_parent() {
    let (model, errors) = recovered_model_and_errors(
        r#"C4Context
Boundary(bank, "Bank") {
  Person(inside, "Inside")
}
}
Person(after, "After")
"#,
    );

    assert!(errors.iter().any(|error| error.contains("unexpected '}'")));
    assert_eq!(model.shapes[1].alias, "after");
    assert_eq!(model.shapes[1].parent_boundary, "global");
}
