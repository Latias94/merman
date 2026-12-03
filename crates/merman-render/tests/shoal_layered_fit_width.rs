#![cfg(all(
    feature = "layout-shoal",
    any(
        feature = "diagram-architecture",
        feature = "diagram-c4",
        feature = "diagram-er",
        feature = "diagram-flowchart",
        feature = "diagram-requirement",
        feature = "diagram-usecase"
    )
))]

use merman_core::{MermaidEngine, ParseOptions};
use merman_render::environment::RenderEnvironment;
use merman_render::family;
use merman_render::svg::{SvgDebugOptions, SvgRenderOptions};
use merman_render::{LayoutAdaptation, LayoutOptions};

const NARROW_WIDTH: f64 = 420.0;

fn view_box(svg: &str) -> [f64; 4] {
    roxmltree::Document::parse(svg)
        .unwrap()
        .root_element()
        .attribute("viewBox")
        .unwrap()
        .split_ascii_whitespace()
        .map(|value| value.parse().unwrap())
        .collect::<Vec<_>>()
        .try_into()
        .unwrap()
}

#[cfg(any(
    feature = "diagram-er",
    feature = "diagram-requirement",
    feature = "diagram-usecase"
))]
fn check_width_turn(source: &str, family_key: &str, from: &str, to: &str) {
    let engine = MermaidEngine::new();
    let environment = RenderEnvironment::deterministic();
    let default = LayoutOptions::headless_svg_defaults();
    let narrow = default
        .clone()
        .with_adaptation(LayoutAdaptation::FitWidth)
        .with_container_size(NARROW_WIDTH, 900.0);
    for (direction, x_order) in [("LR", 1.0), ("RL", -1.0)] {
        let source = format!(
            "---\nconfig:\n  layout: shoal\n  htmlLabels: false\n---\n{}",
            source.replace("$direction", direction)
        );
        let parsed = engine
            .parse_diagram_for_render_model_sync(&source, ParseOptions::strict())
            .unwrap()
            .unwrap()
            .into_presentation();
        let prepare = |options| {
            family::prepare(&parsed, options, environment.begin_session().unwrap()).unwrap()
        };
        let separation = |geometry: &serde_json::Value| {
            let nodes = geometry["layout"][family_key]["nodes"].as_array().unwrap();
            let node = |id| {
                nodes
                    .iter()
                    .find(|node| node["id"].as_str() == Some(id))
                    .unwrap()
            };
            let delta =
                |axis| node(to)[axis].as_f64().unwrap() - node(from)[axis].as_f64().unwrap();
            (delta("x"), delta("y"))
        };
        let natural = prepare(&default);
        let (natural_x, _) = separation(&natural.layout_geometry_json().unwrap());
        assert!(natural_x * x_order > NARROW_WIDTH);
        let natural_width = view_box(
            natural
                .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
                .unwrap()
                .svg(),
        )[2];

        let fitted = prepare(&narrow);
        let observation = fitted.layout_adaptation().unwrap();
        assert_eq!(observation.requested_width(), NARROW_WIDTH);
        assert!(
            !observation.overflowed(),
            "{family_key} {direction}: {observation:?}"
        );
        let (fit_x, fit_y) = separation(&fitted.layout_geometry_json().unwrap());
        assert!(fit_x.abs() < NARROW_WIDTH && fit_y > 0.0);
        let fitted_width = view_box(
            fitted
                .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
                .unwrap()
                .svg(),
        )[2];
        assert!(fitted_width < natural_width && fitted_width <= NARROW_WIDTH);
    }
}

#[cfg(any(
    feature = "diagram-architecture",
    feature = "diagram-c4",
    feature = "diagram-flowchart"
))]
fn fitted_options() -> LayoutOptions {
    LayoutOptions::headless_svg_defaults()
        .with_adaptation(LayoutAdaptation::FitWidth)
        .with_container_size(NARROW_WIDTH, 900.0)
}

#[cfg(any(
    feature = "diagram-architecture",
    feature = "diagram-c4",
    feature = "diagram-flowchart"
))]
fn assert_completed_viewport(rendered: family::RenderedFamilySvg) -> f64 {
    let width = view_box(rendered.svg())[2];
    let observation = rendered.into_completion().layout_adaptation().unwrap();
    assert_eq!(observation.requested_width(), NARROW_WIDTH);
    assert_eq!(observation.actual_width(), width);
    assert_eq!(observation.overflowed(), width > NARROW_WIDTH);
    width
}

#[cfg(feature = "diagram-c4")]
#[test]
fn shoal_c4_contains_the_card_stroke_at_zero_margin_and_reports_fitted_root_width() {
    use merman_render::model::C4DiagramLayout;

    for margin in [0.0, 23.0] {
        let source = format!(
            "---\nconfig: {{layout: shoal, c4: {{diagramMarginX: {margin}}}}}\n---\n\
             C4Context\nSystem(a, \"Card\")\n"
        );
        let diagram = MermaidEngine::new()
            .parse_diagram_for_render_model_sync(&source, ParseOptions::strict())
            .unwrap()
            .unwrap()
            .into_presentation();
        let environment = RenderEnvironment::deterministic();
        let prepare = |options: &LayoutOptions| {
            family::prepare(&diagram, options, environment.begin_session().unwrap()).unwrap()
        };
        let natural = prepare(&LayoutOptions::headless_svg_defaults());
        let layout: C4DiagramLayout =
            serde_json::from_value(natural.layout_json().unwrap()["layout"]["C4Diagram"].clone())
                .unwrap();
        let card = &layout.shapes[0];
        let svg = natural
            .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
            .unwrap();
        let [left, _, width, _] = view_box(svg.svg());
        assert!((left - (card.x - margin - 1.0)).abs() < 1e-6);
        assert!((width - (card.width + 2.0 * (margin + 1.0))).abs() < 1e-6);

        let fitted = prepare(&fitted_options());
        let prepared_width = fitted.layout_adaptation().unwrap().actual_width();
        let fitted_width = assert_completed_viewport(
            fitted
                .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
                .unwrap(),
        );
        assert!((fitted_width - prepared_width).abs() < 1e-6);
    }
}

#[cfg(feature = "diagram-architecture")]
#[test]
fn shoal_architecture_reports_the_root_width_with_the_authored_group_stroke() {
    let render = |stroke| {
        let source = format!(
            "---\nconfig:\n  layout: shoal\n  architecture: {{padding: 17}}\n  themeVariables: {{archGroupBorderWidth: {stroke}px}}\n---\n\
             architecture-beta\ngroup g[Group]\nservice a(server) in g\n"
        );
        let diagram = MermaidEngine::new()
            .parse_diagram_for_render_model_sync(&source, ParseOptions::strict())
            .unwrap()
            .unwrap()
            .into_presentation();
        let artifact = family::prepare(
            &diagram,
            &fitted_options(),
            RenderEnvironment::deterministic().begin_session().unwrap(),
        )
        .unwrap();
        let rendered = artifact
            .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
            .unwrap();
        assert_completed_viewport(rendered)
    };
    assert!((render(12) - render(2) - 10.0).abs() < 1e-6);
}

#[cfg(feature = "diagram-flowchart")]
#[test]
fn shoal_flowchart_reports_the_width_of_each_emitted_root() {
    let diagram = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(
            "---\nconfig: {layout: shoal, look: classic, htmlLabels: false}\n---\nflowchart LR\nA[Authorize]\n",
            ParseOptions::strict(),
        )
        .unwrap()
        .unwrap()
        .into_presentation();
    let environment = RenderEnvironment::deterministic();
    let prepare = || {
        family::prepare(
            &diagram,
            &fitted_options(),
            environment.begin_session().unwrap(),
        )
        .unwrap()
    };
    let options = SvgRenderOptions::default();
    let debug = SvgDebugOptions::default();
    assert_completed_viewport(prepare().render_svg(&options, &debug).unwrap());

    #[cfg(feature = "native-compact")]
    {
        use merman_render::svg::{SvgGeneration, SvgOutputProfile};

        let artifact = prepare();
        let draw_list = artifact.render_draw_list(&options).unwrap();
        let compact_width = assert_completed_viewport(
            artifact
                .render_svg_for_target(
                    &options,
                    &debug,
                    None,
                    SvgGeneration::Full,
                    SvgOutputProfile::NativeCompact,
                )
                .unwrap(),
        );
        assert!((compact_width - draw_list.viewport().view_box.width).abs() < 1e-6);
    }
}

#[cfg(feature = "diagram-er")]
#[test]
fn shoal_can_turn_er_relationships_and_their_crow_foot_ports() {
    check_width_turn(
        "erDiagram\ndirection $direction\n\
         AUTHENTICATION_REQUEST ||--o{ ACCOUNT_CREDENTIAL : verifies\n\
         ACCOUNT_CREDENTIAL ||--|{ PERMISSION_GRANT : authorizes\n\
         PERMISSION_GRANT ||--o| AUDIT_RECORD : records\n",
        "ErDiagram",
        "entity-AUTHENTICATION_REQUEST-0",
        "entity-AUDIT_RECORD-3",
    );
}

#[cfg(feature = "diagram-requirement")]
#[test]
fn shoal_can_turn_requirement_chains_at_narrow_width() {
    check_width_turn(
        "requirementDiagram\ndirection $direction\n\
         requirement A {\n  id: A\n  text: Token construction\n}\n\
         requirement B {\n  id: B\n  text: Token verification\n}\n\
         requirement C {\n  id: C\n  text: Session preparation\n}\n\
         requirement D {\n  id: D\n  text: Response approval\n}\n\
         A - contains -> B\nB - refines -> C\nC - contains -> D\n",
        "RequirementDiagram",
        "A",
        "D",
    );
}

#[cfg(feature = "diagram-usecase")]
#[test]
fn shoal_can_turn_usecase_chains_across_a_system_boundary() {
    check_width_turn(
        "usecase-beta\ndirection $direction\nactor A\nsystemBoundary App(Application)\n\
         B(Authorize a new service account)\nC(Reconcile the received credentials)\n\
         D(Finalize the pending registration)\nend\nA --> B\nB --> C\nC --> D\n",
        "UsecaseDiagram",
        "A",
        "D",
    );
}
