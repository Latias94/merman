#![cfg(all(
    feature = "diagram-flowchart",
    feature = "layout-shoal",
    feature = "native-compact"
))]

use kurbo::{Affine, BezPath, ParamCurve, PathEl, Rect, Shape, Vec2};
use merman_core::{MermaidEngine, ParseOptions};
use merman_render::environment::RenderEnvironment;
use merman_render::model::FlowchartLayout;
use merman_render::svg::{SvgGeneration, SvgOutputProfile};
use merman_render::theme::{Color, NativeTheme};
use merman_render::{LayoutOptions, family};
use merman_theme_contract::v2::ThemeCompiler;
use roxmltree::{Document, Node};

fn render(
    body: &str,
    theme: Option<NativeTheme>,
    profile: SvgOutputProfile,
) -> (FlowchartLayout, String) {
    let source = format!(
        "---\nconfig:\n  layout: shoal\n  look: classic\n  htmlLabels: false\n  flowchart:\n    htmlLabels: false\n    curve: linear\n    diagramPadding: 0\n---\n{body}"
    );
    let diagram = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(&source, ParseOptions::strict())
        .unwrap()
        .unwrap()
        .into_presentation();
    let environment = RenderEnvironment::deterministic();
    let session = match theme {
        Some(theme) => environment.begin_session_with_native_theme(theme),
        None => environment.begin_session(),
    }
    .unwrap()
    .with_canvas_background(Color::TRANSPARENT);
    let artifact =
        family::prepare(&diagram, &LayoutOptions::headless_svg_defaults(), session).unwrap();
    let layout = artifact.layout_geometry_json().unwrap();
    let layout = serde_json::from_value(layout["layout"]["FlowchartV2"].clone()).unwrap();
    let svg = artifact
        .render_svg_for_target(
            &Default::default(),
            &Default::default(),
            None,
            SvgGeneration::Full,
            profile,
        )
        .unwrap()
        .svg()
        .to_owned();
    (layout, svg)
}

fn number(node: Node<'_, '_>, attribute: &str) -> f64 {
    node.attribute(attribute).unwrap().parse().unwrap()
}

fn rect<'a, 'input>(document: &'a Document<'input>) -> Node<'a, 'input> {
    document
        .descendants()
        .find(|node| node.has_tag_name("rect") && node.attribute("rx").is_some())
        .expect("the Stadium owns a rounded rectangle")
}

fn close(actual: f64, expected: f64) {
    assert!((actual - expected).abs() < 1e-6, "{actual} != {expected}");
}

#[test]
fn compact_stadium_uses_the_expanded_shoal_face_and_touches_its_arrow() {
    let single = "flowchart LR\nA[One] --> Z([Go])\n";
    let fan = format!("{single}B[Two] --> Z\nC[Three] --> Z\nD[Four] --> Z\n");
    let mut sizes = Vec::new();
    for body in [single, fan.as_str()] {
        let (layout, svg) = render(body, None, SvgOutputProfile::NativeCompact);
        let stadium = layout.nodes.iter().find(|node| node.id == "Z").unwrap();
        let doc = Document::parse(&svg).unwrap();
        let painted = rect(&doc);
        close(number(painted, "width"), stadium.width);
        close(number(painted, "height"), stadium.height);
        close(number(painted, "rx"), stadium.height / 2.0);
        close(number(painted, "ry"), stadium.height / 2.0);
        sizes.push((stadium.width, stadium.height));
        if body == single {
            continue;
        }

        let (path, end) = doc
            .descendants()
            .filter(|node| node.has_tag_name("path") && node.attribute("marker-end").is_some())
            .find_map(|node| {
                let path = BezPath::from_svg(node.attribute("d").unwrap()).unwrap();
                let last = path.segments().last().unwrap();
                let (start, end) = (last.start(), last.end());
                ((end.x - start.x).abs() < 1e-6 && end.y < start.y).then_some((node, end))
            })
            .expect("the outer edge approaches the bottom of the Stadium");
        let marker_id = path
            .attribute("marker-end")
            .unwrap()
            .strip_prefix("url(#")
            .unwrap()
            .strip_suffix(')')
            .unwrap();
        let marker = doc
            .descendants()
            .find(|node| node.has_tag_name("marker") && node.attribute("id") == Some(marker_id))
            .unwrap();
        let marker_path = marker
            .first_element_child()
            .unwrap()
            .attribute("d")
            .unwrap();
        let glyph = BezPath::from_svg(marker_path).unwrap().bounding_box();
        let scale = number(marker, "markerWidth") / view_box(marker).width();
        let tip_y = end.y - (glyph.x1 - number(marker, "refX")) * scale;
        let left = number(painted, "x");
        let rx = number(painted, "rx");
        assert!(end.x > left + rx && end.x < left + stadium.width - rx);
        close(tip_y, number(painted, "y") + stadium.height);
    }
    assert!(sizes[1].0 > sizes[0].0 && sizes[1].1 > sizes[0].1);
}

fn view_box(node: Node<'_, '_>) -> Rect {
    let dimensions: Vec<_> = node
        .attribute("viewBox")
        .unwrap()
        .split_ascii_whitespace()
        .map(|value| value.parse::<f64>().unwrap())
        .collect();
    let [x, y, width, height] = dimensions[..] else {
        panic!("expected four viewBox coordinates")
    };
    Rect::from_origin_size((x, y), (width, height))
}

fn translation(node: Node<'_, '_>) -> Vec2 {
    let offset = node
        .attribute("transform")
        .unwrap()
        .strip_prefix("translate(")
        .unwrap()
        .strip_suffix(')')
        .unwrap();
    let (x, y) = offset.split_once(',').unwrap();
    Vec2::new(x.trim().parse().unwrap(), y.trim().parse().unwrap())
}

fn outline(node: Node<'_, '_>) -> BezPath {
    if let Some(d) = node.attribute("d") {
        return BezPath::from_svg(d).unwrap();
    }
    let mut outline = BezPath::new();
    for (index, point) in node
        .attribute("points")
        .unwrap()
        .split_whitespace()
        .enumerate()
    {
        let (x, y) = point.split_once(',').unwrap();
        let point = (x.parse::<f64>().unwrap(), y.parse::<f64>().unwrap());
        if index == 0 {
            outline.move_to(point);
        } else {
            outline.line_to(point);
        }
    }
    outline.close_path();
    outline
}

#[test]
fn compact_hexagon_and_cylinder_shadows_follow_closed_outlines_and_expand_the_viewport() {
    const BODY: &str = "flowchart TB\nsubgraph S[Group]\nH{{Hex}} --> C[(Store)]\nend\n";
    let theme = ThemeCompiler::new()
        .compile_json(
            br##"{"schema_version":2,"extends":"paper","form":{"elevation":{
              "kind":"layered_stack","layers":[
                {"dx":-16,"dy":-16,"blur":0,"color":"#FF4564","opacity":0.85},
                {"dx":16,"dy":16,"blur":0,"color":"#29F3EC","opacity":0.85}
              ]}}}"##,
            None,
        )
        .unwrap();
    let native_theme = NativeTheme::new(theme);
    let (_, full) = render(
        BODY,
        Some(native_theme.clone()),
        SvgOutputProfile::MermaidV12Parity,
    );
    let (_, compact) = render(BODY, Some(native_theme), SvgOutputProfile::NativeCompact);
    let full = Document::parse(&full).unwrap();
    let compact = Document::parse(&compact).unwrap();
    let view = view_box(compact.root_element()).inflate(1e-6, 1e-6);
    let full_shadows: Vec<_> = full
        .descendants()
        .filter(|node| node.attribute("data-merman-theme-depth") == Some("node"))
        .collect();
    let compact_shadows: Vec<_> = compact
        .descendants()
        .filter(|node| node.attribute("data-scene-role") == Some("depth"))
        .flat_map(|node| node.children().filter(Node::is_element))
        .collect();
    assert_eq!(full_shadows.len(), 4);
    assert_eq!(compact_shadows.len(), 4);
    for (full, compact) in full_shadows.into_iter().zip(compact_shadows) {
        let full_shape = full.first_element_child().unwrap();
        for attribute in ["fill", "fill-opacity"] {
            assert_eq!(
                compact.attribute(attribute),
                full_shape.attribute(attribute)
            );
        }
        assert!(compact.attribute("stroke").is_none());
        let actual = outline(compact);
        let reference = Affine::translate(translation(full)) * outline(full_shape);
        assert!(matches!(actual.elements().last(), Some(PathEl::ClosePath)));
        // A closed outline has one subpath. The cylinder's foreground rim must not appear here.
        assert_eq!(
            actual
                .elements()
                .iter()
                .filter(|el| matches!(el, PathEl::MoveTo(_)))
                .count(),
            1
        );
        assert_eq!(actual.elements().len(), reference.elements().len());
        for (actual, expected) in actual.segments().zip(reference.segments()) {
            for t in [0.0, 0.5, 1.0] {
                assert!((actual.eval(t) - expected.eval(t)).hypot() < 1e-6);
            }
        }
        let bounds = actual.bounding_box();
        assert!(
            view.contains(bounds.origin()) && view.contains((bounds.x1, bounds.y1)),
            "{view:?} clips {bounds:?}"
        );
    }
}
