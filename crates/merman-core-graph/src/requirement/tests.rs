use super::*;

#[test]
fn body_values_must_fit_one_string_token() {
    let control = OperationControl::new();
    for (block, field) in [
        ("requirement", "id: 1,"),
        ("requirement", "id: REQ-1"),
        ("requirement", "text: a-b"),
        ("requirement", "text: a=b"),
        ("element", "type: a:b"),
        ("element", "docRef: a,b"),
        ("requirement", "id: \u{0085}123"),
    ] {
        let source = format!("requirementDiagram\n{block} r {{\n  {field}\n}}\n");
        let issue = parse_requirement_source_controlled(&source, &control)
            .unwrap()
            .unwrap_err();
        let RequirementIssueLocation::Exact(span) = issue.location else {
            panic!("{field}")
        };
        assert_eq!(
            &source[span.start..span.end],
            field.split_once(": ").unwrap().1
        );
    }
    let source = concat!(
        "requirementDiagram\n",
        "requirement r {\n id: \u{feff}123\n text: \"a-b\"\n}\n",
        "requirement r2 {\n id: \"REQ-1,\"\n text: ok\n}\n",
        "element e {\n type: service\n docRef: docs/api.md\n}\n",
    );
    let model = parse_requirement_source_controlled(source, &control)
        .unwrap()
        .unwrap();
    assert_eq!(model.requirements[0].requirement_id, "123");
    assert_eq!(model.requirements[0].text, "a-b");
    assert_eq!(model.requirements[1].requirement_id, "REQ-1,");
}

#[test]
fn style_components_and_class_ids_have_distinct_tokens() {
    let control = OperationControl::new();
    let prefix =
        "requirementDiagram\nrequirement r {\n id: 1\n}\nclassDef hot fill:#f96,stroke:#333\n";
    for statement in ["class r hot;", "class r hot ;", "class r \"hot\";"] {
        let source = format!("{prefix}{statement}\n");
        assert!(
            parse_requirement_source_controlled(&source, &control)
                .unwrap()
                .is_err(),
            "{statement}"
        );
    }
    let source = format!(
        "{prefix}class r hot,\"a;b\"\nstyle r fill:rgb(1,2,3),stroke:#333,color:var(--accent,#f00),stroke-width:2.5pc,font-size:calc(24pt);\n"
    );
    let model = parse_requirement_source_controlled(&source, &control)
        .unwrap()
        .unwrap();
    assert_eq!(model.requirements[0].classes, ["default", "hot", "a;b"]);
    assert_eq!(
        model.requirements[0].css_styles,
        [
            "fill:#f96",
            "stroke:#333",
            "fill:rgb(1,2,3)",
            "stroke:#333",
            "color:var(--accent,#f00)",
            "stroke-width:2.5pc",
            "font-size:calc(24pt);",
        ]
    );
}

#[test]
fn requirement_direction_lookahead_reuses_same_line_suffix() {
    let source = " prefix direction LR accDescr{} direction BT";
    let mut lookahead = RequirementDirectionLookahead::default();
    let first = lookahead
        .parse(source, 0, source.len(), &OperationControl::new())
        .unwrap()
        .unwrap();
    assert_eq!(first.0.value, Some("BT"));
    let after = source.find("direction BT").unwrap() + "direction BT".len();
    assert!(
        lookahead
            .parse(source, after, source.len(), &OperationControl::new())
            .unwrap()
            .is_none()
    );
}

#[test]
fn requirement_accessibility_block_borrows_original_content_and_preserves_suffix() {
    let source = "accDescr\r\n\u{feff}{\r\n First  \r\n  Next #%%;\r\n}accTitle\n:Value\n";
    let mut cursor = LineCursor::new(source);
    cursor.next_line();
    let parsed = parse_requirement_accessibility(&mut cursor, 0, &OperationControl::new())
        .unwrap()
        .unwrap();
    let value = parsed.value.unwrap();
    assert_eq!(value.text, "First  \r\n  Next #%%;");
    assert_eq!(value.start, source.find("First").unwrap());
    assert_eq!(value.text.as_ptr(), source[value.start..].as_ptr());
    assert_eq!(parsed.statement_span.end, source.find('}').unwrap() + 1);
    assert!(parsed.complete);
    let suffix_start = parsed.statement_span.end;
    assert_eq!(cursor.next_line(), Some(("accTitle", suffix_start)));
    let suffix =
        parse_requirement_accessibility(&mut cursor, suffix_start, &OperationControl::new())
            .unwrap()
            .unwrap();
    assert_eq!(suffix.value.unwrap().text, "Value");
    assert_eq!(cursor.next_line(), Some(("", source.len() - 1)));
    assert!(cursor.next_line().is_none());
}

#[test]
fn requirement_accessibility_scans_observe_cancellation_inside_long_tokens() {
    for source in [
        format!("accTitle{}:Value", "\u{feff}\n".repeat(4096)),
        format!("accTitle:{}", "\u{0085}".repeat(8192)),
        format!("accDescr{{{}", "accDescr{\n".repeat(1024)),
        format!("accDescr{{{}}}", "\u{0085}".repeat(8192)),
    ] {
        let control = OperationControl::new();
        control.cancel_after_checkpoints(5);
        assert!(
            parse_requirement_accessibility(&mut LineCursor::new(&source), 0, &control).is_err()
        );
    }
}

#[test]
fn requirement_unclosed_accessibility_owns_recovery_tail_once() {
    let source = format!("accDescr{{\n{}", "accDescr{\n".repeat(512));
    let control = OperationControl::new();
    control.cancel_after_checkpoints(128);
    let mut cursor = LineCursor::new(&source);
    cursor.next_line();
    let parsed = parse_requirement_accessibility(&mut cursor, 0, &control)
        .unwrap()
        .unwrap();
    assert!(!parsed.complete);
    assert_eq!(parsed.statement_span, SourceSpan::new(0, source.len()));
    assert_eq!(cursor.offset(), source.len());
    assert!(cursor.next_line().is_none());
    assert!(
        parsed
            .value
            .unwrap()
            .text
            .starts_with("accDescr{\naccDescr{")
    );
}
