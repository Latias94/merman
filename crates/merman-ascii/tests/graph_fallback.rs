use merman_ascii::{
    ASCII_OUTPUT_SCHEMA_VERSION, AsciiOutput, AsciiOutputOutcome, AsciiProjection,
    AsciiRenderOptions, AsciiRenderer, AsciiResourcePolicy, AsciiViewportPolicy, OverflowPolicy,
    TerminalWidthProfile,
};
#[cfg(feature = "diagram-flowchart")]
use merman_ascii::{AsciiError, AsciiResourceLimitId};
use merman_core::SemanticParser;
use merman_model::{OperationControl, runtime::RuntimePolicy};
use unicode_width::UnicodeWidthStr;

fn render(
    source: &str,
    width: usize,
    options: AsciiRenderOptions,
    resources: AsciiResourcePolicy,
    control: &OperationControl,
) -> merman_ascii::Result<AsciiOutput> {
    let parsed = SemanticParser::new()
        .parse_diagram_sync(source)
        .expect("the native graph fixture should parse");
    let operation = RuntimePolicy::deterministic().begin_operation().unwrap();
    AsciiRenderer::new(options)?.render_parsed_report(
        &parsed,
        AsciiViewportPolicy::with_max_width(width).overflow(OverflowPolicy::Fallback),
        control,
        &operation,
        resources,
    )
}

fn fallback(source: &str, width: usize) -> AsciiOutput {
    render(
        source,
        width,
        AsciiRenderOptions::ascii(),
        AsciiResourcePolicy::unbounded(),
        &OperationControl::new(),
    )
    .expect("the complete graph document should fit the viewport")
}

fn assert_bounded(report: &AsciiOutput, width: usize) {
    assert_eq!(report.schema_version, ASCII_OUTPUT_SCHEMA_VERSION);
    assert_eq!(report.outcome, AsciiOutputOutcome::Fallback);
    assert_eq!(report.projection, AsciiProjection::StructuredText);
    assert_eq!(report.lossiness.as_str(), "presentation_only");
    assert!(report.fallback.attempted);
    assert_eq!(report.primary_overflowed, Some(true));
    assert!(!report.emitted_overflowed);
    assert!(report.primary_extent.unwrap().width > width);
    assert_eq!(report.emitted_extent.height, report.text.lines().count());
    for line in report.text.lines() {
        let measured = match report.width_profile {
            TerminalWidthProfile::Cjk => UnicodeWidthStr::width_cjk(line),
            _ => UnicodeWidthStr::width(line),
        };
        assert!(measured <= width, "{measured} > {width}: {line:?}");
    }
}

#[test]
fn narrow_graph_documents_keep_authored_labels_and_associations() {
    for (source, expected) in [
        (
            "flowchart LR\nA[Alpha] -->|accept| B[Beta]\nB -->|repeat| A\nC[Isolated]",
            vec!["Alpha", "Beta", "accept", "repeat", "Isolated"],
        ),
        (
            "flowchart LR\nA[客户] -->|审批| B[客户]\nA --> B",
            vec!["A:客户", "B:客户", "审批"],
        ),
        (
            "swimlane-beta LR\nsubgraph C[Customer]\nA[Order]\nend\nsubgraph S[Store]\nB[Ship]\nend\nA --> B",
            vec!["Customer", "Store", "Order", "Ship"],
        ),
        (
            "stateDiagram-v2\n[*] --> Ready\nReady --> Running: begin\nRunning --> [*]",
            vec!["start", "Ready", "Running", "begin", "end"],
        ),
    ] {
        for width in [6, 10] {
            let report = fallback(source, width);
            assert_bounded(&report, width);
            crate::terminal::assert_no_dump_noise(&report.text, source);
            let complete = report.text.split_whitespace().collect::<String>();
            for field in &expected {
                assert!(complete.contains(field), "{field}: {complete}");
            }
        }
    }
}

#[test]
fn reading_keeps_literal_field_names_and_every_parallel_edge() {
    let source = "flowchart LR\nA[bytes=3] -->|one| B[sourceConfig]\nA -->|two| B\nB -->|three| A";
    let report = fallback(source, 16);
    assert_bounded(&report, 16);
    crate::terminal::assert_no_dump_noise(&report.text, source);
    for label in ["bytes=3", "sourceConfig", "one", "two", "three"] {
        assert_eq!(report.text.matches(label).count(), 1, "{}", report.text);
    }
}

#[cfg(feature = "diagram-flowchart")]
#[test]
fn graph_document_admits_exact_cells_and_honors_cumulative_work_and_cancellation() {
    let source = "flowchart LR\nA[Alpha] --> B[Beta]";
    let baseline = fallback(source, 5);
    let cells: usize = baseline.text.lines().map(UnicodeWidthStr::width).sum();
    let exact = render(
        source,
        5,
        AsciiRenderOptions::ascii(),
        AsciiResourcePolicy::unbounded()
            .with_limit(AsciiResourceLimitId::MaxDocumentCells, cells)
            .unwrap(),
        &OperationControl::new(),
    )
    .unwrap();
    assert_eq!(exact.text, baseline.text);
    let error = render(
        source,
        5,
        AsciiRenderOptions::ascii(),
        AsciiResourcePolicy::unbounded()
            .with_limit(AsciiResourceLimitId::MaxDocumentCells, cells - 1)
            .unwrap(),
        &OperationControl::new(),
    )
    .unwrap_err();
    assert!(matches!(error, AsciiError::ResourceLimitExceeded(details)
        if details.limit == AsciiResourceLimitId::MaxDocumentCells));

    let render_at_work = |max_width, limit| {
        render(
            source,
            max_width,
            AsciiRenderOptions::ascii(),
            AsciiResourcePolicy::unbounded()
                .with_limit(AsciiResourceLimitId::MaxLayoutWorkUnits, limit)
                .unwrap(),
            &OperationControl::new(),
        )
    };
    let mut rejected_work = 0usize;
    let mut accepted_work = 1usize;
    loop {
        match render_at_work(5, accepted_work) {
            Ok(_) => break,
            Err(AsciiError::ResourceLimitExceeded(details))
                if details.limit == AsciiResourceLimitId::MaxLayoutWorkUnits =>
            {
                rejected_work = accepted_work;
                accepted_work = accepted_work.checked_mul(2).unwrap();
            }
            Err(error) => panic!("unexpected work probe error: {error}"),
        }
    }
    while accepted_work - rejected_work > 1 {
        let candidate = rejected_work + (accepted_work - rejected_work) / 2;
        match render_at_work(5, candidate) {
            Ok(_) => accepted_work = candidate,
            Err(AsciiError::ResourceLimitExceeded(details))
                if details.limit == AsciiResourceLimitId::MaxLayoutWorkUnits =>
            {
                rejected_work = candidate;
            }
            Err(error) => panic!("unexpected work probe error: {error}"),
        }
    }
    let exact_work = render_at_work(5, accepted_work).unwrap();
    assert_eq!(exact_work.text, baseline.text);
    let error = render_at_work(5, accepted_work - 1).unwrap_err();
    assert!(matches!(error, AsciiError::ResourceLimitExceeded(details)
        if details.limit == AsciiResourceLimitId::MaxLayoutWorkUnits
            && details.actual == accepted_work
            && details.max == accepted_work - 1));

    // Find a late cooperative checkpoint through the public API, without assuming how many
    // checkpoints primary layout or bounded semantic serialization currently consume.
    let mut rejected = 0usize;
    let mut accepted = 1usize;
    let cancelled_render = |checkpoints| {
        let control = OperationControl::new();
        control.cancel_after_checkpoints(checkpoints);
        render(
            source,
            5,
            AsciiRenderOptions::ascii(),
            AsciiResourcePolicy::unbounded(),
            &control,
        )
    };
    loop {
        match cancelled_render(accepted) {
            Ok(_) => break,
            Err(AsciiError::Cancelled(_)) => {
                rejected = accepted;
                accepted = accepted.checked_mul(2).unwrap();
            }
            Err(error) => panic!("unexpected cancellation probe error: {error}"),
        }
    }
    while accepted - rejected > 1 {
        let middle = rejected + (accepted - rejected) / 2;
        match cancelled_render(middle) {
            Ok(_) => accepted = middle,
            Err(AsciiError::Cancelled(_)) => rejected = middle,
            Err(error) => panic!("unexpected cancellation probe error: {error}"),
        }
    }
    assert!(
        matches!(cancelled_render(accepted - 1), Err(AsciiError::Cancelled(cancelled))
        if cancelled.phase == merman_model::OperationPhase::Emit)
    );
    assert_eq!(cancelled_render(accepted).unwrap().text, baseline.text);
}
