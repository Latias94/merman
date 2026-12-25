use merman_core::{MermaidEngine, ParseOptions};
use merman_render::LayoutOptions;
use merman_render::environment::RenderEnvironment;
use merman_render::family;
use merman_render::svg::{SvgDebugOptions, SvgRenderOptions};
use serde_json::{Value, json};

const SOURCE: &str = "requirementDiagram\ndirection LR\nrequirement safety {\nid: R1\ntext: Stop safely\nrisk: low\nverifymethod: test\n}\nelement brake {\ntype: hardware\n}\nbrake - satisfies -> safety\n";

fn render(source: &str, algorithm: &str) -> (Value, String) {
    render_with_config(
        source,
        json!({ "layout": algorithm, "htmlLabels": false }),
        &SvgRenderOptions::default(),
    )
}

fn render_with_config(
    source: &str,
    config: Value,
    svg_options: &SvgRenderOptions,
) -> (Value, String) {
    let engine = MermaidEngine::new()
        .with_site_config(merman_core::presentation::SourcePresentationConfig::from_value(config));
    let parsed = engine
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .expect("parse Requirement")
        .expect("detect Requirement")
        .into_presentation();
    let session = RenderEnvironment::deterministic()
        .begin_session()
        .expect("render session");
    let artifact = family::prepare(&parsed, &LayoutOptions::headless_svg_defaults(), session)
        .expect("prepare Requirement");
    let projection = artifact.layout_json().expect("layout projection");
    let svg = artifact
        .render_svg(svg_options, &SvgDebugOptions::default())
        .expect("render Requirement")
        .svg()
        .to_owned();
    (projection["layout"]["RequirementDiagram"].clone(), svg)
}

#[cfg(feature = "layout-dagre")]
#[test]
fn requirement_registered_layout_keeps_direction_nodes_and_relationship_labels() {
    let (dagre, _) = render(SOURCE, "dagre");
    let (selected, svg) = render(SOURCE, "elk");
    assert_eq!(selected["nodes"].as_array().expect("nodes").len(), 2);
    let nodes = selected["nodes"].as_array().expect("nodes");
    let source = nodes
        .iter()
        .find(|node| node["id"] == "brake")
        .expect("source");
    let target = nodes
        .iter()
        .find(|node| node["id"] == "safety")
        .expect("target");
    assert!(source["x"].as_f64().unwrap() < target["x"].as_f64().unwrap());
    assert_eq!(selected["edges"][0]["from"], "brake");
    assert_eq!(selected["edges"][0]["to"], "safety");
    assert!(selected["edges"][0]["label"]["width"].as_f64().unwrap() > 0.0);
    let document = roxmltree::Document::parse(&svg).expect("valid SVG");
    for text in ["Stop safely", "hardware", "satisfies"] {
        let visible = document
            .descendants()
            .filter(|node| node.is_text())
            .filter_map(|node| node.text())
            .collect::<String>();
        assert!(visible.contains(text), "missing {text}: {visible}");
    }
    #[cfg(feature = "layout-elk")]
    assert_ne!(selected, dagre, "ELK must execute its own provider");
    #[cfg(not(feature = "layout-elk"))]
    assert_eq!(
        selected, dagre,
        "an absent loader uses the declared lean fallback"
    );
}

#[cfg(feature = "layout-dagre")]
#[test]
fn requirement_shared_names_keep_two_boxes_and_resolve_bare_relationships() {
    const SHARED: &str = "requirementElement0-sink-0";
    const COLLISION_SOURCE: &str = r#"requirementDiagram
direction LR
element "requirementElement0-sink-0" {
    type: software
}
requirement "requirementElement0-sink-0" {
    id: "REQ-42"
    text: Must preserve every word of the full requirements card and keep its own geometry
    risk: high
    verifymethod: test
}
element requirementElement0 {
    type: Hardware sender
}
element sink {
    type: Hardware sink
}
requirementElement0 - traces -> sink
requirementElement0 - refines -> "requirementElement0-sink-0"
"requirementElement0-sink-0" - verifies -> sink
"#;

    for backend in [
        "dagre",
        #[cfg(feature = "layout-shoal")]
        "shoal",
        #[cfg(feature = "layout-elk")]
        "elk",
        #[cfg(feature = "layout-grid")]
        "grid",
        #[cfg(feature = "layout-layered")]
        "layered",
    ] {
        let (layout, svg) = render_with_config(
            COLLISION_SOURCE,
            json!({"layout": backend, "theme": "redux-color", "look": "classic", "htmlLabels": false}),
            &SvgRenderOptions {
                diagram_id: Some("shared-names".to_string()),
                ..Default::default()
            },
        );
        let nodes = layout["nodes"].as_array().unwrap();
        assert_eq!(nodes.len(), 4, "{backend}: {nodes:?}");
        let requirement = nodes.iter().find(|node| node["id"] == SHARED).unwrap();
        let element = nodes
            .iter()
            .find(|node| {
                ![SHARED, "requirementElement0", "sink"].contains(&node["id"].as_str().unwrap())
            })
            .unwrap();
        for dimension in ["width", "height"] {
            assert!(
                requirement[dimension].as_f64().unwrap() > element[dimension].as_f64().unwrap(),
                "{backend}: {requirement} and {element}",
            );
        }
        let links = layout["edges"].as_array().unwrap();
        assert_eq!(links.len(), 3, "{backend}: {links:?}");
        for (id, from, to) in [
            (SHARED, "requirementElement0", "sink"),
            (
                "requirementElement0-requirementElement0-sink-0-1",
                "requirementElement0",
                SHARED,
            ),
            ("requirementElement0-sink-0-sink-2", SHARED, "sink"),
        ] {
            let edge = links.iter().find(|edge| edge["id"] == id).unwrap();
            assert_eq!(edge["from"], from, "{backend}: {edge}");
            assert_eq!(edge["to"], to, "{backend}: {edge}");
        }

        let document = roxmltree::Document::parse(&svg).unwrap();
        let mut ids = std::collections::HashSet::new();
        for id in document
            .descendants()
            .filter_map(|node| node.attribute("id"))
        {
            assert!(ids.insert(id), "{backend}: duplicate document ID {id}");
        }
        for (color, text) in [
            ("color-0", "REQ-42"),
            ("color-1", "software"),
            ("color-2", "sender"),
        ] {
            let card = document
                .descendants()
                .find(|node| {
                    node.has_tag_name("g") && node.attribute("data-color-id") == Some(color)
                })
                .unwrap_or_else(|| panic!("{backend}: missing card {color}"));
            assert!(
                card.descendants()
                    .filter(|node| node.is_text())
                    .any(|row| { row.text().is_some_and(|value| value.contains(text)) }),
                "{backend}: {color} must belong to the card with {text}"
            );
        }
    }
}

#[cfg(feature = "layout-elk")]
#[test]
fn requirement_elk_spreads_ports_only_on_the_marked_side() {
    const NODES: &str = "requirementDiagram
direction LR
element Hub {
  type: device
}
element Leaf {
  type: device
}
";
    const RELATIONSHIPS: usize = 11;
    for (relationship, marker_at_start) in [("contains", true), ("satisfies", false)] {
        let line = format!("Hub - {relationship} -> Leaf\n");
        let source = format!("{NODES}{}", line.repeat(RELATIONSHIPS));
        let (layout, svg) = render_with_config(
            &source,
            json!({"layout": "elk", "look": "classic", "htmlLabels": false,
                "elk": {"orientFeedbackEdges": false}}),
            &SvgRenderOptions::default(),
        );
        let edges = layout["edges"].as_array().unwrap();
        assert_eq!(edges.len(), RELATIONSHIPS);
        let port_span = |start| {
            let mut positions = edges.iter().map(|edge| {
                let points = edge["points"].as_array().unwrap();
                let port = if start { points.first() } else { points.last() };
                port.unwrap()["y"].as_f64().unwrap()
            });
            let first = positions.next().unwrap();
            let (min, max) =
                positions.fold((first, first), |(min, max), y| (min.min(y), max.max(y)));
            max - min
        };
        let marked = port_span(marker_at_start);
        let open = port_span(!marker_at_start);
        assert!(
            marked > open + 1.0,
            "{relationship}: marked={marked}, open={open}"
        );

        let document = roxmltree::Document::parse(&svg).unwrap();
        let path = document
            .descendants()
            .find(|node| {
                node.has_tag_name("path") && node.attribute("data-id") == Some("Hub-Leaf-0")
            })
            .unwrap();
        assert_eq!(path.attribute("marker-start").is_some(), marker_at_start);
        assert_eq!(path.attribute("marker-end").is_some(), !marker_at_start);
    }
}

#[cfg(feature = "layout-elk")]
#[test]
fn requirement_elk_self_loop_keeps_one_semantic_edge() {
    let source = format!("{SOURCE}safety - refines -> safety\n");
    let (dagre, _) = render(&source, "dagre");
    let (elk, svg) = render(&source, "elk");
    assert_eq!(dagre["nodes"].as_array().unwrap().len(), 4);
    assert_eq!(elk["nodes"].as_array().unwrap().len(), 2);
    assert_eq!(elk["edges"].as_array().unwrap().len(), 2);
    let edge = &elk["edges"][1];
    assert_eq!(edge["id"], "safety-safety-1");
    assert_eq!(edge["from"], edge["to"]);
    assert!(edge["points"].as_array().unwrap().len() >= 3);
    let document = roxmltree::Document::parse(&svg).expect("valid SVG");
    let path = document
        .descendants()
        .find(|node| {
            node.attribute("data-id") == Some("safety-safety-1") && node.has_tag_name("path")
        })
        .expect("self-loop path");
    assert!(path.attribute("marker-end").is_some());
    assert!(
        path.attribute("d")
            .is_some_and(|path| path.starts_with('M'))
    );
}

#[cfg(feature = "layout-elk")]
#[test]
fn requirement_elk_packing_retains_raw_sections_and_paints_fallback() {
    for algorithm in ["elk.box", "elk.rectpacking"] {
        let (layout, svg) = render(SOURCE, algorithm);
        assert_eq!(layout["edges"][0]["points"], json!([]));
        let document = roxmltree::Document::parse(&svg).expect("valid SVG");
        let path = document
            .descendants()
            .find(|node| node.has_tag_name("path") && node.attribute("data-edge") == Some("true"))
            .expect("relationship path");
        let d = path.attribute("d").expect("path geometry");
        assert!(d.starts_with('M') && d.contains('L'), "{algorithm}: {d}");
        assert!(!svg.contains("NaN") && !svg.contains("undefined"));
        let label = document
            .descendants()
            .find(|node| node.attribute("class") == Some("edgeLabel") && node.has_tag_name("g"))
            .expect("relationship label");
        assert!(
            label
                .attribute("transform")
                .is_some_and(|value| value.starts_with("translate("))
        );
    }
}

#[cfg(feature = "layout-elk")]
#[test]
fn requirement_prototype_ids_keep_nodes_and_edges_in_default_and_dagre_layouts() {
    let fixture = include_str!(
        "../../../fixtures/requirement/upstream_requirement_direction_and_proto_ids_spec.mmd"
    );
    let requirement_proto = SOURCE.replace("safety", "__proto__");
    let element_proto = SOURCE.replace("brake", "__proto__");
    for config in [json!({}), json!({ "layout": "dagre" })] {
        for (source, node_ids, endpoints) in [
            (fixture, ["__proto__", "constructor"], None),
            (
                requirement_proto.as_str(),
                ["brake", "__proto__"],
                Some(("brake", "__proto__")),
            ),
            (
                element_proto.as_str(),
                ["__proto__", "safety"],
                Some(("__proto__", "safety")),
            ),
        ] {
            let (layout, svg) = render_with_config(
                source,
                config.clone(),
                &SvgRenderOptions {
                    diagram_id: Some("prototype-ids".to_string()),
                    ..SvgRenderOptions::default()
                },
            );
            let nodes = layout["nodes"].as_array().expect("nodes");
            assert_eq!(nodes.len(), 2, "{config}");
            let document = roxmltree::Document::parse(&svg).expect("valid SVG");
            let rendered_nodes: Vec<_> = document
                .descendants()
                .filter(|node| {
                    node.has_tag_name("g")
                        && node.attribute("class").is_some_and(|classes| {
                            classes.split_whitespace().any(|class| class == "node")
                        })
                })
                .collect();
            assert_eq!(rendered_nodes.len(), 2, "{config}");
            for id in node_ids {
                assert!(nodes.iter().any(|node| node["id"] == id), "{id}: {config}");
                let dom_id = format!("prototype-ids-{id}");
                assert!(
                    rendered_nodes
                        .iter()
                        .any(|node| node.attribute("id") == Some(dom_id.as_str())),
                    "{dom_id}: {config}"
                );
            }
            let edges = layout["edges"].as_array().expect("edges");
            let rendered_edges: Vec<_> = document
                .descendants()
                .filter(|node| {
                    node.has_tag_name("path") && node.attribute("data-edge") == Some("true")
                })
                .collect();
            assert_eq!(edges.len(), usize::from(endpoints.is_some()), "{config}");
            assert_eq!(rendered_edges.len(), edges.len(), "{config}");
            if let Some((from, to)) = endpoints {
                assert_eq!(edges[0]["from"], from);
                assert_eq!(edges[0]["to"], to);
                let edge_id = format!("{from}-{to}-0");
                assert_eq!(edges[0]["id"], edge_id);
                assert_eq!(
                    rendered_edges[0].attribute("data-id"),
                    Some(edge_id.as_str())
                );
                assert!(rendered_edges[0].attribute("marker-end").is_some());
                assert!(
                    rendered_edges[0]
                        .attribute("d")
                        .is_some_and(|path| path.starts_with('M'))
                );
            }
        }
    }
}

#[cfg(feature = "layout-elk")]
#[test]
fn requirement_label_mode_controls_nodes_edges_and_self_loop_anchors() {
    let source = format!("{SOURCE}safety - refines -> safety\n");
    for algorithm in ["elk", "dagre"] {
        for html_labels in [true, false] {
            let (_, svg) = render_with_config(
                &source,
                json!({"layout": algorithm, "htmlLabels": html_labels}),
                &SvgRenderOptions::default(),
            );
            let doc = roxmltree::Document::parse(&svg).unwrap();
            let foreign_objects = doc
                .descendants()
                .filter(|node| node.has_tag_name("foreignObject"))
                .count();
            if html_labels {
                assert!(foreign_objects > 0);
            } else {
                assert_eq!(foreign_objects, 0, "{algorithm}");
                assert!(doc.descendants().any(|node| node.has_tag_name("text")));
                let visible = doc
                    .descendants()
                    .filter(|node| node.is_text())
                    .filter_map(|node| node.text())
                    .collect::<String>();
                for expected in [
                    "<<Requirement>>",
                    "safety",
                    "Stop safely",
                    "hardware",
                    "satisfies",
                    "refines",
                ] {
                    assert!(
                        visible.contains(expected),
                        "{algorithm}: missing {expected}: {visible}"
                    );
                }
            }
        }
    }
}

#[cfg(feature = "layout-elk")]
#[test]
fn requirement_elk_body_aligns_left_and_keeps_headings_centered() {
    let source = "requirementDiagram\nrequirement R {\ntext: \"short<br/>a much longer body line\"\n}\nelement E {\ntype: \"small<br/>a longer type\"\n}\n";
    for algorithm in ["elk", "dagre"] {
        let (_, svg) = render_with_config(
            source,
            json!({"layout": algorithm, "htmlLabels": true}),
            &SvgRenderOptions::default(),
        );
        let doc = roxmltree::Document::parse(&svg).unwrap();
        let mut bodies = 0;
        let mut headings = 0;
        for div in doc.descendants().filter(|node| node.has_tag_name("div")) {
            let visible = div
                .descendants()
                .filter(|node| node.is_text())
                .filter_map(|node| node.text())
                .collect::<String>();
            let body = visible.starts_with("Text:") || visible.starts_with("Type:");
            let alignment = if body && algorithm == "elk" {
                "text-align: left"
            } else {
                "text-align: center"
            };
            assert!(
                div.attribute("style").unwrap_or("").contains(alignment),
                "{visible}: {svg}"
            );
            if body {
                bodies += 1;
            } else {
                headings += 1;
            }
        }
        assert_eq!(bodies, 2);
        assert_eq!(headings, 4);
    }
}

#[cfg(feature = "layout-elk")]
#[test]
fn requirement_elk_cyclic_entry_respects_relationship_order() {
    let source = "requirementDiagram\nelement B {\ntype: part\n}\nelement A {\ntype: part\n}\nelement C {\ntype: part\n}\nA - refines -> B\nB - refines -> C\nC - refines -> A\n";
    let (layout, _) = render_with_config(
        source,
        json!({"layout":"elk", "elk":{"keepEntryNodeOnTop":true,"cycleBreakingStrategy":"GREEDY_MODEL_ORDER"}}),
        &SvgRenderOptions::default(),
    );
    let nodes = layout["nodes"].as_array().unwrap();
    let y = |id| {
        nodes.iter().find(|node| node["id"] == id).unwrap()["y"]
            .as_f64()
            .unwrap()
    };
    assert!(y("A") < y("B") && y("A") < y("C"), "{layout}");
}

#[cfg(feature = "layout-elk")]
#[test]
fn requirement_elk_line_hops_change_only_crossing_paths() {
    for relationship in ["contains", "satisfies"] {
        let mut source = String::from("requirementDiagram\n");
        for id in ["A", "B", "C", "X", "Y", "Z"] {
            source.push_str(&format!("element {id} {{\ntype: part\n}}\n"));
        }
        for from in ["A", "B", "C"] {
            for to in ["X", "Y", "Z"] {
                source.push_str(&format!("{from} - {relationship} -> {to}\n"));
            }
        }
        let paths = |value: Value| {
            let (_, svg) = render_with_config(
                &source,
                json!({"layout":"elk", "look":"neo", "elk":{"lineHops":value}}),
                &SvgRenderOptions::default(),
            );
            let doc = roxmltree::Document::parse(&svg).unwrap();
            doc.descendants()
                .filter(|node| node.attribute("data-edge") == Some("true"))
                .map(|node| {
                    (
                        node.attribute("data-id").unwrap().to_owned(),
                        (
                            node.attribute("d").unwrap().to_owned(),
                            node.attribute("data-points").unwrap().to_owned(),
                            node.attribute("marker-start").map(str::to_owned),
                            node.attribute("marker-end").map(str::to_owned),
                            node.attribute("style").unwrap().to_owned(),
                        ),
                    )
                })
                .collect::<std::collections::BTreeMap<_, _>>()
        };
        let disabled = paths(json!(false));
        for enabled in [json!(true), json!("gap")] {
            let enabled = paths(enabled);
            let changed = disabled
                .iter()
                .filter(|(id, values)| enabled[*id].0 != values.0)
                .count();
            assert!(
                changed > 0 && changed < disabled.len(),
                "expected only crossed edges to change: {relationship}"
            );
            for (id, (path, points, start, end, style)) in &disabled {
                let actual = &enabled[id];
                assert_eq!(&actual.1, points);
                assert_eq!(&actual.2, start);
                assert_eq!(&actual.3, end);
                if actual.0 == *path {
                    assert_eq!(&actual.4, style);
                    continue;
                }
                let masks: Vec<_> = actual
                    .4
                    .split(';')
                    .filter_map(|declaration| {
                        declaration
                            .trim()
                            .strip_prefix("stroke-dasharray:")
                            .map(str::trim)
                    })
                    .collect();
                assert_eq!(masks.len(), if relationship == "contains" { 1 } else { 3 });
                assert!(
                    masks.iter().all(|mask| *mask == masks[0]),
                    "{id}: {}",
                    actual.4
                );
                let values: Vec<f64> = masks[0]
                    .split_whitespace()
                    .map(|value| value.parse().unwrap())
                    .collect();
                assert_eq!(values.len(), 4, "{id}: {}", actual.4);
                assert_eq!(values[0], 0.0);
                assert_eq!(values[1], 0.0);
                assert!(values[2] > 0.0);
                // afterPaint preserves the fourth number of the original style, even
                // for a repeated dashed pattern, and replaces every dash declaration.
                assert_eq!(
                    values[3],
                    if relationship == "contains" { 0.0 } else { 2.0 }
                );
            }
        }
    }
}

#[cfg(feature = "layout-elk")]
#[test]
fn requirement_svg_labels_preserve_wrapped_markdown_and_bold_names() {
    let source = "requirementDiagram\nrequirement Safety {\ntext: \"**strong** and *emphasis*<br/>second row &amp; value\"\n}\n";
    let (_, svg) = render_with_config(
        source,
        json!({"htmlLabels":false, "layout":"elk"}),
        &SvgRenderOptions::default(),
    );
    let doc = roxmltree::Document::parse(&svg).unwrap();
    assert!(
        !doc.descendants()
            .any(|node| node.has_tag_name("foreignObject"))
    );
    for (word, attribute, value) in [
        ("Safety", "font-weight", "bold"),
        ("strong", "font-weight", "bold"),
        ("emphasis", "font-style", "italic"),
    ] {
        assert!(
            doc.descendants().any(|node| node.has_tag_name("tspan")
                && node.text().is_some_and(|text| text.trim() == word)
                && nearest_svg_text_property(node, attribute) == Some(value)),
            "missing {attribute}={value} for {word}: {svg}"
        );
    }
    let text = doc
        .descendants()
        .filter(|node| node.is_text())
        .filter_map(|node| node.text())
        .collect::<String>();
    assert!(text.contains("second row & value"), "{text}");
    assert!(!text.contains("<br") && !text.contains("**"), "{text}");
}

fn nearest_svg_text_property<'a>(node: roxmltree::Node<'a, 'a>, property: &str) -> Option<&'a str> {
    node.ancestors().find_map(|ancestor| {
        ancestor
            .attribute("style")
            .and_then(|style| {
                style
                    .split(';')
                    .rev()
                    .filter_map(|declaration| declaration.split_once(':'))
                    .find_map(|(name, value)| (name.trim() == property).then_some(value.trim()))
            })
            .or_else(|| ancestor.attribute(property))
    })
}

#[test]
fn requirement_markdown_oracle_observes_the_nearest_final_declaration() {
    let document = roxmltree::Document::parse(r#"<svg><g style="font-weight:bold;font-style:italic"><text><tspan font-weight="bold" style="font-weight:bold;font-weight:normal;font-style:normal">strong</tspan></text></g></svg>"#).unwrap();
    let tspan = document
        .descendants()
        .find(|node| node.has_tag_name("tspan"))
        .unwrap();
    assert_eq!(
        nearest_svg_text_property(tspan, "font-weight"),
        Some("normal")
    );
    assert_eq!(
        nearest_svg_text_property(tspan, "font-style"),
        Some("normal")
    );
}

#[allow(unused_imports)]
use crate::common;
