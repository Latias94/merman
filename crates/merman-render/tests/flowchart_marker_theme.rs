#![cfg(feature = "diagram-flowchart")]

use merman_core::{MermaidEngine, ParseOptions};
use merman_render::environment::RenderEnvironment;
use merman_render::svg::{SvgDebugOptions, SvgRenderOptions};
use merman_render::theme::NativeTheme;
use merman_render::{LayoutOptions, family};
use merman_theme_contract::v2::ThemeCompiler;
use roxmltree::{Document, Node};

#[cfg(feature = "layout-elk")]
#[test]
fn native_theme_v2_flowchart_markers_follow_direction_and_preserve_link_color() {
    let theme = ThemeCompiler::new()
        .compile_json(
            br##"{
                "schema_version":2,"extends":"paper",
                "roles":{"stroke.connector":"#245678"},"form":{"marker_style":"open"}
            }"##,
            None,
        )
        .unwrap();
    let source = "---\nconfig:\n  look: classic\n---\nflowchart LR\nA <--> B\nB --> C\nlinkStyle 1 stroke:#aa5500\n";
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap()
        .into_presentation();
    let session = RenderEnvironment::deterministic()
        .begin_session_with_native_theme(NativeTheme::new(theme))
        .unwrap();
    let rendered = family::prepare(&parsed, &LayoutOptions::headless_svg_defaults(), session)
        .unwrap()
        .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
        .unwrap();
    let document = Document::parse(rendered.svg()).unwrap();
    let edge = |id| {
        document
            .descendants()
            .find(|node| {
                node.attribute("data-edge") == Some("true") && node.attribute("data-id") == Some(id)
            })
            .unwrap()
    };
    let two_way = edge("L_A_B_0");
    let authored = edge("L_B_C_0");
    assert!(
        authored
            .attribute("style")
            .unwrap()
            .contains("stroke:#aa5500")
    );
    let start = marker_path(&document, two_way, "marker-start");
    let end = marker_path(&document, two_way, "marker-end");
    let authored_end = marker_path(&document, authored, "marker-end");
    for path in [start, end, authored_end] {
        assert_eq!(path.attribute("d"), Some("M1 1L10 5L1 9"));
        assert!(path.attribute("style").unwrap().contains("fill: none"));
    }
    assert_eq!(start.attribute("transform"), Some("matrix(-1 0 0 1 10 0)"));
    assert_eq!(end.attribute("transform"), Some("matrix(1 0 0 1 0 0)"));
    assert_eq!(start.attribute("stroke"), None);
    assert_eq!(end.attribute("stroke"), None);
    assert_eq!(authored_end.attribute("stroke"), Some("#aa5500"));
    assert!(
        rendered
            .svg()
            .contains(".marker{fill:#245678;stroke:#245678;")
    );
}

#[cfg(feature = "layout-shoal")]
#[test]
fn native_shoal_open_arrows_touch_both_contours() {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use kurbo::{BezPath, ParamCurve, Point};
    use merman_render::model::LayoutPoint;
    use merman_theme_contract::v2::BuiltinPreset;

    for (kind, body) in [
        ("flowchart", "flowchart LR\nA <--> B"),
        #[cfg(feature = "diagram-agentflow")]
        ("agentflow", "agentflow-beta LR\nA --> B"),
        #[cfg(feature = "diagram-swimlane")]
        (
            "swimlane",
            "swimlane-beta LR\nsubgraph X\nA\nend\nsubgraph Y\nB\nend\nA <--> B",
        ),
    ] {
        for (preset, look) in [
            (BuiltinPreset::Paper, "classic"),
            (BuiltinPreset::Blueprint, "neo"),
        ] {
            let theme = ThemeCompiler::new().compile_preset(preset, None).unwrap();
            let source = format!("---\nconfig:\n  layout: shoal\n  look: {look}\n---\n{body}\n");
            let parsed = MermaidEngine::new()
                .parse_diagram_for_render_model_sync(&source, ParseOptions::strict())
                .unwrap()
                .unwrap()
                .into_presentation();
            let session = RenderEnvironment::deterministic()
                .begin_session_with_native_theme(NativeTheme::new(theme))
                .unwrap();
            let rendered =
                family::prepare(&parsed, &LayoutOptions::headless_svg_defaults(), session)
                    .unwrap()
                    .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
                    .unwrap();
            let doc = Document::parse(rendered.svg()).unwrap();
            let edge = doc
                .descendants()
                .find(|node| node.attribute("data-edge") == Some("true"))
                .unwrap();
            let shaft = BezPath::from_svg(edge.attribute("d").unwrap()).unwrap();
            let points: Vec<LayoutPoint> = serde_json::from_slice(
                &STANDARD
                    .decode(edge.attribute("data-points").unwrap())
                    .unwrap(),
            )
            .unwrap();
            let first = shaft.segments().next().unwrap();
            let last = shaft.segments().last().unwrap();
            for (start, attribute, terminal, tangent, point) in [
                (
                    true,
                    "marker-start",
                    first.start(),
                    first.start() - first.end(),
                    &points[0],
                ),
                (
                    false,
                    "marker-end",
                    last.end(),
                    last.end() - last.start(),
                    points.last().unwrap(),
                ),
            ] {
                if start && kind == "agentflow" {
                    continue;
                }
                let path = marker_path(&doc, edge, attribute);
                let marker = path.parent_element().unwrap();
                let number = |node: Node<'_, '_>, name| {
                    node.attribute(name).unwrap().parse::<f64>().unwrap()
                };
                let glyph_width = marker
                    .attribute("viewBox")
                    .unwrap()
                    .split_whitespace()
                    .nth(2)
                    .unwrap()
                    .parse::<f64>()
                    .unwrap();
                assert_eq!(number(marker, "refX"), glyph_width, "{kind}, {look}");
                assert_eq!(marker.attribute("orient"), Some("auto-start-reverse"));
                assert_eq!(marker.attribute("overflow"), Some("visible"));
                let style = path.attribute("style").unwrap();
                let property = |name| {
                    style
                        .split(';')
                        .filter_map(|value| value.split_once(':'))
                        .find_map(|(key, value)| (key == name).then_some(value))
                        .unwrap()
                };
                assert_eq!(property("stroke-linecap"), "round");
                assert_eq!(property("stroke-linejoin"), "round");
                let stroke_width = property("stroke-width").parse::<f64>().unwrap()
                    * number(marker, "markerWidth")
                    / glyph_width;
                let tip = terminal + tangent.normalize() * (stroke_width / 2.0);
                let gap = tip.distance(Point::new(point.x, point.y));
                assert!(gap < 1e-6, "{kind}, {look}, {attribute}: {gap}");
            }
        }
    }
}

fn marker_path<'a, 'input>(
    document: &'a Document<'input>,
    edge: Node<'_, '_>,
    attribute: &str,
) -> Node<'a, 'input> {
    let id = edge
        .attribute(attribute)
        .and_then(|value| value.strip_prefix("url(#"))
        .and_then(|value| value.strip_suffix(')'))
        .unwrap();
    document
        .descendants()
        .find(|node| node.has_tag_name("marker") && node.attribute("id") == Some(id))
        .unwrap()
        .children()
        .find(|node| node.has_tag_name("path"))
        .unwrap()
}
