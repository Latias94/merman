use crate::support;

use merman_ascii::{
    AsciiDiagram, AsciiError, AsciiGraphPresentation, AsciiOutput, AsciiOutputOutcome,
    AsciiProjection, AsciiRenderOptions, AsciiRenderer, AsciiResourceLimitId, AsciiResourcePolicy,
    AsciiSourceContext, AsciiViewportPolicy, Lossiness, OverflowPolicy,
};
use merman_core::SemanticParser;
use merman_model::families::pie::{PieDiagramModel, PieSection};
#[cfg(feature = "all-diagrams")]
#[path = "chart_projections.rs"]
mod chart_projections;

use merman_model::{
    MermaidConfig, OperationControl, ParsedSemanticDiagram, SemanticDiagramModel,
    runtime::RuntimePolicy,
};

const SMALL: &str = "pie\ntitle Pets\n\"Dogs\": 386\n\"Cats\": 85\n";
const TYPICAL: &str = "pie showData\ntitle Requests\n\"Read\": 7\n\"Write\": 2\n\"Delete\": 1\n";
const DENSE: &str = "pie\ntitle Categories\n\"Direct\": 40\n\"Organic\": 20\n\"Paid\": 15\n\"Referral\": 10\n\"Email\": 5\n\"Social\": 4\n\"App\": 3\n\"QR\": 2\n\"Tiny\": 0.1\n\"Other\": 0.9\n\"Zero\": 0\n";

fn parse(source: &str) -> ParsedSemanticDiagram {
    SemanticParser::new()
        .parse_diagram_sync(source)
        .expect("Pie parses")
}

fn report_with(
    parsed: &ParsedSemanticDiagram,
    options: AsciiRenderOptions,
    viewport: AsciiViewportPolicy,
    control: &OperationControl,
    policy: AsciiResourcePolicy,
) -> merman_ascii::Result<AsciiOutput> {
    let context = RuntimePolicy::deterministic().begin_operation().unwrap();
    AsciiRenderer::new(options)?.render_parsed_report(parsed, viewport, control, &context, policy)
}

fn report(source: &str, options: AsciiRenderOptions, width: usize) -> AsciiOutput {
    report_with(
        &parse(source),
        options,
        AsciiViewportPolicy::with_max_width(width).overflow(OverflowPolicy::Fallback),
        &OperationControl::new(),
        AsciiResourcePolicy::default(),
    )
    .unwrap()
}

fn borrowed(
    model: &PieDiagramModel,
    options: AsciiRenderOptions,
    viewport: AsciiViewportPolicy,
) -> AsciiOutput {
    let config = MermaidConfig::empty_object();
    let context = RuntimePolicy::deterministic().begin_operation().unwrap();
    AsciiRenderer::new(options)
        .unwrap()
        .render_model_report(
            &AsciiDiagram::Pie(model),
            AsciiSourceContext {
                diagram_type: "pie",
                config: &config,
                semantic_config: &config,
                title: None,
            },
            viewport,
            &OperationControl::new(),
            &context,
            AsciiResourcePolicy::default(),
        )
        .unwrap()
}

fn model(values: &[f64]) -> PieDiagramModel {
    PieDiagramModel {
        sections: values
            .iter()
            .enumerate()
            .map(|(index, &value)| PieSection {
                label: format!("Section {}", index + 1),
                value,
            })
            .collect(),
        ..Default::default()
    }
}

fn assert_primary(output: &AsciiOutput, projection: AsciiProjection, width: usize) {
    assert_eq!(output.family, "pie");
    assert_eq!(output.projection, projection, "{}", output.text);
    assert_eq!(output.outcome, AsciiOutputOutcome::Primary);
    assert_eq!(output.primary_extent, Some(output.emitted_extent));
    assert!(!output.fallback.attempted);
    assert!(!output.compact_attempted);
    assert!(!output.emitted_overflowed);
    assert_eq!(output.lossiness, Lossiness::None);
    assert!(output.emitted_extent.width <= width, "{}", output.text);
    assert_eq!(
        support::terminal_extent_with_profile(&output.text, output.width_profile),
        (output.emitted_extent.width, output.emitted_extent.height)
    );
}

#[test]
fn pie_shared_denominator_and_exact_values() {
    for source in [SMALL, TYPICAL, DENSE] {
        for options in [AsciiRenderOptions::ascii(), AsciiRenderOptions::unicode()] {
            for width in [80, 100, 120] {
                let result = report(source, options, width);
                assert_primary(&result, AsciiProjection::Diagrammatic, width);
            }
        }
    }
    let result = report(TYPICAL, AsciiRenderOptions::ascii(), 80);
    for (name, cells, percent, number) in [
        ("Read", 35, "70%", "7"),
        ("Write", 10, "20%", "2"),
        ("Delete", 5, "10%", "1"),
    ] {
        let row = result
            .text
            .lines()
            .find(|line| line.starts_with(name))
            .unwrap();
        assert_eq!(row.matches('#').count(), cells);
        assert!(row.contains(percent));
        assert!(row.ends_with(number));
    }
    assert_eq!(result.text.matches("Requests").count(), 1);
}
#[test]
fn extreme_and_subnormal_shares_keep_exact_denominator() {
    for value in [f64::MAX, f64::from_bits(1)] {
        let output = borrowed(
            &model(&[value, value]),
            AsciiRenderOptions::ascii(),
            AsciiViewportPolicy::unrestricted(),
        );
        assert_eq!(output.text.matches("50%").count(), 2);
    }
    let output = borrowed(
        &model(&[0.0, 1.0, 100000.0]),
        AsciiRenderOptions::ascii(),
        AsciiViewportPolicy::unrestricted(),
    );
    assert!(output.text.contains("<0.1%"));
}
#[test]
fn undefined_shares_keep_values_without_percentages() {
    for values in [&[][..], &[0.0], &[1.0, -1.0], &[f64::NAN]] {
        let result = borrowed(
            &model(values),
            AsciiRenderOptions::ascii(),
            AsciiViewportPolicy::unrestricted(),
        );
        assert_eq!(result.projection, AsciiProjection::StructuredText);
        assert!(!result.text.contains('%'));
    }
}
#[test]
fn resource_failures_and_cancellation_are_not_converted_to_records() {
    let parsed = parse(DENSE);
    for limit in [
        AsciiResourceLimitId::MaxGridCells,
        AsciiResourceLimitId::MaxOutputBytes,
        AsciiResourceLimitId::MaxLayoutWorkUnits,
    ] {
        let policy = AsciiResourcePolicy::default().with_limit(limit, 1).unwrap();
        assert!(matches!(
            report_with(
                &parsed,
                AsciiRenderOptions::ascii(),
                AsciiViewportPolicy::with_max_width(20).overflow(OverflowPolicy::Fallback),
                &OperationControl::new(),
                policy
            ),
            Err(AsciiError::ResourceLimitExceeded(_))
        ));
    }
    for checkpoints in [0, 12, 80] {
        let control = OperationControl::new();
        control.cancel_after_checkpoints(checkpoints);
        assert!(matches!(
            report_with(
                &parsed,
                AsciiRenderOptions::ascii(),
                AsciiViewportPolicy::unrestricted(),
                &control,
                AsciiResourcePolicy::default()
            ),
            Err(AsciiError::Cancelled(_))
        ));
    }
    let error = report_with(
        &parsed,
        AsciiRenderOptions::ascii().with_graph_presentation(AsciiGraphPresentation::Adaptive),
        AsciiViewportPolicy::unrestricted(),
        &OperationControl::new(),
        AsciiResourcePolicy::default(),
    )
    .unwrap_err();
    assert!(matches!(
        error,
        AsciiError::InvalidOption {
            field: "graph_presentation",
            ..
        }
    ));
}

#[test]
fn every_tracked_pie_fixture_renders_complete_bounded_output() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/pie");
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "mmd"))
        .collect();
    files.sort();
    assert!(!files.is_empty());
    for path in files {
        let source = std::fs::read_to_string(&path).unwrap();
        let parsed = parse(&source);
        let output = report_with(
            &parsed,
            AsciiRenderOptions::unicode(),
            AsciiViewportPolicy::with_max_width(80).overflow(OverflowPolicy::Fallback),
            &OperationControl::new(),
            AsciiResourcePolicy::default(),
        )
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        assert!(output.emitted_extent.width <= 80);
        let SemanticDiagramModel::Pie(model) = &parsed.model else {
            panic!("Pie")
        };
        for section in &model.sections {
            if section.label.chars().all(|ch| ch.is_ascii_alphanumeric()) {
                assert!(output.text.contains(&section.label), "{}", output.text);
            }
        }
    }
}
fn bars(text: &str) -> Vec<&str> {
    text.lines()
        .filter_map(|line| {
            line.split_whitespace().find(|part| {
                part.len() == 50 && part.chars().all(|ch| matches!(ch, '#' | '*' | '.'))
            })
        })
        .collect()
}
#[test]
fn proportions_use_a_shared_hundred_percent_denominator_with_an_independent_error_bound() {
    for count in [1, 2, 3, 10, 25, 100] {
        let values: Vec<_> = (0..count)
            .map(|index| ((index * 17 + 3) % 101) as f64)
            .collect();
        let total: f64 = values.iter().sum();
        let output = borrowed(
            &model(&values),
            AsciiRenderOptions::ascii(),
            AsciiViewportPolicy::unrestricted(),
        );
        let rows = bars(&output.text);
        assert_eq!(rows.len(), count);
        for (bar, value) in rows.iter().zip(&values) {
            let filled = bar.chars().filter(|&ch| ch == '#').count();
            assert!(
                (filled as f64 / 50.0 - value / total).abs() <= 0.0100000001,
                "value {value}/{total}: {bar}"
            );
            assert_eq!(bar.contains('*'), *value > 0.0 && filled == 0);
        }
        let starts: Vec<_> = output
            .text
            .lines()
            .map(|line| line.find(['#', '*', '.']).unwrap())
            .collect();
        assert!(
            starts.iter().all(|start| *start == starts[0]),
            "all bars need the same origin"
        );
    }
    let output = borrowed(
        &model(&[1.0, 2.0, 7.0]),
        AsciiRenderOptions::ascii(),
        AsciiViewportPolicy::unrestricted(),
    );
    assert_eq!(
        bars(&output.text)
            .iter()
            .map(|bar| bar.matches('#').count())
            .collect::<Vec<_>>(),
        [5, 10, 35]
    );
}
#[test]
fn half_cell_rounding_distinguishes_adjacent_canonical_values() {
    for (middle, expected) in [(3.0f64.next_down(), 1), (3.0, 1), (3.0f64.next_up(), 0)] {
        let output = borrowed(
            &model(&[1.0, middle, 96.0]),
            AsciiRenderOptions::ascii(),
            AsciiViewportPolicy::unrestricted(),
        );
        assert_eq!(bars(&output.text)[0].matches('#').count(), expected);
        assert_eq!(bars(&output.text)[0].contains('*'), expected == 0);
    }
    let parsed = report(
        "pie\n\"A\": 1\n\"B\": 2.9999999999999996\n\"C\": 96\n",
        AsciiRenderOptions::ascii(),
        80,
    );
    assert_eq!(bars(&parsed.text)[0].matches('#').count(), 1);
    // The same exact tie at widely separated exponents must not overflow or underflow.
    for unit in [f64::from_bits(1), f64::MIN_POSITIVE, 2.0f64.powi(1000)] {
        let output = borrowed(
            &model(&[unit, 99.0 * unit]),
            AsciiRenderOptions::ascii(),
            AsciiViewportPolicy::unrestricted(),
        );
        assert_eq!(bars(&output.text)[0].matches('#').count(), 1);
    }
    for (second, percentage) in [(1999.0, "0.1%"), (1999.0f64.next_up(), "<0.1%")] {
        let output = borrowed(
            &model(&[1.0, second]),
            AsciiRenderOptions::ascii(),
            AsciiViewportPolicy::unrestricted(),
        );
        let row = output
            .text
            .lines()
            .find(|line| line.starts_with("Section 1"))
            .unwrap();
        assert!(row.contains(percentage), "{row}");
        assert_eq!(row.contains('<'), percentage.starts_with('<'));
    }
}
#[test]
fn retained_cells_are_admitted_once_for_each_viewport_document() {
    for source in [SMALL, "pie\n\"Zero\": 0\n"] {
        let parsed = parse(source);
        let options = AsciiRenderOptions::ascii();
        for viewport in [
            AsciiViewportPolicy::unrestricted(),
            AsciiViewportPolicy::with_max_width(20).overflow(OverflowPolicy::Fallback),
        ] {
            let primary = report_with(
                &parsed,
                options,
                viewport.overflow(OverflowPolicy::Allow),
                &OperationControl::new(),
                AsciiResourcePolicy::unbounded(),
            )
            .unwrap();
            let primary_cells = primary.text.lines().map(str::len).sum::<usize>();
            let output = report_with(
                &parsed,
                options,
                viewport,
                &OperationControl::new(),
                AsciiResourcePolicy::unbounded(),
            )
            .unwrap();
            let cells = primary_cells.max(output.text.lines().map(str::len).sum::<usize>());
            let id = AsciiResourceLimitId::MaxDocumentCells;
            for limit in [cells, cells - 1] {
                let policy = AsciiResourcePolicy::unbounded()
                    .with_limit(id, limit)
                    .unwrap();
                let result =
                    report_with(&parsed, options, viewport, &OperationControl::new(), policy);
                if limit == cells {
                    assert_eq!(result.unwrap().text, output.text);
                } else {
                    assert!(
                        matches!(result, Err(AsciiError::ResourceLimitExceeded(details)) if details.limit == id)
                    );
                }
            }
        }
    }
}
#[test]
fn parser_first_label_wins_but_direct_duplicate_occurrences_remain_separate() {
    let output = report(
        "pie\n\"Same\": 1\n\"Same\": 9\n\"Other\": 3\n",
        AsciiRenderOptions::ascii(),
        80,
    );
    assert_eq!(bars(&output.text).len(), 2);
    assert!(
        output
            .text
            .lines()
            .any(|row| row.starts_with("Same") && row.ends_with("25%"))
    );
    let mut direct = model(&[1.0, 3.0]);
    direct.sections[1].label = direct.sections[0].label.clone();
    let output = borrowed(
        &direct,
        AsciiRenderOptions::ascii(),
        AsciiViewportPolicy::unrestricted(),
    );
    assert_eq!(output.text.matches("Section 1").count(), 2);
    assert_eq!(bars(&output.text).len(), 2);
}
