mod document;
mod encode;
mod framing;
mod label;
mod layout;
mod line;
mod normalization;
mod width;
mod wrap;

#[cfg(test)]
use document::encode_text_lines;
#[cfg_attr(
    not(feature = "all-diagrams"),
    allow(
        unused_imports,
        reason = "Family adapters use different projections of the shared text API"
    )
)]
pub(crate) use document::{
    BudgetedTextDocument, BudgetedTextLine, charge_text_layout, try_write_fmt,
    visit_safe_line_fragments, visit_safe_line_graphemes,
};
#[cfg_attr(
    not(feature = "all-diagrams"),
    allow(
        unused_imports,
        reason = "Family adapters use different projections of the shared text API"
    )
)]
pub(crate) use encode::{encode_safe_html_document, visit_html_escaped_text};
#[cfg_attr(
    not(feature = "all-diagrams"),
    allow(
        unused_imports,
        reason = "Family adapters use different projections of the shared text API"
    )
)]
pub(crate) use framing::{
    push_document_field, push_line_field, push_line_list, push_optional_document_field,
    push_wrapped_field, push_wrapped_list, visit_quoted_terminal_text,
};
#[cfg_attr(
    not(feature = "all-diagrams"),
    allow(
        unused_imports,
        reason = "Family adapters use different projections of the shared text API"
    )
)]
pub(crate) use label::{
    LabelBreakPolicy, NormalizedLabelMetrics, NormalizedLabelPlan,
    try_measure_normalized_label_lines, try_plan_normalized_label_lines,
    try_plan_normalized_label_lines_with_policy,
    try_plan_normalized_label_lines_with_policy_and_checkpoint,
};
#[cfg_attr(
    not(feature = "all-diagrams"),
    allow(
        unused_imports,
        reason = "Family adapters use different projections of the shared text API"
    )
)]
pub(crate) use layout::{
    NormalizedTextPlan, NormalizedTrimmedTextPlan, try_clone_layout_text, try_concat_layout_text,
    try_plan_normalized_text, try_plan_normalized_trimmed_literal_rows,
    try_plan_normalized_trimmed_text, try_repeat_layout_char,
};
#[cfg_attr(
    not(feature = "all-diagrams"),
    allow(
        unused_imports,
        reason = "Family adapters use different projections of the shared text API"
    )
)]
pub(crate) use line::{SafeLineBuilder, SafeTextLine};
#[cfg_attr(
    not(feature = "all-diagrams"),
    allow(
        unused_imports,
        reason = "Family adapters use different projections of the shared text API"
    )
)]
pub(crate) use normalization::{
    grapheme_safe_trim, terminal_single_line_text_requires_normalization, terminal_text_is_blank,
    terminal_text_requires_normalization,
};
pub use normalization::{normalize_terminal_diagnostic, normalize_terminal_text};
#[cfg(test)]
#[cfg_attr(
    not(feature = "all-diagrams"),
    allow(
        unused_imports,
        reason = "Family adapters use different projections of the shared text API"
    )
)]
pub(crate) use width::SafeText;
#[cfg_attr(
    not(feature = "all-diagrams"),
    allow(
        unused_imports,
        reason = "Family adapters use different projections of the shared text API"
    )
)]
pub(crate) use width::{
    SafeLine, grapheme_display_width, terminal_char_display_width, terminal_line_display_width,
};
#[cfg_attr(
    not(feature = "all-diagrams"),
    allow(
        unused_imports,
        reason = "Family adapters use different projections of the shared text API"
    )
)]
pub(crate) use wrap::BudgetedWrappedText;
#[cfg(test)]
#[cfg_attr(
    not(feature = "all-diagrams"),
    allow(
        unused_imports,
        reason = "Family adapters use different projections of the shared text API"
    )
)]
pub(crate) use wrap::wrap_safe_lines;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::AsciiColorMode;
    use crate::error::AsciiError;
    use crate::options::{AsciiRenderOptions, TerminalWidthProfile};
    use crate::resource::{AsciiResourceLimitId, AsciiResourcePolicy, ResourceContext};
    use merman_model::resources::ResourceProfile;
    use merman_model::{OperationControl, OperationPhase};
    use std::cell::Cell;
    use unicode_segmentation::UnicodeSegmentation;

    fn unbounded_policy() -> AsciiResourcePolicy {
        AsciiResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput)
    }

    fn policy_with_limit(id: AsciiResourceLimitId, limit: usize) -> AsciiResourcePolicy {
        unbounded_policy()
            .with_limit(id, limit)
            .expect("positive resource limit")
    }

    fn ascii_document(resources: AsciiResourcePolicy) -> BudgetedTextDocument {
        BudgetedTextDocument::new(&AsciiRenderOptions::ascii(), resources)
    }

    fn assert_limit_error(
        error: AsciiError,
        expected_id: AsciiResourceLimitId,
        expected_actual: usize,
        expected_max: usize,
    ) {
        assert!(
            matches!(
                error,
                AsciiError::ResourceLimitExceeded(details)
                    if details.limit == expected_id
                        && details.actual == expected_actual
                        && details.max == expected_max
            ),
            "unexpected error: {error:?} (expected {expected_id:?} actual={expected_actual} max={expected_max})"
        );
    }

    #[test]
    fn budgeted_document_normalization_matches_safe_text_boundary() {
        let options = AsciiRenderOptions::ascii();
        for input in [
            "one\r\ntwo\tthree\rfour",
            "a\u{1b}\u{202e}\u{301}\r\nb",
            "👩‍💻 ✈️ a\u{200c}b 👍🏽",
            "\u{301}\u{200d}\u{fe0f}",
        ] {
            let rendered = encode_text_lines(vec![input.to_string()], &options, unbounded_policy())
                .expect("unbounded budgeted normalization should render");
            let expected = normalize_terminal_text(input);
            assert_eq!(rendered, expected.as_ref());
        }
    }

    #[test]
    fn html_and_plain_output_budgets_enforce_exact_boundaries() {
        let escaped = "&lt;&amp;";
        let html_options = AsciiRenderOptions::ascii().with_color_mode(AsciiColorMode::Html);
        assert_eq!(
            encode_text_lines(
                vec!["<&".to_string()],
                &html_options,
                policy_with_limit(AsciiResourceLimitId::MaxOutputBytes, escaped.len()),
            )
            .unwrap(),
            escaped
        );
        assert_limit_error(
            encode_text_lines(
                vec!["<&".to_string()],
                &html_options,
                policy_with_limit(AsciiResourceLimitId::MaxOutputBytes, escaped.len() - 1),
            )
            .unwrap_err(),
            AsciiResourceLimitId::MaxOutputBytes,
            escaped.len(),
            escaped.len() - 1,
        );

        let text = "中";
        let plain_options = AsciiRenderOptions::ascii();
        assert_eq!(
            encode_text_lines(
                vec![text.to_string()],
                &plain_options,
                policy_with_limit(AsciiResourceLimitId::MaxOutputBytes, text.len()),
            )
            .unwrap(),
            text
        );
        assert_limit_error(
            encode_text_lines(
                vec![text.to_string()],
                &plain_options,
                policy_with_limit(AsciiResourceLimitId::MaxOutputBytes, text.len() - 1),
            )
            .unwrap_err(),
            AsciiResourceLimitId::MaxOutputBytes,
            text.len(),
            text.len() - 1,
        );
    }

    #[test]
    fn document_output_admission_reports_exact_boundaries_for_all_encodings() {
        let cases = [
            (AsciiColorMode::Plain, "<&>\"'中\ntail"),
            (AsciiColorMode::Ansi16, "<&>\"'中\ntail"),
            (AsciiColorMode::Ansi256, "<&>\"'中\ntail"),
            (AsciiColorMode::TrueColor, "<&>\"'中\ntail"),
            (AsciiColorMode::Html, "&lt;&amp;&gt;&quot;&#39;中\ntail"),
        ];

        for (color_mode, expected) in cases {
            let options = AsciiRenderOptions::ascii().with_color_mode(color_mode);
            let exact = policy_with_limit(AsciiResourceLimitId::MaxOutputBytes, expected.len());
            let mut document = BudgetedTextDocument::new(&options, exact);
            document.push_line("<&>\"'中").unwrap();
            document.push_line("tail").unwrap();
            assert_eq!(document.finish().unwrap(), expected, "mode={color_mode:?}");

            let below = policy_with_limit(AsciiResourceLimitId::MaxOutputBytes, expected.len() - 1);
            let mut document = BudgetedTextDocument::new(&options, below);
            document.push_line("<&>\"'中").unwrap();
            let cells_before = document.resources_mut().document_cells_used();
            let error = document.push_line("tail").unwrap_err();
            assert_eq!(document.resources_mut().document_cells_used(), cells_before);
            assert_limit_error(
                error,
                AsciiResourceLimitId::MaxOutputBytes,
                expected.len(),
                expected.len() - 1,
            );
        }
    }

    #[test]
    fn wrapped_output_admission_covers_prefix_word_space_and_continuation_prefix() {
        let prefix_visited = Cell::new(false);
        let mut document =
            ascii_document(policy_with_limit(AsciiResourceLimitId::MaxOutputBytes, 1));
        let error = document
            .push_wrapped_prefixed_line_with("- ", "  ", 80, |line| {
                prefix_visited.set(true);
                line.push_str("a")
            })
            .unwrap_err();
        assert!(!prefix_visited.get());
        assert_limit_error(error, AsciiResourceLimitId::MaxOutputBytes, 2, 1);
        assert_eq!(document.finish().unwrap(), "");

        let mut document =
            ascii_document(policy_with_limit(AsciiResourceLimitId::MaxOutputBytes, 5));
        document
            .push_wrapped_prefixed_line_with("- ", "  ", 80, |line| line.push_str("abc"))
            .unwrap();
        assert_eq!(document.finish().unwrap(), "- abc");

        let mut document =
            ascii_document(policy_with_limit(AsciiResourceLimitId::MaxOutputBytes, 4));
        let error = document
            .push_wrapped_prefixed_line_with("- ", "  ", 80, |line| line.push_str("abc"))
            .unwrap_err();
        assert_limit_error(error, AsciiResourceLimitId::MaxOutputBytes, 5, 4);
        assert_eq!(document.finish().unwrap(), "");

        let mut document =
            ascii_document(policy_with_limit(AsciiResourceLimitId::MaxOutputBytes, 2));
        let error = document
            .push_wrapped_prefixed_line_with("", "", 80, |line| line.push_str("a b"))
            .unwrap_err();
        assert_limit_error(error, AsciiResourceLimitId::MaxOutputBytes, 3, 2);
        assert_eq!(document.finish().unwrap(), "");

        let mut document =
            ascii_document(policy_with_limit(AsciiResourceLimitId::MaxOutputBytes, 5));
        document
            .push_wrapped_prefixed_line_with("", ">>", 1, |line| line.push_str("ab"))
            .unwrap();
        assert_eq!(document.finish().unwrap(), "a\n>>b");

        let mut document =
            ascii_document(policy_with_limit(AsciiResourceLimitId::MaxOutputBytes, 4));
        let error = document
            .push_wrapped_prefixed_line_with("", ">>", 1, |line| line.push_str("ab"))
            .unwrap_err();
        assert_limit_error(error, AsciiResourceLimitId::MaxOutputBytes, 5, 4);
        assert_eq!(document.finish().unwrap(), "");
    }

    #[test]
    fn wrapped_runs_producer_once_and_rolls_back_on_error_or_cancellation() {
        let visits = Cell::new(0usize);
        let mut document = ascii_document(unbounded_policy());
        document
            .push_wrapped_prefixed_line_with("- ", "  ", 80, |line| {
                visits.set(visits.get() + 1);
                line.push_str("body")
            })
            .unwrap();
        assert_eq!(visits.get(), 1);
        assert_eq!(document.finish().unwrap(), "- body");

        let mut document =
            ascii_document(policy_with_limit(AsciiResourceLimitId::MaxDocumentCells, 1));
        document.push_line("x").unwrap();
        let work_before = document.resources_mut().layout_work_used();
        let cells_before = document.resources_mut().document_cells_used();
        document
            .push_wrapped_prefixed_line_with("", "", 80, |line| line.push_str("y"))
            .unwrap_err();
        assert_eq!(document.resources_mut().layout_work_used(), work_before);
        assert_eq!(document.resources_mut().document_cells_used(), cells_before);
        assert_eq!(document.finish().unwrap(), "x");

        let control = OperationControl::new();
        control.cancel_after_checkpoints(4);
        let resources =
            ResourceContext::new(unbounded_policy()).controlled(control, OperationPhase::Emit);
        let mut document =
            BudgetedTextDocument::from_resources(resources.clone(), &AsciiRenderOptions::ascii());
        let error = document
            .push_wrapped_prefixed_line_with("", "", 80, |line| {
                line.push_str(&"chunk ".repeat(128))
            })
            .unwrap_err();
        assert!(matches!(
            error,
            AsciiError::Cancelled(details) if details.phase == OperationPhase::Emit
        ));
        assert_eq!(resources.layout_work_used(), 0);
        assert_eq!(resources.document_cells_used(), 0);
    }

    #[test]
    fn wrapped_prefix_budgets_and_unused_continuation_prefix() {
        let oversized = "x\u{301}";
        assert_eq!(oversized.graphemes(true).count(), 1);
        let policy = unbounded_policy()
            .with_limit(AsciiResourceLimitId::MaxGraphemeBytes, 1)
            .unwrap()
            .with_limit(AsciiResourceLimitId::MaxDocumentCells, 1)
            .unwrap()
            .with_limit(AsciiResourceLimitId::MaxOutputBytes, 1)
            .unwrap();
        let mut document = ascii_document(policy);
        document
            .push_wrapped_prefixed_line_with("", oversized, 80, |line| line.push_str("a"))
            .expect("an unused continuation prefix must not consume content limits");
        assert_eq!(document.finish().unwrap(), "a");

        let producer_visited = Cell::new(false);
        let mut document = ascii_document(policy_with_limit(
            AsciiResourceLimitId::MaxLayoutWorkUnits,
            2,
        ));
        let error = document
            .push_wrapped_prefixed_line_with("abc", "", 80, |line| {
                producer_visited.set(true);
                line.push_str("body")
            })
            .unwrap_err();
        assert!(!producer_visited.get());
        assert_eq!(document.resources_mut().layout_work_used(), 0);
        assert_limit_error(error, AsciiResourceLimitId::MaxLayoutWorkUnits, 3, 2);
    }

    #[test]
    fn wrapped_text_and_quoted_framing_preserve_semantics() {
        let mut document = ascii_document(unbounded_policy());
        document
            .push_wrapped_prefixed_line_with("- ", "  ", 5, |line| {
                line.push_str("abcd ")?;
                line.push_str("e f")
            })
            .unwrap();
        assert_eq!(document.finish().unwrap(), "- abc\n  d\n  e f");

        let mut document = ascii_document(unbounded_policy());
        document
            .push_wrapped_prefixed_line_with("", "", 12, |line| {
                push_wrapped_field(line, "", "value", "before\u{202e}after")
            })
            .unwrap();
        let rendered = document.finish().unwrap();
        assert!(rendered.contains(r"\u{202E}"), "{rendered:?}");
        assert!(!rendered.contains("\\u{2\n02E}"), "{rendered:?}");

        let mut document = ascii_document(unbounded_policy());
        document
            .push_wrapped_prefixed_line_with("- ", "  ", 80, |line| {
                line.push_quoted_text(" leading \"value\" \\ \nnext")
            })
            .unwrap();
        assert_eq!(
            document.finish().unwrap(),
            r#"- " leading \"value\" \\ \nnext""#,
        );

        let mut document = ascii_document(unbounded_policy());
        document
            .push_wrapped_prefixed_line("          ", "          ", "Leaf", 8)
            .unwrap();
        assert_eq!(document.finish().unwrap(), "          Leaf");
    }

    #[test]
    fn safe_text_line_normalizes_html_entities_and_fragment_boundaries() {
        let resources = ResourceContext::new(unbounded_policy());
        let (decoded, lossy) = SafeTextLine::try_from_html_decoded(
            "A &amp; B",
            TerminalWidthProfile::Unicode,
            &resources,
        )
        .unwrap();
        assert_eq!(decoded.as_str(), "A & B");
        assert_eq!(decoded.width(), 5);
        assert!(lossy);

        let (plain, plain_lossy) =
            SafeTextLine::try_from_html_decoded("Plain", TerminalWidthProfile::Unicode, &resources)
                .unwrap();
        assert_eq!(plain.as_str(), "Plain");
        assert!(!plain_lossy);

        // Fragment-boundary combining mark must be checked as one grapheme against MaxGraphemeBytes.
        let tight =
            ResourceContext::new(policy_with_limit(AsciiResourceLimitId::MaxGraphemeBytes, 2));
        let err =
            SafeTextLine::try_from_raw_fragments(TerminalWidthProfile::Unicode, &tight, |push| {
                push("a")?;
                push("\u{301}")
            })
            .unwrap_err();
        assert_limit_error(err, AsciiResourceLimitId::MaxGraphemeBytes, 3, 2);
        assert_eq!(tight.layout_work_used(), 0);
    }

    #[test]
    fn label_plan_widths_match_materialized_wrapped_rows() {
        let cases = [
            ("alpha beta gamma", false, 8, TerminalWidthProfile::Unicode),
            ("alpha\n\nbeta", false, 8, TerminalWidthProfile::Unicode),
            (
                "alpha<br>beta\\ngamma",
                false,
                5,
                TerminalWidthProfile::Unicode,
            ),
            (
                "extraordinary word",
                false,
                4,
                TerminalWidthProfile::Unicode,
            ),
            ("中 文 👩‍💻 ·", false, 4, TerminalWidthProfile::Cjk),
            (" \u{301}word", false, 6, TerminalWidthProfile::Unicode),
            ("\u{1b} value ", true, 7, TerminalWidthProfile::Unicode),
        ];

        for (raw, trim, wrap_width, profile) in cases {
            let resources = ResourceContext::new(unbounded_policy());
            let plan =
                try_plan_normalized_label_lines(raw, profile, trim, Some(wrap_width), &resources)
                    .unwrap()
                    .unwrap();
            let mut planned_widths = Vec::new();
            plan.try_visit_line_widths(raw, &resources, |width| {
                planned_widths.push(width);
                Ok(())
            })
            .unwrap();
            let (lines, width) = plan.materialize(raw, &resources).unwrap().into_parts();
            let actual_widths = lines
                .iter()
                .map(|line| terminal_line_display_width(line, profile))
                .collect::<Vec<_>>();
            assert_eq!(planned_widths, actual_widths, "raw={raw:?}");
            assert_eq!(plan.metrics().line_count, lines.len(), "raw={raw:?}");
            assert_eq!(plan.metrics().max_width, width, "raw={raw:?}");
        }
    }

    #[test]
    fn cjk_and_grapheme_budgets_enforce_exact_boundaries() {
        let cjk_options =
            AsciiRenderOptions::ascii().with_terminal_width_profile(TerminalWidthProfile::Cjk);
        assert_eq!(
            encode_text_lines(
                vec!["·".to_string()],
                &cjk_options,
                policy_with_limit(AsciiResourceLimitId::MaxDocumentCells, 2),
            )
            .unwrap(),
            "·"
        );
        assert_limit_error(
            encode_text_lines(
                vec!["·".to_string()],
                &cjk_options,
                policy_with_limit(AsciiResourceLimitId::MaxDocumentCells, 1),
            )
            .unwrap_err(),
            AsciiResourceLimitId::MaxDocumentCells,
            2,
            1,
        );

        let grapheme = "👩‍💻";
        let options = AsciiRenderOptions::ascii();
        assert_eq!(
            encode_text_lines(
                vec![grapheme.to_string()],
                &options,
                policy_with_limit(AsciiResourceLimitId::MaxGraphemeBytes, grapheme.len()),
            )
            .unwrap(),
            grapheme
        );
        assert_limit_error(
            encode_text_lines(
                vec![grapheme.to_string()],
                &options,
                policy_with_limit(AsciiResourceLimitId::MaxGraphemeBytes, grapheme.len() - 1),
            )
            .unwrap_err(),
            AsciiResourceLimitId::MaxGraphemeBytes,
            grapheme.len(),
            grapheme.len() - 1,
        );
    }

    #[test]
    fn label_break_policies_preserve_sequence_message_semantics() {
        let raw = "alpha\n\nbeta<br>gamma\\ndelta";
        let resources = ResourceContext::new(unbounded_policy());
        let wrapped = try_plan_normalized_label_lines_with_policy(
            raw,
            TerminalWidthProfile::Unicode,
            false,
            Some(80),
            LabelBreakPolicy::SequenceMessage { wrap: true },
            &resources,
        )
        .unwrap()
        .unwrap()
        .materialize(raw, &resources)
        .unwrap()
        .into_parts()
        .0;
        assert_eq!(wrapped, ["alpha", "beta", "gamma\\ndelta"]);

        let resources = ResourceContext::new(unbounded_policy());
        let visible = try_plan_normalized_label_lines_with_policy(
            raw,
            TerminalWidthProfile::Unicode,
            false,
            None,
            LabelBreakPolicy::SequenceMessage { wrap: false },
            &resources,
        )
        .unwrap()
        .unwrap()
        .materialize(raw, &resources)
        .unwrap()
        .into_parts()
        .0;
        assert_eq!(visible, ["alpha\\u{A}\\u{A}beta", "gamma\\ndelta"]);
    }
}
