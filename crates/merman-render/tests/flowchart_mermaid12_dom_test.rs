use merman_core::{MermaidEngine, ParseOptions};
use merman_render::LayoutOptions;
use merman_render::environment::RenderEnvironment;
use merman_render::family;
use merman_render::svg::{SvgDebugOptions, SvgRenderOptions};

fn render_flowchart(source: &str) -> String {
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::default())
        .expect("parse Flowchart")
        .expect("Flowchart diagram")
        .into_presentation();
    let session = RenderEnvironment::deterministic().begin_session().unwrap();
    family::prepare(&parsed, &LayoutOptions::headless_svg_defaults(), session)
        .expect("layout Flowchart")
        .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
        .expect("render Flowchart")
        .svg()
        .to_owned()
}

#[cfg(all(feature = "layout-dagre", feature = "rough-svg"))]
#[test]
fn flowchart_look_selects_complete_colored_marker_definitions() {
    for look in ["classic", "neo", "handDrawn"] {
        let svg = render_flowchart(&format!(
            "---\nconfig:\n  layout: dagre\n  look: {look}\n---\nflowchart LR\nA <--> B\nB o--o C\nC x--x D\nlinkStyle default stroke:#123456\n"
        ));
        let document = roxmltree::Document::parse(&svg).expect("valid SVG");
        let mut references = 0;
        for edge in document
            .descendants()
            .filter(|node| node.attribute("data-edge") == Some("true"))
        {
            for attribute in ["marker-start", "marker-end"] {
                let reference = edge.attribute(attribute).expect("double-ended marker");
                let id = reference
                    .strip_prefix("url(#")
                    .unwrap()
                    .strip_suffix(')')
                    .unwrap();
                assert_eq!(id.contains("-margin"), look == "neo", "{id}");
                let color_suffix = if look == "handDrawn" {
                    "_stroke__123456"
                } else {
                    "__123456"
                };
                assert!(id.ends_with(color_suffix), "{id}");
                let marker = document
                    .descendants()
                    .find(|node| node.has_tag_name("marker") && node.attribute("id") == Some(id))
                    .expect("every reference resolves to its colored marker");
                for shape in marker.children().filter(|node| {
                    node.has_tag_name("path")
                        || node.has_tag_name("circle")
                        || node.has_tag_name("line")
                }) {
                    let color = if look == "handDrawn" {
                        None
                    } else {
                        Some("#123456")
                    };
                    assert_eq!(shape.attribute("stroke"), color);
                    if id.contains("-point") {
                        assert_eq!(shape.attribute("fill"), color);
                    }
                }
                references += 1;
            }
        }
        assert_eq!(references, 6);
        for rect in document.descendants().filter(|node| {
            node.has_tag_name("rect") && node.attribute("class") == Some("basic label-container")
        }) {
            assert_eq!(
                rect.attribute("rx"),
                None,
                "Neo does not add native SVG radii to ordinary process rectangles"
            );
            assert_eq!(rect.attribute("ry"), None);
        }
    }
}

#[cfg(feature = "layout-elk")]
#[test]
fn flowchart_elk_edge_group_uses_shared_plural_class() {
    let svg = render_flowchart("flowchart LR\nA --> B\n");
    let document = roxmltree::Document::parse(&svg).unwrap();
    assert!(
        document
            .descendants()
            .any(|node| node.attribute("class") == Some("edges edgePaths"))
    );
}

#[cfg(feature = "layout-dagre")]
#[test]
fn flowchart_neo_animated_edges_keep_unoffset_markers() {
    let svg = render_flowchart(
        "---\nconfig:\n  layout: dagre\n  look: neo\n---\nflowchart LR\nA e1@--> B\ne1@{ animate: true }\nlinkStyle default stroke:red\n",
    );
    let document = roxmltree::Document::parse(&svg).unwrap();
    let edge = document
        .descendants()
        .find(|node| node.attribute("data-edge") == Some("true"))
        .unwrap();
    let reference = edge.attribute("marker-end").unwrap();
    assert!(reference.ends_with("-pointEnd_red)"), "{reference}");
    let id = reference
        .strip_prefix("url(#")
        .unwrap()
        .strip_suffix(')')
        .unwrap();
    assert!(
        document
            .descendants()
            .any(|node| node.has_tag_name("marker") && node.attribute("id") == Some(id))
    );
}

#[cfg(feature = "layout-dagre")]
#[test]
fn flowchart_null_edge_metadata_restores_animation_and_curve_defaults() {
    for default_interpolate in ["", "linkStyle default interpolate natural\n"] {
        let source = format!(
            "---\nconfig:\n  layout: dagre\n  look: classic\n  flowchart:\n    curve: linear\n---\nflowchart LR\nA --> B\nB --> C\nA e1@--> C\n{default_interpolate}"
        );
        let baseline = render_flowchart(&source);
        let reset = render_flowchart(&format!(
            "{source}e1@{{ animate: true, animation: fast, curve: step }}\ne1@{{ animate: null, animation: null, curve: null }}\n"
        ));
        let baseline_document = roxmltree::Document::parse(&baseline).unwrap();
        let reset_document = roxmltree::Document::parse(&reset).unwrap();
        let baseline_edge = baseline_document
            .descendants()
            .find(|node| {
                node.attribute("data-edge") == Some("true")
                    && node.attribute("data-id") == Some("e1")
            })
            .unwrap();
        let reset_edge = reset_document
            .descendants()
            .find(|node| {
                node.attribute("data-edge") == Some("true")
                    && node.attribute("data-id") == Some("e1")
            })
            .unwrap();

        assert!(
            !reset_edge
                .attribute("class")
                .unwrap()
                .split_whitespace()
                .any(|class| class.starts_with("edge-animation-")),
            "explicit null must remove the generated animation class"
        );
        assert_eq!(
            reset_edge.attribute("d"),
            baseline_edge.attribute("d"),
            "cleared curve must use the same fallback as an unconfigured edge: {default_interpolate:?}"
        );
        assert_eq!(
            reset_edge.attribute("marker-end"),
            baseline_edge.attribute("marker-end"),
            "cleared animation must restore the ordinary marker"
        );
    }
}

#[cfg(feature = "layout-dagre")]
#[test]
fn flowchart_empty_metadata_label_keeps_the_existing_caption() {
    for html_labels in [true, false] {
        let svg = render_flowchart(&format!(
            "---\nconfig:\n  layout: dagre\n  flowchart:\n    htmlLabels: {html_labels}\n---\nflowchart LR\nA[**Original**] --> B\nA@{{ label: \"\", labelType: markdown }}\n"
        ));
        let document = roxmltree::Document::parse(&svg).unwrap();

        assert!(
            document.descendants().any(|node| {
                node.is_text()
                    && node
                        .text()
                        .is_some_and(|text| text.contains("**Original**"))
            }),
            "empty metadata must preserve the plain caption with htmlLabels={html_labels}"
        );
    }
}

#[cfg(feature = "layout-elk")]
#[test]
fn flowchart_elk_diamond_departures_stay_on_the_routed_axis() {
    use base64::Engine as _;
    let svg = render_flowchart(include_str!("../../../fixtures/flowchart/basic.mmd"));
    let document = roxmltree::Document::parse(&svg).unwrap();
    for id in ["L_B_C_0", "L_B_D_0"] {
        let edge = document
            .descendants()
            .find(|node| {
                node.attribute("data-id") == Some(id) && node.attribute("data-edge") == Some("true")
            })
            .unwrap();
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(edge.attribute("data-points").unwrap())
            .unwrap();
        let points: Vec<serde_json::Value> = serde_json::from_slice(&decoded).unwrap();
        assert_eq!(points.len(), 5);
        assert_eq!(
            points[0]["x"], points[1]["x"],
            "orthogonal diamond departure"
        );
        let y = points[0]["y"].as_f64().unwrap();
        assert!(
            (y - 242.83326625823975).abs() < 1e-6,
            "upstream outline attachment: {y}"
        );
        let path = edge.attribute("d").unwrap();
        assert_eq!(
            path.matches('Q').count(),
            2,
            "no diagonal terminal turn: {path}"
        );
    }
}

#[cfg(feature = "layout-elk")]
#[test]
fn flowchart_elk_rounding_is_independent_of_theme_node_radius() {
    let source = "flowchart TD\nA[Start] --> B{Choice}\nB -->|Yes| C[OK]\nB -->|No| D[Fail]\n";
    let paths = |radius| {
        let svg = render_flowchart(&format!(
            "---\nconfig:\n  themeVariables:\n    radius: {radius}\n---\n{source}"
        ));
        let document = roxmltree::Document::parse(&svg).unwrap();
        document
            .descendants()
            .filter(|node| node.attribute("data-edge") == Some("true"))
            .map(|node| node.attribute("d").unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(paths(5), paths(24));
}

#[cfg(feature = "layout-elk")]
#[test]
fn flowchart_elk_line_hops_follow_elk_config_and_preserve_routes() {
    let source = "flowchart TD\nA & B --> C & D\n";
    let edges = |config: &str| {
        let svg = render_flowchart(&format!("---\nconfig:\n{config}---\n{source}"));
        let document = roxmltree::Document::parse(&svg).unwrap();
        document
            .descendants()
            .filter(|node| node.attribute("data-edge") == Some("true"))
            .map(|node| {
                (
                    node.attribute("d").unwrap().to_owned(),
                    node.attribute("data-points").unwrap().to_owned(),
                )
            })
            .collect::<Vec<_>>()
    };
    let swimlane_disabled = edges("  swimlane:\n    lineHops: false\n");
    let elk_disabled = edges("  elk:\n    lineHops: false\n");
    let elk_gap = edges("  elk:\n    lineHops: gap\n");
    assert!(
        swimlane_disabled.iter().any(|(path, _)| path.contains('A')),
        "default ELK crossings have arcs"
    );
    assert!(elk_disabled.iter().all(|(path, _)| !path.contains('A')));
    assert!(
        elk_gap
            .iter()
            .any(|(path, _)| path.matches('M').count() > 1),
        "gap splits the painted path"
    );
    for ((swimlane_disabled, elk_disabled), elk_gap) in
        swimlane_disabled.iter().zip(&elk_disabled).zip(&elk_gap)
    {
        assert_eq!(
            swimlane_disabled.1, elk_disabled.1,
            "paint must preserve routed geometry"
        );
        assert_eq!(swimlane_disabled.1, elk_gap.1);
    }
}

#[cfg(all(feature = "layout-dagre", feature = "rough-svg"))]
#[test]
fn flowchart_start_stop_aliases_apply_effective_small_shadow() {
    for look in ["neo", "classic", "handDrawn"] {
        for (raw, enabled) in [
            ("true", true),
            ("false", false),
            ("'false'", true),
            ("1", true),
            ("0", false),
            ("''", false),
        ] {
            let svg = render_flowchart(&format!(
                "---\nconfig:\n  layout: dagre\n  look: {look}\n  theme: redux\n  themeVariables:\n    nodeShadow: {raw}\n---\nflowchart LR\nA@{{ shape: start }}\nB@{{ shape: sm-circ }}\nC@{{ shape: small-circle }}\nD@{{ shape: stop }}\nE@{{ shape: fr-circ }}\nF@{{ shape: framed-circle }}\n"
            ));
            let document = roxmltree::Document::parse(&svg).expect("valid SVG");
            let mut checked = 0;
            for node in document.descendants().filter(|node| {
                matches!(
                    node.attribute("class"),
                    Some("node default" | "rough-node default")
                )
            }) {
                let shape = node.children().find(|child| child.is_element()).unwrap();
                let shadow = shape.attribute("style").is_some_and(|style| {
                    style.contains("filter:url(#") && style.ends_with("-drop-shadow-small)")
                });
                assert_eq!(shadow, enabled && look != "handDrawn", "{look}, {enabled}");
                checked += 1;
            }
            assert_eq!(checked, 6);
        }
    }
}
