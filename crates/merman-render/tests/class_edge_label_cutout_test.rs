#![cfg(all(feature = "diagram-class", feature = "layout-shoal"))]

use kurbo::{BezPath, PathEl, Rect, Shape};
use merman_core::{MermaidEngine, ParseOptions};
use merman_render::environment::RenderEnvironment;
use merman_render::theme::{Appearance, Color, NativeTheme, ThemeCompiler};
use merman_render::{LayoutOptions, family};
use merman_render_core::theme_svg::edge_label_background::literal_fill;
use roxmltree::{Document, Node};

fn render(body: &str, html: bool, mode: &str, canvas: Color) -> String {
    let source = format!(
        "---\nconfig: {{\"layout\":\"shoal\",\"look\":\"handDrawn\",\"htmlLabels\":{html},\"class\":{{\"htmlLabels\":{html}}}}}\n---\nclassDiagram\ndirection LR\n{body}"
    );
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(&source, ParseOptions::strict())
        .unwrap()
        .unwrap();
    let theme = ThemeCompiler::new()
        .compile_json(
            format!(
                r#"{{"schema_version":2,"extends":"studio","form":{{"edge_label_bg":"{mode}"}}}}"#
            )
            .as_bytes(),
            Some(Appearance::Dark),
        )
        .unwrap();
    let session = RenderEnvironment::deterministic()
        .begin_session_with_native_theme(NativeTheme::new(theme).with_background(canvas))
        .unwrap();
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

fn translation(node: Node<'_, '_>) -> (f64, f64) {
    let (x, y) = node
        .attribute("transform")
        .unwrap()
        .strip_prefix("translate(")
        .unwrap()
        .strip_suffix(')')
        .unwrap()
        .split_once(',')
        .unwrap();
    (x.trim().parse().unwrap(), y.trim().parse().unwrap())
}

fn assert_cutout(doc: &Document<'_>, caption: &str, html: bool, automatic_plate: bool) {
    let label = doc
        .descendants()
        .find(|node| {
            node.attribute("class") == Some("label")
                && node.attribute("data-id").is_some()
                && node.descendants().any(|text| text.text() == Some(caption))
        })
        .unwrap();
    let host = doc
        .descendants()
        .find(|path| {
            path.has_tag_name("path")
                && path.attribute("data-edge") == Some("true")
                && path.attribute("data-id") == label.attribute("data-id")
        })
        .unwrap();
    let url = host.attribute("clip-path").expect(caption);
    let id = url
        .strip_prefix("url(#")
        .unwrap()
        .strip_suffix(')')
        .unwrap();
    assert!(
        doc.descendants()
            .filter(|node| node.attribute("clip-path") == Some(url))
            .all(|node| node == host
                || (Some(node) == host.prev_sibling_element()
                    && node.attribute("aria-hidden") == Some("true")
                    && node.attribute("data-edge").is_none()
                    && node.attribute("d") == host.attribute("d"))),
        "the window belongs to its host edge only"
    );
    let mut definitions = doc
        .descendants()
        .filter(|node| node.attribute("id") == Some(id));
    let clip = definitions.next().unwrap();
    assert!(clip.has_tag_name("clipPath"));
    assert!(definitions.next().is_none());
    let shape = clip.first_element_child().unwrap();
    assert_eq!(shape.attribute("clip-rule"), Some("evenodd"));
    let path = BezPath::from_svg(shape.attribute("d").unwrap()).unwrap();
    let inner = path
        .elements()
        .iter()
        .rposition(|el| matches!(el, PathEl::MoveTo(_)))
        .unwrap();
    assert!(inner > 0);
    let hole = BezPath::from_vec(path.elements()[inner..].to_vec()).bounding_box();
    let (x, y) = translation(label.parent_element().unwrap());
    let plate = label
        .parent_element()
        .unwrap()
        .children()
        .find(|node| node.attribute("class") == Some("merman-edge-label-background"));
    assert_eq!(plate.is_some(), automatic_plate, "{caption}");
    let (background, (dx, dy)) = if let Some(plate) = plate {
        assert_eq!(plate.attribute("fill-opacity"), Some("0.88"));
        assert!(plate.attribute("rx").unwrap().parse::<f64>().unwrap() <= 10.0);
        (plate, (0.0, 0.0))
    } else {
        (
            label
                .descendants()
                .find(|node| {
                    if html {
                        node.has_tag_name("foreignObject")
                    } else {
                        node.has_tag_name("rect") && node.attribute("class") == Some("background")
                    }
                })
                .unwrap(),
            translation(label),
        )
    };
    let number = |attr| {
        background
            .attribute(attr)
            .unwrap_or("0")
            .parse::<f64>()
            .unwrap()
    };
    let expected = Rect::from_origin_size(
        (x + dx + number("x"), y + dy + number("y")),
        (number("width"), number("height")),
    );
    for (a, b) in [
        (hole.x0, expected.x0),
        (hole.y0, expected.y0),
        (hole.x1, expected.x1),
        (hole.y1, expected.y1),
    ] {
        assert!((a - b).abs() < 1e-6, "{caption}: {hole:?} vs {expected:?}");
    }
    assert!(doc.descendants().any(|node| {
        node.has_tag_name("path")
            && node.attribute("d") == host.attribute("d")
            && node.attribute("marker-end").is_some()
    }));
}

#[test]
fn transparent_canvas_cuts_class_relations_inside_and_outside_namespaces() {
    let source = "namespace Platform {\nclass Catalog\nclass Service\n}\n\
        Gateway --> Service : routes\nGateway ..> Catalog : healthcheck\n\
        Service --> Catalog : reads\nProbe --> Gateway\n";
    for html in [false, true] {
        let svg = render(source, html, "auto", Color::TRANSPARENT);
        let doc = Document::parse(&svg).unwrap();
        for caption in ["routes", "healthcheck", "reads"] {
            assert_cutout(&doc, caption, html, true);
        }
    }
}

#[test]
fn explicit_transparent_class_labels_cut_their_host_on_an_opaque_canvas() {
    let source = "A --> B : connects\n";
    for html in [false, true] {
        let svg = render(source, html, "transparent", Color::rgb(240, 240, 240));
        assert_cutout(&Document::parse(&svg).unwrap(), "connects", html, false);
    }
}

#[test]
fn class_multiplicities_use_the_automatic_backing_on_a_transparent_canvas() {
    let source = "A \"1\" --> \"0..*\" B : dispatch\nA \"1\" *-- \"1..8\" B : owns\n";
    for html in [false, true] {
        for mode in ["auto", "canvas", "transparent", "pill"] {
            let svg = render(source, html, mode, Color::TRANSPARENT);
            let doc = Document::parse(&svg).unwrap();
            let terminals = doc
                .descendants()
                .filter(|node| node.attribute("class") == Some("edgeTerminals"));
            let mut text = Vec::new();
            for terminal in terminals {
                let label = terminal
                    .descendants()
                    .filter(Node::is_text)
                    .filter_map(|part| part.text())
                    .collect::<String>();
                if label.is_empty() {
                    continue;
                }
                text.push(label);
                let plate = terminal.first_element_child().unwrap();
                if mode == "auto" {
                    assert_eq!(
                        plate.attribute("class"),
                        Some("merman-edge-label-background")
                    );
                    assert_eq!(plate.attribute("fill-opacity"), Some("0.88"));
                    let fill = Color::parse(plate.attribute("fill").unwrap()).unwrap();
                    let ink = Color::parse("#E5ECF6").unwrap();
                    for host in [Color::rgb(0, 0, 0), Color::rgb(255, 255, 255)] {
                        assert!(ink.contrast(fill.composite(host, 0.88)) >= 4.5);
                    }
                    assert_eq!(
                        plate.next_sibling_element().unwrap().attribute("class"),
                        Some("inner")
                    );
                } else {
                    assert_eq!(plate.attribute("class"), Some("inner"));
                }
            }
            text.sort_unstable();
            assert_eq!(text, ["0..*", "1", "1", "1..8"]);
        }
    }
}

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
        .last()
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
    let layouts = if cfg!(feature = "layout-dagre") {
        &["shoal", "dagre"][..]
    } else {
        &["shoal"][..]
    };
    for layout in layouts {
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
