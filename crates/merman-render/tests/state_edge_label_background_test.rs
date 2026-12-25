#![cfg(all(
    feature = "diagram-state",
    any(
        feature = "layout-dagre",
        feature = "layout-elk",
        feature = "layout-shoal"
    )
))]

use merman_core::{MermaidEngine, ParseOptions, presentation::SourcePresentationConfig};
use merman_render::environment::RenderEnvironment;
use merman_render::theme::{Color, NativeTheme};
use merman_render::{LayoutOptions, family};
use merman_theme_contract::v2::ThemeCompiler;
use roxmltree::{Document, Node};
use serde_json::{Value, json};

#[cfg(any(feature = "layout-dagre", feature = "layout-elk"))]
const SOURCE: &str = "stateDiagram-v2
state Outer {
  state Inner {
    A --> B: inner transition
  }
  C --> D: outer transition
}
X --> Y: canvas transition
classDef backdrop fill:#88CCCC80
class Inner backdrop
";
const CANVAS: &str = "#F1EEE3";
const CONTAINER: &str = "#244464";
const NODE: &str = "#EDF4FC";
const BORDER: &str = "#516D87";

fn render(source: &str, config: Value, mode: Option<&str>) -> String {
    render_with_canvas(source, config, mode, Color::parse(CANVAS).unwrap())
}

fn render_with_canvas(source: &str, config: Value, mode: Option<&str>, canvas: Color) -> String {
    let parsed = MermaidEngine::new()
        .with_site_config(SourcePresentationConfig::from_value(config))
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap();
    let environment = RenderEnvironment::deterministic();
    let session = if let Some(mode) = mode {
        let theme = json!({
            "schema_version": 2,
            "extends": "studio",
            "roles": {
                "surface.container": CONTAINER,
                "surface.node": NODE,
                "surface.emphasis": "#BA573A",
                "stroke.border": BORDER
            },
            "form": {"edge_label_bg": mode, "elevation": "flat"}
        });
        let theme = ThemeCompiler::new()
            .compile_json(&serde_json::to_vec(&theme).unwrap(), None)
            .unwrap();
        environment
            .begin_session_with_native_theme(NativeTheme::new(theme))
            .unwrap()
            .with_canvas_background(canvas)
    } else {
        environment.begin_session().unwrap()
    };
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

fn label<'a, 'input>(doc: &'a Document<'input>, text: &str) -> Node<'a, 'input> {
    doc.descendants()
        .find(|node| {
            node.attribute("class") == Some("label")
                && node.parent().and_then(|parent| parent.attribute("class")) == Some("edgeLabel")
                && node
                    .descendants()
                    .filter(Node::is_text)
                    .filter_map(|part| part.text())
                    .collect::<String>()
                    == text
        })
        .unwrap_or_else(|| panic!("missing State transition label {text}"))
}

fn backplate<'a, 'input>(label: Node<'a, 'input>) -> Option<Node<'a, 'input>> {
    label.parent()?.children().find(|node| {
        node.has_tag_name("rect") && node.attribute("class") == Some("merman-edge-label-background")
    })
}

fn extent(node: Node<'_, '_>, name: &str) -> f64 {
    node.attribute(name).unwrap().parse().unwrap()
}

#[cfg(feature = "layout-shoal")]
#[test]
fn state_shoal_auto_transparent_caption_keeps_text_format_and_supports_cutout_only() {
    use kurbo::{BezPath, Point, Shape};

    let source = "stateDiagram-v2\nstate Cluster {\nA --> B: inside\n}\nX --> Y: outside\n";
    for html in [false, true] {
        for mode in ["auto", "canvas", "transparent"] {
            let svg = render_with_canvas(
                source,
                json!({"layout":"shoal", "htmlLabels":html}),
                Some(mode),
                Color::TRANSPARENT,
            );
            let doc = Document::parse(&svg).unwrap();
            for text in ["inside", "outside"] {
                let label = label(&doc, text);
                assert_eq!(
                    label
                        .descendants()
                        .any(|node| node.has_tag_name("foreignObject")),
                    html
                );
                let plate = backplate(label);
                assert_eq!(plate.is_some(), mode == "auto");
                if let Some(plate) = plate {
                    assert_eq!(plate.attribute("fill-opacity"), Some("0.88"));
                    assert!(extent(plate, "rx") <= 10.0);
                    if text == "inside" {
                        assert_eq!(plate.attribute("fill"), Some(CONTAINER));
                    }
                }
                let edge = doc
                    .descendants()
                    .find(|node| {
                        node.attribute("data-et") == Some("edge")
                            && node.attribute("data-id") == label.attribute("data-id")
                    })
                    .unwrap();
                let id = edge
                    .attribute("clip-path")
                    .unwrap()
                    .strip_prefix("url(#")
                    .unwrap()
                    .strip_suffix(')')
                    .unwrap();
                let frame = doc
                    .descendants()
                    .find(|node| node.attribute("id") == Some(id))
                    .unwrap()
                    .first_element_child()
                    .unwrap();
                let frame = BezPath::from_svg(frame.attribute("d").unwrap()).unwrap();
                let anchor = label
                    .parent_element()
                    .unwrap()
                    .attribute("transform")
                    .unwrap()
                    .strip_prefix("translate(")
                    .unwrap()
                    .strip_suffix(')')
                    .unwrap();
                let (x, y) = anchor.split_once(',').unwrap();
                assert_eq!(
                    frame.winding(Point::new(
                        x.trim().parse().unwrap(),
                        y.trim().parse().unwrap()
                    )) % 2,
                    0
                );
            }
        }
    }
}

#[cfg(any(feature = "layout-dagre", feature = "layout-elk"))]
#[test]
fn state_auto_backplates_follow_nested_paint_and_canvas_in_both_label_modes() {
    let blended = Color::parse("#88CCCC80")
        .unwrap()
        .composite(Color::parse(CONTAINER).unwrap(), 1.0)
        .to_string();
    for layout in [
        #[cfg(feature = "layout-dagre")]
        "dagre",
        #[cfg(feature = "layout-elk")]
        "elk",
    ] {
        for html in [false, true] {
            let svg = render(
                SOURCE,
                json!({"layout": layout, "look": "classic", "htmlLabels": html}),
                Some("auto"),
            );
            let doc = Document::parse(&svg).unwrap();
            for (text, fill) in [
                ("inner transition", blended.as_str()),
                ("outer transition", CONTAINER),
                ("canvas transition", CANVAS),
            ] {
                let label = label(&doc, text);
                let plate = backplate(label).unwrap();
                assert_eq!(
                    plate.attribute("fill"),
                    Some(fill),
                    "{layout}, {html}, {text}"
                );
                assert_eq!(plate.attribute("rx"), Some("4"));
                assert_eq!(plate.attribute("ry"), Some("4"));
                let footprint = label
                    .descendants()
                    .find(|node| {
                        if html {
                            node.has_tag_name("foreignObject")
                        } else {
                            node.attribute("class") == Some("background")
                        }
                    })
                    .unwrap();
                assert!((extent(plate, "width") - extent(footprint, "width") - 8.0).abs() < 1e-6);
                assert!((extent(plate, "height") - extent(footprint, "height") - 4.0).abs() < 1e-6);
            }
            let gradient = doc
                .descendants()
                .find(|node| {
                    node.has_tag_name("linearGradient")
                        && node
                            .attribute("id")
                            .is_some_and(|id| id.contains("merman-state-composite-header"))
                })
                .unwrap();
            assert_eq!(
                gradient
                    .last_element_child()
                    .unwrap()
                    .attribute("stop-opacity"),
                Some("0")
            );
        }
    }
}

#[test]
fn state_edge_label_paint_keeps_native_and_mermaid_defaults_independent() {
    let layout = if cfg!(feature = "layout-dagre") {
        "dagre"
    } else if cfg!(feature = "layout-elk") {
        "elk"
    } else {
        "shoal"
    };
    let source = "stateDiagram-v2\nA --> B: move\n";
    for html in [false, true] {
        let config = json!({"layout": layout, "look": "classic", "htmlLabels": html});
        let native_svg = render(source, config.clone(), Some("pill"));
        let doc = Document::parse(&native_svg).unwrap();
        let plate = backplate(label(&doc, "move")).unwrap();
        assert_eq!(plate.attribute("fill"), Some(NODE));
        assert_eq!(plate.attribute("stroke"), Some(BORDER));
        assert_eq!(plate.attribute("stroke-width"), Some("0.75"));
        assert!((extent(plate, "rx") - extent(plate, "height") / 2.0).abs() < 1e-6);

        for mode in [Some("transparent"), None] {
            let svg = render(source, config.clone(), mode);
            let doc = Document::parse(&svg).unwrap();
            assert!(backplate(label(&doc, "move")).is_none());
            assert_eq!(svg.contains(".edgeLabel rect{opacity:0.5;"), mode.is_none());
        }

        for (edge_fill, svg_label_fill) in [
            (Some("#A18263"), None),
            (Some("#A18263"), Some("#B29374")),
            (None, Some("#B29374")),
        ] {
            let mut authored = config.clone();
            authored["themeVariables"] = json!({"transitionLabelColor": "#102938"});
            if let Some(fill) = edge_fill {
                authored["themeVariables"]["edgeLabelBackground"] = json!(fill);
            }
            if let Some(fill) = svg_label_fill {
                authored["themeVariables"]["labelBackgroundColor"] = json!(fill);
            }
            assert_eq!(render(source, authored.clone(), Some("pill")), native_svg);
            let svg = render(source, authored, None);
            let doc = Document::parse(&svg).unwrap();
            assert!(backplate(label(&doc, "move")).is_none());
            if let Some(fill) = edge_fill {
                assert!(svg.contains(&format!(".edgeLabel p{{background-color:{fill};")));
            }
            if let Some(fill) = svg_label_fill {
                assert!(svg.contains(&format!(".edgeLabel .label rect{{fill:{fill};")));
            }
            assert!(
                svg.contains(".edgeLabel .label text{fill:#102938;"),
                "{svg}"
            );
        }
    }
}

#[cfg(feature = "layout-shoal")]
#[test]
fn state_shoal_backplate_keeps_native_neo_transition_and_marker_geometry() {
    let config = json!({"layout": "shoal", "look": "neo", "htmlLabels": false});
    let source = "stateDiagram-v2\nA --> B: move\n";
    let auto = render(source, config.clone(), Some("auto"));
    let transparent = render(source, config, Some("transparent"));
    let auto = Document::parse(&auto).unwrap();
    let transparent = Document::parse(&transparent).unwrap();
    let edge = |doc: &Document<'_>| {
        let path = doc
            .descendants()
            .find(|node| node.attribute("data-edge") == Some("true"))
            .unwrap();
        ["style", "d", "data-points", "marker-end"]
            .map(|attr| path.attribute(attr).unwrap().to_owned())
    };
    assert!(!edge(&auto)[0].contains("stroke-dasharray"));
    assert_eq!(edge(&auto), edge(&transparent));
    assert_eq!(
        backplate(label(&auto, "move")).unwrap().attribute("fill"),
        Some(CANVAS)
    );
}

#[cfg(feature = "layout-shoal")]
#[test]
fn state_shoal_cuts_out_the_label_box_in_nested_svg_coordinates() {
    use kurbo::{BezPath, Rect, Shape};

    let source = "stateDiagram-v2\nstate InScope {\nA --> B: advance\n}\n";
    for html in [false, true] {
        let svg = render(
            source,
            json!({"layout": "shoal", "look": "neo", "htmlLabels": html}),
            None,
        );
        let doc = Document::parse(&svg).unwrap();
        let label = label(&doc, "advance");
        let caption = label.parent().unwrap();
        let edge = doc
            .descendants()
            .find(|node| {
                node.attribute("data-et") == Some("edge")
                    && node.attribute("data-id") == label.attribute("data-id")
            })
            .unwrap();
        assert!(edge.attribute("marker-end").is_some());
        assert_eq!(
            edge.parent().unwrap().parent(),
            caption.parent().unwrap().parent()
        );
        let id = edge
            .attribute("clip-path")
            .unwrap()
            .strip_prefix("url(#")
            .unwrap()
            .strip_suffix(')')
            .unwrap();
        let clip = doc
            .descendants()
            .find(|node| node.has_tag_name("clipPath") && node.attribute("id") == Some(id))
            .unwrap()
            .first_element_child()
            .unwrap();
        assert_eq!(clip.attribute("clip-rule"), Some("evenodd"));
        let (_, gap) = clip.attribute("d").unwrap().split_once('Z').unwrap();
        let gap = BezPath::from_svg(gap).unwrap().bounding_box();
        let position = caption
            .attribute("transform")
            .unwrap()
            .trim_start_matches("translate(")
            .trim_end_matches(')');
        let (x, y) = position.split_once(',').unwrap();
        let center = (
            x.trim().parse::<f64>().unwrap(),
            y.trim().parse::<f64>().unwrap(),
        );
        let surface = label
            .descendants()
            .find(|node| {
                node.has_tag_name("foreignObject") || node.attribute("class") == Some("background")
            })
            .unwrap();
        let expected = Rect::from_center_size(
            center,
            (extent(surface, "width"), extent(surface, "height")),
        );
        for (actual, expected) in [gap.x0, gap.y0, gap.x1, gap.y1].into_iter().zip([
            expected.x0,
            expected.y0,
            expected.x1,
            expected.y1,
        ]) {
            assert!((actual - expected).abs() < 1e-7, "{gap:?} vs {expected:?}");
        }
    }
}

#[cfg(feature = "layout-shoal")]
#[test]
fn state_shoal_dark_composite_paints_header_and_adapts_edge_label_ink() {
    let config = json!({"layout": "shoal", "htmlLabels": true});
    let source = "stateDiagram-v2\n\
classDef darkBox fill:#1e293b,stroke:#475569,color:#f8fafc\n\
state Active {\n\
  Running --> Paused : pause\n\
}\n\
class Active darkBox\n";
    let svg = render(source, config, Some("auto"));
    let doc = Document::parse(&svg).unwrap();
    let outer = doc
        .descendants()
        .find(|n| n.has_tag_name("rect") && n.attribute("class") == Some("outer"))
        .expect("composite outer rect");
    assert!(
        outer
            .attribute("style")
            .unwrap_or_default()
            .contains("fill:#1e293b !important;"),
        "dark composite header should adopt authored dark fill: {:?}",
        outer.attribute("style")
    );
    let edge_label = label(&doc, "pause");
    assert_eq!(
        backplate(edge_label).unwrap().attribute("fill"),
        Some("#1E293B")
    );
    let span = edge_label
        .descendants()
        .find(|n| n.has_tag_name("span") && n.attribute("class") == Some("edgeLabel"))
        .expect("HTML edgeLabel span");
    assert!(
        span.attribute("style")
            .unwrap_or_default()
            .contains("color:#FFFFFF !important;"),
        "edge label inside dark composite must adapt text ink for contrast: {:?}",
        span.attribute("style")
    );
}

#[cfg(feature = "rough-svg")]
#[cfg(feature = "layout-shoal")]
#[test]
fn shoal_state_authored_surfaces_pick_default_ink_in_both_label_modes() {
    let source = "stateDiagram-v2\n\
classDef darkBox fill:#1e293b\n\
classDef lightBox fill:#f8fafc\n\
classDef customInk fill:#1e293b,color:#89abcdef\n\
state Active {\n\
  Running --> Paused : pause\n\
}\n\
state Light {\n\
  Idle\n\
}\n\
class Active,Running darkBox\n\
class Light lightBox\n\
class Paused customInk\n";
    for html in [false, true] {
        for look in ["classic", "handDrawn"] {
            let svg = render(
                source,
                json!({"layout":"shoal", "look":look, "htmlLabels":html}),
                Some("auto"),
            );
            let document = Document::parse(&svg).unwrap();
            let label_tag = if html { "span" } else { "text" };
            let property = if html { "color" } else { "fill" };
            // The custom surface.emphasis (#BA573A) already resolves text.on_emphasis to #FFFFFF,
            // so Active inherits #FFFFFF from .cluster-label while Light adapts inline to #0F172A.
            let expected_cluster_rule = if html {
                ".cluster-label .nodeLabel{color:#FFFFFF;}"
            } else {
                ".cluster-label text{fill:#FFFFFF;}"
            };
            assert!(
                svg.contains(expected_cluster_rule),
                "{look} missing composite title rule {expected_cluster_rule}"
            );
            for (text, ink) in [
                ("Active", None),
                ("Light", Some("#0F172A")),
                ("Running", Some("#FFFFFF")),
                ("Paused", Some("#89abcdef")),
            ] {
                let label = document
                    .descendants()
                    .find(|node| {
                        node.has_tag_name(label_tag)
                            && node
                                .descendants()
                                .filter(Node::is_text)
                                .filter_map(|part| part.text())
                                .collect::<String>()
                                == text
                    })
                    .unwrap_or_else(|| panic!("missing {look} {label_tag} for {text}"));
                let style = label.attribute("style").unwrap_or_default();
                if let Some(ink) = ink {
                    assert!(
                        style.contains(&format!("{property}:{ink}")),
                        "{look} {text}: {}",
                        &svg[label.range()]
                    );
                } else {
                    assert!(
                        !style.contains(&format!("{property}:")),
                        "{look} {text} should inherit already-contrasting composite ink: {}",
                        &svg[label.range()]
                    );
                }
            }
            assert_eq!(
                backplate(label(&document, "pause"))
                    .unwrap()
                    .attribute("fill"),
                Some("#1E293B")
            );
        }
    }
}

#[cfg(feature = "layout-shoal")]
#[test]
fn shoal_state_titled_leaf_applies_authored_ink_to_both_html_labels() {
    let source = "stateDiagram-v2\n\
state \"Titled\" as T\n\
T : Description\n\
style T fill:#161d2e,color:#f8fafc\n\
T --> End\n";
    let svg = render(
        source,
        json!({"layout":"shoal", "look":"classic", "htmlLabels":true}),
        None,
    );
    let doc = Document::parse(&svg).unwrap();
    for text in ["Titled", "Description"] {
        let label = doc
            .descendants()
            .find(|node| node.has_tag_name("p") && node.text() == Some(text))
            .unwrap()
            .parent_element()
            .unwrap();
        assert_eq!(label.attribute("class"), Some("nodeLabel"));
        assert!(
            label
                .attribute("style")
                .unwrap_or_default()
                .contains("color:#f8fafc !important"),
            "{}",
            &svg[label.range()]
        );
    }
}

#[cfg(feature = "layout-shoal")]
#[test]
fn shoal_state_composite_title_uses_the_svg_default_ink_for_contrast() {
    let source = "stateDiagram-v2\n\
state Active {\n\
  Running --> Paused: pause\n\
}\n\
classDef authored fill:#161d2e\n\
class Active authored\n";
    for html in [false, true] {
        let svg = render(
            source,
            json!({
                "layout": "shoal", "look": "classic", "htmlLabels": html,
                "themeVariables": {"stateLabelColor": "#ffffff", "textColor": "#131300"}
            }),
            None,
        );
        let doc = Document::parse(&svg).unwrap();
        let title = doc
            .descendants()
            .find(|node| node.attribute("class") == Some("cluster-label"))
            .unwrap()
            .descendants()
            .find(|node| node.has_tag_name(if html { "span" } else { "text" }))
            .unwrap();
        if html {
            assert!(title.attribute("style").is_none(), "{svg}");
        } else {
            assert_eq!(title.attribute("style"), Some("fill:#FFFFFF !important"));
        }
    }
}

#[cfg(feature = "rough-svg")]
#[cfg(feature = "layout-shoal")]
#[test]
fn shoal_state_composite_header_clips_without_reapplying_authored_opacity() {
    let canvas = Color::parse(CANVAS).unwrap();
    let composed = Color::parse("#161d2e").unwrap().composite(canvas, 0.1);
    for html in [false, true] {
        for look in ["classic", "handDrawn"] {
            for (fill_opacity, sampled_color) in
                [("0.5", Some(composed.to_string())), ("var(--op)", None)]
            {
                let opacity = if sampled_color.is_some() {
                    "opacity:0.2,"
                } else {
                    ""
                };
                let source = format!(
                    "stateDiagram-v2\nstate Active {{\n  Running --> Paused: pause\n}}\n\
                     classDef authored fill:#161d2e,{opacity}fill-opacity:{fill_opacity}\n\
                     classDef other fill-opacity:0.8\n\
                     class Active other\nclass Active authored\n"
                );
                let svg = render(
                    &source,
                    json!({"layout":"shoal", "look":look, "htmlLabels":html}),
                    Some("auto"),
                );
                let doc = Document::parse(&svg).unwrap();
                let find_class = |class| {
                    doc.descendants()
                        .find(|node| node.attribute("class") == Some(class))
                        .unwrap()
                };
                let header = find_class("outer");
                let body = find_class("inner");
                let header_fill = if look == "handDrawn" {
                    header.first_element_child().unwrap()
                } else {
                    header
                };
                let header_opacity_owner = if html {
                    header.parent_element().unwrap()
                } else {
                    header_fill
                };
                let header_opacity_style = header_opacity_owner.attribute("style").unwrap();
                assert!(
                    header_opacity_style
                        .contains(&format!("fill-opacity:{fill_opacity} !important")),
                    "{header_opacity_style}"
                );
                if sampled_color.is_some() {
                    assert!(header_opacity_style.contains("opacity:0.2 !important"));
                }
                let gradient_id = header_fill
                    .attribute("style")
                    .unwrap()
                    .split_once("fill:url(#")
                    .unwrap()
                    .1
                    .split_once(')')
                    .unwrap()
                    .0;
                let gradient = doc
                    .descendants()
                    .find(|node| node.attribute("id") == Some(gradient_id))
                    .unwrap();
                assert!(gradient.has_tag_name("linearGradient"));
                assert_eq!(
                    gradient
                        .children()
                        .filter(Node::is_element)
                        .map(|stop| stop.attribute("stop-opacity").unwrap_or("1"))
                        .collect::<Vec<_>>(),
                    ["1", "1", "0"],
                    "{look}, html={html}, {fill_opacity}"
                );
                if look == "classic" {
                    assert_eq!(gradient.attribute("y2"), body.attribute("y"));
                } else if html {
                    assert_eq!(body.attribute("style"), Some(header_opacity_style));
                    assert!(body.children().filter(Node::is_element).all(|path| {
                        path.attribute("style").is_some_and(|style| {
                            !style.split(';').any(|entry| entry.starts_with("opacity:"))
                        })
                    }));
                }
                assert_eq!(
                    backplate(label(&doc, "pause")).and_then(|plate| plate.attribute("fill")),
                    sampled_color.as_deref(),
                    "{look}, html={html}, {fill_opacity}"
                );
            }
        }
    }
}
