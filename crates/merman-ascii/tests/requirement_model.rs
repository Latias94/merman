use merman_ascii::{
    AsciiColorMode, AsciiDiagram, AsciiError, AsciiGraphPresentation, AsciiOutput, AsciiProjection,
    AsciiRenderOptions, AsciiRenderer, AsciiResourceLimitId, AsciiResourcePolicy,
    AsciiSourceContext, AsciiViewportPolicy, OverflowPolicy,
};
use merman_core::SemanticParser;
use merman_model::families::requirement::RequirementDiagramModel;
use merman_model::{
    MermaidConfig, OperationControl, ParsedSemanticDiagram, SemanticDiagramModel,
    runtime::RuntimePolicy,
};

const SMALL: &str = "requirementDiagram\nrequirement reliable {\nid: \"R-1\"\ntext: Handle requests\nrisk: high\nverifymethod: test\n}\nelement suite {\ntype: test suite\ndocRef: tests/api\n}\nsuite - verifies -> reliable\n";
const DENSE: &str = include_str!(
    "../../../fixtures/requirement/upstream_docs_requirementdiagram_larger_example_010.mmd"
);
const TYPICAL: &str = "requirementDiagram\nrequirement service {\nid: \"R-1\"\ntext: Serve requests\n}\nfunctionalRequirement audit {\nid: \"R-2\"\ntext: Record results\n}\nelement suite {\ntype: test suite\n}\nservice - contains -> audit\nsuite - verifies -> audit\n";

fn parse(source: &str) -> ParsedSemanticDiagram {
    SemanticParser::new()
        .parse_diagram_sync(source)
        .expect("Requirement parses")
}

fn model(source: &str) -> RequirementDiagramModel {
    let SemanticDiagramModel::Requirement(model) = parse(source).model else {
        panic!("Requirement model");
    };
    model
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

fn borrowed(model: &RequirementDiagramModel, width: usize) -> AsciiOutput {
    let context = RuntimePolicy::deterministic().begin_operation().unwrap();
    let config = MermaidConfig::empty_object();
    AsciiRenderer::new(AsciiRenderOptions::ascii())
        .unwrap()
        .render_model_report(
            &AsciiDiagram::Requirement(model),
            AsciiSourceContext {
                diagram_type: "requirement",
                config: &config,
                semantic_config: &config,
                title: None,
            },
            AsciiViewportPolicy::with_max_width(width).overflow(OverflowPolicy::Fallback),
            &OperationControl::new(),
            &context,
            AsciiResourcePolicy::default(),
        )
        .unwrap()
}

#[test]
fn declarations_and_links_use_their_own_words_in_every_direction() {
    for direction in ["TB", "BT", "LR", "RL"] {
        let mut data = model(SMALL);
        data.direction = direction.into();
        let output = borrowed(&data, 120);
        assert_eq!(
            output.projection,
            AsciiProjection::Diagrammatic,
            "{}",
            output.text
        );
        for label in [
            "reliable",
            "[Requirement]",
            "R-1",
            "Handle requests",
            "risk: high",
            "verify: test",
            "test suite",
            "verifies",
        ] {
            assert_eq!(
                output.text.matches(label).count(),
                1,
                "{label}: {}",
                output.text
            );
        }
        crate::terminal::assert_no_dump_noise(&output.text, SMALL);
    }
}

#[test]
fn ambiguous_or_missing_nodes_keep_relationships_in_reading_order() {
    let mut missing = model(SMALL);
    missing.relationships[0].src = "missing".into();
    let mut duplicate = model(SMALL);
    duplicate
        .requirements
        .push(duplicate.requirements[0].clone());
    for data in [missing, duplicate] {
        let output = borrowed(&data, 80);
        assert_eq!(output.projection, AsciiProjection::StructuredText);
        assert!(output.text.contains(&data.relationships[0].src));
        assert!(output.text.contains("verifies -> reliable"));
    }
}

#[test]
fn narrow_reading_keeps_text_and_badges() {
    for source in [SMALL, TYPICAL, DENSE] {
        let output = report(
            source,
            AsciiRenderOptions::unicode().with_graph_presentation(AsciiGraphPresentation::Adaptive),
            12,
        );
        assert!(output.emitted_extent.width <= 12);
        assert_eq!(output.projection, AsciiProjection::StructuredText);
        let text = output.text.split_whitespace().collect::<String>();
        for requirement in model(source).requirements {
            assert!(
                text.contains(&requirement.name.split_whitespace().collect::<String>()),
                "{text}"
            );
        }
        crate::terminal::assert_no_dump_noise(&output.text, source);
    }
}

#[test]
fn every_tracked_requirement_fixture_has_complete_bounded_adaptive_output() {
    let directory =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/requirement");
    let mut paths: Vec<_> = std::fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "mmd"))
        .collect();
    paths.sort();
    assert!(!paths.is_empty());
    for path in paths {
        let source = std::fs::read_to_string(&path).unwrap();
        let output = report_with(
            &parse(&source),
            AsciiRenderOptions::unicode().with_graph_presentation(AsciiGraphPresentation::Adaptive),
            AsciiViewportPolicy::with_max_width(80).overflow(OverflowPolicy::Fallback),
            &OperationControl::new(),
            AsciiResourcePolicy::default(),
        )
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        assert!(output.emitted_extent.width <= 80, "{}", path.display());
        let authored = model(&source);
        let compact = output.text.split_whitespace().collect::<String>();
        for (index, _) in authored.relationships.iter().enumerate() {
            assert!(
                compact.contains(&authored.relationships[index].rel_type),
                "{}: missing edge occurrence {}",
                path.display(),
                index + 1
            );
        }
    }
}

#[test]
fn resource_failures_and_cancellation_never_become_reading_fallbacks() {
    let parsed = parse(DENSE);
    for limit in [
        AsciiResourceLimitId::MaxGridCells,
        AsciiResourceLimitId::MaxOutputBytes,
        AsciiResourceLimitId::MaxLayoutWorkUnits,
    ] {
        let policy = AsciiResourcePolicy::default().with_limit(limit, 1).unwrap();
        let error = report_with(
            &parsed,
            AsciiRenderOptions::ascii().with_graph_presentation(AsciiGraphPresentation::Adaptive),
            AsciiViewportPolicy::with_max_width(80).overflow(OverflowPolicy::Fallback),
            &OperationControl::new(),
            policy,
        )
        .unwrap_err();
        assert!(
            matches!(error, AsciiError::ResourceLimitExceeded(_)),
            "{error}"
        );
    }
    let control = OperationControl::new();
    control.cancel();
    let error = report_with(
        &parsed,
        AsciiRenderOptions::ascii(),
        AsciiViewportPolicy::unrestricted(),
        &control,
        AsciiResourcePolicy::default(),
    )
    .unwrap_err();
    assert!(matches!(error, AsciiError::Cancelled(_)), "{error}");
}

#[test]
fn requirement_diagram_preserves_ansi_and_html_colors_without_double_escaping() {
    let parsed = parse(SMALL);
    let plain = report_with(
        &parsed,
        AsciiRenderOptions::ascii().with_color_mode(AsciiColorMode::Plain),
        AsciiViewportPolicy::unrestricted(),
        &OperationControl::new(),
        AsciiResourcePolicy::default(),
    )
    .unwrap();
    assert_eq!(plain.projection, AsciiProjection::Diagrammatic);

    let ansi = report_with(
        &parsed,
        AsciiRenderOptions::ascii().with_color_mode(AsciiColorMode::TrueColor),
        AsciiViewportPolicy::unrestricted(),
        &OperationControl::new(),
        AsciiResourcePolicy::default(),
    )
    .unwrap();
    assert_eq!(ansi.projection, AsciiProjection::Diagrammatic);
    assert!(
        ansi.text.contains("\u{1b}["),
        "TrueColor requirement diagram must emit real ANSI escapes:\n{:?}",
        ansi.text
    );
    assert!(
        !ansi.text.contains("\\u{1B}"),
        "ANSI escapes in requirement topology must NOT be escaped as literal \\u{{1B}}:\n{:?}",
        ansi.text
    );

    let html = report_with(
        &parsed,
        AsciiRenderOptions::ascii().with_color_mode(AsciiColorMode::Html),
        AsciiViewportPolicy::unrestricted(),
        &OperationControl::new(),
        AsciiResourcePolicy::default(),
    )
    .unwrap();
    assert_eq!(html.projection, AsciiProjection::Diagrammatic);
    assert!(
        html.text.contains("<span style="),
        "HTML requirement diagram must emit real <span> elements:\n{}",
        html.text
    );
    assert!(
        !html.text.contains("&lt;span style="),
        "HTML topology spans must NOT be double-escaped:\n{}",
        html.text
    );
    assert!(
        !html.text.contains("Requirement records"),
        "record dumps must be absent in HTML output:\n{}",
        html.text
    );
}
