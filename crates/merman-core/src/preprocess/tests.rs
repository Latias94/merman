use super::config_policy::{FrontmatterCapture, sanitize_directive};
#[cfg(feature = "editor-facts")]
use super::rewrite_order::MAX_REWRITE_DEPTH;
use super::*;
use crate::MAX_DIAGRAM_NESTING_DEPTH;
use merman_core_preprocess::MappedSource;
use merman_core_preprocess::frontmatter::dedent_frontmatter_body_controlled;
use merman_core_preprocess::scan::controlled::CONTROLLED_SCAN_CHECKPOINT_BYTES;
use merman_core_preprocess::text::{
    normalize_crlf_controlled, normalize_html_tag_attributes_like_upstream_controlled,
};
use serde_json::{Map, Value, json};

fn preprocess_builtin<'source>(
    input: &'source str,
    diagram_type: Option<&str>,
    control: &OperationControl,
) -> OperationControlResult<Result<PreprocessResult<'source>>> {
    preprocess_builtin_semantic_controlled(
        input,
        diagram_type,
        CompatibilityPolicy::default(),
        &MermaidConfig::empty_object(),
        control,
    )
}

#[cfg(feature = "editor-facts")]
fn preprocess_policy(recovery: DirectiveRecoveryMode) -> PreprocessPolicy {
    PreprocessPolicy::new(
        CompatibilityPolicy::default(),
        recovery,
        &MermaidConfig::empty_object(),
        &OperationControl::new(),
    )
}

#[test]
fn wrap_requires_an_assignable_single_init_argument() {
    let control = OperationControl::new();
    for directives in [
        "%%{init: 5}%%\n%%{wrap}%%",
        "%%{wrap}%%\n%%{initialize: 'theme'}%%",
        "%%{init: false}%%\n%%{wrap}%%",
        "%%{init: -2.5}%%\n%%{wrap}%%",
        "%%{init: -1e400}%%\n%%{wrap}%%",
        "%%{init: \"\\ud800\"}%%\n%%{wrap}%%",
    ] {
        let source = format!("{directives}\ngantt\nTask :a1, 2024-01-01, 3d\n");
        assert!(matches!(
            preprocess_builtin(&source, Some("gantt"), &control).unwrap(),
            Err(Error::InvalidDirectiveJson { .. })
        ));
        #[cfg(feature = "editor-facts")]
        {
            let captured = capture_source_config(&source);
            assert!(matches!(
                captured.outcome,
                PreprocessCaptureResult::Failed(Error::InvalidDirectiveJson { .. })
            ));
            assert_eq!(captured.source_config.directives().len(), 2);
            assert!(!captured.source_config.rewrite_safe());
        }
    }
    for (directives, expects_wrap) in [
        ("%%{init: 5}%%", false),
        ("%%{init: -0}%%\n%%{wrap}%%", true),
        ("%%{init: -0.0e5}%%\n%%{wrap}%%", true),
        ("%%{init: ''}%%\n%%{wrap}%%", true),
        ("%%{init: {}}%%\n%%{wrap}%%", true),
        ("%%{init: []}%%\n%%{wrap}%%", false),
        ("%%{init: [{\"theme\":\"dark\"}]}%%\n%%{wrap}%%", false),
        ("%%{init: 5}%%\n%%{initialize: {}}%%\n%%{wrap}%%", true),
        ("%%{wrap}%%", true),
    ] {
        let source = format!("{directives}\ngantt\n");
        let parsed = preprocess_builtin(&source, Some("gantt"), &control)
            .unwrap()
            .unwrap();
        assert_eq!(parsed.code(), "gantt\n");
        if expects_wrap {
            assert_eq!(parsed.config.get_path(&["wrap"]), Some(&Value::Bool(true)));
        } else {
            assert_eq!(parsed.config.get_path(&["wrap"]), None);
        }
        if directives.contains("{\"theme\":\"dark\"}") {
            assert_eq!(parsed.config.get_path(&["theme"]), None);
            assert_eq!(
                parsed.config.get_path(&["0", "theme"]),
                Some(&Value::String("dark".to_owned()))
            );
        }
    }
}

#[test]
fn builtin_preprocess_borrows_source_through_frontmatter_removal() {
    let prefix = "\u{feff}---\ntitle: Démo\n---\n \n";
    let body = "flowchart TD\n甲-->乙\n";
    let original = format!("{prefix}{body}");
    let result = preprocess_builtin(&original, Some("flowchart"), &OperationControl::new())
        .unwrap()
        .unwrap();
    assert_eq!(result.code().as_ptr(), original[prefix.len()..].as_ptr());
    assert_eq!(result.code(), body);
    assert_eq!(result.title.as_deref(), Some("Démo"));
    let original_len = original.len();
    let owned = result.into_owned();
    drop(original);
    assert_eq!(owned.code(), body);
    assert_eq!(
        owned.source.try_map_span(SourceSpan::new(0, body.len())),
        Some(SourceSpan::new(prefix.len(), original_len))
    );
}

#[cfg(feature = "editor-facts")]
#[test]
fn init_rewrite_uses_first_detector_namespace_without_scanning_the_diagram_tail() {
    let source = concat!(
        "%%{ init: {config: {mirrorActors: false, actorMargin: 17}, ",
        "sequence: {actorMargin: 17, mirrorActors: false}} }%%\n",
        "flowchart TD\nA-->B\n",
    );
    let detected = std::cell::Cell::new(0);
    let detector = |_: &str, _: &OperationControl| {
        detected.set(detected.get() + 1);
        Ok(Ok("sequence"))
    };
    let capture = preprocess_source_capture_controlled(
        source,
        &detector,
        &|_| false,
        Some("flowchart"),
        preprocess_policy(DirectiveRecoveryMode::Strict),
        SourceConfigCaptureMode::Collect,
        &OperationControl::new(),
    )
    .expect("first parse was not cancelled");
    let namespace = capture.source_config.legacy_init_namespace();
    let spans = [capture.source_config.directives()[0].full_span()];
    assert_eq!(namespace, Some("sequence"));
    assert_eq!(detected.get(), 1);
    let config = capture.into_result().expect("parsed override").config;

    let long_source = format!("{source}{}", "%% unrelated tail\n".repeat(64 * 1024));
    let control = OperationControl::new();
    control.cancel_after_checkpoints(128);
    let ordered = source_config_rewrite_order_controlled(
        &long_source,
        FrontmatterRewrite::Insert {
            frontmatter: None,
            config: config.as_value(),
        },
        &spans,
        namespace,
        1024,
        MAX_REWRITE_DEPTH,
        &control,
    )
    .expect("order capture must not scan the tail")
    .expect("order evidence");
    let (authored, admitted) = &ordered.directives[0];
    assert_eq!(admitted, config.as_value());
    let keys: Vec<_> = authored
        .view()
        .get("sequence")
        .expect("first detector's namespace")
        .entries()
        .map(|(key, _)| key)
        .collect();
    assert_eq!(keys, ["mirrorActors", "actorMargin"]);
    assert_eq!(detected.get(), 1);
}

#[test]
fn frontmatter_collection_text_preserves_source_order() {
    let mut source = String::from("---\nanchor: &ordered {z: 1, a: \"café\\n\"}\n");
    source.push_str("commented: # first comment\n");
    source.push_str(&"#\n".repeat(1056));
    source.push_str(
        "title: [*ordered, {y: false, b: null}]\ndisplayMode: *ordered\n---\nflowchart TD\nA-->B",
    );

    let assert_fields = |capture: FrontmatterCapture| {
        let processed = capture.result.expect("frontmatter parses");
        assert_eq!(
            processed.title.as_deref(),
            Some(r#"[{"z":1,"a":"café\n"},{"y":false,"b":null}]"#),
        );
        assert_eq!(
            processed.config.get_str("gantt.displayMode"),
            Some(r#"{"z":1,"a":"café\n"}"#),
        );
    };
    let control = OperationControl::new();
    let policy = PreprocessPolicy::new(
        CompatibilityPolicy::Mermaid12,
        DirectiveRecoveryMode::Strict,
        &MermaidConfig::empty_object(),
        &control,
    );
    assert_fields(
        process_frontmatter_controlled(
            &source,
            policy,
            &|_| false,
            #[cfg(feature = "editor-facts")]
            SourceConfigCaptureMode::Omit,
            &control,
        )
        .unwrap(),
    );
    #[cfg(feature = "editor-facts")]
    {
        let captured = process_frontmatter_controlled(
            &source,
            policy,
            &|_| false,
            SourceConfigCaptureMode::Collect,
            &control,
        )
        .unwrap();
        assert!(captured.keys.is_empty());
        assert_fields(captured);
    }
}

#[cfg(feature = "lean-presentation")]
#[test]
fn init_literal_key_preserves_theme_selection_and_color_error() {
    let engine = crate::MermaidEngine::new();
    let literal = r#""$serde_json::private::RawValue":"blue""#;
    let color = r#""primaryColor":"COLOR""#;
    for keys in [[literal, color], [color, literal]] {
        let source = format!(
            "%%{{init: {{theme: 'base', themeVariables: {{ {} }}}}}}%%\nflowchart TD\nA-->B",
            keys.join(", ")
        );
        let metadata = engine
            .parse_metadata_sync(&source.replace("COLOR", "#204080"))
            .unwrap();
        assert_eq!(metadata.effective_config.get_str("theme"), Some("base"));
        assert_eq!(
            metadata
                .effective_config
                .get_str("themeVariables.primaryColor"),
            Some("#204080")
        );

        let error = engine
            .parse_metadata_sync(&source.replace("COLOR", "not-a-color"))
            .unwrap_err();
        assert!(
            matches!(
                error,
                Error::ThemeColor(crate::theme_color::ColorError::UnsupportedFormat { ref input })
                    if input == "not-a-color"
            ),
            "{error}"
        );
    }
}

#[test]
fn comments_consume_preceding_blank_lines_but_preserve_following_blank_lines() {
    for (input, expected) in [
        ("first\n%% one\n\n%% two\nlast", "first\nlast"),
        ("first\n\n \t\n%% one\nlast", "first\nlast"),
        ("first\n%% one\n\nlast", "first\n\nlast"),
        ("first\n\nlast", "first\n\nlast"),
        ("first\n%% one\n \t\n%% two\n\nlast", "first\n\nlast"),
        ("first\n\n%% one", "first\n"),
        ("first %% inline\n\nlast", "first %% inline\n\nlast"),
        ("first\n\n%%\nlast", "first\n\n%%\nlast"),
        ("first\n\n%%", "first\n\n%%"),
        ("first\n\n%% \nlast", "first\nlast"),
        (
            "first\n\n%%{init: {}}%%\nlast",
            "first\n\n%%{init: {}}%%\nlast",
        ),
    ] {
        let mut source = PreprocessedSource::new(input);
        remove_mermaid_comments_controlled(
            &mut source,
            #[cfg(feature = "editor-facts")]
            false,
            &OperationControl::new(),
        )
        .expect("active operation");
        trim_source_start_controlled(source.mapped_mut(), &OperationControl::new())
            .expect("active operation");
        assert_eq!(source.text(), expected, "{input:?}");
    }
}

#[test]
fn comments_follow_ecmascript_whitespace_and_multiline_anchors() {
    for (input, expected) in [
        ("\u{feff}\n \t%% comment\nfirst", "first"),
        ("\u{feff}first", "first"),
        ("\u{0085}first", "\u{0085}first"),
        (
            "first\n\u{0085}%% comment\nlast",
            "first\n\u{0085}%% comment\nlast",
        ),
        ("first\n\u{feff} \n\u{3000}%% comment\nlast", "first\nlast"),
        ("first\u{2028}%% comment\nlast", "first\u{2028}last"),
        ("first\u{2029}%% comment\nlast", "first\u{2029}last"),
        ("first\n%% comment\u{2028}last\nend", "first\nend"),
    ] {
        let mut source = PreprocessedSource::new(input);
        remove_mermaid_comments_controlled(
            &mut source,
            #[cfg(feature = "editor-facts")]
            false,
            &OperationControl::new(),
        )
        .expect("active operation");
        trim_source_start_controlled(source.mapped_mut(), &OperationControl::new())
            .expect("active operation");
        assert_eq!(source.text(), expected, "{input:?}");
    }
}

#[cfg(any(feature = "lean-presentation", feature = "diagram-agentflow"))]
#[test]
fn preprocessing_retains_bom_column_only_for_the_original_parser_start() {
    for (input, expected_offset) in [
        ("flowchart TD\nA", (0, 0)),
        ("\u{feff}flowchart TD\nA", (0, 1)),
        ("\u{feff}flowchart TD\nA\n%% trailing comment", (0, 1)),
        ("\u{feff}  flowchart TD\nA", (0, 0)),
        ("\u{feff}%% leading comment\nflowchart TD\nA", (0, 0)),
    ] {
        let result = preprocess_builtin(input, Some("flowchart-v2"), &OperationControl::new())
            .unwrap()
            .unwrap();
        assert_eq!(
            result.source.parser_position_offset(),
            expected_offset,
            "{input:?}"
        );
    }
}

#[test]
fn preprocessing_keeps_unicode_spans_across_scan_chunks() {
    let prefix = " \u{3000}\nflowchart TD\nA[\"";
    let padding = "x".repeat(CONTROLLED_SCAN_CHECKPOINT_BYTES - prefix.len() - 1);
    for (suffix, expected_suffix) in [
        ("雪\"];\n", "雪\"];\n"),
        (
            "雪<br title=\"call\">#alpha;\"]\r\n%% trailing comment\n",
            "雪<br title='call'>ﬂ°alpha¶ß\"]\n",
        ),
    ] {
        let input = format!("{prefix}{padding}{suffix}");
        let result = preprocess_builtin(&input, Some("flowchart-v2"), &OperationControl::new())
            .unwrap()
            .unwrap();
        assert_eq!(
            result.code(),
            format!("flowchart TD\nA[\"{padding}{expected_suffix}")
        );
        let start = result.code().find('雪').unwrap();
        let original = input.find('雪').unwrap();
        let len = '雪'.len_utf8();
        assert_eq!(
            result
                .source
                .try_map_span(crate::SourceSpan::new(start, start + len)),
            Some(crate::SourceSpan::new(original, original + len)),
        );
    }

    let source = "x".repeat(CONTROLLED_SCAN_CHECKPOINT_BYTES * 4);
    let control = OperationControl::new();
    control.cancel_after_checkpoints(2);
    assert!(PreprocessMarkers::scan(&source, &control).is_err());
}

#[test]
fn comment_runs_preserve_original_utf8_spans_after_source_cleanup() {
    let input = concat!(
        "\u{feff}---\r\ntitle: Comments\r\n---\r\n",
        "%%{init: {flowchart: {htmlLabels: false}}}%%\r\n",
        "flowchart TD\r\nA[\"`first\r\n%% comment\r\n\r\n%% comment\r\nlast 雪`\"]\r\n",
    );
    for known_type in [None, Some("flowchart-v2")] {
        let result = preprocess_builtin(input, known_type, &OperationControl::new())
            .expect("active operation")
            .expect("source preprocessing");
        assert_eq!(result.title.as_deref(), Some("Comments"));
        assert_eq!(result.config.as_value()["flowchart"]["htmlLabels"], false);
        assert_eq!(result.code(), "flowchart TD\nA[\"`first\nlast 雪`\"]\n");
        for value in ["first", "last 雪"] {
            let start = result.code().find(value).expect("retained label text");
            let original_start = input.find(value).expect("original label text");
            assert_eq!(
                result
                    .source
                    .try_map_span(crate::SourceSpan::new(start, start + value.len())),
                Some(crate::SourceSpan::new(
                    original_start,
                    original_start + value.len(),
                )),
            );
        }
        let first = result.code().find("first").unwrap();
        let last = result.code().find("last 雪").unwrap() + "last 雪".len();
        assert_eq!(
            result
                .source
                .try_map_span(crate::SourceSpan::new(first, last)),
            None,
        );
    }
}

#[cfg(feature = "editor-facts")]
#[test]
fn comment_evidence_excludes_consumed_blank_lines() {
    let input = "first\n \t\n  %% 雪\n\n\u{feff}%% last\nlast";
    let mut source = PreprocessedSource::new(input);
    remove_mermaid_comments_controlled(&mut source, true, &OperationControl::new())
        .expect("active operation");
    assert_eq!(source.text(), "first\nlast");
    let comments = source
        .global_expected_syntax()
        .iter()
        .map(|expected| &input[expected.span.start..expected.span.end])
        .collect::<Vec<_>>();
    assert_eq!(comments, ["  %% 雪", "\u{feff}%% last"]);
}

#[test]
fn preprocess_keeps_entity_encoding_and_source_maps_on_both_parser_buffers() {
    for (header, diagram_type) in [
        ("agentflow-beta", "agentflow"),
        ("eventmodeling", "eventmodeling"),
    ] {
        let input = format!(
            "---\r\ntitle: Encoding\r\n---\r\n%% comment #35;\r\n{header}\r\nA[\"<span title=\"😀\">#35;</span>\"]\r\n"
        );
        for known_type in [None, Some(diagram_type)] {
            let control = OperationControl::new();
            let result = preprocess_builtin(&input, known_type, &control)
                .expect("active operation")
                .expect("built-in preprocessing");
            assert_eq!(result.title.as_deref(), Some("Encoding"));
            assert!(!result.code().contains("%% comment"));
            assert!(result.code().contains("title='😀'>ﬂ°°35¶ß</span>"));
            let with_comments = result.with_comments.as_ref().expect("family parser input");
            assert!(with_comments.text().contains("%% comment #35;"));
            assert!(with_comments.text().contains("title='😀'>#35;</span>"));

            let selected = select_family_parser_source_controlled(
                &input,
                result.source,
                result.with_comments,
                diagram_type,
                &MermaidConfig::empty_object(),
                &control,
            )
            .expect("active operation");
            assert!(selected.text().contains("%% comment ﬂ°°35¶ß"));
            assert!(selected.text().contains("title='😀'>ﬂ°°35¶ß</span>"));
            let emoji = selected.text().find('😀').expect("attribute value");
            let mapped = selected
                .try_map_span(crate::SourceSpan::new(emoji, emoji + '😀'.len_utf8()))
                .expect("original attribute span");
            assert_eq!(&input[mapped.start..mapped.end], "😀");
        }
    }
}

#[test]
fn builtin_preprocess_preserves_family_comments_without_a_full_registry() {
    for (header, diagram_type) in [
        ("agentflow-beta", "agentflow"),
        ("eventmodeling", "eventmodeling"),
    ] {
        let input = format!("{header}\n%% family comment\nNode");
        for known_type in [None, Some(diagram_type)] {
            let result = preprocess_builtin(&input, known_type, &OperationControl::new())
                .expect("active operation")
                .expect("built-in preprocessing");
            assert!(!result.code().contains("%% family comment"));
            assert!(
                result
                    .with_comments
                    .as_ref()
                    .expect("family parser input")
                    .text()
                    .contains("%% family comment")
            );
        }
    }
}

#[cfg(feature = "editor-facts")]
#[test]
fn captured_detection_panic_does_not_swallow_cancellation() {
    let control = OperationControl::new();
    let detector = |_text: &str, control: &OperationControl| {
        control.cancel();
        panic!("detector cancelled before panicking");
    };
    let result = preprocess_source_capture_controlled(
        "%%{init: {config: {htmlLabels: false}}}%%\nflowchart TD\nA-->B",
        &detector,
        &|_| false,
        None,
        preprocess_policy(DirectiveRecoveryMode::Strict),
        SourceConfigCaptureMode::Collect,
        &control,
    );
    assert!(matches!(result, Err(crate::OperationCancelled { .. })));
}

fn transformed(
    input: &str,
    transform: fn(&mut MappedSource<'_>, &OperationControl) -> OperationControlResult<()>,
) -> String {
    let control = OperationControl::new();
    let mut source = MappedSource::new_controlled(input, false, &control).unwrap();
    transform(&mut source, &control).unwrap();
    source.into_text()
}

#[test]
fn frontmatter_depth_ignores_brackets_in_yaml_comments_and_block_scalars() {
    let brackets = "[".repeat(MAX_DIAGRAM_NESTING_DEPTH + 1);
    for (body, expected_css) in [
        (format!("# {brackets}\nconfig:\n  theme: dark\n"), None),
        (
            format!("config:\n  theme: dark\n  themeCSS: |-\n    {brackets}\n"),
            Some(brackets.as_str()),
        ),
    ] {
        let input = format!("---\n{body}---\nerror\n");
        let result = preprocess_builtin(&input, Some("error"), &OperationControl::new())
            .expect("active operation")
            .expect("brackets in comments and scalars do not add YAML collections");

        assert_eq!(result.config.get_str("theme"), Some("dark"));
        assert_eq!(result.config.get_str("themeCSS"), expected_css);
        assert_eq!(result.code(), "error\n");
    }
}

#[test]
fn frontmatter_depth_rejects_actual_flow_and_block_collections() {
    let depth = MAX_DIAGRAM_NESTING_DEPTH + 1;
    for body in [
        format!(
            "config:\n  values: {}0{}\n",
            "[".repeat(depth),
            "]".repeat(depth)
        ),
        format!("config:\n  values:\n    {}0\n", "- ".repeat(depth)),
    ] {
        let input = format!("---\n{body}---\nerror\n");
        let error = preprocess_builtin(&input, Some("error"), &OperationControl::new())
            .expect("active operation")
            .expect_err("real collection depth remains bounded by the YAML parser");
        let Error::InvalidFrontMatterYaml { message, .. } = error else {
            panic!("unexpected frontmatter error: {error}");
        };
        assert!(
            message.contains("recursion limit exceeded")
                || message.contains("config nesting exceeds"),
            "unexpected YAML error: {message}"
        );
    }
}

#[test]
fn controlled_frontmatter_apis_preserve_existing_block_semantics() {
    for (source, expected_block) in [
        ("---\ntitle: Demo\n---\nflowchart TD\n", true),
        (" \t--- \r\n \ttitle: Demo\r\n \t---\r\nflowchart TD", true),
        (
            "\u{2003}---\n\u{2003}title: Demo\n\u{2003}---\nflowchart TD",
            true,
        ),
        ("---\r\r\ntitle: Demo\r\n---\r\r\nflowchart TD", true),
        ("---\rtitle: Demo\r---\rflowchart TD", true),
        ("---\ntitle: Demo\n--- \u{2003}\nflowchart TD", true),
        ("---\ntitle: Demo\n---", false),
        ("--- trailing\ntitle: Demo\n---\nflowchart TD", false),
        ("---\ntitle: Demo\n \t---\nflowchart TD", false),
        ("---", false),
    ] {
        let control = OperationControl::new();
        let controlled = split_frontmatter_block_controlled(source, &control)
            .expect("an active parse control must not cancel");
        let wrapped = split_frontmatter_block(source);

        assert_eq!(controlled.is_some(), expected_block, "source: {source:?}");
        assert_eq!(
            controlled.is_some(),
            wrapped.is_some(),
            "source: {source:?}"
        );
        if let (Some(controlled), Some(wrapped)) = (controlled, wrapped) {
            assert_eq!(controlled.full, wrapped.full, "source: {source:?}");
            assert_eq!(controlled.body, wrapped.body, "source: {source:?}");
            assert_eq!(controlled.indent, wrapped.indent, "source: {source:?}");
            assert_eq!(
                controlled.dedented_body, wrapped.dedented_body,
                "source: {source:?}"
            );
            assert_eq!(controlled.stripped, wrapped.stripped, "source: {source:?}");

            let location = locate_frontmatter_block_controlled(source, &OperationControl::new())
                .expect("an active parse control must not cancel")
                .expect("a split block must have a location");
            assert_eq!(location.full, controlled.full, "source: {source:?}");
            assert_eq!(location.body, controlled.body, "source: {source:?}");
            assert_eq!(location.indent, controlled.indent, "source: {source:?}");
            assert_eq!(location.stripped, controlled.stripped, "source: {source:?}");
            assert_eq!(&source[location.full.end..], controlled.stripped);
        }
    }
}

#[test]
fn frontmatter_matches_upstream_greedy_whitespace_and_lazy_fences() {
    for (source, indent, body, stripped) in [
        ("---\n\n---\n\nMORE\n---\n", "", "---\n\nMORE", ""),
        (
            "---\r\n\r\n---\n\r\nMORE\r\n---\r\n",
            "",
            "---\n\r\nMORE",
            "",
        ),
        ("---\n\n\n---\ngraph TD\n", "", "", "graph TD\n"),
        (
            "---\ntitle: x\n---\n \t\n  graph TD\n",
            "",
            "title: x",
            "  graph TD\n",
        ),
        (
            "---\r\r\ntitle: Demo\r\n---\r\r\nflowchart TD",
            "",
            "title: Demo",
            "flowchart TD",
        ),
        (
            "\u{feff}---\n\u{feff}title: x\n\u{feff}---\ngraph TD",
            "\u{feff}",
            "\u{feff}title: x",
            "graph TD",
        ),
        (
            "---\ntitle: |\n  ---\n  still the body\n---\ngraph TD",
            "",
            "title: |\n  ---\n  still the body",
            "graph TD",
        ),
    ] {
        let block = locate_frontmatter_block_controlled(source, &OperationControl::new())
            .unwrap()
            .unwrap();
        assert_eq!(block.indent, indent, "{source:?}");
        assert_eq!(
            &source[block.body.start..block.body.end],
            body,
            "{source:?}"
        );
        assert_eq!(block.stripped, stripped, "{source:?}");
        assert_eq!(block.full.end, source.len() - stripped.len());
    }
    for source in [
        "---\ntitle: x\n---",
        "---\ntitle: x\n---   ",
        "\u{0085}---\ntitle: x\n---\ngraph TD",
        "----\ntitle: x\n----\ngraph TD",
    ] {
        assert!(
            locate_frontmatter_block_controlled(source, &OperationControl::new())
                .unwrap()
                .is_none(),
            "{source:?}"
        );
    }
}

#[test]
fn frontmatter_distinguishes_adjacent_fences_from_a_blank_body() {
    for newline in ["\n", "\r\n", "\r"] {
        let source = format!("---{newline}---{newline}");
        assert!(split_frontmatter_block(&source).is_none(), "{source:?}");

        let source = format!("---{newline}{newline}---{newline}");
        let block = split_frontmatter_block(&source).expect("an actual blank line forms a body");
        let body_start = 3 + newline.len();
        assert_eq!(
            block.body,
            FrontmatterByteSpan {
                start: body_start,
                end: body_start,
            },
            "{source:?}"
        );
        assert_eq!(block.full.end, source.len(), "{source:?}");
    }
}

#[test]
fn frontmatter_whitespace_only_input_is_scanned_and_cancellable() {
    for line in [" \n", " \r\n"] {
        let source = format!("---{}", line.repeat(16_000));
        assert!(
            locate_frontmatter_block_controlled(&source, &OperationControl::new())
                .unwrap()
                .is_none()
        );
        let control = OperationControl::new();
        control.cancel_after_checkpoints(3);
        assert!(locate_frontmatter_block_controlled(&source, &control).is_err());
    }
}

#[test]
fn controlled_frontmatter_split_preserves_indented_body_bytes() {
    for newline in ["\n", "\r\n"] {
        let opening = format!("  ---{newline}");
        let body = format!("  title: 雪😀{newline}  config:{newline}    theme: dark");
        let closing = format!("{newline}  ---{newline}  {newline}");
        let diagram = "  flowchart TD";
        let source = format!("{opening}{body}{closing}{diagram}");
        let block = split_frontmatter_block_controlled(&source, &OperationControl::new())
            .expect("an active parse control must not cancel")
            .expect("frontmatter block");

        assert_eq!(block.indent, "  ");
        assert_eq!(
            block.body,
            FrontmatterByteSpan {
                start: opening.len(),
                end: opening.len() + body.len(),
            }
        );
        assert_eq!(block.full.end, opening.len() + body.len() + closing.len());
        assert_eq!(
            block.dedented_body.as_ref(),
            format!("title: 雪😀{newline}config:{newline}  theme: dark")
        );
        assert_eq!(block.stripped, diagram);
    }
}

#[test]
fn controlled_frontmatter_split_preserves_bare_cr_body_bytes() {
    let source = "  ---\r  title: Demo\r  config:\r    theme: dark\r  ---\rflowchart TD";
    let block = split_frontmatter_block_controlled(source, &OperationControl::new())
        .expect("an active parse control must not cancel")
        .expect("frontmatter block");

    assert_eq!(block.indent, "  ");
    assert_eq!(
        &source[block.body.start..block.body.end],
        "  title: Demo\r  config:\r    theme: dark"
    );
    assert_eq!(block.dedented_body, "title: Demo\rconfig:\r  theme: dark");
    assert_eq!(block.stripped, "flowchart TD");
}

#[test]
fn controlled_frontmatter_split_preserves_long_opening_body_and_indent_semantics() {
    let indent = " ".repeat(8 * 1024);
    let value = "x".repeat(8 * 1024);
    let indented_body = format!("{indent}title: {value}");
    let source = format!("{indent}---\n{indented_body}\n{indent}---\nflowchart TD");
    let block = split_frontmatter_block_controlled(&source, &OperationControl::new())
        .expect("an active parse control must not cancel")
        .expect("frontmatter block");

    let dedented_body = format!("title: {value}");
    assert_eq!(block.indent, indent.as_str());
    assert_eq!(
        &source[block.body.start..block.body.end],
        indented_body.as_str()
    );
    assert_eq!(block.dedented_body.as_ref(), dedented_body.as_str());
    assert_eq!(block.stripped, "flowchart TD");
}

#[test]
fn frontmatter_location_cancels_deterministically_on_a_long_opening_line() {
    let indent = " ".repeat(16 * 1024);
    let source = format!("{indent}---\n{indent}---\nflowchart TD");
    let control = OperationControl::new();
    control.cancel_after_checkpoints(2);

    assert!(locate_frontmatter_block_controlled(&source, &control).is_err());
}

#[test]
fn frontmatter_location_cancels_deterministically_on_a_long_body() {
    let source = format!("---\n{}\n---\nflowchart TD", "x".repeat(16 * 1024));
    let control = OperationControl::new();
    control.cancel_after_checkpoints(2);

    assert!(locate_frontmatter_block_controlled(&source, &control).is_err());
}

#[test]
fn frontmatter_location_cancels_deterministically_on_a_long_closing_line() {
    let source = format!(
        "---\ntitle: Demo\n---{}\nflowchart TD",
        " ".repeat(16 * 1024)
    );
    let control = OperationControl::new();
    control.cancel_after_checkpoints(2);

    assert!(locate_frontmatter_block_controlled(&source, &control).is_err());
}

#[test]
fn frontmatter_dedent_cancels_deterministically_on_a_long_indented_body() {
    let body = format!("  {}", "x".repeat(16 * 1024));
    let control = OperationControl::new();
    control.cancel_after_checkpoints(2);

    assert!(dedent_frontmatter_body_controlled(&body, "  ", &control).is_err());
}

#[test]
fn controlled_frontmatter_yaml_fields_match_the_legacy_wrapper() {
    let yaml = "title: Demo\nconfig:\n  theme: dark\n";
    let controlled = parse_frontmatter_yaml_fields_controlled(yaml, &OperationControl::new())
        .expect("an active parse control must not cancel")
        .expect("valid frontmatter YAML");

    assert_eq!(controlled, parse_frontmatter_yaml_fields(yaml).unwrap());

    let cancelled = OperationControl::new();
    cancelled.cancel();
    assert!(parse_frontmatter_yaml_fields_controlled(yaml, &cancelled).is_err());
}

#[test]
fn bounded_frontmatter_yaml_fields_honor_caller_materialization_limits() {
    let result = parse_frontmatter_yaml_fields_bounded_controlled(
        "values: [one, two, three, four]\n",
        1024,
        16,
        8,
        &OperationControl::new(),
    )
    .expect("an active parse control must not cancel");

    let error = result.expect_err("the caller budget must reject materialization");
    assert!(error.contains("safe materialization budget"));
}

#[cfg(feature = "editor-facts")]
fn capture_source_config(input: &str) -> PreprocessCaptureOutcome<'_> {
    let detector =
        |text: &str, control: &OperationControl| {
            Ok(crate::detect::detect_builtin_controlled(
                text,
                CompatibilityPolicy::default(),
                control,
            )?
            .map(|fact| fact.id))
        };
    preprocess_source_capture_controlled(
        input,
        &detector,
        &|_| false,
        Some("flowchart-v2"),
        preprocess_policy(DirectiveRecoveryMode::RecoverLine),
        SourceConfigCaptureMode::Collect,
        &OperationControl::new(),
    )
    .expect("an active parse control must not cancel")
}

#[cfg(feature = "editor-facts")]
#[test]
fn source_config_evidence_maps_crlf_unicode_and_indentation_to_original_source() {
    let source = concat!(
        "\u{feff}  ---\r\n",
        "  title: 图\r\n",
        "  config:\r\n",
        "    flowchart:\r\n",
        "      \"htmlLabels\": false\r\n",
        "  ---\r\n",
        "%%{ initialize: { flowchart: { 'htmlLabels': false } } }%%\r\n",
        "flowchart TD\r\n",
        "A-->B\r\n",
    );
    let captured = capture_source_config(source);
    assert!(matches!(
        &captured.outcome,
        PreprocessCaptureResult::Ready(_)
    ));
    let evidence = captured.source_config;

    let frontmatter = evidence.frontmatter().expect("frontmatter evidence");
    assert_eq!(frontmatter.indent(), "  ");
    assert!(
        source[frontmatter.full_span().start..frontmatter.full_span().end].starts_with("  ---\r\n")
    );
    let directives = evidence.directives();
    assert_eq!(directives.len(), 1);
    assert_eq!(directives[0].order(), 0);
    assert_eq!(directives[0].keyword(), "initialize");
    let keyword = directives[0].keyword_span();
    assert_eq!(&source[keyword.start..keyword.end], "initialize");

    let frontmatter_key = evidence
        .keys()
        .iter()
        .find(|key| {
            key.origin() == SourceConfigOrigin::Frontmatter
                && key.matches_path(&["config", "flowchart", "htmlLabels"])
        })
        .expect("frontmatter htmlLabels evidence");
    assert_eq!(
        frontmatter_key.path_segments().collect::<Vec<_>>(),
        ["config", "flowchart", "htmlLabels"]
    );
    assert_eq!(
        &source[frontmatter_key.span().start..frontmatter_key.span().end],
        "htmlLabels"
    );
    let directive_key = evidence
        .keys()
        .iter()
        .find(|key| {
            key.origin() == SourceConfigOrigin::Directive { directive_index: 0 }
                && key.matches_path(&["flowchart", "htmlLabels"])
        })
        .expect("directive htmlLabels evidence");
    assert_eq!(
        &source[directive_key.span().start..directive_key.span().end],
        "htmlLabels"
    );
    assert!(frontmatter_key.order() < directive_key.order());
    assert!(evidence.rewrite_safe());
}

#[cfg(feature = "editor-facts")]
#[test]
fn json5_evidence_omits_escaped_and_array_nested_keys_without_disabling_rewrite() {
    let source = concat!(
        r#"%%{init: { flowchart: { "html\u004cabels": false }, values: [{ htmlLabels: false }] }}%%"#,
        "\nflowchart TD\nA-->B\n",
    );
    let captured = capture_source_config(source);
    assert!(matches!(
        &captured.outcome,
        PreprocessCaptureResult::Ready(_)
    ));
    let evidence = captured.source_config;

    assert!(evidence.rewrite_safe());
    assert!(
        evidence
            .keys()
            .iter()
            .any(|key| key.matches_path(&["flowchart"]))
    );
    assert!(!evidence.keys().iter().any(|key| {
        key.matches_path(&["flowchart", "htmlLabels"])
            || key.matches_path(&["values", "htmlLabels"])
    }));
}

#[cfg(feature = "editor-facts")]
#[test]
fn source_config_evidence_retains_first_yaml_error_and_later_directive_facts() {
    let source = concat!(
        "---\n",
        "config:\n",
        "  flowchart:\n",
        "    htmlLabels: false\n",
        "  broken: [\n",
        "---\n",
        "%%{ initialize: { lazyLoadedDiagrams: true } }%%\n",
        "flowchart TD\nA-->B\n",
    );
    let captured = capture_source_config(source);
    assert!(matches!(
        &captured.outcome,
        PreprocessCaptureResult::Failed(Error::InvalidFrontMatterYaml { .. })
    ));
    assert!(!captured.source_config.rewrite_safe());
    assert!(captured.source_config.keys().iter().any(|key| {
        key.origin() == SourceConfigOrigin::Frontmatter
            && key.matches_path(&["config", "flowchart", "htmlLabels"])
    }));
    let directive = captured
        .source_config
        .directives()
        .iter()
        .find(|directive| directive.keyword() == "initialize")
        .expect("later directive evidence survives the YAML error");
    let span = directive.keyword_span();
    assert_eq!(&source[span.start..span.end], "initialize");
    assert!(captured.source_config.keys().iter().any(|key| {
        matches!(key.origin(), SourceConfigOrigin::Directive { .. })
            && key.matches_path(&["lazyLoadedDiagrams"])
    }));
}

#[cfg(feature = "editor-facts")]
#[test]
fn source_config_evidence_retains_later_directives_after_a_directive_budget_error() {
    let nested = format!(
        "{}true{}",
        "{".repeat(MAX_DIAGRAM_NESTING_DEPTH + 1),
        "}".repeat(MAX_DIAGRAM_NESTING_DEPTH + 1)
    );
    let source = format!(
        "%%{{init: {nested}}}%%\n%%{{initialize: {{ theme: 'dark' }} }}%%\nflowchart TD\nA-->B\n"
    );
    let captured = capture_source_config(&source);
    assert!(matches!(
        &captured.outcome,
        PreprocessCaptureResult::Failed(Error::InvalidDirectiveJson { .. })
    ));
    assert_eq!(captured.source_config.directives().len(), 2);
    assert_eq!(captured.source_config.directives()[0].keyword(), "init");
    assert_eq!(
        captured.source_config.directives()[1].keyword(),
        "initialize"
    );
    assert!(!captured.source_config.rewrite_safe());
}

#[cfg(feature = "editor-facts")]
#[test]
fn incomplete_directive_capture_stops_after_the_keyword() {
    let nested = format!(
        "{}true{}",
        "{".repeat(MAX_DIAGRAM_NESTING_DEPTH + 1),
        "}".repeat(MAX_DIAGRAM_NESTING_DEPTH + 1)
    );
    let source = format!("%%{{ initialize: {nested}\nflowchart TD\nA-->B\n");
    let captured = capture_source_config(&source);

    assert!(matches!(
        &captured.outcome,
        PreprocessCaptureResult::Ready(_)
    ));
    let directive = &captured.source_config.directives()[0];
    assert_eq!(directive.keyword(), "initialize");
    assert!(!directive.complete());
    assert!(captured.source_config.keys().is_empty());
    assert!(!captured.source_config.rewrite_safe());
}

#[cfg(feature = "editor-facts")]
#[test]
fn source_config_evidence_weight_does_not_scale_with_unrelated_diagram_body() {
    let prefix = "%%{init: { theme: 'dark' }}%%\nflowchart TD\n";
    let small = capture_source_config(&format!("{prefix}A-->B\n")).source_config;
    let large_source = format!("{prefix}{}", "A-->B\n".repeat(16_384));
    let large = capture_source_config(&large_source).source_config;

    assert_eq!(small, large);
    assert_eq!(
        small.estimated_owned_heap_bytes(),
        large.estimated_owned_heap_bytes()
    );
    assert!(large.estimated_owned_heap_bytes() < large_source.len() / 100);
}

#[cfg(feature = "editor-facts")]
#[test]
fn source_config_evidence_paths_remain_linear_for_deep_wide_json5() {
    let mut config = String::new();
    for depth in 0..64 {
        config.push_str(&format!("level{depth}:{{"));
    }
    config.push_str(&"repeated:0,".repeat(2_048));
    config.push_str("tail:1");
    config.push_str(&"}".repeat(64));
    let source = format!("%%{{init: {{{config}}}}}%%\nflowchart TD\nA-->B\n");

    let captured = capture_source_config(&source);
    assert!(matches!(
        &captured.outcome,
        PreprocessCaptureResult::Ready(_)
    ));
    assert!(captured.source_config.keys().len() > 2_048);
    assert!(
        captured.source_config.estimated_owned_heap_bytes() < source.len().saturating_mul(64),
        "shared path prefixes must keep retained evidence proportional to source bytes"
    );
}

#[cfg(feature = "editor-facts")]
#[test]
fn source_config_evidence_drops_unneeded_frontmatter_field_values() {
    let small =
        capture_source_config("---\nnotes: small\n---\nflowchart TD\nA-->B\n").source_config;
    let large = capture_source_config(&format!(
        "---\nnotes: \"{}\"\n---\nflowchart TD\nA-->B\n",
        "x".repeat(256 * 1024)
    ))
    .source_config;

    assert!(small.frontmatter().unwrap().config_replacement().is_none());
    assert!(large.frontmatter().unwrap().config_replacement().is_none());
    assert_eq!(
        small.estimated_owned_heap_bytes(),
        large.estimated_owned_heap_bytes()
    );
}

#[cfg(feature = "editor-facts")]
#[test]
fn frontmatter_config_admission_preserves_config_order_evidence() {
    let captured = capture_source_config(concat!(
        "---\nconfig:\n",
        "  flowchart:\n",
        "    maxEdges: 5\n",
        "    curve: linear\n",
        "  sankey:\n",
        "    nodeColors: {Output.Node: 'rgb(1 2 3 / 50%)'}\n",
        "  treeView:\n",
        "    filenameIcons: {WidgetFontFamily: 'fa:bell', README.md: false}\n",
        "---\nflowchart TD\nA-->B\n",
    ));
    let replacement = captured
        .source_config
        .frontmatter()
        .expect("frontmatter evidence")
        .config_replacement()
        .expect("authored config order retained");
    let order = source_config_rewrite_order_controlled(
        "",
        FrontmatterRewrite::Replace {
            frontmatter: replacement,
            config: &json!({}),
        },
        &[],
        None,
        1024,
        MAX_REWRITE_DEPTH,
        &OperationControl::new(),
    )
    .unwrap()
    .unwrap()
    .frontmatter_config
    .unwrap()
    .value;
    assert_eq!(order["flowchart"]["maxEdges"], 5);
    assert_eq!(
        order["treeView"]["filenameIcons"]["README.md"].as_bool(),
        Some(false)
    );

    let admitted = captured.into_result().expect("admitted configuration");
    assert_eq!(
        admitted.config.as_value(),
        &json!({
            "flowchart": {"curve": "linear"},
            "sankey": {"nodeColors": {"Output.Node": "rgb(1 2 3 / 50%)"}},
            "treeView": {"filenameIcons": {"WidgetFontFamily": "fa:bell"}}
        })
    );
}

#[cfg(feature = "editor-facts")]
#[test]
fn frontmatter_rewrite_safety_is_local_to_the_config_value() {
    let commented_without_config = capture_source_config(concat!(
        "---\n",
        "# keep this comment\n",
        "title: Demo\n",
        "---\n",
        "%%{init: { theme: 'dark' }}%%\n",
        "flowchart TD\nA-->B\n",
    ))
    .source_config;
    assert!(commented_without_config.rewrite_safe());
    assert!(
        !commented_without_config
            .frontmatter()
            .expect("frontmatter")
            .rewrite_safe()
    );

    let commented_with_config = capture_source_config(concat!(
        "---\n",
        "# keep this comment\n",
        "config:\n",
        "  theme: default\n",
        "---\n",
        "%%{init: { theme: 'dark' }}%%\n",
        "flowchart TD\nA-->B\n",
    ))
    .source_config;
    assert!(commented_with_config.rewrite_safe());
    assert!(
        commented_with_config
            .frontmatter()
            .expect("frontmatter")
            .config_replacement()
            .is_some()
    );
    let commented_config_value = capture_source_config(concat!(
        "---\nconfig:\n  # keep\n  theme: default\n---\n",
        "%%{init: { theme: 'dark' }}%%\nflowchart TD\nA-->B\n",
    ));
    assert!(!commented_config_value.source_config.rewrite_safe());
}

#[test]
fn normalize_crlf_matches_mermaid_line_ending_cleanup() {
    assert_eq!(
        transformed("flowchart TD\r\nA-->B\rC-->D\n", normalize_crlf_controlled),
        "flowchart TD\nA-->B\nC-->D\n"
    );
    assert_eq!(transformed("\r\r\n\n", normalize_crlf_controlled), "\n\n\n");
}

#[test]
fn normalize_html_tag_attributes_matches_mermaid_cleanup_shape() {
    assert_eq!(
        transformed(
            r#"<span title="A" data-empty="">Label</span><br disabled="yes">"#,
            normalize_html_tag_attributes_like_upstream_controlled,
        ),
        r#"<span title='A' data-empty=''>Label</span><br disabled='yes'>"#
    );
    assert_eq!(
        transformed(
            r#"<é title="A"><_x value="B"><1 n="C">"#,
            normalize_html_tag_attributes_like_upstream_controlled,
        ),
        r#"<é title="A"><_x value='B'><1 n='C'>"#
    );
    assert_eq!(
        transformed(
            r#"<span a="x" title="A>B">"#,
            normalize_html_tag_attributes_like_upstream_controlled,
        ),
        r#"<span a='x' title="A>B">"#
    );
    assert_eq!(
        transformed(
            r#"<<span title="A">"#,
            normalize_html_tag_attributes_like_upstream_controlled,
        ),
        r#"<<span title='A'>"#
    );
}

#[test]
fn normalize_html_attribute_quotes_keep_exact_unicode_source_spans() {
    let original = r#"flowchart TD
A["<span title="😀">Label</span>"]
"#;
    let control = OperationControl::new();
    let mut source = MappedSource::new_controlled(original, false, &control).unwrap();
    normalize_html_tag_attributes_like_upstream_controlled(&mut source, &control).unwrap();

    assert!(source.text().contains("title='😀'"));
    let emoji = source.text().find('😀').unwrap();
    let mapped = source
        .try_map_span(crate::SourceSpan::new(emoji, emoji + '😀'.len_utf8()))
        .expect("normalized attribute value span");
    assert_eq!(&original[mapped.start..mapped.end], "😀");
}

#[test]
fn encode_entity_placeholders_matches_mermaid_ascii_word_shape() {
    assert_eq!(
        transformed(
            "Hello #there; #andHere;#77653;",
            encode_mermaid_entities_like_upstream_controlled,
        ),
        "Hello ﬂ°there¶ß ﬂ°andHere¶ßﬂ°°77653¶ß"
    );
    assert_eq!(
        transformed(
            "style this; is ; everything :something#not-nothing; and this too;",
            encode_mermaid_entities_like_upstream_controlled,
        ),
        "style this; is ; everything :something#not-nothing; and this too"
    );
    assert_eq!(
        transformed(
            "classDef this; is ; everything :something#not-nothing; and this too;",
            encode_mermaid_entities_like_upstream_controlled,
        ),
        "classDef this; is ; everything :something#not-nothing; and this too"
    );
    assert_eq!(
        transformed(
            "style a fill:#fff; style b fill:#000;",
            encode_mermaid_entities_like_upstream_controlled,
        ),
        "style a fill:ﬂ°fff¶ß style b fill:#000"
    );
    assert_eq!(
        transformed(
            "style a fill: #fff;",
            encode_mermaid_entities_like_upstream_controlled,
        ),
        "style a fill: ﬂ°fff¶ß"
    );
    assert_eq!(
        transformed(
            r#"style a fill:#fff,font-family:"a;b""#,
            encode_mermaid_entities_like_upstream_controlled,
        ),
        r#"style a fill:#fff,font-family:"a;b""#,
    );
    assert_eq!(
        transformed(
            "#é; #+123; #has-dash;",
            encode_mermaid_entities_like_upstream_controlled,
        ),
        "#é; #+123; #has-dash;"
    );
}

#[test]
fn sanitize_directive_handles_deep_values_with_small_stack() {
    const DEPTH: usize = 2_048;
    let mut value = deep_directive_value(DEPTH, Value::String("<blocked>".to_string()));

    let handle = std::thread::Builder::new()
        .name("preprocess-deep-directive-sanitize".to_string())
        .stack_size(64 * 1024)
        .spawn(move || {
            sanitize_directive(&mut value);
            let leaf = deep_directive_leaf(&value, DEPTH)
                .and_then(Value::as_str)
                .map(str::to_owned);
            crate::json_value::drop_value_nonrecursive(value);
            assert_eq!(leaf.as_deref(), Some("<blocked>"));
        })
        .expect("spawn deep directive sanitizer test");
    handle
        .join()
        .expect("deep directive sanitizer should finish without stack overflow");
}

#[test]
fn sanitize_directive_replaces_unbalanced_css_like_mermaid() {
    let mut value = json!({
        "themeCSS": "} * { background: red }",
        "fontFamily": "valid { nested: value; }",
        "railroad": {
            "fontFamily": "missing { close"
        },
        "flowchart": {
            "fontFamily": "misplaced",
            "altFontFamily": "missing { close"
        }
    });

    sanitize_directive(&mut value);

    assert_eq!(
        value["themeCSS"],
        Value::String("{ /* ERROR: Unbalanced CSS */ }".to_string())
    );
    assert_eq!(value["fontFamily"], "valid { nested: value; }");
    assert_eq!(
        value["railroad"]["fontFamily"],
        Value::String("{ /* ERROR: Unbalanced CSS */ }".to_string())
    );
    assert!(value["flowchart"].get("fontFamily").is_none());
    assert!(value["flowchart"].get("altFontFamily").is_none());
}

#[test]
fn sanitize_directive_leaves_theme_values_for_shared_source_admission() {
    let mut value = json!({
        "gitGraph": {"mainBranchName": "host<br>override"},
        "themeVariables": {
            "primaryColor": "#123456",
            "secondaryColor": "rgb(1, 2, 3)",
            "tertiaryColor": "url(javascript:alert(1))",
            "noteBkgColor": "hsl(120, 50%, 25.5%)",
            "noteTextColor": "red-blue"
        }
    });

    sanitize_directive(&mut value);

    assert_eq!(value["gitGraph"]["mainBranchName"], "host<br>override");
    assert_eq!(value["themeVariables"]["primaryColor"], "#123456");
    assert_eq!(value["themeVariables"]["secondaryColor"], "rgb(1, 2, 3)");
    assert_eq!(
        value["themeVariables"]["tertiaryColor"],
        "url(javascript:alert(1))"
    );
    assert_eq!(
        value["themeVariables"]["noteBkgColor"],
        "hsl(120, 50%, 25.5%)"
    );
    assert_eq!(value["themeVariables"]["noteTextColor"], "red-blue");
}

#[test]
fn sanitize_directive_uses_generated_config_shape_for_all_value_kinds() {
    let mut value = json!({
        "notAConfigKey": "removed",
        "theme": null,
        "prototype": "removed",
        "constructor": "removed",
        "deterministicIDSeed": "accepted undefined key",
        "sequence": {
            "messageFont": "accepted function key",
            "unknownNestedKey": true
        },
        "secure": ["theme"],
        "flowchart": {
            "secure": ["htmlLabels"],
            "htmlLabels": false
        }
    });

    sanitize_directive(&mut value);

    assert_eq!(
        value,
        json!({
            "deterministicIDSeed": "accepted undefined key",
            "sequence": {
                "messageFont": "accepted function key"
            },
            "flowchart": {
                "htmlLabels": false
            }
        })
    );
}

#[test]
fn sanitize_directive_keeps_mermaid_12_4_layered_options() {
    let mut value = json!({
        "layout": "layered",
        "layered": {
            "edgeRouting": "curved",
            "lineHops": false,
            "__proto__": {"edgeRouting": "linear"},
            "unknownLayeredKey": 1
        }
    });
    sanitize_directive(&mut value);
    assert_eq!(
        value,
        json!({
            "layout": "layered",
            "layered": {"edgeRouting": "curved", "lineHops": false}
        })
    );
}

#[test]
fn sanitize_directive_preserves_valid_dictionary_entries() {
    let mut value = json!({
        "sankey": {
            "nodeColors": {
                "shortHex": "#abc",
                "alphaHex": "#12345678",
                "rgb": "rgb(0, 10%, 255)",
                "hsl": "hsl(120, 50%, 25.5%)",
                "named": "rebeccapurple"
            }
        },
        "treeView": {
            "filenameIcons": {
                "Makefile": "cmake",
                "README.md": "fa:bell"
            },
            "extensionIcons": {
                ".ts": "logos:typescript-icon",
                ".txt": "none"
            }
        }
    });

    sanitize_directive(&mut value);

    assert_eq!(value["sankey"]["nodeColors"]["shortHex"], "#abc");
    assert_eq!(value["sankey"]["nodeColors"]["alphaHex"], "#12345678");
    assert_eq!(value["sankey"]["nodeColors"]["rgb"], "rgb(0, 10%, 255)");
    assert_eq!(value["sankey"]["nodeColors"]["hsl"], "hsl(120, 50%, 25.5%)");
    assert_eq!(value["sankey"]["nodeColors"]["named"], "rebeccapurple");
    assert_eq!(value["treeView"]["filenameIcons"]["README.md"], "fa:bell");
    assert_eq!(
        value["treeView"]["extensionIcons"][".ts"],
        "logos:typescript-icon"
    );
}

#[test]
fn sanitize_directive_removes_invalid_dictionary_values() {
    let mut value = json!({
        "sankey": {
            "nodeColors": {
                "valid": "#ff0000",
                "short": "#12",
                "function": "url(javascript:alert(1))",
                "wrongType": 42
            }
        },
        "treeView": {
            "filenameIcons": {
                "valid": "docker",
                "markup": "<script>alert(1)</script>",
                "wrongType": false
            },
            "extensionIcons": {
                ".ts": "logos:typescript-icon",
                ".css": "not a valid name",
                ".json": "one:two:three"
            }
        }
    });

    sanitize_directive(&mut value);

    assert_eq!(value["sankey"]["nodeColors"], json!({ "valid": "#ff0000" }));
    assert_eq!(
        value["treeView"]["filenameIcons"],
        json!({ "valid": "docker" })
    );
    assert_eq!(
        value["treeView"]["extensionIcons"],
        json!({ ".ts": "logos:typescript-icon" })
    );
}

#[test]
fn sanitize_directive_removes_suspicious_dictionary_keys() {
    let mut value = json!({
        "sankey": {
            "nodeColors": {
                "__proto__hack": "red",
                "prototype": "green",
                "constructor.js": "blue",
                "safe": "black"
            }
        },
        "treeView": {
            "filenameIcons": {
                "__proto__hack": "docker",
                "prototype.ts": "docker",
                "constructor.js": "docker",
                "a.ts": "docker"
            }
        }
    });

    sanitize_directive(&mut value);

    assert_eq!(value["sankey"]["nodeColors"], json!({ "safe": "black" }));
    assert_eq!(
        value["treeView"]["filenameIcons"],
        json!({ "a.ts": "docker" })
    );
}

#[test]
fn sanitize_directive_validates_dictionary_arrays_like_javascript_objects() {
    let mut value = json!({
        "sankey": {
            "nodeColors": ["#ff0000", "url(javascript:alert(1))", 42]
        },
        "treeView": {
            "extensionIcons": ["logos:typescript-icon", "not a valid name", false]
        }
    });

    sanitize_directive(&mut value);

    assert_eq!(
        value["sankey"]["nodeColors"],
        json!(["#ff0000", null, null])
    );
    assert_eq!(
        value["treeView"]["extensionIcons"],
        json!(["logos:typescript-icon", null, null])
    );
}

#[test]
fn sanitize_directive_reserves_literal_dictionary_keys_only_at_family_paths() {
    let mut value = json!({
        "sankey": [[{"nodeColors": {"Intake.Node": "rebeccapurple"}}]],
        "treeView": [[{"filenameIcons": {"WidgetFontFamily": "fa:bell", "Makefile": "none"}}]],
        "flowchart": {"nodeColors": {"Intake.Node": "blue", "htmlLabels": false}}
    });

    sanitize_directive(&mut value);

    assert_eq!(
        value,
        json!({
            "sankey": [[{"nodeColors": {"Intake.Node": "rebeccapurple"}}]],
            "treeView": [[{"filenameIcons": {"WidgetFontFamily": "fa:bell", "Makefile": "none"}}]],
            "flowchart": {}
        })
    );
}

#[test]
fn path_aware_schema_rejects_misplaced_security_and_config_keys_in_directives_and_frontmatter() {
    let mut directive = json!({
        "flowchart": {
            "securityLevel": "loose",
            "dompurifyConfig": {"ADD_ATTR": ["onclick"]},
            "maxEdges": 999999,
            "nodeColors": {"A": "red"},
            "subGraphTitleMargin": {
                "top": 4,
                "securityLevel": "loose",
                "curve": "linear"
            },
            "htmlLabels": false
        },
        "elk": {
            "securityLevel": "loose",
            "mergeEdges": true
        },
        "sequence": {
            "curve": "linear",
            "mirrorActors": false
        },
        "themeVariables": {
            "maxEdges": 999999,
            "securityLevel": "loose",
            "dompurifyConfig": {},
            "primaryColor": "#123456",
            "darkMode": true,
            "radar": {
                "axisColor": "#654321",
                "maxEdges": 1
            }
        },
        "fontWeight": "700"
    });
    sanitize_directive(&mut directive);
    assert_eq!(
        directive,
        json!({
            "flowchart": {
                "subGraphTitleMargin": {"top": 4},
                "htmlLabels": false
            },
            "elk": {"mergeEdges": true},
            "sequence": {"mirrorActors": false},
            "themeVariables": {
                "primaryColor": "#123456",
                "darkMode": true,
                "radar": {"axisColor": "#654321"}
            },
            "fontWeight": "700"
        })
    );

    let frontmatter = concat!(
        "---\n",
        "config:\n",
        "  flowchart:\n",
        "    securityLevel: loose\n",
        "    dompurifyConfig: {}\n",
        "    maxEdges: 999999\n",
        "    nodeColors: {A: red}\n",
        "    subGraphTitleMargin:\n",
        "      bottom: 8\n",
        "      securityLevel: loose\n",
        "    curve: linear\n",
        "  elk:\n",
        "    securityLevel: loose\n",
        "    mergeEdges: true\n",
        "  themeVariables:\n",
        "    maxEdges: 999999\n",
        "    securityLevel: loose\n",
        "    dompurifyConfig: {}\n",
        "    primaryColor: '#123456'\n",
        "    zenuml:\n",
        "      backgroundColor: '#E6EFDD'\n",
        "      maxEdges: 1\n",
        "  wardley-beta:\n",
        "    showGrid: false\n",
        "    securityLevel: loose\n",
        "---\n",
        "flowchart TD\n",
        "A-->B\n",
    );
    let result = preprocess_builtin(frontmatter, Some("flowchart"), &OperationControl::new())
        .expect("active operation")
        .expect("frontmatter preprocessing");
    assert_eq!(
        result.config.as_value(),
        &json!({
            "flowchart": {
                "subGraphTitleMargin": {"bottom": 8},
                "curve": "linear"
            },
            "elk": {"mergeEdges": true},
            "themeVariables": {
                "primaryColor": "#123456",
                "zenuml": {"backgroundColor": "#E6EFDD"}
            },
            "wardley-beta": {"showGrid": false}
        })
    );
}

#[test]
fn frontmatter_replaces_unbalanced_theme_css_like_directives() {
    let input = "---\nconfig:\n  themeCSS: \".a { color: red;\"\n---\nflowchart TD\nA-->B\n";
    let result = preprocess_builtin(input, Some("flowchart"), &OperationControl::new())
        .expect("active operation")
        .expect("frontmatter preprocessing");

    assert_eq!(
        result.config.get_str("themeCSS"),
        Some("{ /* ERROR: Unbalanced CSS */ }")
    );
}

#[test]
fn frontmatter_drops_nested_suspicious_keys_while_keeping_valid_options() {
    let input = concat!(
        "---\n",
        "config:\n",
        "  flowchart:\n",
        "    __evil: 1\n",
        "    myproto: 2\n",
        "    myconstr: 3\n",
        "    curve: linear\n",
        "---\n",
        "flowchart TD\n",
        "A-->B\n",
    );
    let result = preprocess_builtin(input, Some("flowchart"), &OperationControl::new())
        .expect("active operation")
        .expect("frontmatter preprocessing");

    assert_eq!(
        result.config.as_value(),
        &json!({
            "flowchart": {
                "curve": "linear"
            }
        })
    );
}

#[test]
fn frontmatter_preserves_literal_dictionary_keys_with_leading_underscores() {
    let input = concat!(
        "---\n",
        "config:\n",
        "  treeView:\n",
        "    filenameIcons:\n",
        "      \"__init__.py\": \"mdi:language-python\"\n",
        "---\n",
        "flowchart TD\n",
        "A-->B\n",
    );
    let result = preprocess_builtin(input, Some("flowchart"), &OperationControl::new())
        .expect("active operation")
        .expect("frontmatter preprocessing");

    assert_eq!(
        result.config.as_value(),
        &json!({
            "treeView": {
                "filenameIcons": {
                    "__init__.py": "mdi:language-python"
                }
            }
        })
    );
}

#[test]
fn directive_root_font_family_replaces_unbalanced_css() {
    let input = "%%{init: {\"fontFamily\": \"Arial { broken\"}}%%\nflowchart TD\nA-->B\n";
    let result = preprocess_builtin(input, Some("flowchart"), &OperationControl::new())
        .expect("active operation")
        .expect("directive preprocessing");

    assert_eq!(
        result.config.get_str("fontFamily"),
        Some("{ /* ERROR: Unbalanced CSS */ }")
    );
    assert_eq!(
        result.config.get_str("themeVariables.fontFamily"),
        Some("{ /* ERROR: Unbalanced CSS */ }")
    );
}

fn deep_directive_value(depth: usize, leaf: Value) -> Value {
    let mut inner = Map::new();
    inner.insert("htmlLabels".to_string(), leaf);
    let mut value = Value::Object(inner);
    for _ in 0..depth {
        value = Value::Array(vec![value]);
    }
    let mut root = Map::new();
    root.insert("flowchart".to_string(), value);
    Value::Object(root)
}

fn deep_directive_leaf(value: &Value, depth: usize) -> Option<&Value> {
    let mut current = value.as_object()?.get("flowchart")?;
    for _ in 0..depth {
        current = current.as_array()?.first()?;
    }
    current.as_object()?.get("htmlLabels")
}
