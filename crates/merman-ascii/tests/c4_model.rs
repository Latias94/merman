use crate::support;

use merman_ascii::{
    AsciiColorMode, AsciiDiagram, AsciiError, AsciiLayoutProfile, AsciiOutput, AsciiOutputOutcome,
    AsciiProjection, AsciiRenderOptions, AsciiRenderer, AsciiResourceLimitId, AsciiResourcePolicy,
    AsciiSourceContext, AsciiViewportPolicy, Lossiness, OverflowPolicy, TerminalWidthProfile,
};
use merman_core::SemanticParser;
use merman_model::families::c4::C4DiagramModel;
use merman_model::{
    MermaidConfig, OperationControl, ParsedSemanticDiagram, SemanticDiagramModel,
    runtime::RuntimePolicy,
};

const BASIC: &str = include_str!("../../../fixtures/c4/basic.mmd");
const MEDIUM: &str = include_str!("../../merman/benches/fixtures/c4_medium.mmd");
const NESTED: &str = "C4Container\nBoundary(outer, \"Outer\") {\nContainer_Boundary(inner, \"Inner\") {\nContainer(api, \"Endpoint\", \"Rust\", \"Serve requests\")\n}\n}\n";

fn parse(source: &str) -> ParsedSemanticDiagram {
    let parsed = SemanticParser::new()
        .parse_diagram_sync(source)
        .expect("C4 source parses");
    assert_eq!(parsed.metadata.diagram_type, "c4");
    parsed
}

fn c4(parsed: &ParsedSemanticDiagram) -> &C4DiagramModel {
    let SemanticDiagramModel::C4(model) = &parsed.model else {
        panic!("expected a C4 semantic model");
    };
    model
}

fn model(source: &str) -> C4DiagramModel {
    c4(&parse(source)).clone()
}

fn report_with(
    parsed: &ParsedSemanticDiagram,
    options: AsciiRenderOptions,
    viewport: AsciiViewportPolicy,
    control: &OperationControl,
    resources: AsciiResourcePolicy,
) -> merman_ascii::Result<AsciiOutput> {
    let context = RuntimePolicy::deterministic().begin_operation().unwrap();
    AsciiRenderer::new(options)?
        .render_parsed_report(parsed, viewport, control, &context, resources)
}

fn report(source: &str, options: AsciiRenderOptions, viewport: AsciiViewportPolicy) -> AsciiOutput {
    report_with(
        &parse(source),
        options,
        viewport,
        &OperationControl::new(),
        AsciiResourcePolicy::default(),
    )
    .unwrap()
}

fn borrowed(model: &C4DiagramModel, viewport: AsciiViewportPolicy) -> AsciiOutput {
    let context = RuntimePolicy::deterministic().begin_operation().unwrap();
    let config = MermaidConfig::empty_object();
    AsciiRenderer::new(AsciiRenderOptions::ascii())
        .unwrap()
        .render_model_report(
            &AsciiDiagram::C4(model),
            AsciiSourceContext {
                diagram_type: "c4",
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

fn bounded(width: usize) -> AsciiViewportPolicy {
    AsciiViewportPolicy::with_max_width(width).overflow(OverflowPolicy::Fallback)
}

fn assert_measured(output: &AsciiOutput) {
    assert_eq!(
        support::terminal_extent_with_profile(&output.text, output.width_profile),
        (output.emitted_extent.width, output.emitted_extent.height),
        "{}",
        output.text
    );
    assert!(!output.emitted_overflowed, "{}", output.text);
}

fn assert_primary(output: &AsciiOutput, projection: AsciiProjection) {
    assert_eq!(output.projection, projection, "{}", output.text);
    assert_eq!(output.outcome, AsciiOutputOutcome::Primary);
    assert_eq!(output.primary_extent, Some(output.emitted_extent));
    assert_eq!(output.lossiness, Lossiness::None);
    assert!(!output.fallback.attempted);
    assert_eq!(
        output.requested_layout_profile,
        AsciiLayoutProfile::Canonical
    );
    assert_eq!(
        output.requested_graph_presentation,
        merman_ascii::AsciiGraphPresentation::Strict
    );
    assert!(!output.compact_attempted);
    assert_measured(output);
}

fn position(text: &str, label: &str) -> (usize, usize) {
    text.lines()
        .enumerate()
        .find_map(|(y, line)| line.find(label).map(|x| (x, y)))
        .unwrap_or_else(|| panic!("missing {label:?}:\n{text}"))
}

#[test]
fn five_views_show_labels_and_roles_in_both_charsets() {
    for header in [
        "C4Context",
        "C4Container",
        "C4Component",
        "C4Dynamic",
        "C4Deployment",
    ] {
        let source = BASIC.replacen("C4Context", header, 1);
        for options in [AsciiRenderOptions::ascii(), AsciiRenderOptions::unicode()] {
            let output = report(&source, options, bounded(80));
            assert_primary(&output, AsciiProjection::Diagrammatic);
            for label in [
                "Customer",
                "Banking System",
                "[Person]",
                "[Software System]",
                "Uses",
                "A customer",
                "Does banking",
            ] {
                assert!(output.text.contains(label), "{label}: {}", output.text);
            }
            for key in ["S1 ", "E1", "global"] {
                assert!(!output.text.contains(key));
            }
            crate::terminal::assert_no_dump_noise(&output.text, &source);
        }
    }
}

#[test]
fn cards_align_with_relationships_and_disambiguate_duplicates() {
    for (verb, arrows) in [("Rel", 1), ("BiRel", 2)] {
        let source = format!(
            "C4Context\nPerson(first, \"Guest\")\nPerson(second, \"Guest\")\n{verb}(first,second,\"Calls\",\"HTTPS\")\n"
        );
        let output = report(&source, AsciiRenderOptions::ascii(), bounded(100));
        assert_primary(&output, AsciiProjection::Diagrammatic);
        assert_eq!(output.text.matches("Guest").count(), 2);
        assert_eq!(output.text.matches(['<', '>']).count(), arrows);
        let first = position(&output.text, "first");
        let second = position(&output.text, "second");
        let caption = position(&output.text, "Calls / HTTPS");
        assert!(
            first.0 < caption.0 && caption.0 < second.0,
            "{}",
            output.text
        );
    }
}

#[test]
fn boundaries_show_technology_and_description_in_context() {
    let output = report(NESTED, AsciiRenderOptions::unicode(), bounded(100));
    assert_primary(&output, AsciiProjection::Diagrammatic);
    for pair in [
        "Outer",
        "Inner",
        "Endpoint",
        "[Container]",
        "Rust",
        "Serve requests",
    ]
    .windows(2)
    {
        assert!(
            position(&output.text, pair[0]).1 < position(&output.text, pair[1]).1,
            "{}",
            output.text
        );
    }
}

#[test]
fn ambiguous_hierarchies_and_endpoints_select_reading_text() {
    let mut invalid = model(NESTED);
    invalid.shapes[0].parent_boundary = "missing".into();
    let mut orphan = model(BASIC);
    orphan.rels[0].to_alias = "missing".into();
    let mut unknown = model(BASIC);
    unknown.c4_type = "unknown".into();
    for data in [invalid, orphan, unknown] {
        let output = borrowed(&data, bounded(80));
        assert_primary(&output, AsciiProjection::StructuredText);
        for node in &data.shapes {
            assert!(output.text.contains(&node.alias));
        }
        crate::terminal::assert_no_dump_noise(&output.text, "");
    }
}

#[test]
fn viewport_reflows_cards_without_losing_literals_or_relationships() {
    for source in [
        BASIC.to_owned(),
        NESTED.to_owned(),
        MEDIUM.to_owned(),
        BASIC.replace("Customer", "客户 bytes=42"),
    ] {
        for profile in [TerminalWidthProfile::Unicode, TerminalWidthProfile::Cjk] {
            let options = AsciiRenderOptions::unicode().with_terminal_width_profile(profile);
            let output = report(&source, options, bounded(16));
            assert_measured(&output);
            assert!(output.emitted_extent.width <= 16);
            assert_eq!(output.projection, AsciiProjection::StructuredText);
            crate::terminal::assert_no_dump_noise(&output.text, &source);
            if source.contains("bytes=42") {
                assert!(output.text.contains("bytes=42"));
            }
            let complete = output.text.split_whitespace().collect::<String>();
            for relation in model(&source).rels {
                assert!(
                    complete.contains(&relation.from_alias)
                        && complete.contains(&relation.to_alias)
                );
            }
        }
    }
}

#[test]
fn resource_limits_and_cancellation_are_terminal_instead_of_selecting_records() {
    let parsed = parse(NESTED);
    for limit in [
        AsciiResourceLimitId::MaxGridCells,
        AsciiResourceLimitId::MaxOutputBytes,
        AsciiResourceLimitId::MaxLayoutWorkUnits,
        AsciiResourceLimitId::MaxNestingDepth,
    ] {
        let result = report_with(
            &parsed,
            AsciiRenderOptions::ascii(),
            bounded(20),
            &OperationControl::new(),
            AsciiResourcePolicy::default().with_limit(limit, 1).unwrap(),
        );
        assert!(
            matches!(&result, Err(AsciiError::ResourceLimitExceeded(details)) if details.limit == limit),
            "{limit:?}: {result:?}"
        );
    }
    for checkpoints in [0, 16] {
        let control = OperationControl::new();
        control.cancel_after_checkpoints(checkpoints);
        let result = report_with(
            &parsed,
            AsciiRenderOptions::ascii(),
            bounded(20),
            &control,
            AsciiResourcePolicy::default(),
        );
        assert!(
            matches!(result, Err(AsciiError::Cancelled(_))),
            "{result:?}"
        );
    }
}

#[test]
fn c4_preserves_ansi_and_html_colors_and_escapes_untrusted_esc() {
    let source = BASIC.replace("Customer", "Customer\u{1b}[31m");
    let plain = report(
        &source,
        AsciiRenderOptions::ascii().with_color_mode(AsciiColorMode::Plain),
        AsciiViewportPolicy::unrestricted(),
    );
    let ansi = report(
        &source,
        AsciiRenderOptions::ascii().with_color_mode(AsciiColorMode::TrueColor),
        AsciiViewportPolicy::unrestricted(),
    );
    let html = report(
        &source,
        AsciiRenderOptions::ascii().with_color_mode(AsciiColorMode::Html),
        AsciiViewportPolicy::unrestricted(),
    );

    assert_eq!(ansi.emitted_extent, plain.emitted_extent);
    assert_eq!(html.emitted_extent, plain.emitted_extent);
    assert!(
        ansi.text.contains("\u{1b}[38;2;"),
        "expected ANSI TrueColor SGR:\n{}",
        ansi.text
    );
    assert!(
        ansi.text.contains("\\u{1B}[31m"),
        "untrusted ESC must stay escaped:\n{}",
        ansi.text
    );
    assert!(
        html.text.contains("<span style=\""),
        "expected HTML color spans:\n{}",
        html.text
    );
    assert!(!html.text.contains('\u{1b}'));
}

#[test]
fn long_captions_are_numbered_once_and_escaped_for_html() {
    let title = "Send a signed request to the payment service";
    let source = BASIC.replace("Uses", title);
    for mode in [AsciiColorMode::Plain, AsciiColorMode::Html] {
        let output = report(
            &source,
            AsciiRenderOptions::ascii().with_color_mode(mode),
            AsciiViewportPolicy::unrestricted(),
        );
        assert_eq!(output.text.matches(title).count(), 1, "{}", output.text);
        assert_eq!(output.text.matches("[1]").count(), 2, "{}", output.text);
    }
}
