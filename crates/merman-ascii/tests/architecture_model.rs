use crate::support;

use merman_ascii::{
    AsciiColorMode, AsciiDiagram, AsciiError, AsciiGraphPresentation, AsciiLayoutProfile,
    AsciiOutput, AsciiOutputOutcome, AsciiProjection, AsciiRenderOptions, AsciiRenderer,
    AsciiResourceLimitId, AsciiResourcePolicy, AsciiSourceContext, AsciiViewportPolicy,
    OverflowPolicy, TerminalWidthProfile,
};
use merman_core::SemanticParser;
use merman_model::families::architecture::{
    ArchitectureDiagramModel, ArchitectureLayoutDirection, ArchitectureLayoutHintModel,
};
use merman_model::{
    MermaidConfig, OperationControl, ParsedSemanticDiagram, SemanticDiagramModel,
    runtime::RuntimePolicy,
};

const BASIC: &str =
    "architecture-beta\nservice a(server)[Gateway]\nservice b(database)[Storage]\na:R --> L:b\n";
const GROUPS: &str = include_str!(
    "../../../fixtures/architecture/upstream_html_demos_architecture_groups_within_groups_002.mmd"
);
const CONTACTS: &str = include_str!(
    "../../../fixtures/architecture/upstream_html_demos_architecture_group_edges_007.mmd"
);
const JUNCTIONS: &str =
    include_str!("../../../fixtures/architecture/upstream_docs_architecture_junctions_016.mmd");

fn parse(source: &str) -> ParsedSemanticDiagram {
    SemanticParser::new()
        .parse_diagram_sync(source)
        .expect("Architecture source parses")
}

fn model(source: &str) -> ArchitectureDiagramModel {
    let SemanticDiagramModel::Architecture(model) = parse(source).model else {
        panic!("Architecture model")
    };
    model
}

fn render(
    source: &str,
    options: AsciiRenderOptions,
    viewport: AsciiViewportPolicy,
) -> merman_ascii::Result<AsciiOutput> {
    let context = RuntimePolicy::deterministic().begin_operation().unwrap();
    AsciiRenderer::new(options)?.render_parsed_report(
        &parse(source),
        viewport,
        &OperationControl::new(),
        &context,
        AsciiResourcePolicy::default(),
    )
}

fn detached(model: &ArchitectureDiagramModel) -> AsciiOutput {
    let context = RuntimePolicy::deterministic().begin_operation().unwrap();
    let config = MermaidConfig::empty_object();
    AsciiRenderer::new(AsciiRenderOptions::ascii())
        .unwrap()
        .render_model_report(
            &AsciiDiagram::Architecture(model),
            AsciiSourceContext {
                diagram_type: "architecture",
                config: &config,
                semantic_config: &config,
                title: None,
            },
            AsciiViewportPolicy::unrestricted(),
            &OperationControl::new(),
            &context,
            AsciiResourcePolicy::default(),
        )
        .unwrap()
}

fn scene(output: &AsciiOutput) -> &str {
    assert_eq!(
        output.projection,
        AsciiProjection::Diagrammatic,
        "{}",
        output.text
    );
    &output.text
}

fn compact(text: &str) -> String {
    text.chars().filter(|ch| !ch.is_whitespace()).collect()
}

fn measured(output: &AsciiOutput) {
    assert_eq!(
        support::terminal_extent_with_profile(&output.text, output.width_profile),
        (output.emitted_extent.width, output.emitted_extent.height)
    );
}

fn position(text: &str, needle: &str) -> (usize, usize) {
    text.lines()
        .enumerate()
        .find_map(|(y, row)| row.find(needle).map(|x| (x, y)))
        .unwrap_or_else(|| panic!("missing {needle}:\n{text}"))
}

#[test]
fn services_use_declared_horizontal_geometry_and_complete_edge_records() {
    let output = render(
        BASIC,
        AsciiRenderOptions::ascii(),
        AsciiViewportPolicy::unrestricted(),
    )
    .unwrap();
    let scene = scene(&output);
    let (a, b) = (position(scene, "Gateway"), position(scene, "Storage"));
    assert!(a.0 < b.0, "{scene}");
    assert!(scene.contains('>'), "{scene}");
    for label in ["[server]", "[database]"] {
        assert!(scene.contains(label), "{scene}");
    }
    assert_eq!(output.outcome, AsciiOutputOutcome::Primary);
    measured(&output);
}

#[test]
fn every_cardinal_port_pair_and_independent_heads_has_a_spatial_primary() {
    for left in ['L', 'R', 'T', 'B'] {
        for right in ['L', 'R', 'T', 'B'] {
            for arrow in ["--", "<--", "-->", "<-->", ">--<"] {
                let source = format!(
                    "architecture-beta\nservice a(server)[Alpha]\nservice b(server)[Beta]\na:{left} {arrow} {right}:b\n"
                );
                let output = render(
                    &source,
                    AsciiRenderOptions::ascii(),
                    AsciiViewportPolicy::unrestricted(),
                )
                .unwrap_or_else(|error| panic!("{left} {arrow} {right}: {error:?}"));
                let scene = scene(&output);
                assert!(scene.contains("Alpha") && scene.contains("Beta"), "{scene}");
                assert_eq!(
                    scene
                        .replace("server", "")
                        .chars()
                        .filter(|ch| matches!(ch, '<' | '>' | '^' | 'v'))
                        .count(),
                    arrow.chars().filter(|ch| matches!(ch, '<' | '>')).count(),
                    "{scene}"
                );
            }
        }
    }
}

#[test]
fn representative_groups_contacts_and_junctions_render_without_dropping_entities() {
    for source in [GROUPS, CONTACTS, JUNCTIONS] {
        let output = render(
            source,
            AsciiRenderOptions::ascii(),
            AsciiViewportPolicy::unrestricted(),
        )
        .unwrap();
        let scene = scene(&output);
        let model = model(source);
        for node in &model.nodes {
            if let Some(title) = &node.title {
                assert!(compact(scene).contains(&compact(title)), "{title}: {scene}");
            }
        }
        for group in &model.groups {
            if let Some(title) = &group.title {
                assert!(compact(scene).contains(&compact(title)), "{title}: {scene}");
            }
        }
        measured(&output);
    }
}

#[test]
fn aligned_rows_and_columns_preserve_order_and_center_across_groups() {
    let source = "architecture-beta\ngroup top(cloud)[Top]\ngroup bottom(cloud)[Bottom]\nservice a(server)[Alpha] in top\nservice b(server)[Bravo] in top\nservice c(server)[Charlie] in bottom\nservice d(server)[Delta] in bottom\na:B --> T:c\nb:B --> T:d\nalign row a b\nalign row c d\nalign column a c\nalign column b d\n";
    let output = render(
        source,
        AsciiRenderOptions::ascii(),
        AsciiViewportPolicy::unrestricted(),
    )
    .unwrap();
    let scene = scene(&output);
    let (a, b, c, d) = (
        position(scene, "Alpha"),
        position(scene, "Bravo"),
        position(scene, "Charlie"),
        position(scene, "Delta"),
    );
    assert_eq!(a.1, b.1, "{scene}");
    assert_eq!(c.1, d.1, "{scene}");
    assert!(a.0 < b.0 && c.0 < d.0 && a.1 < c.1, "{scene}");
    assert_eq!(
        a.0 + "Alpha".len() / 2,
        c.0 + "Charlie".len() / 2,
        "{scene}"
    );
    assert_eq!(b.0 + "Bravo".len() / 2, d.0 + "Delta".len() / 2, "{scene}");
}

#[test]
fn exclusive_opposite_ports_keep_a_straight_spine_and_perpendicular_junction_branches() {
    let source = "architecture-beta\nservice user(internet)[User]\nservice gateway(server)[Gateway]\nservice a(server)[Worker A]\nservice b(server)[Worker B]\njunction hub\nuser:R -- L:gateway\ngateway:R -- L:hub\na:B -- T:hub\nb:T -- B:hub\n";
    let output = render(
        source,
        AsciiRenderOptions::ascii(),
        AsciiViewportPolicy::unrestricted(),
    )
    .unwrap();
    let scene = scene(&output);
    let center = |text: &str| {
        let (x, y) = position(scene, text);
        (x + text.len() / 2, y)
    };
    let (user, gateway, a, b, hub) = (
        center("User [internet]"),
        center("Gateway [server]"),
        center("Worker A [server]"),
        center("Worker B [server]"),
        center("[+]"),
    );
    assert_eq!(user.1, gateway.1, "{scene}");
    assert_eq!(gateway.1, hub.1, "{scene}");
    assert!(user.0 < gateway.0 && gateway.0 < hub.0, "{scene}");
    assert_eq!(a.0, b.0, "{scene}");
    // An even-width diamond caption rounds one cell beside its exact contour center.
    // Geometry-level tests assert exact port and center coordinates independently.
    assert!(a.0.abs_diff(hub.0) <= 1, "{scene}");
    assert!(a.1 < hub.1 && hub.1 < b.1, "{scene}");
}

#[test]
fn ambiguous_or_nonspatial_detached_models_are_honest_complete_records() {
    let base = model(BASIC);
    let mut cases = Vec::new();
    let mut empty_id = base.clone();
    empty_id.nodes[0].id.clear();
    cases.push(empty_id);
    let mut duplicate = base.clone();
    duplicate.nodes.push(duplicate.nodes[0].clone());
    cases.push(duplicate);
    let mut missing = base.clone();
    missing.edges[0].rhs_id = "Missing endpoint".into();
    cases.push(missing);
    let mut side = base.clone();
    side.edges[0].lhs_dir = 'X';
    cases.push(side);
    let mut group = base.clone();
    group.edges[0].lhs_group = Some(true);
    cases.push(group);
    let mut owner = base.clone();
    owner.nodes[0].in_group = Some("Unknown group".into());
    cases.push(owner);
    let mut align = base.clone();
    for members in [["a", "b"], ["b", "a"]] {
        align.layout_hints.push(ArchitectureLayoutHintModel {
            direction: ArchitectureLayoutDirection::Row,
            members: members.into_iter().map(String::from).collect(),
        });
    }
    cases.push(align);
    let mut repeated = base.clone();
    repeated.layout_hints.push(ArchitectureLayoutHintModel {
        direction: ArchitectureLayoutDirection::Row,
        members: vec!["a".into(), "a".into()],
    });
    cases.push(repeated);
    for model in cases {
        let output = detached(&model);
        assert_eq!(
            output.projection,
            AsciiProjection::StructuredText,
            "{}",
            output.text
        );
        assert_eq!(output.outcome, AsciiOutputOutcome::Primary);
        assert!(!output.fallback.attempted);
        assert!(output.text.contains("Gateway") && output.text.contains("Storage"));
    }
}

#[test]
fn equivalent_centers_and_three_member_order_cycles_keep_complete_records() {
    for hints in [
        "align row a b\nalign row b c\nalign row c a\n",
        "align row a b\nalign column a b\n",
    ] {
        let source = format!(
            "architecture-beta\nservice a(server)[Alpha]\nservice b(server)[Beta]\nservice c(server)[Gamma]\n{hints}"
        );
        let output = render(
            &source,
            AsciiRenderOptions::ascii(),
            AsciiViewportPolicy::unrestricted(),
        )
        .unwrap();
        assert_eq!(
            output.projection,
            AsciiProjection::StructuredText,
            "{}",
            output.text
        );
        for value in ["Alpha", "Beta", "Gamma"] {
            assert!(output.text.contains(value));
        }
        assert!(!output.fallback.attempted);
    }
}

#[test]
fn narrow_viewports_reflow_the_complete_records() {
    for width in [60, 80, 100, 120] {
        let natural = render(
            CONTACTS,
            AsciiRenderOptions::ascii(),
            AsciiViewportPolicy::unrestricted(),
        )
        .unwrap();
        let output = render(
            CONTACTS,
            AsciiRenderOptions::ascii(),
            AsciiViewportPolicy::with_max_width(width).overflow(OverflowPolicy::Fallback),
        )
        .unwrap();
        assert!(output.emitted_extent.width <= width);
        if output.outcome == AsciiOutputOutcome::Fallback {
            for node in model(CONTACTS).nodes {
                assert!(compact(&output.text).contains(&node.id));
            }
        } else {
            assert_eq!(output.text, natural.text);
        }
        measured(&output);
    }
}

#[test]
fn cjk_width_and_all_primary_encodings_keep_authored_text() {
    let source = BASIC
        .replace("Gateway", "接收请求")
        .replace("Storage", "写入队列");
    for profile in [TerminalWidthProfile::Unicode, TerminalWidthProfile::Cjk] {
        for color in [
            AsciiColorMode::Plain,
            AsciiColorMode::Ansi16,
            AsciiColorMode::Ansi256,
            AsciiColorMode::TrueColor,
            AsciiColorMode::Html,
        ] {
            let options = AsciiRenderOptions::unicode()
                .with_color_mode(color)
                .with_terminal_width_profile(profile);
            let output = render(&source, options, AsciiViewportPolicy::unrestricted()).unwrap();
            assert_eq!(output.projection, AsciiProjection::Diagrammatic);
            assert!(output.text.contains("接收请求") && output.text.contains("写入队列"));
        }
    }
}

#[test]
fn only_advertised_layout_and_presentation_profiles_are_admitted() {
    for layout in [AsciiLayoutProfile::Auto, AsciiLayoutProfile::Compact] {
        let mut options = AsciiRenderOptions::ascii();
        options.layout_profile = layout;
        assert!(render(BASIC, options, AsciiViewportPolicy::unrestricted()).is_err());
    }
    let mut options = AsciiRenderOptions::ascii();
    options.graph_presentation = AsciiGraphPresentation::Adaptive;
    assert!(render(BASIC, options, AsciiViewportPolicy::unrestricted()).is_err());
}

#[test]
fn resource_and_cancellation_failures_never_turn_into_record_success() {
    let context = RuntimePolicy::deterministic().begin_operation().unwrap();
    let renderer = AsciiRenderer::new(AsciiRenderOptions::ascii()).unwrap();
    for limit in [
        AsciiResourceLimitId::MaxGridCells,
        AsciiResourceLimitId::MaxOutputBytes,
        AsciiResourceLimitId::MaxLayoutWorkUnits,
        AsciiResourceLimitId::MaxNestingDepth,
    ] {
        let result = renderer.render_parsed_report(
            &parse(GROUPS),
            AsciiViewportPolicy::unrestricted(),
            &OperationControl::new(),
            &context,
            AsciiResourcePolicy::default().with_limit(limit, 1).unwrap(),
        );
        assert!(
            matches!(&result,Err(AsciiError::ResourceLimitExceeded(details)) if details.limit==limit),
            "{limit:?}: {result:?}"
        );
    }
    for checkpoints in [0, 16] {
        let control = OperationControl::new();
        control.cancel_after_checkpoints(checkpoints);
        let result = renderer.render_parsed_report(
            &parse(GROUPS),
            AsciiViewportPolicy::unrestricted(),
            &control,
            &context,
            AsciiResourcePolicy::default(),
        );
        assert!(
            matches!(result, Err(AsciiError::Cancelled(_))),
            "{result:?}"
        );
    }
}

#[test]
fn large_sibling_group_separates_in_near_linear_work() {
    let mut source = String::from("architecture-beta\ngroup cloud(cloud)[Cloud]\n");
    for i in 0..48 {
        source.push_str(&format!("service s{i}(server)[S{i}] in cloud\n"));
    }
    let parsed = parse(&source);
    let context = RuntimePolicy::deterministic().begin_operation().unwrap();
    let renderer = AsciiRenderer::new(AsciiRenderOptions::ascii()).unwrap();
    // Under the old O(S^4) all-pairs clique, 48 siblings required >5M layout work units.
    // With O(S log S) sorted-chain separation, work stays well within Interactive default limits.
    let policy = AsciiResourcePolicy::default()
        .with_limit(AsciiResourceLimitId::MaxLayoutWorkUnits, 250_000)
        .unwrap();
    let output = renderer
        .render_parsed_report(
            &parsed,
            AsciiViewportPolicy::unrestricted(),
            &OperationControl::new(),
            &context,
            policy,
        )
        .expect("48 sibling services should lay out well under 250k layout work units");
    assert_eq!(output.projection, AsciiProjection::Diagrammatic);
    assert!(output.text.contains("S0") && output.text.contains("S47"));
}

#[test]
fn architecture_preserves_ansi_and_html_colors_and_escapes_untrusted_esc() {
    let mut parsed = parse(BASIC);
    let merman_model::SemanticDiagramModel::Architecture(model) = &mut parsed.model else {
        panic!("expected architecture model");
    };
    model.nodes[0].title = Some("Gateway\u{1b}[31m".to_string());

    let context = RuntimePolicy::deterministic().begin_operation().unwrap();
    let run = |mode| {
        AsciiRenderer::new(AsciiRenderOptions::ascii().with_color_mode(mode))
            .unwrap()
            .render_parsed_report(
                &parsed,
                AsciiViewportPolicy::unrestricted(),
                &OperationControl::new(),
                &context,
                AsciiResourcePolicy::default(),
            )
            .unwrap()
    };
    let plain = run(AsciiColorMode::Plain);
    let ansi = run(AsciiColorMode::TrueColor);
    let html = run(AsciiColorMode::Html);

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
fn edge_titles_use_the_route_before_a_numbered_legend() {
    let mut data = model(BASIC);
    for caption in ["HTTPS", "Retrieve all outstanding orders"] {
        data.edges[0].title = Some(caption.into());
        let output = detached(&data);
        let diagram = scene(&output);
        assert_eq!(diagram.matches(caption).count(), 1, "{diagram}");
        assert_eq!(
            diagram.matches("[1]").count(),
            if caption == "HTTPS" { 0 } else { 2 },
            "{diagram}"
        );
    }
}
