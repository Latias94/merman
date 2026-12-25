use merman_core::{MermaidEngine, ParseOptions};
use merman_render::LayoutOptions;
use merman_render::environment::{RenderEnvironment, RenderSession};
use merman_render::family;
use merman_render::svg::{SvgDebugOptions, SvgRenderOptions};

fn render_er(layout: &str, look: &str) -> String {
    let source = format!(
        "---\nconfig:\n  layout: {layout}\n  look: {look}\n  themeVariables:\n    strokeWidth: 3\n    mainBkg: '#123456'\n---\nerDiagram\nA ||--o{{ B : owns\n"
    );
    render_er_source(&source)
}

fn render_er_source(source: &str) -> String {
    render_er_in_session(
        source,
        RenderEnvironment::deterministic().begin_session().unwrap(),
    )
}

fn render_er_in_session(source: &str, session: RenderSession) -> String {
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::default())
        .unwrap()
        .unwrap()
        .into_presentation();
    family::prepare(&parsed, &LayoutOptions::headless_svg_defaults(), session)
        .unwrap()
        .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
        .unwrap()
        .svg()
        .to_owned()
}

#[cfg(feature = "layout-dagre")]
#[test]
fn er_classic_zero_markers_respect_the_canvas() {
    use merman_render::theme::Color;

    let environment = RenderEnvironment::deterministic();
    let source =
        "---\nconfig:\n  layout: dagre\n  look: classic\n---\nerDiagram\nA |o--o{ B : owns\n";
    for (background, fill) in [
        (Color::TRANSPARENT, "none"),
        (Color::rgb(18, 52, 86), "#123456"),
    ] {
        let session = environment
            .begin_session()
            .unwrap()
            .with_canvas_background(background);
        let svg = render_er_in_session(source, session);
        let doc = roxmltree::Document::parse(&svg).unwrap();
        let circles = doc
            .descendants()
            .filter(|node| {
                node.has_tag_name("circle") && node.parent().unwrap().has_tag_name("marker")
            })
            .collect::<Vec<_>>();
        assert_eq!(circles.len(), 4);
        for circle in circles {
            assert_eq!(circle.attribute("fill"), Some(fill));
        }
        if fill == "none" {
            let edge = doc
                .descendants()
                .find(|node| node.attribute("data-edge") == Some("true"))
                .unwrap();
            let mask_id = edge
                .attribute("mask")
                .unwrap()
                .strip_prefix("url(#")
                .unwrap()
                .trim_end_matches(')');
            let mask = doc
                .descendants()
                .find(|node| node.attribute("id") == Some(mask_id))
                .unwrap();
            assert!(mask.has_tag_name("mask"));
            assert_eq!(mask.attribute("maskUnits"), Some("userSpaceOnUse"));
            assert_eq!(
                mask.children()
                    .filter(|child| child.has_tag_name("circle"))
                    .count(),
                2
            );
        }
    }
}

#[cfg(feature = "layout-shoal")]
#[test]
fn er_shoal_dashed_single_cardinalities_join_the_entity_wall() {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use kurbo::{BezPath, ParamCurve, PathEl, PathSeg, Point, Shape};
    use merman_render::model::LayoutPoint;

    for look in ["classic", "neo"] {
        let svg = render_er_source(&format!(
            r#"---
config:
  layout: shoal
  look: {look}
---
erDiagram
  direction RL
  subgraph Domain ["Domain"]
    A ||..o| B : first
    C |o..|| D : second
  end
  style Domain fill:#1a1a2e
"#,
        ));
        let document = roxmltree::Document::parse(&svg).unwrap();
        let edges: Vec<_> = document
            .descendants()
            .filter(|node| node.attribute("data-edge") == Some("true"))
            .collect();
        assert_eq!(edges.len(), 2);
        for edge in edges {
            assert!(
                edge.attribute("class")
                    .unwrap()
                    .contains("edge-pattern-dashed")
            );
            let reference = |node: roxmltree::Node<'_, '_>, attribute| {
                let id = node
                    .attribute(attribute)
                    .unwrap()
                    .strip_prefix("url(#")
                    .unwrap()
                    .strip_suffix(')')
                    .unwrap();
                document
                    .descendants()
                    .find(|node| node.attribute("id") == Some(id))
                    .unwrap()
            };
            let points: Vec<LayoutPoint> = serde_json::from_slice(
                &STANDARD
                    .decode(edge.attribute("data-points").unwrap())
                    .unwrap(),
            )
            .unwrap();
            let shaft = BezPath::from_svg(edge.attribute("d").unwrap()).unwrap();
            let clip = reference(edge.parent_element().unwrap(), "clip-path");
            let clip = clip.first_element_child().unwrap();
            assert_eq!(clip.attribute("clip-rule"), Some("evenodd"));
            let frame = BezPath::from_svg(clip.attribute("d").unwrap()).unwrap();
            let contours: Vec<_> = frame
                .elements()
                .split_inclusive(|element| matches!(element, PathEl::ClosePath))
                .collect();
            assert_eq!(contours.len(), 2);
            let center = BezPath::from_vec(contours[1].to_vec())
                .bounding_box()
                .center();
            let number = |node: roxmltree::Node<'_, '_>, attribute| {
                node.attribute(attribute).unwrap().parse::<f64>().unwrap()
            };
            let terminals = [
                (
                    "marker-start",
                    &points[0],
                    shaft.segments().next().unwrap().start(),
                ),
                (
                    "marker-end",
                    points.last().unwrap(),
                    shaft.segments().last().unwrap().end(),
                ),
            ];
            for (attribute, contact, shaft_end) in terminals {
                let marker = reference(edge, attribute);
                let x = number(marker, "refX");
                let wall = if attribute == "marker-start" {
                    0.0
                } else {
                    number(marker, "markerWidth")
                };
                let stem = shaft_end - Point::new(contact.x, contact.y);
                assert!((stem.hypot() - 15.0).abs() < 1e-6);
                assert_eq!((x - wall).abs(), 15.0);
                let glyph = marker.last_element_child().unwrap();
                let path = BezPath::from_svg(glyph.attribute("d").unwrap()).unwrap();
                assert!(
                    path.segments()
                        .any(|segment| matches!(segment, PathSeg::Line(line)
                    if line.p0 == Point::new(wall, 9.0) && line.p1 == Point::new(x, 9.0)))
                );
                if let Some(circle) = marker.children().find(|shape| shape.has_tag_name("circle")) {
                    assert_eq!(circle.attribute("fill"), Some("none"));
                    let expected = shaft_end + stem.normalize() * number(circle, "r");
                    assert!((center - expected).hypot() < 1e-6);
                    assert_eq!(frame.winding(center) % 2, 0);
                }
            }
        }
    }
}

#[cfg(feature = "layout-shoal")]
#[test]
fn er_shoal_reveals_the_host_behind_zero_markers_without_a_known_canvas() {
    let source = "---\nconfig:\n  layout: shoal\n  look: neo\n---\nerDiagram\nA |o..o| B : owns\n";
    let svg = render_er_source(source);
    let document = roxmltree::Document::parse(&svg).unwrap();
    let edge = document
        .descendants()
        .find(|node| node.attribute("data-edge") == Some("true"))
        .unwrap();
    assert!(
        edge.parent_element()
            .unwrap()
            .attribute("clip-path")
            .is_some()
    );
    for circle in document.descendants().filter(|node| {
        node.has_tag_name("circle") && node.parent_element().unwrap().has_tag_name("marker")
    }) {
        assert_eq!(circle.attribute("fill"), Some("none"));
    }
}

#[cfg(all(feature = "layout-dagre", feature = "rough-svg"))]
#[test]
fn er_neo_cardinality_markers_use_theme_and_source_geometry() {
    for look in ["neo", "classic", "handDrawn"] {
        let svg = render_er("dagre", look);
        let document = roxmltree::Document::parse(&svg).unwrap();
        let markers: Vec<_> = document
            .descendants()
            .filter(|node| node.has_tag_name("marker"))
            .collect();
        assert_eq!(markers.len(), 8);
        for marker in markers {
            assert_eq!(
                marker.attribute("markerUnits"),
                (look == "neo").then_some("userSpaceOnUse")
            );
            for shape in marker.children().filter(|node| node.is_element()) {
                assert_eq!(
                    shape.attribute("stroke-width"),
                    (look == "neo").then_some("3")
                );
                if shape.has_tag_name("circle") {
                    assert_eq!(
                        shape.attribute("fill"),
                        Some(if look == "neo" { "#123456" } else { "white" })
                    );
                    if marker.attribute("id").unwrap().ends_with("zeroOrMoreStart") {
                        assert_eq!(
                            shape.attribute("cx"),
                            Some(if look == "neo" { "45.5" } else { "48" })
                        );
                    }
                    if marker.attribute("id").unwrap().ends_with("zeroOrMoreEnd") {
                        assert_eq!(
                            shape.attribute("cx"),
                            Some(if look == "neo" { "11" } else { "9" })
                        );
                    }
                }
            }
        }
    }
}

#[cfg(feature = "layout-elk")]
#[test]
fn er_elk_common_painter_keeps_edges_between_clusters_and_nodes() {
    let svg = render_er("elk", "neo");
    let document = roxmltree::Document::parse(&svg).unwrap();
    let root = document
        .descendants()
        .find(|node| node.attribute("class") == Some("root"))
        .unwrap();
    let groups: Vec<_> = root
        .children()
        .filter(|node| node.is_element())
        .map(|node| node.attribute("class").unwrap_or(""))
        .collect();
    assert_eq!(
        groups,
        ["clusters", "edges edgePaths", "edgeLabels", "nodes"]
    );
}

#[cfg(feature = "layout-elk")]
#[test]
fn er_elk_uses_rounded_paths_default_fill_and_neo_masks() {
    for look in ["neo", "classic"] {
        let svg = render_er_source(&format!(
            "---\nconfig:\n  layout: elk\n  look: {look}\n---\nerDiagram\nCUSTOMER ||--|{{ ADDRESS : invoiced\nCUSTOMER ||..|{{ ADDRESS : receives\n"
        ));
        let document = roxmltree::Document::parse(&svg).unwrap();
        let paths: Vec<_> = document
            .descendants()
            .filter(|node| node.attribute("data-edge") == Some("true"))
            .collect();
        assert_eq!(paths.len(), 2);
        assert!(
            paths
                .iter()
                .any(|path| path.attribute("d").unwrap().contains('Q'))
        );
        for path in paths {
            assert!(!path.attribute("d").unwrap().contains('C'));
            let style = path.attribute("style").unwrap();
            assert!(style.ends_with("fill:none;;;fill:none"), "{style}");
            assert!(!style.contains("undefined"), "{style}");
            if look == "neo" {
                assert!(style.starts_with("stroke-dasharray: 0 0 "), "{style}");
                assert!(style.contains("stroke-dashoffset: 0;"), "{style}");
                if path
                    .attribute("class")
                    .unwrap()
                    .contains("edge-pattern-dashed")
                {
                    assert!(style.starts_with("stroke-dasharray: 0 0 2 2 "), "{style}");
                }
            } else {
                assert!(!style.contains("stroke-dashoffset:"), "{style}");
            }
        }
    }
}

#[cfg(feature = "layout-elk")]
#[test]
fn er_neo_stylesheet_matches_mermaid12_reference() {
    let name = "upstream_cypress_erdiagram_spec_should_render_an_er_diagram_with_multiple_relationships_between_003";
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures");
    let source = std::fs::read_to_string(root.join("er").join(format!("{name}.mmd"))).unwrap();
    let upstream =
        std::fs::read_to_string(root.join("upstream-svgs/er").join(format!("{name}.svg"))).unwrap();
    let local = render_er_source(&source);
    let stylesheet = |svg: &str| {
        roxmltree::Document::parse(svg)
            .unwrap()
            .descendants()
            .find(|node| node.has_tag_name("style"))
            .and_then(|node| node.text())
            .unwrap()
            .to_owned()
    };
    assert_eq!(
        stylesheet(&local),
        stylesheet(&upstream).replace(name, "merman")
    );
}

#[cfg(feature = "layout-elk")]
#[test]
fn er_palette_styles_cover_stamped_slots_and_wrap_backgrounds() {
    let svg = render_er_source(
        "---\nconfig:\n  theme: redux-color\n  themeVariables:\n    THEME_COLOR_LIMIT: 1\n    borderColorArray: ['#112233 ', '#445566']\n    bkgColorArray: ['#aabbcc ']\n---\nerDiagram\nA ||--o{ B : owns\n",
    );
    assert!(svg.contains(r##"[data-color-id="color-1"].node path{stroke:#445566;fill:#aabbcc;}"##));
    assert!(svg.contains(r##"[data-color-id="color-0"].node path{stroke:#112233;fill:#aabbcc;}"##));
}
