use merman_ascii::{
    ASCII_OUTPUT_SCHEMA_VERSION, AsciiError, AsciiOutput, AsciiOutputOutcome, AsciiProjection,
    AsciiRenderOptions, AsciiRenderer, AsciiResourceLimitId, AsciiResourcePolicy, AsciiTrimPolicy,
    AsciiViewportPolicy, OverflowPolicy, TerminalWidthProfile,
};
use merman_core::SemanticParser;
use merman_model::{OperationControl, ParsedSemanticDiagram, runtime::RuntimePolicy};
use serde_json::json;

use unicode_width::UnicodeWidthStr;

fn parsed(source: &str) -> ParsedSemanticDiagram {
    SemanticParser::new()
        .parse_diagram_sync(source)
        .expect("the relation reading fixture should parse")
}

fn render(
    parsed: &ParsedSemanticDiagram,
    width: usize,
    options: AsciiRenderOptions,
    resources: AsciiResourcePolicy,
    control: &OperationControl,
) -> merman_ascii::Result<AsciiOutput> {
    let operation = RuntimePolicy::deterministic().begin_operation().unwrap();
    AsciiRenderer::new(options)?.render_parsed_report(
        parsed,
        AsciiViewportPolicy::with_max_width(width)
            .overflow(OverflowPolicy::Fallback)
            .trim(AsciiTrimPolicy::TrimTrailingSpaces),
        control,
        &operation,
        resources,
    )
}

fn fallback(
    parsed: &ParsedSemanticDiagram,
    width: usize,
    options: AsciiRenderOptions,
) -> AsciiOutput {
    let report = render(
        parsed,
        width,
        options,
        AsciiResourcePolicy::unbounded(),
        &OperationControl::new(),
    )
    .expect("the reading document should be complete and bounded");
    assert_eq!(report.schema_version, ASCII_OUTPUT_SCHEMA_VERSION);
    assert_eq!(report.outcome, AsciiOutputOutcome::Fallback);
    assert_eq!(report.projection, AsciiProjection::StructuredText);
    assert_eq!(report.lossiness.as_str(), "presentation_only");
    assert!(report.fallback.attempted);
    assert!(!report.trimmed, "authored trailing spaces must survive");
    assert!(report.primary_extent.unwrap().width > width);
    assert_eq!(report.emitted_extent.height, report.text.lines().count());
    for line in report.text.lines() {
        let cells = match report.width_profile {
            TerminalWidthProfile::Cjk => UnicodeWidthStr::width_cjk(line),
            _ => UnicodeWidthStr::width(line),
        };
        assert!(cells <= width, "{cells} > {width}: {line:?}");
    }
    report
}

#[test]
fn narrow_reading_keeps_members_cardinality_and_relationship_labels() {
    for (source, fields) in [
        (
            "classDiagram\nclass Account {\n+String name\n+save()\n}\nAccount <|-- Customer : extends",
            vec![
                "Account",
                "Customer",
                "inheritance",
                "extends",
                "Stringname",
                "save()",
            ],
        ),
        (
            "erDiagram\nCUSTOMER ||--o{ ORDER : places\nCUSTOMER {\nint id PK\n}\nORDER {\nint customer_id FK\n}",
            vec!["CUSTOMER", "ORDER", "idPK", "customer_idFK", "places"],
        ),
    ] {
        let input = parsed(source);
        for width in [6, 10] {
            for profile in [TerminalWidthProfile::Cjk, TerminalWidthProfile::Unicode] {
                let output = fallback(
                    &input,
                    width,
                    AsciiRenderOptions::ascii().with_terminal_width_profile(profile),
                );
                let compact = output.text.split_whitespace().collect::<String>();
                for field in &fields {
                    assert!(compact.contains(field), "{field}: {compact}");
                }
                assert!(!compact.contains("bytes=") && !compact.contains("sourceConfig"));
            }
        }
    }
}

fn small_fixtures() -> Vec<ParsedSemanticDiagram> {
    vec![
        #[cfg(feature = "diagram-class")]
        parsed("classDiagram\ndirection LR\nA --> B : owns\n"),
        #[cfg(feature = "diagram-er")]
        parsed("erDiagram\ndirection LR\nA ||--o{ B : owns\n"),
    ]
}

#[test]
fn reading_fallback_preserves_tiny_viewports_and_exact_document_and_output_boundaries() {
    for mut parsed in small_fixtures() {
        for width in [1, 2, 4] {
            fallback(&parsed, width, AsciiRenderOptions::ascii());
        }
        // Make the emitted-byte boundary dominate the admitted serialization as well. The
        // retained config payload wraps once per cell without relying on serializer internals.
        parsed.metadata.config = merman_model::MermaidConfig::from_value(json!({
            "retained": "budgeted source data ".repeat(128)
        }));
        let width = 1;
        let baseline = fallback(&parsed, width, AsciiRenderOptions::ascii());
        let cells: usize = baseline.text.lines().map(UnicodeWidthStr::width).sum();
        for (id, exact) in [
            (AsciiResourceLimitId::MaxDocumentCells, cells),
            (AsciiResourceLimitId::MaxOutputBytes, baseline.text.len()),
        ] {
            let resources = AsciiResourcePolicy::unbounded()
                .with_limit(id, exact)
                .unwrap();
            let report = render(
                &parsed,
                width,
                AsciiRenderOptions::ascii(),
                resources,
                &OperationControl::new(),
            )
            .expect("the exact measured boundary should succeed");
            assert_eq!(report.text, baseline.text);
            let resources = AsciiResourcePolicy::unbounded()
                .with_limit(id, exact - 1)
                .unwrap();
            let error = render(
                &parsed,
                width,
                AsciiRenderOptions::ascii(),
                resources,
                &OperationControl::new(),
            )
            .expect_err("a complete document must fail rather than truncate at N-1");
            assert!(matches!(error, AsciiError::ResourceLimitExceeded(details)
                if details.limit == id && details.actual == exact && details.max == exact - 1));
        }
    }
}

#[test]
fn reading_fallback_observes_late_cancellation_instead_of_returning_a_partial_document() {
    for parsed in small_fixtures() {
        let baseline = fallback(&parsed, 8, AsciiRenderOptions::ascii());
        let attempt = |checkpoints| {
            let control = OperationControl::new();
            control.cancel_after_checkpoints(checkpoints);
            render(
                &parsed,
                8,
                AsciiRenderOptions::ascii(),
                AsciiResourcePolicy::unbounded(),
                &control,
            )
        };
        let mut rejected = 0;
        let mut accepted = 1usize;
        loop {
            match attempt(accepted) {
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
            match attempt(middle) {
                Ok(_) => accepted = middle,
                Err(AsciiError::Cancelled(_)) => rejected = middle,
                Err(error) => panic!("unexpected cancellation probe error: {error}"),
            }
        }
        assert!(
            matches!(attempt(accepted - 1), Err(AsciiError::Cancelled(cancelled))
            if cancelled.phase == merman_model::OperationPhase::Emit)
        );
        assert_eq!(attempt(accepted).unwrap().text, baseline.text);
    }
}
