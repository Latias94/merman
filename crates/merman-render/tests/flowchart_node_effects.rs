#![cfg(feature = "diagram-flowchart")]

use merman_core::presentation::SourcePresentationConfig;
use merman_core::{MermaidEngine, ParseOptions};
use merman_render::environment::RenderEnvironment;
use merman_render::svg::{SvgDebugOptions, SvgRenderOptions};
use merman_render::theme::NativeTheme;
use merman_render::{LayoutOptions, family};
use merman_theme_contract::v2::{BuiltinPreset, ThemeCompiler};
use roxmltree::{Document, Node};
use serde_json::{Value, json};

fn render(source: &str, config: Value, elevation: Option<Value>) -> String {
    let theme = elevation.map(|elevation| {
        let document = json!({
            "schema_version": 2, "extends": "paper", "form": {"elevation": elevation},
        });
        NativeTheme::new(
            ThemeCompiler::new()
                .compile_json(&serde_json::to_vec(&document).unwrap(), None)
                .unwrap(),
        )
    });
    render_with_theme(source, config, theme)
}

fn render_with_theme(source: &str, config: Value, theme: Option<NativeTheme>) -> String {
    let parsed = MermaidEngine::new()
        .with_site_config(SourcePresentationConfig::from_value(config))
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap()
        .into_presentation();
    let environment = RenderEnvironment::deterministic();
    let session = match theme {
        Some(theme) => environment.begin_session_with_native_theme(theme),
        None => environment.begin_session(),
    }
    .unwrap();
    family::prepare(&parsed, &LayoutOptions::headless_svg_defaults(), session)
        .unwrap()
        .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
        .unwrap()
        .svg()
        .to_owned()
}

fn node<'a, 'input>(document: &'a Document<'input>, id: &str) -> Node<'a, 'input> {
    document
        .descendants()
        .find(|element| {
            element.attribute("data-et") == Some("node") && element.attribute("data-id") == Some(id)
        })
        .unwrap()
}

fn rect<'a, 'input>(document: &'a Document<'input>, id: &str) -> Node<'a, 'input> {
    node(document, id)
        .children()
        .find(|child| child.has_tag_name("rect"))
        .expect("the node still owns its direct shape child")
}

#[cfg(feature = "layout-dagre")]
#[test]
fn native_theme_v2_flowchart_elevation_keeps_foreground_styles_and_expands_the_viewport() {
    let source =
        "flowchart LR\nA[Alpha]:::dim --> B[Beta]\nclassDef dim opacity:0.5\nstyle B filter:none\n";
    let config = json!({"layout": "dagre", "look": "classic", "htmlLabels": true});
    let flat = render(source, config.clone(), Some(json!("flat")));
    let raised = render(
        source,
        config,
        Some(json!({"kind":"glow","color":"#4A5B6C","blur":8,"opacity":0.5})),
    );
    let flat = Document::parse(&flat).unwrap();
    let raised = Document::parse(&raised).unwrap();
    for id in ["A", "B"] {
        assert_eq!(
            node(&flat, id).attribute("transform"),
            node(&raised, id).attribute("transform")
        );
    }
    let view_box_size = |document: &Document<'_>| {
        let dimensions: Vec<f64> = document
            .root_element()
            .attribute("viewBox")
            .unwrap()
            .split_ascii_whitespace()
            .map(|dimension| dimension.parse().unwrap())
            .collect();
        (dimensions[2], dimensions[3])
    };
    let (flat_width, flat_height) = view_box_size(&flat);
    let (raised_width, raised_height) = view_box_size(&raised);
    assert!(raised_width > flat_width && raised_height > flat_height);

    let depth: Vec<_> = raised
        .descendants()
        .filter(|node| node.attribute("data-merman-theme-depth") == Some("node"))
        .collect();
    assert_eq!(depth.len(), 1, "B's authored filter owns its shape");
    assert_eq!(
        depth[0].attribute("transform"),
        node(&raised, "A").attribute("transform")
    );
    assert!(
        depth[0]
            .descendants()
            .all(|child| !child.has_tag_name("foreignObject"))
    );
    let path = depth[0]
        .children()
        .find(|child| child.has_tag_name("path"))
        .unwrap();
    assert_eq!(path.attribute("fill"), Some("#4A5B6C"));
    assert!(path.attribute("filter").is_some());
    let edge = raised
        .descendants()
        .find(|node| node.attribute("data-edge") == Some("true"))
        .unwrap();
    assert!(depth[0].range().end <= edge.range().start);
    assert!(
        node(&raised, "A")
            .descendants()
            .any(|child| child.has_tag_name("foreignObject"))
    );
    let shape = rect(&raised, "A");
    assert!(shape.attribute("filter").is_none());
    assert!(
        shape
            .attribute("style")
            .unwrap()
            .contains("opacity:0.5 !important")
    );
}

#[cfg(feature = "layout-shoal")]
#[test]
fn shoal_flowchart_adapts_label_ink_only_for_opaque_authored_fills() {
    let source = r#"flowchart LR
A[Dark] --> B[Translucent] --> C[Default] --> D[Custom Ink] --> E[Variable Opacity]
style A fill:#0f172a
style B fill:#0f172a,fill-opacity:0.2
style D fill:#0f172a,color:#475569
style E fill:#0f172a,fill-opacity:var(--node-opacity),--node-opacity:0.2
"#;
    for html in [true, false] {
        let svg = render(
            source,
            json!({"layout": "shoal", "look": "neo", "htmlLabels": html}),
            Some(json!("flat")),
        );
        let document = Document::parse(&svg).unwrap();
        let label_style = |id| {
            node(&document, id)
                .descendants()
                .find(|element| element.has_tag_name(if html { "span" } else { "text" }))
                .unwrap()
                .attribute("style")
                .unwrap_or_default()
        };
        let property = if html { "color" } else { "fill" };
        assert!(label_style("A").contains(&format!("{property}:#FFFFFF !important")));
        assert_eq!(label_style("B"), label_style("C"));
        assert_eq!(label_style("E"), label_style("C"));
        assert!(label_style("D").contains(&format!("{property}:#475569 !important")));
    }
}

#[cfg(feature = "layout-shoal")]
#[test]
fn shoal_flowchart_does_not_treat_shape_fill_as_the_external_label_surface() {
    let source = r#"flowchart LR
I@{ shape: icon, label: "Icon caption" }
G@{ img: "https://mermaid.js.org/favicon.svg", label: "Image caption", h: 60 }
B@{ shape: brace, label: "Brace caption" }
E@{ shape: bpmn-start, label: "Event caption" }
A@{ shape: bpmn-activity, label: "Activity caption" }
I --> G --> B --> E --> A
"#;
    let styled = format!("{source}classDef dark fill:#0f172a\nclass I,G,B,E,A dark\n");
    for html in [true, false] {
        let config = json!({"layout": "shoal", "look": "neo", "htmlLabels": html});
        let render = |input| render(input, config.clone(), Some(json!("flat")));
        let control = render(source);
        let sample = render(styled.as_str());
        let control = Document::parse(&control).unwrap();
        let sample = Document::parse(&sample).unwrap();
        let label_style = |doc: &Document<'_>, id: &str| {
            let tag = if html || matches!(id, "I" | "G") {
                "span"
            } else {
                "text"
            };
            node(doc, id)
                .descendants()
                .find(|element| element.has_tag_name(tag))
                .unwrap_or_else(|| panic!("missing {tag} caption for {id}, html={html}"))
                .attribute("style")
                .unwrap_or_default()
                .to_owned()
        };
        for id in ["I", "G", "B", "E"] {
            assert_eq!(
                label_style(&control, id),
                label_style(&sample, id),
                "{id}, html={html}"
            );
        }
        let property = if html { "color" } else { "fill" };
        assert!(label_style(&sample, "A").contains(&format!("{property}:#FFFFFF !important")));
    }
}

#[cfg(feature = "layout-shoal")]
#[test]
fn shoal_fork_join_elevation_matches_painted_bars_and_expands_the_viewbox() {
    use kurbo::{BezPath, Rect, Shape, Vec2};

    let translation = |element: Node<'_, '_>| {
        let (x, y) = element
            .attribute("transform")
            .unwrap()
            .strip_prefix("translate(")
            .unwrap()
            .strip_suffix(')')
            .unwrap()
            .split_once(',')
            .unwrap();
        Vec2::new(x.trim().parse().unwrap(), y.trim().parse().unwrap())
    };
    let path_bounds = |path: Node<'_, '_>| {
        BezPath::from_svg(path.attribute("d").unwrap())
            .unwrap()
            .bounding_box()
    };
    for (direction, shape, bar_size) in [("BT", "fork", (70.0, 10.0)), ("RL", "join", (10.0, 70.0))]
    {
        let source = format!("flowchart {direction}\nF@{{ shape: {shape} }}\n");
        let svg = render(
            &source,
            json!({
                "layout": "shoal", "look": "neo", "htmlLabels": false,
                "state": {"padding": 16}, "flowchart": {"diagramPadding": 0},
            }),
            Some(json!({
                "kind": "layered_stack",
                "layers": [{"dx": 12, "dy": 14, "color": "#445566"}],
            })),
        );
        let document = Document::parse(&svg).unwrap();
        let bar = node(&document, "F");
        let body = bar
            .descendants()
            .find(|element| {
                element.has_tag_name("path") && element.attribute("stroke") == Some("none")
            })
            .unwrap();
        let shadow = document
            .descendants()
            .find(|element| element.attribute("data-merman-theme-depth") == Some("node"))
            .expect("ForkJoin has a native depth layer");
        let silhouette = path_bounds(shadow.first_element_child().unwrap());
        assert_eq!(silhouette, Rect::from_center_size((0.0, 0.0), bar_size));
        assert_eq!(silhouette, path_bounds(body));
        assert_eq!(
            translation(shadow) - translation(bar),
            Vec2::new(12.0, 14.0)
        );
        let shadow_bounds = silhouette + translation(shadow);
        let viewbox: Vec<f64> = document
            .root_element()
            .attribute("viewBox")
            .unwrap()
            .split_ascii_whitespace()
            .map(|value| value.parse().unwrap())
            .collect();
        assert!((viewbox[0] + viewbox[2] - shadow_bounds.x1).abs() < 1e-6);
        assert!((viewbox[1] + viewbox[3] - shadow_bounds.y1).abs() < 1e-6);
    }
}

#[cfg(feature = "layout-shoal")]
#[test]
fn shoal_native_elevation_covers_the_exotic_closed_shapes() {
    let source = r#"flowchart LR
A@{ shape: hourglass } --> B@{ shape: bolt }
C@{ shape: notch-rect, label: "Notch" } --> D@{ shape: curv-trap, label: "Display" }
D --> E@{ shape: flag, label: "Flag" } --> F@{ shape: tri, label: "Tri" }
F --> G@{ shape: flip-tri, label: "Flip" } --> H@{ shape: delay, label: "Delay" }
H --> I@{ shape: doc, label: "Document" } --> J@{ shape: docs, label: "Stack" }
J --> K@{ shape: odd, label: "Odd" } --> L@{ shape: cross-circ } --> M@{ shape: fr-circ }
"#;
    let svg = render(
        source,
        json!({"layout":"shoal", "look":"neo", "htmlLabels":false}),
        Some(json!({"kind":"layered_stack", "layers":[{"dx":0,"dy":0,"color":"#445566"}]})),
    );
    let document = Document::parse(&svg).unwrap();
    let shadows: Vec<_> = document
        .descendants()
        .filter(|element| element.attribute("data-merman-theme-depth") == Some("node"))
        .collect();
    for id in [
        "A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M",
    ] {
        let center = node(&document, id).attribute("transform");
        let path = shadows
            .iter()
            .find(|shadow| shadow.attribute("transform") == center)
            .and_then(|shadow| shadow.first_element_child())
            .and_then(|path| path.attribute("d"))
            .unwrap_or_else(|| panic!("missing shadow for {id}"));
        use kurbo::Shape;
        assert!(
            kurbo::BezPath::from_svg(path)
                .unwrap()
                .bounding_box()
                .area()
                > 0.0
        );
    }
}

#[cfg(feature = "rough-svg")]
#[cfg(feature = "layout-shoal")]
#[test]
fn shoal_paper_cut_elevation_follows_the_painted_shape_silhouettes() {
    use kurbo::{Affine, BezPath, PathEl, Point, Shape, Vec2};
    use merman_render::theme::Color;
    use merman_render_core::mermaid_style::visit_parsed_style_declarations;

    let source = concat!(
        "flowchart LR\n",
        "A[(Storage)] --> B@{ shape: hex, label: 'Hexagon' }\n",
        "B --> C@{ shape: trap-b, label: 'Trapezoid' }\n",
        "C --> D@{ shape: trap-t, label: 'Inverted' }\n",
        "D --> E@{ shape: lean-l, label: 'Left' } --> F@{ shape: lean-r, label: 'Right' }\n",
        "F --> G[[Subroutine]] --> H@{ shape: cloud, label: 'Cloud' }\n",
        "H --> I@{ shape: person, label: 'Person' }\n",
        "I --> J@{ shape: h-cyl, label: 'Horizontal' } --> K@{ shape: lin-cyl, label: 'Lined' }\n",
    );
    let theme = NativeTheme::new(
        ThemeCompiler::new()
            .compile_preset(BuiltinPreset::PaperCut, None)
            .unwrap(),
    );
    let svg = render_with_theme(
        source,
        json!({"layout":"shoal", "look":"handDrawn", "htmlLabels":false, "handDrawnSeed":7}),
        Some(theme),
    );
    let document = Document::parse(&svg).unwrap();
    let translation = |element: Node<'_, '_>| {
        let (x, y) = element
            .attribute("transform")
            .unwrap()
            .strip_prefix("translate(")
            .unwrap()
            .strip_suffix(')')
            .unwrap()
            .split_once(',')
            .unwrap();
        Vec2::new(x.trim().parse().unwrap(), y.trim().parse().unwrap())
    };
    let shadows: Vec<_> = document
        .descendants()
        .filter(|element| element.attribute("data-merman-theme-depth") == Some("node"))
        .collect();
    assert_eq!(shadows.len(), 11 * 3);
    for shadow in &shadows {
        let paint = shadow
            .children()
            .find(|child| child.has_tag_name("path"))
            .unwrap();
        assert!(
            Color::parse(paint.attribute("fill").unwrap())
                .unwrap()
                .channels()[3]
                > 0
        );
        let opacity = |value: &str| value.parse::<f64>().unwrap() > 0.0;
        assert!(paint.attribute("fill-opacity").is_none_or(opacity));
        for element in paint.ancestors() {
            assert!(element.attribute("opacity").is_none_or(opacity));
            assert_ne!(element.attribute("display"), Some("none"));
            assert_ne!(element.attribute("visibility"), Some("hidden"));
            if let Some(style) = element.attribute("style") {
                visit_parsed_style_declarations(style, |declaration| {
                    match declaration.property() {
                        "opacity" | "fill-opacity" => assert!(opacity(declaration.value())),
                        "display" => assert_ne!(declaration.value(), "none"),
                        "visibility" => assert_ne!(declaration.value(), "hidden"),
                        _ => {}
                    }
                });
            }
        }
    }
    for id in ["A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K"] {
        let node = node(&document, id);
        let center = translation(node);
        let minor_offset = center + Vec2::new(2.0, 3.0);
        let shadow = shadows
            .iter()
            .find(|&&shadow| (translation(shadow) - minor_offset).hypot() < 1e-6)
            .unwrap_or_else(|| panic!("missing hard shadow for {id}"));
        let shape = BezPath::from_svg(
            shadow
                .first_element_child()
                .unwrap()
                .attribute("d")
                .unwrap(),
        )
        .unwrap();
        let mut expected = BezPath::new();
        for backing in node
            .descendants()
            .filter(|element| element.attribute("class") == Some("merman-rough-backing"))
        {
            let offset = backing
                .ancestors()
                .take_while(|ancestor| *ancestor != node)
                .filter(|ancestor| ancestor.attribute("transform").is_some())
                .fold(Vec2::ZERO, |offset, element| offset + translation(element));
            expected.extend(
                (Affine::translate(offset)
                    * BezPath::from_svg(backing.attribute("d").unwrap()).unwrap())
                .elements()
                .iter()
                .copied(),
            );
        }
        let expected_bounds = expected.bounding_box();
        assert!(expected_bounds.area() > 0.0, "missing backing for {id}");
        let actual_bounds = shape.bounding_box();
        assert!(
            (expected_bounds.origin() - actual_bounds.origin()).hypot() < 0.001,
            "{id}"
        );
        assert!(
            (expected_bounds.size().to_vec2() - actual_bounds.size().to_vec2()).hypot() < 0.001,
            "{id}"
        );
        assert!(
            shape
                .elements()
                .iter()
                .any(|element| matches!(element, PathEl::ClosePath))
        );
        for x in 1..10 {
            for y in 1..10 {
                let point = Point::new(
                    expected_bounds.x0 + expected_bounds.width() * (f64::from(x) + 0.31) / 10.0,
                    expected_bounds.y0 + expected_bounds.height() * (f64::from(y) + 0.47) / 10.0,
                );
                assert_eq!(
                    shape.contains(point),
                    expected.contains(point),
                    "{id} at {point:?}"
                );
            }
        }
    }
}

#[cfg(feature = "layout-dagre")]
#[test]
fn native_theme_v2_uses_the_blueprint_border_for_neo_cylinders() {
    let theme = NativeTheme::new(
        ThemeCompiler::new()
            .compile_preset(BuiltinPreset::Blueprint, None)
            .unwrap(),
    );
    let svg = render_with_theme(
        "flowchart LR\nA[(Default)] --> B[(Authored)]\nstyle B stroke:#123456,stroke-width:3px",
        json!({"layout":"dagre", "look":"neo"}),
        Some(theme),
    );
    let document = Document::parse(&svg).unwrap();
    let css = document
        .descendants()
        .find(|element| element.has_tag_name("style"))
        .and_then(|element| element.text())
        .unwrap();
    assert!(css.contains(r#"[data-look="neo"].node path{stroke:#C5E4FF;stroke-width:1.25px;}"#));
    let authored = node(&document, "B")
        .children()
        .find(|element| element.has_tag_name("path"))
        .unwrap();
    let style = authored.attribute("style").unwrap();
    assert!(style.contains("stroke:#123456") || style.contains("stroke:rgb(18, 52, 86)"));
    assert!(style.contains("stroke-width:3px"));
}

#[cfg(feature = "layout-dagre")]
#[test]
fn neo_rectangle_defaults_keep_shape_specific_radius() {
    for (palette, default_radius) in [("default", "5"), ("neo", "3")] {
        for (shape, radius) in [
            ("[Rectangle]", None),
            ("(Rounded rectangle)", Some(default_radius)),
        ] {
            let source = format!("---\nconfig:\n  theme: {palette}\n---\nflowchart LR\nA{shape}\n");
            let svg = render(&source, json!({"layout":"dagre","look":"neo"}), None);
            let document = Document::parse(&svg).unwrap();
            let rect = rect(&document, "A");
            assert_eq!(rect.attribute("rx"), radius, "{source}");
            assert_eq!(rect.attribute("ry"), radius, "{source}");
        }
    }
}

#[cfg(feature = "layout-dagre")]
#[test]
fn rectangle_source_radius_keeps_each_axis_and_declaration_precedence() {
    for look in ["classic", "neo"] {
        for shape in ["[Rectangle]", "(Rounded rectangle)"] {
            for (declarations, rx, ry) in [
                ("style A rx:4px", Some("4"), None),
                ("style A rx:4px!important,RX:6px", Some("4"), None),
                ("style A rx:4px,RX:6px,rx:8px", Some("8"), None),
                ("style A ry:6px", None, Some("6")),
                (
                    "classDef corner rx:4px,ry:6px\nclass A corner\nstyle A ry:2px",
                    Some("4"),
                    Some("2"),
                ),
                ("style A rx:4px!important,rx:8px,ry:0", Some("4"), Some("0")),
            ] {
                let source = format!(
                    "---\nconfig:\n  theme: default\n---\nflowchart LR\nA{shape}\n{declarations}"
                );
                let svg = render(&source, json!({"layout":"dagre","look":look}), None);
                let document = Document::parse(&svg).unwrap();
                let rect = rect(&document, "A");
                let fallback = shape.starts_with('(').then_some("5");
                assert_eq!(rect.attribute("rx"), rx.or(fallback), "{look} {source}");
                assert_eq!(rect.attribute("ry"), ry.or(fallback), "{look} {source}");
            }
        }
    }
}
