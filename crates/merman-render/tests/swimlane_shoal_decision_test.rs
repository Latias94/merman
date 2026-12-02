#![cfg(all(feature = "diagram-swimlane", feature = "layout-shoal"))]

use merman_core::{MermaidEngine, ParseOptions};
use merman_render::environment::RenderEnvironment;
use merman_render::model::{SwimlaneLayout, SwimlaneNodeLayout};
use merman_render::theme::NativeTheme;
use merman_render::{LayoutOptions, family};
use merman_theme_contract::v2::{BuiltinPreset, ThemeCompiler};

#[test]
fn studio_swimlane_decisions_respect_an_explicit_minimum_width() {
    let studio = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, None)
        .unwrap();
    let layout_decision = |minimum| {
        let source = format!(
            "---\nconfig:\n  layout: shoal\n  htmlLabels: false\n{minimum}---\n\
             swimlane-beta LR\nsubgraph L[Review]\nA{{OK?}} --> B[Next]\nend\n"
        );
        let parsed = MermaidEngine::new()
            .parse_diagram_for_render_model_sync(&source, ParseOptions::strict())
            .unwrap()
            .unwrap();
        let session = RenderEnvironment::deterministic()
            .begin_session_with_native_theme(NativeTheme::new(studio.clone()))
            .unwrap();
        let artifact =
            family::prepare(parsed.presentation(), &LayoutOptions::default(), session).unwrap();
        let json = artifact.layout_geometry_json().unwrap();
        let layout: SwimlaneLayout =
            serde_json::from_value(json["layout"]["SwimlaneDiagram"].clone()).unwrap();
        layout
            .nodes
            .into_iter()
            .find(|node| node.id == "A")
            .unwrap()
    };

    let natural = layout_decision("");
    let zero = layout_decision("  flowchart: {minNodeWidth: 0}\n");
    let wide = layout_decision("  flowchart: {minNodeWidth: 300}\n");
    let dimensions = |node: &SwimlaneNodeLayout| [node.width, node.height];
    assert_eq!(dimensions(&natural), dimensions(&zero));
    assert!(natural.label_width < 300.0);
    assert_eq!(wide.label_width, 300.0);
    assert_eq!(wide.label_height, natural.label_height);
    assert!((wide.width - natural.width - (300.0 - natural.label_width)).abs() < 1e-6);
    assert!((wide.width / wide.height - 1.6).abs() < 1e-6);
}
