#![cfg(all(
    feature = "diagram-flowchart",
    feature = "layout-dagre",
    feature = "layout-shoal",
    feature = "native-compact"
))]

use kurbo::{Affine, BezPath, ParamCurve, PathEl, Rect, Shape, Vec2};
use merman_core::{MermaidEngine, ParseOptions};
use merman_render::environment::RenderEnvironment;
use merman_render::model::FlowchartLayout;
use merman_render::resources::{RenderResourcePolicy, ResourceLimitId};
use merman_render::svg::{SvgGeneration, SvgOutputProfile};
use merman_render::theme::{Color, NativeTheme};
use merman_render::{Error, LayoutOptions, family};
use merman_render_flow::shape_geometry::{
    FlowchartDecorationPaint, FlowchartShapeBoundary, FlowchartShapeCommand, FlowchartShapeGeometry,
};
use merman_theme_contract::v2::ThemeCompiler;
use roxmltree::{Document, Node};

fn render(
    body: &str,
    theme: Option<NativeTheme>,
    profile: SvgOutputProfile,
) -> (FlowchartLayout, String) {
    try_render(
        "shoal",
        body,
        theme,
        profile,
        RenderResourcePolicy::unbounded_for_trusted_input(),
    )
    .unwrap()
}

fn try_render(
    layout: &str,
    body: &str,
    theme: Option<NativeTheme>,
    profile: SvgOutputProfile,
    resources: RenderResourcePolicy,
) -> Result<(FlowchartLayout, String), Error> {
    let source = format!(
        "---\nconfig:\n  layout: {layout}\n  look: classic\n  htmlLabels: false\n  flowchart:\n    htmlLabels: false\n    curve: linear\n    diagramPadding: 0\n---\n{body}"
    );
    let diagram = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(&source, ParseOptions::strict())
        .unwrap()
        .unwrap()
        .into_presentation();
    let environment = RenderEnvironment::deterministic().with_resource_policy(resources);
    let session = match theme {
        Some(theme) => environment.begin_session_with_native_theme(theme),
        None => environment.begin_session(),
    }
    .unwrap()
    .with_canvas_background(Color::TRANSPARENT);
    let artifact = family::prepare(&diagram, &LayoutOptions::headless_svg_defaults(), session)?;
    let layout = artifact.layout_geometry_json()?;
    let layout = serde_json::from_value(layout["layout"]["FlowchartV2"].clone()).unwrap();
    let svg = artifact
        .render_svg_for_target(
            &Default::default(),
            &Default::default(),
            None,
            SvgGeneration::Full,
            profile,
        )?
        .svg()
        .to_owned();
    Ok((layout, svg))
}

fn inherited_attr<'tree>(node: Node<'tree, '_>, name: &str) -> Option<&'tree str> {
    node.attribute(name).or_else(|| {
        node.ancestors()
            .skip(1)
            .filter(|ancestor| ancestor.has_tag_name("g"))
            .find_map(|group| group.attribute(name))
    })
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
            .filter(|node| {
                node.has_tag_name("path") && inherited_attr(*node, "marker-end").is_some()
            })
            .find_map(|node| {
                let path = BezPath::from_svg(node.attribute("d").unwrap()).unwrap();
                let last = path.segments().last().unwrap();
                let (start, end) = (last.start(), last.end());
                ((end.x - start.x).abs() < 1e-6 && end.y < start.y).then_some((node, end))
            })
            .expect("the outer edge approaches the bottom of the Stadium");
        let marker_id = inherited_attr(path, "marker-end")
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
        assert_eq!(
            inherited_attr(compact, "fill"),
            inherited_attr(full_shape, "fill")
        );
        assert_eq!(
            compact.attribute("fill-opacity"),
            full_shape.attribute("fill-opacity")
        );
        assert!(inherited_attr(compact, "stroke").is_none());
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

fn node_items<'a, 'input>(doc: &'a Document<'input>) -> Vec<Node<'a, 'input>> {
    doc.descendants()
        .filter(|node| node.attribute("data-scene-role") == Some("node"))
        .flat_map(|node| node.children().filter(Node::is_element))
        .collect()
}

fn geometry<'a>(layout: &'a FlowchartLayout, id: &str) -> &'a FlowchartShapeGeometry {
    let node = layout.nodes.iter().find(|node| node.id == id).unwrap();
    let geometry = layout
        .shape_geometries
        .iter()
        .find(|entry| entry.id == id)
        .unwrap();
    let allocated = geometry.allocated;
    assert_eq!(
        (allocated.x, allocated.y, allocated.width, allocated.height),
        (node.x, node.y, node.width, node.height)
    );
    geometry
}

#[test]
fn compact_paints_every_crisp_shape_and_glyphless_bpmn_kind() {
    let cases = [
        "anchor",
        "bang",
        "browser",
        "bow-rect",
        "brace-l",
        "brace-r",
        "braces",
        "bucket",
        "choice",
        "circle",
        "cloud",
        "console",
        "cross-circ",
        "curv-trap",
        "cylinder",
        "datastore",
        "delay",
        "diamond",
        "folder",
        "div-rect",
        "document",
        "double-circle",
        "filled-circle",
        "fork",
        "fr-circ",
        "hexagon",
        "horizontal-cylinder",
        "hourglass",
        "trap-t",
        "lean-l",
        "lean-r",
        "lightning-bolt",
        "lined-cylinder",
        "lined-document",
        "manual-file",
        "manual-input",
        "notch-pent",
        "notch-rect",
        "note",
        "odd",
        "paper-tape",
        "person",
        "rect",
        "rounded",
        "shaded-process",
        "small-circle",
        "stacked-document",
        "stacked-rectangle",
        "stadium",
        "subroutine",
        "tagged-document",
        "tagged-rectangle",
        "text",
        "trapezoid",
        "triangle",
        "window-pane",
        "bpmn-start",
        "bpmn-intermediate",
        "bpmn-boundary",
        "bpmn-end",
        "bpmn-gateway",
        "bpmn-activity",
        "bpmn-data",
        "bpmn-data-store",
        "bpmn-annotation",
    ];
    assert_eq!(cases.len(), 58 - 2 + 9);
    for shape in cases {
        let source = format!("flowchart TD\nA[Caption]\nA@{{shape: {shape}}}\n");
        let (layout, svg) = try_render(
            "shoal",
            &source,
            None,
            SvgOutputProfile::NativeCompact,
            RenderResourcePolicy::unbounded_for_trusted_input(),
        )
        .unwrap_or_else(|error| panic!("{shape}: {error}"));
        let node = geometry(&layout, "A");
        let doc = Document::parse(&svg).unwrap();
        let items = node_items(&doc);
        assert!(!items.is_empty(), "{shape}");
        assert_eq!(
            items.iter().any(|item| item.text() == Some("Caption")),
            node.label_bounds.is_some(),
            "{shape}"
        );
        assert_eq!(
            node.boundary.is_none(),
            matches!(
                shape,
                "brace-l" | "brace-r" | "braces" | "text" | "bpmn-annotation"
            ),
            "{shape}"
        );
        if shape == "rect" {
            assert_eq!(inherited_attr(items[0], "stroke-width"), Some("2"));
        }
        if shape == "bpmn-boundary" {
            let rings: Vec<_> = items
                .iter()
                .filter(|item| item.has_tag_name("circle"))
                .collect();
            assert_eq!(rings.len(), 2);
            assert!(
                rings
                    .iter()
                    .all(|ring| ring.attribute("stroke-dasharray").is_none())
            );
        }
    }
}

#[test]
fn asset_shapes_export_only_known_geometry() {
    let cases = [
        (r#"icon: "missing:icon""#, None),
        (r#"icon: "missing:icon", form: "circle""#, Some("circle")),
        (r#"icon: "missing:icon", form: "rounded""#, Some("rect")),
        (r#"icon: "missing:icon", form: "square""#, Some("rect")),
        (r#"img: "https://example.com/frame.png""#, Some("rect")),
    ];
    for (shape, boundary) in cases {
        let source = format!(
            "---\nconfig:\n  layout: dagre\n  htmlLabels: false\n  flowchart:\n    curve: linear\n---\nflowchart TD\nA@{{{shape}, w: 96, h: 72}}\nA[Caption]"
        );
        let parsed = MermaidEngine::new()
            .parse_diagram_for_render_model_sync(&source, ParseOptions::strict())
            .unwrap()
            .unwrap()
            .into_presentation();
        let session = RenderEnvironment::deterministic().begin_session().unwrap();
        let artifact =
            family::prepare(&parsed, &LayoutOptions::headless_svg_defaults(), session).unwrap();
        let snapshot = artifact.layout_geometry_json().unwrap();
        let layout = &snapshot["layout"]["FlowchartV2"];
        assert_eq!(layout["nodes"][0]["id"], "A", "{shape}");
        let geometry = &layout["shapeGeometries"][0];
        assert_eq!(geometry["boundary"]["shape"].as_str(), boundary, "{shape}");
        let image = shape.starts_with("img:");
        assert_eq!(
            geometry["contentBounds"]["width"],
            if image { 120.0 } else { 96.0 },
            "{shape}"
        );
        assert_eq!(
            geometry["contentBounds"]["height"],
            if image { 72.0 } else { 96.0 },
            "{shape}"
        );
        assert!(
            geometry["labelBounds"]["width"].as_f64().unwrap() > 0.0,
            "{shape}"
        );
        let encoded = serde_json::to_string(geometry).unwrap();
        assert!(!encoded.contains("missing:icon") && !encoded.contains("example.com"));
        assert!(
            matches!(
                artifact.render_svg_for_target(
                    &Default::default(),
                    &Default::default(),
                    None,
                    SvgGeneration::Full,
                    SvgOutputProfile::NativeCompact,
                ),
                Err(Error::UnsupportedSvgOutputProfile { .. })
            ),
            "{shape}"
        );
    }
}

#[test]
fn ellipse_only_retains_its_layout_slot() {
    use merman_model::OperationControl;
    use merman_model::presentation::{PresentationDiagram, RenderSemanticModel};
    use merman_model::resources::InputResourcePolicy;

    let (metadata, model, context) = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(
            "---\nconfig:\n  layout: dagre\n  htmlLabels: false\n  flowchart:\n    curve: linear\n---\nflowchart TD\nA[Caption]",
            ParseOptions::strict(),
        )
        .unwrap()
        .unwrap()
        .into_presentation()
        .into_parts();
    let RenderSemanticModel::Flowchart(mut model) = model else {
        panic!("expected a Flowchart model");
    };
    model.nodes[0].layout_shape = Some("ellipse".into());
    let diagram = PresentationDiagram::try_from_frozen(
        metadata,
        RenderSemanticModel::Flowchart(model),
        context,
        &InputResourcePolicy::default(),
        &OperationControl::new(),
    )
    .unwrap()
    .unwrap();
    let prepare = || {
        let session = RenderEnvironment::deterministic().begin_session().unwrap();
        family::prepare(&diagram, &LayoutOptions::headless_svg_defaults(), session).unwrap()
    };
    let artifact = prepare();
    let snapshot = artifact.layout_geometry_json().unwrap();
    let layout = &snapshot["layout"]["FlowchartV2"];
    assert_eq!(layout["nodes"][0]["id"], "A");
    assert!(layout["nodes"][0]["width"].as_f64().unwrap() > 0.0);
    assert!(layout.get("shapeGeometries").is_none());
    assert!(
        prepare()
            .render_svg(&Default::default(), &Default::default())
            .is_err()
    );
    assert!(matches!(
        artifact.render_svg_for_target(
            &Default::default(),
            &Default::default(),
            None,
            SvgGeneration::Full,
            SvgOutputProfile::NativeCompact,
        ),
        Err(Error::UnsupportedSvgOutputProfile { .. })
    ));
}

#[test]
fn compact_resolves_classic_stroke_and_px_radii_but_rejects_relative_radii() {
    for radius in ["8px", "2em"] {
        let source = format!(
            "---\nconfig:\n  layout: dagre\n  look: classic\n  htmlLabels: false\n  themeVariables:\n    strokeWidth: 3\n    radius: {radius}\n  flowchart:\n    curve: linear\n---\nflowchart TD\nA[Process]\nB(Rounded)"
        );
        let parsed = MermaidEngine::new()
            .parse_diagram_for_render_model_sync(&source, ParseOptions::strict())
            .unwrap()
            .unwrap()
            .into_presentation();
        let session = RenderEnvironment::deterministic().begin_session().unwrap();
        let artifact =
            family::prepare(&parsed, &LayoutOptions::headless_svg_defaults(), session).unwrap();
        let result = artifact.render_svg_for_target(
            &Default::default(),
            &Default::default(),
            None,
            SvgGeneration::Full,
            SvgOutputProfile::NativeCompact,
        );
        if radius == "2em" {
            assert!(matches!(
                result,
                Err(Error::UnsupportedSvgOutputProfile {
                    reason: "flowchart-rectangle-radius",
                    ..
                })
            ));
        } else {
            let svg = result.unwrap();
            let doc = Document::parse(svg.svg()).unwrap();
            let rects: Vec<_> = node_items(&doc)
                .into_iter()
                .filter(|item| item.has_tag_name("rect"))
                .collect();
            assert_eq!(rects.len(), 2);
            assert!(
                rects
                    .iter()
                    .all(|rect| inherited_attr(*rect, "stroke-width") == Some("3"))
            );
            assert_eq!(rects[1].attribute("rx"), Some("8"));
            assert_eq!(rects[1].attribute("ry"), Some("8"));
        }
    }
}

#[test]
fn compact_rejects_non_crisp_looks_and_rich_labels_without_fallback() {
    for (look, html, node) in [
        ("handDrawn", false, "A[Cloud]\nA@{shape: cloud}"),
        ("neo", false, "A[Cloud]\nA@{shape: cloud}"),
        ("classic", true, "A[Cloud]\nA@{shape: cloud}"),
        ("classic", false, "A@{shape: cloud, label: '**Markdown**'}"),
        ("classic", false, "A@{shape: doc, label: 'R&amp;D'}"),
        ("classic", false, "A@{shape: doc, label: '<b>R&D</b>'}"),
        #[cfg(feature = "math")]
        ("classic", false, "A[\"$$x^2$$\"]"),
        (
            "classic",
            false,
            "A@{shape: bpmn-start, icon: 'bpmn:message'}",
        ),
    ] {
        let source = format!(
            "---\nconfig:\n  layout: dagre\n  look: {look}\n  htmlLabels: {html}\n  flowchart:\n    curve: linear\n---\nflowchart TD\n{node}"
        );
        let parsed = MermaidEngine::new()
            .parse_diagram_for_render_model_sync(&source, ParseOptions::strict())
            .unwrap()
            .unwrap()
            .into_presentation();
        let session = RenderEnvironment::deterministic().begin_session().unwrap();
        let artifact =
            family::prepare(&parsed, &LayoutOptions::headless_svg_defaults(), session).unwrap();
        assert!(
            matches!(
                artifact.render_svg_for_target(
                    &Default::default(),
                    &Default::default(),
                    None,
                    SvgGeneration::Full,
                    SvgOutputProfile::NativeCompact,
                ),
                Err(Error::UnsupportedSvgOutputProfile { .. })
            ),
            "{source}"
        );
    }
}

#[test]
fn cloud_rotation_and_asymmetric_radii_survive_both_json_projections() {
    let source = "flowchart TD\nA[Cloud]\nA@{shape: cloud}\nB[Frame]\nstyle B rx:8px,ry:3px\n";
    for backend in ["dagre", "shoal"] {
        let (layout, svg) = try_render(
            backend,
            source,
            None,
            SvgOutputProfile::NativeCompact,
            RenderResourcePolicy::unbounded_for_trusted_input(),
        )
        .unwrap();
        let cloud = geometry(&layout, "A");
        let Some(FlowchartShapeBoundary::Path { commands }) = &cloud.boundary else {
            panic!("expected Cloud path");
        };
        let rotations: Vec<_> = commands
            .iter()
            .filter_map(|command| match command {
                FlowchartShapeCommand::Arc {
                    x_axis_rotation_deg,
                    ..
                } => Some(*x_axis_rotation_deg),
                _ => None,
            })
            .collect();
        assert!(rotations.iter().any(|&rotation| rotation != 0.0));
        let doc = Document::parse(&svg).unwrap();
        let items = node_items(&doc);
        let paths: Vec<_> = items
            .iter()
            .filter_map(|node| node.attribute("d"))
            .collect();
        assert_eq!(paths.len(), 2);
        let svg_rotations = paths
            .iter()
            .map(|path| {
                svgtypes::PathParser::from(*path)
                    .filter_map(|segment| match segment.unwrap() {
                        svgtypes::PathSegment::EllipticalArc {
                            x_axis_rotation, ..
                        } => Some(x_axis_rotation),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
            })
            .find(|arcs| arcs.len() == rotations.len())
            .unwrap();
        assert_eq!(rotations, svg_rotations);
        let Some(FlowchartShapeBoundary::Rect { rx, ry, .. }) = &geometry(&layout, "B").boundary
        else {
            panic!("expected rounded rectangle");
        };
        assert_eq!((*rx, *ry), (8.0, 3.0));
        let rounded = paths
            .iter()
            .find(|path| path.matches("A8 3 0 0 1").count() == 4)
            .unwrap();
        assert!(rounded.ends_with('Z'));
    }
}

#[test]
fn multipart_bounds_and_paint_order_match_the_compact_scene() {
    let body = "flowchart TD\nA[Browser]\nA@{shape: browser}\nB[Person]\nB@{shape: person}\n";
    let (layout, svg) = render(body, None, SvgOutputProfile::NativeCompact);
    let doc = Document::parse(&svg).unwrap();
    let items = node_items(&doc);
    let tags: Vec<_> = items.iter().map(|item| item.tag_name().name()).collect();
    assert_eq!(
        tags,
        [
            "rect", "path", "circle", "circle", "circle", "rect", "text", "rect", "circle", "text"
        ]
    );
    let browser = geometry(&layout, "A");
    let person = geometry(&layout, "B");
    let Some(FlowchartShapeBoundary::Rect { bounds, .. }) = &browser.boundary else {
        panic!("expected browser frame");
    };
    close(number(items[0], "width"), bounds.width);
    close(number(items[0], "height"), bounds.height);
    let offset = Vec2::new(
        number(items[0], "x") - bounds.x,
        number(items[0], "y") - bounds.y,
    );
    for (index, part) in browser.decorations.iter().enumerate() {
        if let FlowchartDecorationPaint::Fill {
            geometry: FlowchartShapeBoundary::Circle { cx, cy, radius },
        } = part.paint
        {
            close(number(items[index + 1], "cx"), offset.x + cx);
            close(number(items[index + 1], "cy"), offset.y + cy);
            close(number(items[index + 1], "r"), radius);
        }
    }
    let label = browser.label_bounds.unwrap();
    close(
        number(items[6], "x"),
        offset.x + label.x + label.width / 2.0,
    );
    close(number(items[6], "y"), offset.y + label.y);
    assert!(label.y + label.height / 2.0 > 0.0);
    let Some(FlowchartShapeBoundary::Compound { parts }) = &person.boundary else {
        panic!("expected Person body then head");
    };
    assert!(matches!(
        parts.as_slice(),
        [
            FlowchartShapeBoundary::Rect { .. },
            FlowchartShapeBoundary::Circle { .. }
        ]
    ));
}

#[test]
fn collapsed_group_is_one_visible_nested_node_with_after_label_decorations() {
    let body = "flowchart TD\nsubgraph Outer[Outer]\nsubgraph Inner[Collapsed]\nA[Hidden] --> B[Also hidden]\nend\nend\nC[Visible] --> A\nInner@{ view: collapsed }\n";
    let (layout, svg) = render(body, None, SvgOutputProfile::NativeCompact);
    let collapsed = geometry(&layout, "Inner");
    assert_eq!(layout.shape_geometries.len(), 2);
    assert_eq!(layout.clusters.len(), 1);
    assert!(
        layout
            .shape_geometries
            .iter()
            .all(|node| matches!(node.id.as_str(), "C" | "Inner"))
    );
    assert_eq!(collapsed.decorations.len(), 4);
    assert!(collapsed.decorations.iter().all(|part| part.after_label));
    let doc = Document::parse(&svg).unwrap();
    let items = node_items(&doc);
    let labels: Vec<_> = items.iter().filter_map(Node::text).collect();
    assert_eq!(
        labels.iter().filter(|&&text| text == "Collapsed").count(),
        1
    );
    assert!(
        labels
            .iter()
            .all(|label| !label.to_lowercase().contains("hidden"))
    );
    let label = items
        .iter()
        .position(|item| item.text() == Some("Collapsed"))
        .unwrap();
    assert!(items[label - 1].has_tag_name("rect"));
    assert!(items[label + 1].has_tag_name("path"));
    assert_eq!(items[label + 1].attribute("stroke-dasharray"), Some("3 3"));
    assert!(
        items[label + 2..label + 5]
            .iter()
            .all(|item| item.has_tag_name("circle"))
    );
}

#[test]
fn shoal_compact_contacts_reach_irregular_outlines_or_reject_invisible_faces() {
    for shape in ["lean-l", "cylinder", "horizontal-cylinder", "brace-l"] {
        let source = format!("flowchart LR\nX[Input] --- A[Target]\nA@{{shape: {shape}}}\n");
        let (_, svg) = try_render(
            "shoal",
            &source,
            None,
            SvgOutputProfile::NativeCompact,
            RenderResourcePolicy::unbounded_for_trusted_input(),
        )
        .unwrap_or_else(|error| panic!("{shape}: {error}"));
        let doc = Document::parse(&svg).unwrap();
        let route = doc
            .descendants()
            .find(|node| node.attribute("data-scene-role") == Some("edge"))
            .unwrap()
            .first_element_child()
            .unwrap();
        let end = outline(route).segments().last().unwrap().end();
        let parts = node_items(&doc);
        let target = parts[2];
        use kurbo::ParamCurveNearest;
        assert!(
            outline(target)
                .segments()
                .any(|segment| segment.nearest(end, 1e-6).distance_sq < 1e-10),
            "{shape}: {end:?}"
        );
    }
    let source = "flowchart LR\nA[Brace] --- X[Output]\nA@{shape: brace-l}\n";
    assert!(matches!(
        try_render(
            "shoal",
            source,
            None,
            SvgOutputProfile::NativeCompact,
            RenderResourcePolicy::unbounded_for_trusted_input()
        ),
        Err(Error::UnsupportedSvgOutputProfile {
            reason: "flowchart-shoal-node-contour",
            ..
        })
    ));
}

#[test]
fn compact_element_preflight_counts_decorations_and_label_rows() {
    let source = "flowchart TD\nA[Browser]\nA@{shape: browser}\nB[Caption]\nB@{shape: text}\n";
    let (_, svg) = render(source, None, SvgOutputProfile::NativeCompact);
    let count = Document::parse(&svg)
        .unwrap()
        .descendants()
        .filter(Node::is_element)
        .count();
    let render_with_limit = |limit| {
        try_render(
            "shoal",
            source,
            None,
            SvgOutputProfile::NativeCompact,
            RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(ResourceLimitId::MaxSvgElements, limit)
                .unwrap(),
        )
    };
    assert_eq!(render_with_limit(count).unwrap().1, svg);
    let error = render_with_limit(count - 1).unwrap_err();
    assert!(error.to_string().contains("max_svg_elements"), "{error}");
}
