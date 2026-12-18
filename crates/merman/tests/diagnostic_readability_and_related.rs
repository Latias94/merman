#[cfg(all(
    feature = "diagram-flowchart",
    feature = "diagram-state",
    feature = "diagram-sequence"
))]
#[test]
fn terminal_diagnostic_surfaces_remapped_opener_spans_and_help() {
    use merman::{OperationControl, RenderError, Renderer};

    let renderer = Renderer::new();

    // Unclosed subgraph preceded by YAML frontmatter and an init directive: related span must
    // point to `subgraph` in the original source byte offsets, not preprocessed offsets.
    let source = "---\ntitle: Demo\n---\n%%{init: {'theme': 'default'}}%%\nflowchart TD\n  subgraph Auth\n    A --> B\n";
    let err = renderer
        .parse_semantic(source, OperationControl::new())
        .expect_err("unclosed subgraph must fail");
    let RenderError::Parse(terminal) = err else {
        panic!("expected parse error, got {err:?}");
    };
    let details = terminal.terminal_diagnostic_details();
    assert!(
        details
            .help
            .as_deref()
            .is_some_and(|h| h.contains("`end`") && h.contains("`subgraph`")),
        "expected actionable help, got {:?}",
        details.help
    );
    assert!(
        !details.related.is_empty(),
        "expected related opener span for unclosed subgraph"
    );
    let opener = &details.related[0];
    assert_eq!(
        &source[opener.span.start..opener.span.end],
        "subgraph",
        "related span must map back to original user source"
    );

    // Unclosed composite state brace.
    let state_src = "stateDiagram-v2\n  state Active {\n    [*] --> Running\n";
    let state_err = renderer
        .parse_semantic(state_src, OperationControl::new())
        .expect_err("unclosed state block must fail");
    let RenderError::Parse(state_diag) = state_err else {
        panic!("expected parse error, got {state_err:?}");
    };
    let state_details = state_diag.terminal_diagnostic_details();
    assert_eq!(
        &state_src[state_details.related[0].span.start..state_details.related[0].span.end],
        "{"
    );
    assert!(
        state_details
            .help
            .as_deref()
            .is_some_and(|h| h.contains("`}`"))
    );

    // Unclosed sequence loop.
    let seq_src = "sequenceDiagram\n  loop Heartbeat\n    Alice->>Bob: ping\n";
    let seq_err = renderer
        .parse_semantic(seq_src, OperationControl::new())
        .expect_err("unclosed loop must fail");
    let RenderError::Parse(seq_diag) = seq_err else {
        panic!("expected parse error, got {seq_err:?}");
    };
    let seq_details = seq_diag.terminal_diagnostic_details();
    assert_eq!(
        &seq_src[seq_details.related[0].span.start..seq_details.related[0].span.end],
        "loop"
    );
    assert!(
        seq_details
            .help
            .as_deref()
            .is_some_and(|h| h.contains("`end`"))
    );
}

#[test]
fn detect_type_failure_suggests_only_enabled_diagram_headers() {
    use merman::{OperationControl, RenderError, Renderer};

    let renderer = Renderer::new();
    let cases: [(&str, &str, bool); 4] = [
        (
            "flowchar TD\nA --> B\n",
            "flowchart TD",
            cfg!(any(
                feature = "diagram-flowchart",
                feature = "lean-flowchart"
            )),
        ),
        (
            "sequnceDiagram\nAlice->>Bob: hi\n",
            "sequenceDiagram",
            cfg!(any(feature = "diagram-sequence", feature = "lean-sequence")),
        ),
        (
            "architecure-beta\nservice api\n",
            "architecture-beta",
            cfg!(feature = "diagram-architecture"),
        ),
        (
            "gnatt\ntitle Demo\n",
            "gantt",
            cfg!(feature = "diagram-gantt"),
        ),
    ];
    for (input, expected, parser_enabled) in cases {
        let err = renderer
            .parse_semantic(input, OperationControl::new())
            .expect_err("misspelled header should not detect");
        let RenderError::Parse(terminal) = err else {
            panic!("expected parse error for {input:?}, got {err:?}");
        };
        let details = terminal.terminal_diagnostic_details();
        assert_eq!(details.code, "merman.parse.no_diagram_detected");
        if parser_enabled {
            assert!(
                details
                    .help
                    .as_deref()
                    .is_some_and(|h| h.contains(expected)),
                "expected suggestion `{expected}` for {input:?}, got {:?}",
                details.help
            );
        } else {
            assert!(
                details
                    .help
                    .as_deref()
                    .is_none_or(|h| !h.contains(expected)),
                "disabled parser `{expected}` must not be suggested for {input:?}, got {:?}",
                details.help
            );
        }
    }
}

#[cfg(all(feature = "analysis", feature = "diagram-flowchart"))]
#[test]
fn analysis_projects_related_opener_spans_into_markdown_host_coordinates() {
    use merman::analysis::{AnalysisOptions, Analyzer, SourceDescriptor, SourceKind};

    let markdown =
        "# Architecture\n\n```mermaid\nflowchart TD\n  subgraph Pipeline\n    A --> B\n```\n";
    let options = AnalysisOptions::default().with_source(SourceDescriptor {
        kind: SourceKind::Markdown,
        path: Some("doc.md".to_string()),
        diagram_index: None,
        language: "markdown".to_string(),
    });
    let analyzer = Analyzer::with_options(options);
    let payload = analyzer.analyze(markdown);
    let parse_diag = payload
        .diagnostics
        .iter()
        .find(|d| d.id == "merman.parse.diagram_parse")
        .expect("expected parse diagnostic");
    assert!(
        parse_diag
            .help
            .as_deref()
            .is_some_and(|h| h.contains("`end`") && h.contains("`subgraph`")),
        "expected analysis help, got {:?}",
        parse_diag.help
    );
    let opener = parse_diag
        .related
        .iter()
        .find(|r| r.message.contains("subgraph"))
        .expect("expected related opener location in analysis payload");
    let span = opener.span.expect("related opener has host document span");
    assert_eq!(&markdown[span.byte_start..span.byte_end], "subgraph");
    assert_eq!(span.line, 5);
}
