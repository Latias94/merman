use super::*;

#[test]
fn gitgraph_statement_scan_can_cancel_inside_a_multiline_string() {
    let source = format!("commit tag:\"first\n{}\"\n", "x".repeat(32_768));
    let control = OperationControl::new();
    control.cancel_after_checkpoints(3);
    assert!(matches!(
        gitgraph_statement(&source, 0, &control),
        Err(OperationCancelled { .. })
    ));
}

#[test]
fn gitgraph_quoted_converter_decodes_langium_escapes_and_preserves_source_spans() {
    let control = OperationControl::new();
    for quote in ['\'', '"'] {
        let raw = r#"第一\b\f\n\r\t\v\0\q\\n\"\'"#;
        let source = format!("{quote}{raw}{quote}");
        let mut parser = LineParser::new(&source).with_base(11);
        let parsed = parser.parse_quoted_spanned(&control).unwrap().unwrap();
        assert_eq!(parsed.text, "第一\u{0008}\u{000c}\n\r\t\u{000b}\0q\\n\"'");
        assert_eq!(parsed.span, SourceSpan::new(12, 12 + raw.len()));
        assert!(parser.is_eof());
    }
}

#[test]
fn gitgraph_parser_keeps_raw_cr_and_crlf_boundaries() {
    // The engine normalizes CR before parsing; the family still owns exact raw EOL boundaries.
    let control = OperationControl::new();
    assert!(matches!(
        parse_git_graph_command(
            "commit id:\"C\"\r",
            0,
            #[cfg(feature = "editor-facts")]
            false,
            &control,
        ),
        Err(GitGraphCommandParseAbort::Invalid(_))
    ));
    assert_eq!(
        gitgraph_statement("commit\r\n", 0, &control).unwrap(),
        ("commit", 8)
    );
}

#[test]
fn gitgraph_mermaid_12_4_branch_sanitization_and_reference_parity() {
    use merman_model::MermaidConfig;

    let control = OperationControl::new();
    let strict_root = MermaidConfig::from_value(serde_json::json!({
        "securityLevel": "strict",
        "htmlLabels": true
    }));

    let parse_gitgraph = |source: &str| {
        GitGraphHeader::parse(source, &control)
            .unwrap()
            .and_then(|header| header.into_syntax(&control).unwrap())
            .and_then(|syntax| {
                syntax
                    .into_model_controlled(
                        "gitGraph",
                        &strict_root,
                        |_ns, seq, _len| format!("{seq:07x}"),
                        &control,
                    )
                    .unwrap()
            })
    };

    for invalid in [
        "gitGraph\ncommit\nbranch \"#br<br>\"\nbranch \"<br>br#\"\n",
        "gitGraph\nbranch \"a#br#b\"\nbranch \"a<br/>b\"\n",
        "gitGraph\nbranch \"a=b\"\nbranch \"a&equals;b\"\n",
        "gitGraph\nbranch \"<b>x</b>\"\nbranch \"&lt;b&gt;x&lt;/b&gt;\"\n",
        "gitGraph\n  commit\n  branch 2024-release\n  commit\n",
        "gitGraph\n  commit\n  branch 1\n",
        "gitGraph\n  commit\n  branch 0.1\n",
        "gitGraph\n  commit\n  branch 10.0\n",
        "gitGraph\n  commit\n  branch 12.0.1\n",
        "gitGraph\n  commit\n  branch commit\n  commit\n",
        "gitGraph\n  commit\n  branch LR\n",
        "gitGraph\n  commit\n  branch NORMAL\n",
        "gitGraph\n  commit\n  branch title-fix\n",
    ] {
        assert!(
            parse_gitgraph(invalid).is_err(),
            "expected gitGraph to reject: {invalid:?}"
        );
    }

    for valid in [
        "gitGraph\ncommit\nbranch 1.0\ncommit\n",
        "gitGraph\ncommit\nbranch 1.0.1\ncommit\n",
        "gitGraph\ncommit\nbranch 1.2-fix\ncommit\n",
        "gitGraph\ncommit\nbranch true\ncommit\n",
        "gitGraph\ncommit\nbranch false\ncommit\n",
        "gitGraph\ncommit\nbranch \"2024-release\"\ncommit\n",
        "gitGraph\ncommit\nbranch \"commit\"\ncommit\n",
        "gitGraph\ncommit\nbranch commit-fix\ncommit\n",
        "gitGraph\ncommit\nbranch normal\ncommit\n",
        "gitGraph\ncommit\nbranch \"a=b\"\ncheckout \"a=b\"\ncommit\n",
    ] {
        assert!(
            parse_gitgraph(valid).is_ok(),
            "expected gitGraph to accept: {valid:?}"
        );
    }
}

#[test]
fn gitgraph_deep_unrelated_config_does_not_recurse_on_small_stack() {
    use merman_model::MermaidConfig;

    let handle = std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            let mut deep = serde_json::Value::Null;
            for _ in 0..8_000 {
                let mut map = serde_json::Map::new();
                map.insert("nested".to_string(), deep);
                deep = serde_json::Value::Object(map);
            }
            let mut root = serde_json::Map::new();
            let mut gg = serde_json::Map::new();
            gg.insert("unrelatedDeep".to_string(), deep);
            root.insert("gitGraph".to_string(), serde_json::Value::Object(gg));
            let config = MermaidConfig::from_value(serde_json::Value::Object(root));

            let control = OperationControl::new();
            let source = "gitGraph\ncommit id:\"c1\"\n";
            let model = GitGraphHeader::parse(source, &control)
                .unwrap()
                .unwrap()
                .into_syntax(&control)
                .unwrap()
                .unwrap()
                .into_model_controlled(
                    "gitGraph",
                    &config,
                    |_ns, seq, _len| format!("{seq:07x}"),
                    &control,
                )
                .unwrap()
                .unwrap();
            assert_eq!(model.commits.len(), 1);
        })
        .unwrap();
    handle.join().unwrap();
}
