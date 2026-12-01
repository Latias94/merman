use merman_ascii::{
    ASCII_OUTPUT_SCHEMA_VERSION, AsciiColorMode, AsciiError, AsciiLayoutProfile,
    AsciiOutputEncoding, AsciiOutputOutcome, AsciiOverflowPolicy, AsciiProjection,
    AsciiRenderOptions, AsciiRenderer, AsciiViewportPolicy, OverflowPolicy,
};
use merman_core::{SemanticParser, presentation::MermaidEngine};
use merman_model::OperationControl;
use merman_model::presentation::RenderSemanticModel;
use unicode_width::UnicodeWidthStr;

use crate::support;

fn parsed_model(source: &str) -> merman_model::ParsedSemanticDiagram {
    SemanticParser::new()
        .parse_diagram_sync(source)
        .expect("canonical diagram should parse")
}

fn render_report(
    source: &str,
    policy: AsciiViewportPolicy,
) -> merman_ascii::Result<merman_ascii::AsciiOutput> {
    render_report_with_resources(source, policy, merman_ascii::AsciiResourcePolicy::default())
}

fn render_report_with_resources(
    source: &str,
    policy: AsciiViewportPolicy,
    resources: merman_ascii::AsciiResourcePolicy,
) -> merman_ascii::Result<merman_ascii::AsciiOutput> {
    render_report_with_options_and_resources(source, AsciiRenderOptions::ascii(), policy, resources)
}

fn render_report_with_options(
    source: &str,
    options: AsciiRenderOptions,
    policy: AsciiViewportPolicy,
) -> merman_ascii::Result<merman_ascii::AsciiOutput> {
    render_report_with_options_and_resources(
        source,
        options,
        policy,
        merman_ascii::AsciiResourcePolicy::default(),
    )
}

fn render_report_with_options_and_resources(
    source: &str,
    options: AsciiRenderOptions,
    policy: AsciiViewportPolicy,
    resources: merman_ascii::AsciiResourcePolicy,
) -> merman_ascii::Result<merman_ascii::AsciiOutput> {
    let parsed = parsed_model(source);
    let operation = MermaidEngine::new()
        .begin_operation()
        .expect("operation context should be available");
    AsciiRenderer::new(options)?.render_parsed_report(
        &parsed,
        policy,
        &OperationControl::new(),
        &operation,
        resources,
    )
}

fn visible_document_cells(text: &str) -> usize {
    text.split('\n').map(UnicodeWidthStr::width).sum()
}

fn assert_fallback_document_cell_boundary(source: &str, max_width: usize) {
    let viewport =
        AsciiViewportPolicy::with_max_width(max_width).overflow(OverflowPolicy::Fallback);
    let baseline = render_report(source, viewport).expect("unbounded fallback should render");
    assert_eq!(baseline.outcome, AsciiOutputOutcome::Fallback);
    let exact_cells = visible_document_cells(baseline.as_text());
    assert!(exact_cells > 0);

    let exact_resources = merman_ascii::AsciiResourcePolicy::unbounded()
        .with_limit(
            merman_ascii::AsciiResourceLimitId::MaxDocumentCells,
            exact_cells,
        )
        .expect("limit should be valid");
    let exact = render_report_with_resources(source, viewport, exact_resources)
        .expect("fallback should fit its measured document-cell budget");
    assert_eq!(exact.as_text(), baseline.as_text());

    let below_resources = merman_ascii::AsciiResourcePolicy::unbounded()
        .with_limit(
            merman_ascii::AsciiResourceLimitId::MaxDocumentCells,
            exact_cells - 1,
        )
        .expect("limit should be valid");
    let error = render_report_with_resources(source, viewport, below_resources)
        .expect_err("one fewer fallback document cell should fail");
    assert!(matches!(
        error,
        AsciiError::ResourceLimitExceeded(details)
            if details.limit == merman_ascii::AsciiResourceLimitId::MaxDocumentCells
                && details.actual == exact_cells
                && details.max == exact_cells - 1
    ));
}

#[test]
fn default_report_preserves_text_projection_and_records_extent() {
    let report = render_report("flowchart LR\nA --> B", AsciiViewportPolicy::default())
        .expect("default report should render");
    assert_eq!(report.outcome, AsciiOutputOutcome::Primary);
    assert_eq!(report.projection, AsciiProjection::Diagrammatic);
    assert_eq!(report.primary_extent, Some(report.emitted_extent));
    assert_eq!(report.primary_extent.unwrap().width, 15);
    assert_eq!(report.primary_extent.unwrap().height, 3);
    assert_eq!(report.primary_overflowed, Some(false));
    assert!(!report.emitted_overflowed);
    assert!(!report.fallback.attempted);
    assert_eq!(report.schema_version, ASCII_OUTPUT_SCHEMA_VERSION);
    assert_eq!(report.encoding, AsciiOutputEncoding::Plain);
    assert_eq!(report.as_text(), report.text);
}

#[cfg(all(feature = "diagram-gantt", feature = "diagram-git-graph"))]
#[test]
fn family_reports_fit_the_single_render_work_boundary_without_replanning() {
    for (source, max_expected_work, records) in [
        (
            "gantt\ndateFormat YYYY-MM-DD\nDesign: design,2026-01-01,1d\nBuild: build,after design,2d\n",
            19_651usize,
            "Gantt records",
        ),
        (
            "gitGraph LR:\ncommit id:\"A\" msg:\"Initial\"\nbranch feature\ncommit id:\"F\" msg:\"Work\"\ncheckout main\ncommit id:\"B\" msg:\"Base\"\nmerge feature id:\"M\" tag:\"v1\"\n",
            14_451usize,
            "GitGraph records",
        ),
    ] {
        let baseline = render_report(source, AsciiViewportPolicy::unrestricted()).unwrap();
        let mut lo = 1usize;
        let mut hi = max_expected_work;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let policy = merman_ascii::AsciiResourcePolicy::unbounded()
                .with_limit(merman_ascii::AsciiResourceLimitId::MaxLayoutWorkUnits, mid)
                .unwrap();
            if render_report_with_resources(source, AsciiViewportPolicy::unrestricted(), policy)
                .is_ok()
            {
                hi = mid;
            } else {
                lo = mid + 1;
            }
        }
        let exact_work = lo;
        assert!(exact_work <= max_expected_work);

        for limit in [exact_work, exact_work - 1] {
            let policy = merman_ascii::AsciiResourcePolicy::unbounded()
                .with_limit(
                    merman_ascii::AsciiResourceLimitId::MaxLayoutWorkUnits,
                    limit,
                )
                .unwrap();
            let result =
                render_report_with_resources(source, AsciiViewportPolicy::unrestricted(), policy);
            if limit == exact_work {
                let output = result.unwrap();
                assert_eq!(output.text, baseline.text);
                assert_eq!(output.projection, AsciiProjection::Diagrammatic);
                assert_eq!(output.outcome, AsciiOutputOutcome::Primary);
                assert!(output.text.contains(records));
            } else {
                assert!(
                    matches!(result, Err(AsciiError::ResourceLimitExceeded(details))
                    if details.limit == merman_ascii::AsciiResourceLimitId::MaxLayoutWorkUnits
                        && details.actual == exact_work && details.max == limit),
                    "unexpected result for exact_work={exact_work}, limit={limit}: {result:?}"
                );
            }
        }
    }
}

#[cfg(feature = "diagram-er")]
#[test]
fn er_group_reports_distinguish_genuine_geometry_from_the_reading_fallback() {
    let source = concat!(
        "erDiagram\ndirection LR\n",
        "subgraph Left [Left Domain]\nA\nend\n",
        "subgraph Right [Right Domain]\nB\nend\n",
        "Left ||..o{ Right : owns\n",
    );
    let primary = render_report(source, AsciiViewportPolicy::default())
        .expect("ER groups must render as a primary diagram before fallback selection");
    assert_eq!(primary.projection, AsciiProjection::Diagrammatic);
    assert_eq!(primary.outcome, AsciiOutputOutcome::Primary);
    assert_eq!(primary.primary_extent, Some(primary.emitted_extent));
    assert!(!primary.fallback.attempted);
    assert!(
        primary.text.contains(r#"group(bytes=4)="Left""#),
        "{}",
        primary.text
    );
    assert!(primary.text.contains("| A |"), "{}", primary.text);

    let fallback = render_report(
        source,
        AsciiViewportPolicy::with_max_width(12).overflow(OverflowPolicy::Fallback),
    )
    .expect("admitted ER groups should reach the existing bounded reading document");
    assert_eq!(fallback.projection, AsciiProjection::StructuredText);
    assert_eq!(fallback.outcome, AsciiOutputOutcome::Fallback);
    assert_eq!(fallback.lossiness.as_str(), "presentation_only");
    assert_eq!(fallback.primary_extent, primary.primary_extent);
    assert_eq!(fallback.primary_overflowed, Some(true));
    assert!(fallback.fallback.attempted);
    assert!(fallback.emitted_extent.width <= 12, "{}", fallback.text);
}

#[test]
fn report_metadata_identifies_the_exact_output_encoding() {
    for (color_mode, expected) in [
        (AsciiColorMode::Plain, AsciiOutputEncoding::Plain),
        (AsciiColorMode::Ansi16, AsciiOutputEncoding::Ansi16),
        (AsciiColorMode::Ansi256, AsciiOutputEncoding::Ansi256),
        (AsciiColorMode::TrueColor, AsciiOutputEncoding::TrueColor),
        (AsciiColorMode::Html, AsciiOutputEncoding::Html),
    ] {
        let mut options = AsciiRenderOptions::unicode();
        options.color_mode = color_mode;
        let report = render_report_with_options(
            "flowchart LR\nA[Alpha] --> B[Beta]",
            options,
            AsciiViewportPolicy::default(),
        )
        .unwrap_or_else(|error| panic!("{color_mode:?} report should render: {error}"));

        assert_eq!(report.encoding, expected);
        assert_eq!(report.metadata().encoding, expected.as_str());
    }
}

#[test]
fn styled_output_rejects_a_plain_only_fallback_request_before_rendering() {
    let mut options = AsciiRenderOptions::unicode();
    options.color_mode = AsciiColorMode::Ansi16;
    let error = render_report_with_options(
        "flowchart LR\nA[Alpha] --> B[Beta]",
        options,
        AsciiViewportPolicy::with_max_width(5).overflow(OverflowPolicy::Fallback),
    )
    .expect_err("styled output cannot promise the plain-only complete fallback");

    assert_eq!(
        error,
        AsciiError::InvalidOption {
            field: "ascii_viewport.overflow",
            message: "fallback is not admitted for the selected output encoding",
        }
    );
}

#[test]
fn allow_returns_complete_wide_report() {
    let report = render_report(
        "flowchart LR\nA[Alpha] --> B[Beta]",
        AsciiViewportPolicy::with_max_width(5).overflow(OverflowPolicy::Allow),
    )
    .expect("Allow should return a complete wide result");
    assert_eq!(report.outcome, AsciiOutputOutcome::WideAllowed);
    assert_eq!(report.primary_overflowed, Some(true));
    assert!(report.primary_extent.unwrap().width > 5);
    assert!(report.text.contains("Alpha"));
    assert!(report.text.contains("Beta"));
}

#[test]
fn error_policy_returns_independent_width_error() {
    let error = render_report(
        "flowchart LR\nA[Alpha] --> B[Beta]",
        AsciiViewportPolicy::with_max_width(5).overflow(AsciiOverflowPolicy::Error),
    )
    .expect_err("Error must reject an over-wide primary projection");
    assert!(matches!(
        error,
        AsciiError::WidthOverflow { max_width: 5, .. }
    ));
}

#[test]
fn structured_fallback_reflows_complete_text() {
    let report = render_report(
        "timeline\ntitle Basic\n2024 : Event with a long authored value",
        AsciiViewportPolicy::with_max_width(10).overflow(OverflowPolicy::Fallback),
    )
    .expect("structured text should have a bounded fallback");
    assert_eq!(report.outcome, AsciiOutputOutcome::Fallback);
    assert_eq!(report.projection, AsciiProjection::StructuredText);
    assert!(report.fallback.attempted);
    assert_eq!(
        report.fallback.reason.map(|reason| reason.as_str()),
        Some("primary_overflow")
    );
    assert!(report.emitted_extent.width <= 10);
    assert!(
        report.text.replace('\n', "").contains("Basic"),
        "{}",
        report.text
    );
    assert!(
        report.text.replace('\n', "").contains("Event"),
        "{}",
        report.text
    );
}

#[test]
fn diagrammatic_fallback_preserves_typed_semantics() {
    let report = render_report(
        "flowchart LR\nA[Alpha] --> B[Beta]",
        AsciiViewportPolicy::with_max_width(5).overflow(OverflowPolicy::Fallback),
    )
    .expect("typed semantic fallback should be available");
    assert_eq!(report.outcome, AsciiOutputOutcome::Fallback);
    assert_eq!(report.projection, AsciiProjection::StructuredText);
    assert_eq!(report.lossiness.as_str(), "presentation_only");
    assert!(report.emitted_extent.width <= 5, "{}", report.text);
    let flattened = report.text.replace(['\n', ' ', '"'], "");
    assert!(flattened.contains("Alpha"), "{}", report.text);
    assert!(flattened.contains("Beta"), "{}", report.text);
}

#[test]
fn diagrammatic_fallback_keeps_typed_flowchart_edge_markers() {
    let report = render_report(
        "graph LR;A o--x B;",
        AsciiViewportPolicy::with_max_width(12).overflow(OverflowPolicy::Fallback),
    )
    .expect("typed flowchart fallback should preserve edge semantics");
    assert_eq!(report.outcome, AsciiOutputOutcome::Fallback);
    let flattened = report.text.replace('\n', "");
    assert!(flattened.contains("startMarker"), "{}", report.text);
    assert!(flattened.contains("circle"), "{}", report.text);
    assert!(flattened.contains("endMarker"), "{}", report.text);
    assert!(flattened.contains("cross"), "{}", report.text);
}

#[test]
fn diagrammatic_fallback_keeps_terminal_controls_visible() {
    let report = render_report(
        "flowchart LR\nA[\"alpha\u{202e}beta\"] --> B",
        AsciiViewportPolicy::with_max_width(12).overflow(OverflowPolicy::Fallback),
    )
    .expect("typed flowchart fallback should normalize terminal controls");

    assert_eq!(report.outcome, AsciiOutputOutcome::Fallback);
    assert!(report.emitted_extent.width <= 12, "{}", report.text);
    assert!(!report.text.contains('\u{202e}'), "{}", report.text);
    assert!(report.text.contains("\\u{202E}"), "{}", report.text);
}

#[test]
fn sequence_fallback_preserves_empty_authored_property_objects() {
    let source = concat!(
        "sequenceDiagram\n",
        "participant A\n",
        "properties A: {\"payload\": {}}\n",
        "participant B\n",
        "A->>B: A long authored message forcing a wide primary projection",
    );
    let report = render_report(
        source,
        AsciiViewportPolicy::with_max_width(12).overflow(OverflowPolicy::Fallback),
    )
    .expect("typed sequence fallback should preserve empty authored objects");

    assert_eq!(report.outcome, AsciiOutputOutcome::Fallback);
    assert_eq!(report.lossiness.as_str(), "presentation_only");
    assert!(report.emitted_extent.width <= 12, "{}", report.text);
    let flattened = report.text.replace('\n', "");
    assert!(
        flattened.contains("model.actors.A.properties.payload: {}"),
        "{}",
        report.text
    );
}

#[test]
fn empty_extent_is_reportable_without_special_sentinel_text() {
    let model = RenderSemanticModel::Timeline(Default::default());
    let operation = MermaidEngine::new()
        .begin_operation()
        .expect("operation context should be available");
    let report = AsciiRenderer::new(AsciiRenderOptions::ascii())
        .expect("options should validate")
        .render_model_report(
            &support::full_model::view(&model),
            merman_ascii::AsciiSourceContext {
                diagram_type: model.kind(),
                config: &merman_model::MermaidConfig::empty_object(),
                semantic_config: &merman_model::MermaidConfig::empty_object(),
                title: None,
            },
            AsciiViewportPolicy::default(),
            &OperationControl::new(),
            &operation,
            merman_ascii::AsciiResourcePolicy::default(),
        )
        .expect("empty typed model should render a report");
    assert!(!report.text.contains("<empty>"));
    assert_eq!(report.emitted_extent.height, report.text.lines().count());
}

#[test]
fn compact_profile_is_explicit_and_reported() {
    let renderer = AsciiRenderer::new(
        AsciiRenderOptions::ascii().with_layout_profile(AsciiLayoutProfile::Compact),
    )
    .expect("compact options should validate");
    let parsed = parsed_model("flowchart LR\nA[Alpha] --> B[Beta]");
    let operation = MermaidEngine::new()
        .begin_operation()
        .expect("operation context should be available");
    let report = renderer
        .render_parsed_report(
            &parsed,
            AsciiViewportPolicy::default(),
            &OperationControl::new(),
            &operation,
            merman_ascii::AsciiResourcePolicy::default(),
        )
        .expect("compact profile should render");
    assert_eq!(report.layout_profile, Some(AsciiLayoutProfile::Compact));
}

#[test]
fn compact_profile_preserves_explicit_canonical_values_from_builders() {
    let options = AsciiRenderOptions::ascii()
        .with_layout_profile(AsciiLayoutProfile::Compact)
        .with_graph_padding_x(5)
        .with_flowchart_node_label_wrap_width(40);
    let renderer = AsciiRenderer::new(options).expect("options should validate");
    let parsed = parsed_model("flowchart LR\nA[Alpha] --> B[Beta]");
    let operation = MermaidEngine::new()
        .begin_operation()
        .expect("operation context should be available");
    let report = renderer
        .render_parsed_report(
            &parsed,
            AsciiViewportPolicy::default(),
            &OperationControl::new(),
            &operation,
            merman_ascii::AsciiResourcePolicy::default(),
        )
        .expect("explicit canonical values should remain valid");
    assert_eq!(report.layout_profile, Some(AsciiLayoutProfile::Compact));
    assert!(report.text.contains("Alpha"));
}

#[test]
fn fallback_uses_the_render_wide_work_ledger() {
    let source = "flowchart LR\nA[Alpha] --> B[Beta]";
    let find_exact_work = |viewport: AsciiViewportPolicy| {
        let try_limit = |limit| {
            let resources = merman_ascii::AsciiResourcePolicy::unbounded()
                .with_limit(
                    merman_ascii::AsciiResourceLimitId::MaxLayoutWorkUnits,
                    limit,
                )
                .expect("limit should be valid");
            render_report_with_resources(source, viewport, resources)
        };
        let mut rejected = 0usize;
        let mut accepted = 1usize;
        loop {
            match try_limit(accepted) {
                Ok(_) => break,
                Err(AsciiError::ResourceLimitExceeded(details))
                    if details.limit == merman_ascii::AsciiResourceLimitId::MaxLayoutWorkUnits =>
                {
                    rejected = accepted;
                    accepted = accepted
                        .checked_mul(2)
                        .expect("small fixture work budget should not overflow");
                }
                Err(error) => panic!("work-budget probe failed unexpectedly: {error}"),
            }
        }
        while accepted - rejected > 1 {
            let mid = rejected + (accepted - rejected) / 2;
            match try_limit(mid) {
                Ok(_) => accepted = mid,
                Err(AsciiError::ResourceLimitExceeded(details))
                    if details.limit == merman_ascii::AsciiResourceLimitId::MaxLayoutWorkUnits =>
                {
                    rejected = mid;
                }
                Err(error) => panic!("work-budget probe failed unexpectedly: {error}"),
            }
        }
        accepted
    };

    let primary_work = find_exact_work(AsciiViewportPolicy::unrestricted());
    let fallback_viewport =
        AsciiViewportPolicy::with_max_width(5).overflow(OverflowPolicy::Fallback);
    let combined_work = find_exact_work(fallback_viewport);
    assert!(
        combined_work > primary_work,
        "fallback must accumulate work on top of primary layout ({combined_work} <= {primary_work})"
    );

    let resources = merman_ascii::AsciiResourcePolicy::default()
        .with_limit(
            merman_ascii::AsciiResourceLimitId::MaxLayoutWorkUnits,
            combined_work - 1,
        )
        .expect("limit should be valid");
    let error = render_report_with_resources(source, fallback_viewport, resources)
        .expect_err("primary and fallback work must share one cumulative ledger");
    assert!(matches!(
        error,
        AsciiError::ResourceLimitExceeded(details)
            if details.limit == merman_ascii::AsciiResourceLimitId::MaxLayoutWorkUnits
                && details.actual == combined_work
                && details.max == combined_work - 1
    ));
}

#[test]
fn flowchart_fallback_rolls_back_speculative_document_cells() {
    let source = "flowchart LR\nA[Alpha] --> B[Beta]";
    assert_fallback_document_cell_boundary(source, 5);
}

#[test]
fn sequence_fallback_preserves_primary_work_in_the_render_wide_ledger() {
    let source = concat!(
        "sequenceDiagram\n",
        "participant Alice\n",
        "participant Bob\n",
        "Alice->>Bob: Request with a long authored message\n",
        "Bob-->>Alice: Response with another long authored message\n",
    );
    let viewport = AsciiViewportPolicy::with_max_width(12).overflow(OverflowPolicy::Fallback);
    let render_at_work_limit = |limit| {
        let resources = merman_ascii::AsciiResourcePolicy::unbounded()
            .with_limit(
                merman_ascii::AsciiResourceLimitId::MaxLayoutWorkUnits,
                limit,
            )
            .expect("limit should be valid");
        render_report_with_resources(source, viewport, resources)
    };

    let mut rejected_work = 0usize;
    let mut accepted_work = 1usize;
    loop {
        match render_at_work_limit(accepted_work) {
            Ok(_) => break,
            Err(AsciiError::ResourceLimitExceeded(details))
                if details.limit == merman_ascii::AsciiResourceLimitId::MaxLayoutWorkUnits =>
            {
                rejected_work = accepted_work;
                accepted_work = accepted_work
                    .checked_mul(2)
                    .expect("small fixture work budget should not overflow");
            }
            Err(error) => panic!("work-budget probe failed unexpectedly: {error}"),
        }
    }
    while accepted_work - rejected_work > 1 {
        let candidate = rejected_work + (accepted_work - rejected_work) / 2;
        match render_at_work_limit(candidate) {
            Ok(_) => accepted_work = candidate,
            Err(AsciiError::ResourceLimitExceeded(details))
                if details.limit == merman_ascii::AsciiResourceLimitId::MaxLayoutWorkUnits =>
            {
                rejected_work = candidate;
            }
            Err(error) => panic!("work-budget probe failed unexpectedly: {error}"),
        }
    }

    let report = render_at_work_limit(accepted_work)
        .expect("the exact cumulative primary-plus-fallback work boundary should succeed");
    assert_eq!(report.outcome, AsciiOutputOutcome::Fallback);

    let error = render_at_work_limit(accepted_work - 1)
        .expect_err("the N-1 cumulative work boundary should fail");

    assert!(matches!(
        error,
        AsciiError::ResourceLimitExceeded(details)
            if details.limit == merman_ascii::AsciiResourceLimitId::MaxLayoutWorkUnits
                && details.actual == accepted_work
                && details.max == accepted_work - 1
    ));
}

#[test]
fn class_fallback_rolls_back_speculative_document_cells() {
    let source = "classDiagram\nclass A\nclass B\nA --> B : owns";
    assert_fallback_document_cell_boundary(source, 4);
}

#[test]
fn er_fallback_rolls_back_speculative_document_cells() {
    let source = "erDiagram\nA\nB\nA ||--o{ B : owns";
    assert_fallback_document_cell_boundary(source, 4);
}

#[test]
fn canonical_report_payload_contains_the_binding_metadata_subset() {
    let report = render_report(
        "timeline\ntitle Basic\n2024 : Event",
        AsciiViewportPolicy::default(),
    )
    .expect("report should render");
    let json = serde_json::to_value(report.report()).expect("report should serialize");
    let metadata = report.metadata();

    assert_eq!(json["kind"], "ascii");
    assert_eq!(json["schema_version"], metadata.schema_version);
    assert_eq!(json["family"], metadata.family);
    assert_eq!(json["projection"], metadata.projection);
    assert_eq!(json["encoding"], metadata.encoding);
    assert_eq!(json["primary_width"], metadata.primary_width.unwrap());
    assert_eq!(json["emitted_height"], metadata.emitted_height);
    assert_eq!(json["text"], report.as_text());
}
