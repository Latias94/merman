#![cfg(all(
    feature = "diagram-swimlane",
    any(feature = "layout-shoal", feature = "math")
))]

use merman_core::{MermaidEngine, ParseOptions};
use merman_render::LayoutOptions;
use merman_render::environment::RenderEnvironment;
use merman_render::family;

#[cfg(feature = "layout-shoal")]
fn render_shoal(source: &str) -> (String, merman_render::model::SwimlaneLayout) {
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap()
        .into_presentation();
    let session = RenderEnvironment::deterministic().begin_session().unwrap();
    let artifact = family::prepare(&parsed, &LayoutOptions::default(), session).unwrap();
    let layout = serde_json::from_value(
        artifact.layout_json().unwrap()["layout"]["SwimlaneDiagram"].clone(),
    )
    .unwrap();
    let svg = artifact
        .render_svg(&Default::default(), &Default::default())
        .unwrap()
        .svg()
        .to_owned();
    (svg, layout)
}

#[cfg(feature = "layout-shoal")]
fn node_foreign_object<'doc, 'input>(
    doc: &'doc roxmltree::Document<'input>,
    id: &str,
) -> roxmltree::Node<'doc, 'input> {
    doc.descendants()
        .find(|node| {
            node.attribute("data-id") == Some(id) && node.attribute("data-et") == Some("node")
        })
        .unwrap()
        .descendants()
        .find(|node| node.has_tag_name("foreignObject"))
        .unwrap()
}

#[cfg(feature = "math")]
#[test]
fn classic_builtin_swimlane_skips_empty_nested_math_when_finalizing_resvg() {
    use merman_render::svg::SvgPipeline;

    let source = r#"---
config:
  layout: swimlane
  look: classic
  htmlLabels: true
  flowchart: {htmlLabels: true}
---
swimlane-beta TB
subgraph Lane[Review]
  subgraph Hidden["$$x^2$$"]
  end
  subgraph Visible[Visible group]
    Card["$$y^2$$"]
  end
end
"#;
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap()
        .into_presentation();
    let session = RenderEnvironment::deterministic()
        .with_compiled_math_renderer()
        .begin_session()
        .unwrap();
    let artifact =
        family::prepare(&parsed, &LayoutOptions::headless_svg_defaults(), session).unwrap();
    let layout: merman_render::model::SwimlaneLayout = serde_json::from_value(
        artifact.layout_json().unwrap()["layout"]["SwimlaneDiagram"].clone(),
    )
    .unwrap();
    let svg = artifact
        .render_svg(&Default::default(), &Default::default())
        .unwrap()
        .finalize_resvg(&SvgPipeline::resvg_safe())
        .unwrap();
    let hidden = layout
        .lanes
        .iter()
        .find(|lane| lane.id == "Hidden")
        .unwrap();
    assert_eq!(hidden.parent_id.as_deref(), Some("Lane"));
    assert_eq!(hidden.title_label_width, 0.0);
    assert_eq!(hidden.title_label_height, 0.0);
    let doc = roxmltree::Document::parse(svg.svg().as_str()).unwrap();
    assert!(
        !doc.descendants()
            .any(|node| node.attribute("data-id") == Some("Hidden"))
    );
    assert!(doc.descendants().any(|node| {
        node.attribute("data-id") == Some("Visible") && node.attribute("data-et") == Some("cluster")
    }));
    let card = doc
        .descendants()
        .find(|node| {
            node.attribute("data-id") == Some("Card") && node.attribute("data-et") == Some("node")
        })
        .unwrap();
    assert!(card.descendants().any(|node| {
        node.has_tag_name("use")
            && node.attribute("class").is_some_and(|classes| {
                classes
                    .split_ascii_whitespace()
                    .any(|class| class == "merman-prepared-math-native")
            })
    }));
}

#[cfg(feature = "layout-shoal")]
#[test]
fn shoal_swimlane_triangle_and_manual_file_honor_explicit_minimum_in_layout_and_svg() {
    let source = |flowchart| {
        format!(
            r#"---
config:
  layout: shoal
  look: classic
  htmlLabels: true
  flowchart: {flowchart}
---
swimlane-beta TB
subgraph Lane[Review]
  Extract@{{ shape: tri, label: "Q" }}
  File@{{ shape: manual-file, label: "Q" }}
end
"#
        )
    };
    let (_, natural) = render_shoal(&source("{htmlLabels: true}"));
    let (svg, explicit) = render_shoal(&source("{htmlLabels: true, minNodeWidth: 144}"));
    let doc = roxmltree::Document::parse(&svg).unwrap();
    for id in ["Extract", "File"] {
        let natural = natural.nodes.iter().find(|node| node.id == id).unwrap();
        let explicit = explicit.nodes.iter().find(|node| node.id == id).unwrap();
        assert!(natural.label_width < 144.0);
        assert!(explicit.width > natural.width);
        assert!((explicit.label_width - 144.0).abs() < 1e-6);
        let viewport = node_foreign_object(&doc, id);
        assert_eq!(viewport.attribute("width"), Some("144"));
        assert!(viewport.children().any(|node| {
            node.attribute("style")
                .is_some_and(|style| style.split(';').any(|rule| rule.trim() == "width: 144px"))
        }));
    }
}

#[cfg(feature = "layout-shoal")]
#[test]
fn shoal_swimlane_structural_label_class_border_expands_layout_and_svg() {
    let source = r#"---
config:
  layout: shoal
  look: classic
  htmlLabels: true
  flowchart: {htmlLabels: true, minNodeWidth: 0}
---
swimlane-beta TB
subgraph Lane[Review]
  Card[same]
end
"#;
    let (_, plain) = render_shoal(source);
    let (svg, bordered) = render_shoal(&format!(
        "{source}classDef label display:inline-block,border:8px solid red\n"
    ));
    let doc = roxmltree::Document::parse(&svg).unwrap();
    let plain = plain.nodes.iter().find(|node| node.id == "Card").unwrap();
    let bordered = bordered
        .nodes
        .iter()
        .find(|node| node.id == "Card")
        .unwrap();
    let viewport = node_foreign_object(&doc, "Card");
    for (axis, original, measured, label_original, label_measured) in [
        (
            "width",
            plain.width,
            bordered.width,
            plain.label_width,
            bordered.label_width,
        ),
        (
            "height",
            plain.height,
            bordered.height,
            plain.label_height,
            bordered.label_height,
        ),
    ] {
        let painted = viewport.attribute(axis).unwrap().parse::<f64>().unwrap();
        assert!((measured - original - 16.0).abs() < 1e-6);
        assert!((label_measured - label_original - 16.0).abs() < 1e-6);
        assert!((painted - label_measured).abs() < 1e-6);
    }
}
