#![cfg(all(
    feature = "layout-shoal",
    any(feature = "diagram-class", feature = "diagram-usecase")
))]

use merman_core::{MermaidEngine, ParseOptions};
use merman_render::environment::RenderEnvironment;
use merman_render::svg::{SvgPipeline, SvgRenderOptions};
use merman_render::theme::{Appearance, Color, NativeTheme};
use merman_render::{LayoutOptions, family};
use merman_theme_contract::v2::{BuiltinPreset, ThemeCompiler};
use roxmltree::{Document, Node};

fn assert_marker(body: &str, attribute: &str, check: impl Fn(Node<'_, '_>)) {
    let source = format!("---\nconfig: {{layout: shoal, htmlLabels: false}}\n---\n{body}");
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(&source, ParseOptions::strict())
        .unwrap()
        .unwrap();
    let theme = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, Some(Appearance::Dark))
        .unwrap();
    let session = RenderEnvironment::deterministic()
        .begin_session_with_native_theme(NativeTheme::new(theme))
        .unwrap()
        .with_canvas_background(Color::TRANSPARENT);
    let rendered = family::prepare(
        parsed.presentation(),
        &LayoutOptions::headless_svg_defaults(),
        session,
    )
    .unwrap()
    .render_svg(&SvgRenderOptions::default(), &Default::default())
    .unwrap();
    let check_svg = |svg: &str| {
        let document = Document::parse(svg).unwrap();
        let id = document
            .descendants()
            .find_map(|node| node.attribute(attribute))
            .unwrap();
        let id = id.strip_prefix("url(#").unwrap().strip_suffix(')').unwrap();
        let marker = document
            .descendants()
            .find(|node| node.has_tag_name("marker") && node.attribute("id") == Some(id))
            .unwrap();
        check(marker);
    };
    check_svg(rendered.svg());
    let portable = rendered.finalize_resvg(&SvgPipeline::resvg_safe()).unwrap();
    check_svg(portable.svg().as_str());
}

#[cfg(feature = "diagram-class")]
#[test]
fn shoal_class_lollipops_keep_the_namespace_visible_inside_the_ring() {
    assert_marker(
        "classDiagram\ndirection LR\nnamespace Applications {\nclass A\nclass B\n}\nA ()-- B\n",
        "marker-start",
        |marker| {
            let circle = marker.first_element_child().unwrap();
            assert!(circle.has_tag_name("circle"));
            assert_eq!(circle.attribute("fill"), Some("transparent"));
        },
    );
}

#[cfg(feature = "diagram-usecase")]
#[test]
fn shoal_usecase_generalization_exposes_the_panel_through_the_triangle() {
    assert_marker(
        "usecase-beta\ndirection LR\nsystemBoundary App(Application)\nA(Review)\nB(Approve)\nend\nB --|> A\n",
        "marker-end",
        |marker| {
            assert!(marker.attribute("class").unwrap().contains("extension"));
            let shape = marker.first_element_child().unwrap();
            assert!(shape.attribute("style").unwrap().contains("fill:none"));
        },
    );
}
