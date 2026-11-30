#![cfg(all(
    feature = "layout-shoal",
    any(
        feature = "diagram-er",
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
        let viewport_width = |svg: &str| {
            roxmltree::Document::parse(svg)
                .unwrap()
                .root_element()
                .attribute("viewBox")
                .unwrap()
                .split_ascii_whitespace()
                .nth(2)
                .unwrap()
                .parse::<f64>()
                .unwrap()
        };
        let natural = prepare(&default);
        let (natural_x, _) = separation(&natural.layout_geometry_json().unwrap());
        assert!(natural_x * x_order > NARROW_WIDTH);
        let natural_width = viewport_width(
            natural
                .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
                .unwrap()
                .svg(),
        );

        let fitted = prepare(&narrow);
        let observation = fitted.layout_adaptation().unwrap();
        assert_eq!(observation.requested_width(), NARROW_WIDTH);
        assert!(
            !observation.overflowed(),
            "{family_key} {direction}: {observation:?}"
        );
        let (fit_x, fit_y) = separation(&fitted.layout_geometry_json().unwrap());
        assert!(fit_x.abs() < NARROW_WIDTH && fit_y > 0.0);
        let fitted_width = viewport_width(
            fitted
                .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
                .unwrap()
                .svg(),
        );
        assert!(fitted_width < natural_width && fitted_width <= NARROW_WIDTH);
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
