#![cfg(all(
    feature = "diagram-class",
    any(feature = "layout-shoal", feature = "layout-dagre")
))]

use merman_core::{MermaidEngine, ParseOptions};
use merman_render::environment::RenderEnvironment;
use merman_render::theme::{Color, NativeTheme};
use merman_render::{LayoutOptions, family};
use merman_render_core::theme_svg::edge_label_background::literal_fill;
use merman_theme_contract::v2::ThemeCompiler;
use roxmltree::{Document, Node};

const NAMESPACE_RELATIONS: &str = "classDiagram\ndirection LR\nnamespace Shadow {\nclass A\nclass B\n}\n\
    class C\nA --> B : internal\nB <|--* C : crossing\n";
const WHITE: Color = Color::rgb(255, 255, 255);
const DARK: Color = Color::rgb(17, 17, 17);

fn render_namespace_relations(
    layout: &str,
    cluster: &str,
    line: &str,
    canvas: Color,
    native: bool,
) -> String {
    let source = format!(
        "---\nconfig:\n  layout: {layout}\n  look: neo\n  theme: base\n  themeVariables:\n    clusterBkg: \"{cluster}\"\n{line}---\n{NAMESPACE_RELATIONS}"
    );
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(&source, ParseOptions::strict())
        .unwrap()
        .unwrap();
    let env = RenderEnvironment::deterministic();
    let session = if native {
        let theme = ThemeCompiler::new()
            .compile_json(
                br##"{"schema_version":2,"extends":"studio","roles":{"surface.container":"#111111"},"form":{"edge_label_bg":"transparent"}}"##,
                None,
            )
            .unwrap();
        env.begin_session_with_native_theme(NativeTheme::new(theme))
    } else {
        env.begin_session()
    }
    .unwrap()
    .with_canvas_background(canvas);
    family::prepare(
        parsed.presentation(),
        &LayoutOptions::headless_svg_defaults(),
        session,
    )
    .unwrap()
    .render_svg(&Default::default(), &Default::default())
    .unwrap()
    .svg()
    .to_owned()
}

fn declaration<'a>(style: &'a str, property: &str) -> Option<&'a str> {
    style
        .split(';')
        .filter_map(|rule| rule.split_once(':'))
        .filter_map(|(name, value)| (name.trim() == property).then_some(value.trim()))
        .next_back()
}

fn rule(doc: &Document<'_>, selector: &str, property: &str) -> Color {
    let css = doc
        .descendants()
        .find(|n| n.has_tag_name("style"))
        .unwrap()
        .text()
        .unwrap();
    let block = css
        .split_once(selector)
        .unwrap()
        .1
        .split_once('}')
        .unwrap()
        .0;
    literal_fill(declaration(block, property).unwrap()).unwrap()
}

fn paint(node: Node<'_, '_>, property: &str) -> Option<Color> {
    node.attribute("style")
        .and_then(|style| declaration(style, property))
        .or_else(|| node.attribute(property))
        .and_then(literal_fill)
}

fn edge<'a, 'input>(doc: &'a Document<'input>, id: &str) -> Node<'a, 'input> {
    doc.descendants()
        .find(|n| n.attribute("data-edge") == Some("true") && n.attribute("data-id") == Some(id))
        .unwrap()
}

fn marker<'a, 'input>(shaft: Node<'a, 'input>, side: &str) -> Node<'a, 'input> {
    let parent = shaft.parent_element().unwrap();
    let reference = parent
        .children()
        .filter(|n| n.attribute("d") == shaft.attribute("d"))
        .find_map(|n| n.attribute(side))
        .expect("marker on the shaft or its coincident carrier");
    let id = reference
        .strip_prefix("url(#")
        .unwrap()
        .strip_suffix(')')
        .unwrap();
    parent
        .document()
        .descendants()
        .find(|n| n.has_tag_name("marker") && n.attribute("id") == Some(id))
        .expect("local marker definition")
}

#[cfg(feature = "layout-shoal")]
#[test]
fn shoal_class_adapts_the_shaft_and_each_marker_to_the_painted_namespace() {
    let svg = render_namespace_relations("shoal", "#111111", "", WHITE, false);
    let authored = render_namespace_relations(
        "shoal",
        "#111111",
        "    lineColor: '#0b0b0b'\n",
        WHITE,
        false,
    );
    let doc = Document::parse(&svg).unwrap();
    let authored = Document::parse(&authored).unwrap();
    let fill = rule(&doc, ".cluster rect{", "fill");
    let default_ink = rule(&doc, ".relation{", "stroke");
    assert_eq!(fill, DARK);

    let internal = edge(&doc, "id_A_B_1");
    let internal_marker = marker(internal, "marker-end");
    assert!(
        paint(internal, "stroke")
            .unwrap_or(default_ink)
            .contrast(fill)
            >= 3.0
    );
    assert!(
        paint(internal_marker.first_element_child().unwrap(), "fill")
            .unwrap_or(default_ink)
            .contrast(fill)
            >= 3.0
    );

    let crossing = edge(&doc, "id_B_C_2");
    let control = edge(&authored, "id_B_C_2");
    let start = marker(crossing, "marker-start");
    let end = marker(crossing, "marker-end");
    assert!(
        paint(start.first_element_child().unwrap(), "stroke")
            .unwrap_or(default_ink)
            .contrast(fill)
            >= 3.0
    );
    assert!(
        paint(end.first_element_child().unwrap(), "fill")
            .unwrap_or(default_ink)
            .contrast(WHITE)
            >= 3.0
    );
    assert_eq!(
        paint(start.first_element_child().unwrap(), "fill"),
        Some(Color::TRANSPARENT)
    );

    assert_eq!(crossing.attribute("d"), control.attribute("d"));
    assert_eq!(
        crossing.attribute("data-points"),
        control.attribute("data-points")
    );
    let control_start = marker(control, "marker-start");
    for attribute in [
        "refX",
        "refY",
        "markerWidth",
        "markerHeight",
        "viewBox",
        "orient",
        "markerUnits",
    ] {
        assert_eq!(
            start.attribute(attribute),
            control_start.attribute(attribute),
            "{attribute}"
        );
    }
    assert_eq!(
        start.first_element_child().unwrap().attribute("points"),
        control_start
            .first_element_child()
            .unwrap()
            .attribute("points")
    );
    assert_eq!(
        rule(&authored, ".relation{", "stroke"),
        Color::rgb(11, 11, 11)
    );
    assert_eq!(paint(control, "stroke"), None);
    assert_eq!(
        paint(control_start.first_element_child().unwrap(), "stroke"),
        None
    );
}

#[cfg(feature = "layout-shoal")]
#[test]
fn shoal_class_composites_namespace_alpha_over_the_runtime_canvas() {
    let cluster = "rgba(0, 0, 0, 0.5)";
    for canvas in [WHITE, DARK] {
        let svg = render_namespace_relations("shoal", cluster, "", canvas, false);
        let doc = Document::parse(&svg).unwrap();
        let fill = rule(&doc, ".cluster rect{", "fill").composite(canvas, 1.0);
        let shaft = edge(&doc, "id_A_B_1");
        let adapted = paint(shaft, "stroke");
        assert_eq!(adapted.is_some(), canvas == DARK);
        assert!(
            adapted
                .unwrap_or_else(|| rule(&doc, ".relation{", "stroke"))
                .contrast(fill)
                >= 3.0
        );
    }
}

#[test]
fn class_namespace_casing_reuses_the_caption_cutout() {
    for layout in [
        #[cfg(feature = "layout-shoal")]
        "shoal",
        #[cfg(feature = "layout-dagre")]
        "dagre",
    ] {
        let svg = render_namespace_relations(layout, "#ffffde", "", WHITE, true);
        let doc = Document::parse(&svg).unwrap();
        let fill = rule(&doc, ".cluster rect{", "fill");
        assert_eq!(fill, DARK);
        let shaft = edge(&doc, "id_B_C_2");
        let clip = shaft
            .attribute("clip-path")
            .expect("transparent caption cutout");
        let casing = shaft
            .prev_sibling_element()
            .expect("contrasting casing beneath shaft");
        assert_eq!(casing.attribute("d"), shaft.attribute("d"));
        assert_eq!(casing.attribute("clip-path"), Some(clip));
        assert_eq!(casing.attribute("aria-hidden"), Some("true"));
        let ink = paint(shaft, "stroke").unwrap_or_else(|| rule(&doc, ".relation{", "stroke"));
        let outline = paint(casing, "stroke").expect("casing ink");
        for surface in [fill, WHITE] {
            assert!(
                ink.contrast(surface).max(outline.contrast(surface)) >= 3.0,
                "{layout}"
            );
        }
        for side in ["marker-start", "marker-end"] {
            assert!(marker(shaft, side).first_element_child().is_some());
        }
    }
}

#[cfg(feature = "layout-shoal")]
#[test]
fn shoal_class_dark_entity_divider_uses_important_inline_stroke() {
    let source = r##"---
config:
  layout: shoal
  htmlLabels: false
---
classDiagram
  class Account {
    +int id
    +debit()
  }
  style Account fill:#111111
"##;
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap();
    let session = RenderEnvironment::deterministic()
        .begin_session()
        .unwrap()
        .with_canvas_background(WHITE);
    let svg = family::prepare(
        parsed.presentation(),
        &LayoutOptions::headless_svg_defaults(),
        session,
    )
    .unwrap()
    .render_svg(&Default::default(), &Default::default())
    .unwrap()
    .svg()
    .to_owned();
    let doc = Document::parse(&svg).unwrap();
    let dividers: Vec<_> = doc
        .descendants()
        .filter(|n| {
            n.has_tag_name("path")
                && n.parent().is_some_and(|p| {
                    p.attribute("class")
                        .is_some_and(|cls| cls.split_whitespace().any(|c| c == "divider"))
                })
        })
        .collect();
    assert!(!dividers.is_empty(), "expected class member dividers");
    for divider in dividers {
        let style = divider.attribute("style").unwrap_or_default();
        assert!(
            style.contains("stroke:#FFFFFF !important"),
            "divider must override .divider path CSS with !important: {style}"
        );
    }
}
