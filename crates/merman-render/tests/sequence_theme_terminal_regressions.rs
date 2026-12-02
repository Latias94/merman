#![cfg(feature = "diagram-sequence")]

use merman_core::{MermaidEngine, ParseOptions, presentation::SourcePresentationConfig};
use merman_render::LayoutOptions;
use merman_render::environment::RenderEnvironment;
use merman_render::family;
use merman_render::model::SequenceDiagramLayout;
use merman_render::svg::{SvgDebugOptions, SvgRenderOptions};
use merman_render::theme::NativeTheme;
use merman_theme_contract::v2::{BuiltinPreset, ThemeCompiler};
use serde_json::{Value, json};

const DIAGRAM_ID: &str = "sequence-terminals";

fn native_fixture() -> NativeTheme {
    let theme = ThemeCompiler::new()
        .compile_json(
            br##"{
        "schema_version": 2, "extends": "paper-cut",
        "typography": {"base_size_px": 23},
        "roles": {"surface.container": "#D9DBDD", "text.title": "#154567"},
        "form": {"radius": 11, "connector_width": 2.5, "marker_style": "open"}
    }"##,
            None,
        )
        .unwrap();
    NativeTheme::new(theme)
}

fn render(
    source: &str,
    config: Value,
    theme: Option<&NativeTheme>,
    environment: RenderEnvironment,
) -> String {
    render_with_layout(source, config, theme, environment).0
}

fn render_with_layout(
    source: &str,
    config: Value,
    theme: Option<&NativeTheme>,
    environment: RenderEnvironment,
) -> (String, SequenceDiagramLayout) {
    let engine =
        MermaidEngine::new().with_site_config(SourcePresentationConfig::from_value(config));
    let parsed = engine
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap()
        .into_presentation();
    let session = match theme {
        Some(theme) => environment.begin_session_with_native_theme(theme.clone()),
        None => environment.begin_session(),
    }
    .unwrap();
    let prepared = family::prepare(&parsed, &LayoutOptions::default(), session).unwrap();
    let projection = prepared.layout_json().unwrap();
    let layout = serde_json::from_value(projection["layout"]["SequenceDiagram"].clone()).unwrap();
    let svg = prepared
        .render_svg(
            &SvgRenderOptions {
                diagram_id: Some(DIAGRAM_ID.to_owned()),
                ..SvgRenderOptions::default()
            },
            &SvgDebugOptions::default(),
        )
        .unwrap()
        .svg()
        .to_owned();
    (svg, layout)
}

fn number(node: roxmltree::Node<'_, '_>, name: &str) -> f64 {
    node.attribute(name)
        .unwrap()
        .trim_end_matches("px")
        .parse()
        .unwrap()
}

fn has_class(node: roxmltree::Node<'_, '_>, class: &str) -> bool {
    node.attribute("class")
        .is_some_and(|value| value.split_whitespace().any(|value| value == class))
}

fn view_box(document: &roxmltree::Document<'_>) -> [f64; 4] {
    document
        .root_element()
        .attribute("viewBox")
        .unwrap()
        .split_whitespace()
        .map(|value| value.parse().unwrap())
        .collect::<Vec<_>>()
        .try_into()
        .unwrap()
}

fn translated_y(node: roxmltree::Node<'_, '_>) -> f64 {
    node.ancestors()
        .filter_map(|ancestor| ancestor.attribute("transform"))
        .map(|transform| {
            let components = transform
                .strip_prefix("translate(")
                .unwrap_or_else(|| panic!("unexpected transform {transform}"))
                .strip_suffix(')')
                .unwrap()
                .split([',', ' '])
                .filter(|value| !value.is_empty())
                .map(|value| value.parse::<f64>().unwrap())
                .collect::<Vec<_>>();
            components.get(1).copied().unwrap_or(0.0)
        })
        .sum()
}

#[test]
fn classic_untyped_glyphs_keep_legacy_top_and_footer_positions() {
    for (actor_type, height, top_center, footer_center) in [
        ("actor", 65.0, 67.5, 67.5),
        ("boundary", 64.0, 68.5, 68.0),
        ("control", 84.0, 66.5, 69.0),
        ("entity", 64.0, 68.5, 69.0),
        ("database", 70.0, 67.5, 70.0),
    ] {
        for mirror in [false, true] {
            let (svg, layout) = render_with_layout(
                &format!("sequenceDiagram\nparticipant A@{{\"type\":\"{actor_type}\"}} as A\n"),
                json!({"theme":"base","look":"classic","sequence":{"mirrorActors":mirror}}),
                None,
                RenderEnvironment::deterministic(),
            );
            let document = roxmltree::Document::parse(&svg).unwrap();
            let top = layout
                .nodes
                .iter()
                .find(|node| node.id == "actor-top-A")
                .unwrap();
            let footer = layout
                .nodes
                .iter()
                .find(|node| node.id == "actor-bottom-A")
                .unwrap();
            let footer_y = footer.y - footer.height / 2.0;
            assert_eq!(top.height, height, "{actor_type}");
            assert_eq!(
                footer.height,
                if mirror { height } else { 0.0 },
                "{actor_type}"
            );
            let labels = document
                .descendants()
                .filter(|node| node.has_tag_name("text") && has_class(*node, "actor"))
                .collect::<Vec<_>>();
            assert_eq!(labels.len(), if mirror { 2 } else { 1 });
            for label in labels {
                let center = number(label, "y") + translated_y(label);
                let expected = if center >= footer_y {
                    footer_y + footer_center
                } else {
                    top_center
                };
                assert_eq!(center, expected, "{actor_type}: {svg}");
            }
        }
    }
}

#[test]
fn popup_root_margins_follow_independent_sequence_configuration() {
    let links: serde_json::Map<String, Value> = (0..8)
        .map(|index| {
            (
                format!("Item {index}"),
                Value::String(format!("https://example.com/{index}")),
            )
        })
        .collect();
    for theme in [None, Some(native_fixture())] {
        let stroke_outset = theme
            .as_ref()
            .map_or(0.0, |theme| theme.resolved().form().stroke_width / 2.0);
        for (margin_y, box_margin) in [(10.0, 10.0), (20.0, 7.0), (5.0, 12.0)] {
            for mirror in [false, true] {
                for boxed in [false, true] {
                    let actors = if boxed {
                        "box Group\nparticipant A as Actor\nend\n"
                    } else {
                        "participant A as Actor\n"
                    };
                    let source = format!("sequenceDiagram\n{actors}links A: {}\n", json!(links));
                    let svg = render(
                        &source,
                        json!({"theme": "base", "look": "classic", "sequence": {
                            "mirrorActors": mirror, "forceMenus": true,
                            "diagramMarginY": margin_y, "boxMargin": box_margin,
                            "bottomMarginAdj": 3
                        }}),
                        theme.as_ref(),
                        RenderEnvironment::deterministic(),
                    );
                    let document = roxmltree::Document::parse(&svg).unwrap();
                    let panel = document
                        .descendants()
                        .find(|node| {
                            node.has_tag_name("rect") && has_class(*node, "actorPopupMenuPanel")
                        })
                        .unwrap();
                    let panel_bottom = number(panel, "y") + number(panel, "height");
                    let viewport = view_box(&document);
                    // The upstream popup height already includes its entire panel. Only mirrored
                    // actors subtract boxMargin. Native paint also extends beyond its geometry.
                    let expected_padding =
                        margin_y + if mirror { 3.0 - box_margin } else { 0.0 } + stroke_outset;
                    assert!(
                        (viewport[1] + viewport[3] - panel_bottom - expected_padding).abs() < 1e-6,
                        "margin={margin_y}, boxMargin={box_margin}, mirror={mirror}, boxed={boxed}: viewport={viewport:?}, panel_bottom={panel_bottom}, expected_padding={expected_padding}"
                    );
                }
            }
        }
    }
}

#[cfg(feature = "math")]
#[test]
fn primary_control_math_uses_the_frame_center_at_two_keyword_widths() {
    for keyword_width in [50, 100] {
        for keyword in ["loop", "alt", "critical"] {
            let source = format!("sequenceDiagram\n{keyword} $$x^2$$\nA->>B: Work\nend\n");
            let svg = render(
                &source,
                json!({"look":"classic","sequence":{"labelBoxWidth":keyword_width,"wrap":false}}),
                None,
                RenderEnvironment::deterministic().with_compiled_math_renderer(),
            );
            let document = roxmltree::Document::parse(&svg).unwrap();
            let control = document
                .descendants()
                .find(|node| node.attribute("data-et") == Some("control-structure"))
                .unwrap();
            let frame_top = control
                .children()
                .find(|node| has_class(*node, "loopLine"))
                .unwrap();
            let math = control
                .children()
                .find(|node| node.has_tag_name("foreignObject"))
                .unwrap();
            let center = (number(frame_top, "x1") + number(frame_top, "x2")) / 2.0;
            assert_eq!(
                number(math, "x"),
                (center - number(math, "width") / 2.0).round(),
                "{keyword}, labelBoxWidth={keyword_width}"
            );
            assert_eq!(number(math, "y"), number(frame_top, "y1").round());
        }
    }
}

#[test]
fn native_sequence_paints_control_frames_and_measures_actor_labels_with_the_theme_font() {
    let svg = render(
        "sequenceDiagram\ntitle Native sequence\nparticipant A as Reader\nparticipant B as Service\nloop Retry\nA->>+B: Request\nB-->>-A: Reply\nend\n",
        json!({}),
        Some(&native_fixture()),
        RenderEnvironment::deterministic(),
    );
    let document = roxmltree::Document::parse(&svg).unwrap();
    let frame = document
        .descendants()
        .find(|node| has_class(*node, "merman-sequence-frame-surface"))
        .unwrap();
    assert_eq!(frame.attribute("fill"), Some("#D9DBDD"));
    let marker = document
        .descendants()
        .find(|node| node.attribute("id") == Some("sequence-terminals-arrowhead"))
        .unwrap();
    assert_eq!(marker.attribute("overflow"), Some("visible"));
    let tip = marker.first_element_child().unwrap();
    assert_eq!(tip.attribute("fill"), Some("none"));
    assert_eq!(tip.attribute("stroke-linecap"), Some("round"));
    assert_eq!(tip.attribute("stroke-linejoin"), Some("round"));
    let actor = document
        .descendants()
        .find(|node| node.has_tag_name("rect") && has_class(*node, "actor-top"))
        .unwrap();
    assert_eq!(actor.attribute("rx"), Some("11"));
    let label = document
        .descendants()
        .find(|node| node.tag_name().name() == "tspan" && node.text() == Some("Reader"))
        .unwrap();
    assert!(
        label
            .parent()
            .unwrap()
            .attribute("style")
            .unwrap()
            .contains("font-size:23px")
    );
    let title = document
        .descendants()
        .find(|node| node.has_tag_name("text") && node.text() == Some("Native sequence"))
        .unwrap();
    assert_eq!(title.attribute("fill"), Some("#154567"));
}

#[test]
fn native_sequence_open_marker_meets_lifelines_and_activation_edges() {
    let theme = NativeTheme::new(
        ThemeCompiler::new()
            .compile_json(
                br##"{
                    "schema_version": 2, "extends": "paper",
                    "roles": {"stroke.connector": "#345678"},
                    "form": {"radius": 0, "stroke_width": 1, "connector_width": 3, "marker_style": "open"}
                }"##,
                None,
            )
            .unwrap(),
    );
    let (svg, layout) = render_with_layout(
        r#"sequenceDiagram
    participant A
    participant B
    A<<->>B: Both lifelines
    A->>+B: Open activation
    B<<-->>A: Reverse from activation
    deactivate B
    A->B: Headless
    B-->A: Dotted headless
"#,
        json!({"sequence": {"diagramMarginX": 0, "diagramMarginY": 0, "mirrorActors": false}}),
        Some(&theme),
        RenderEnvironment::deterministic(),
    );
    let document = roxmltree::Document::parse(&svg).unwrap();
    let style = document
        .descendants()
        .find(|node| node.has_tag_name("style"))
        .unwrap()
        .text()
        .unwrap();
    assert!(style.contains(".messageLine0{stroke-width:3px;"));
    assert!(!style.contains(r#"[id="sequence-terminals-arrowhead"] path"#));
    let marker = document
        .descendants()
        .find(|node| node.attribute("id") == Some("sequence-terminals-arrowhead"))
        .unwrap();
    assert_eq!(marker.attribute("orient"), Some("auto-start-reverse"));
    assert_eq!(marker.attribute("viewBox"), Some("0 0 10 10"));
    assert_eq!(marker.attribute("markerWidth"), Some("12"));
    assert_eq!(marker.attribute("markerHeight"), Some("12"));
    let glyph = marker.first_element_child().unwrap();
    assert_eq!(glyph.attribute("stroke"), Some("#345678"));
    let stroke = number(glyph, "stroke-width") * number(marker, "markerWidth") / 10.0;
    assert_eq!(stroke, 3.0);

    let center = |id| layout.nodes.iter().find(|node| node.id == id).unwrap().x;
    let a = center("actor-top-A");
    let b = center("actor-top-B");
    let activation = &layout.activations[0];
    let active_left = activation.x - 0.5;
    let radius = stroke / 2.0;
    let shafts = document
        .descendants()
        .filter(|node| node.has_tag_name("line") && node.attribute("data-et") == Some("message"))
        .collect::<Vec<_>>();
    assert_eq!(shafts.len(), 5);
    let marker_url = "url(#sequence-terminals-arrowhead)";
    for (shaft, direction, start_contact, end_contact) in [
        (shafts[0], 1.0, Some(a + 0.5), Some(b - 0.5)),
        (shafts[1], 1.0, None, Some(active_left)),
        (shafts[2], -1.0, Some(active_left), Some(a + 0.5)),
        (shafts[3], 1.0, None, None),
        (shafts[4], -1.0, None, None),
    ] {
        assert_eq!(
            shaft.attribute("marker-start"),
            start_contact.map(|_| marker_url)
        );
        assert_eq!(
            shaft.attribute("marker-end"),
            end_contact.map(|_| marker_url)
        );
        if let Some(contact) = start_contact {
            assert_eq!(number(shaft, "x1") - direction * radius, contact);
        }
        if let Some(contact) = end_contact {
            assert_eq!(number(shaft, "x2") + direction * radius, contact);
        }
    }
    assert_eq!(number(shafts[3], "x1"), a + 1.0);
    assert_eq!(number(shafts[3], "x2"), b - 1.0);
    assert!(has_class(shafts[4], "messageLine1"));
}

#[test]
fn native_sequence_title_wraps_above_and_centers_on_the_actor_span() {
    let title = "A long sequence title that keeps its full text clear of the diagram participants";
    let svg = render(
        &format!("sequenceDiagram\ntitle {title}\nparticipant A\nA->>A: Retry\n"),
        json!({}),
        Some(&native_fixture()),
        RenderEnvironment::deterministic(),
    );
    let doc = roxmltree::Document::parse(&svg).unwrap();
    let root = doc.root_element();
    let view_box: Vec<f64> = root
        .attribute("viewBox")
        .unwrap()
        .split_ascii_whitespace()
        .map(|s| s.parse().unwrap())
        .collect();
    let actor = doc
        .descendants()
        .find(|node| node.has_tag_name("rect") && has_class(*node, "actor-top"))
        .unwrap();
    let y = |node: roxmltree::Node<'_, '_>| node.attribute("y").unwrap().parse::<f64>().unwrap();
    let lines: Vec<_> = root
        .children()
        .filter(|node| node.has_tag_name("text") && node.attribute("fill") == Some("#154567"))
        .collect();
    assert!(lines.len() >= 2);
    assert!(
        lines
            .iter()
            .all(|line| line.attribute("text-anchor") == Some("middle"))
    );
    let middle = view_box[0] + view_box[2] / 2.0;
    for &line in &lines {
        let x: f64 = line.attribute("x").unwrap().parse().unwrap();
        assert!((x - middle).abs() <= 4.0, "{x} vs {middle}");
        assert!(view_box[1] < y(line) && y(line) < y(actor));
    }
    assert!(lines.windows(2).all(|p| y(p[0]) < y(p[1])));
    assert_eq!(
        lines
            .iter()
            .filter_map(|node| node.text())
            .collect::<Vec<_>>()
            .join(" "),
        title
    );
}

#[test]
fn native_sequence_reserves_long_signal_note_and_self_message_spans() {
    let prose = "Validate every journal and its verification summary before committing the replacement projection";
    let actors = "participant A\nparticipant Unused\nparticipant B\nparticipant C\n";
    let render_case = |body: String| {
        render_with_layout(
            &format!("sequenceDiagram\n{actors}{body}\n"),
            json!({"sequence": {"hideUnusedParticipants": true, "wrap": false}}),
            Some(&native_fixture()),
            RenderEnvironment::deterministic(),
        )
        .1
    };
    let actors_for = |layout: &SequenceDiagramLayout| {
        let actor = |id: &str| {
            let node = layout.nodes.iter().find(|node| node.id == id).unwrap();
            (node.x, node.width)
        };
        [
            actor("actor-top-A"),
            actor("actor-top-B"),
            actor("actor-top-C"),
        ]
    };
    let short = render_case("A->>B: Ping\nA->>C: Commit".to_owned());
    let [(short_a, _), _, (short_c, _)] = actors_for(&short);
    let long = render_case(format!("A->>B: Ping\nA->>C: {prose}"));
    let [(a, _), _, (c, _)] = actors_for(&long);
    let signal = long
        .edges
        .iter()
        .find(|edge| edge.id.starts_with("msg-") && edge.to == "C")
        .unwrap();
    let label = signal.label.as_ref().unwrap();
    assert!(c - a > short_c - short_a + 100.0);
    assert!(label.x - label.width / 2.0 > a && label.x + label.width / 2.0 < c);

    // Hiding Unused makes the signal endpoints adjacent after source margins were measured.
    let newly_adjacent = render_case(format!("B->>A: {prose}\nB->>C: Commit"));
    let [(a, _), (b, _), _] = actors_for(&newly_adjacent);
    let signal = newly_adjacent
        .edges
        .iter()
        .find(|edge| edge.id.starts_with("msg-") && edge.from == "B" && edge.to == "A")
        .unwrap();
    let label = signal.label.as_ref().unwrap();
    assert!(label.x - label.width / 2.0 > a && label.x + label.width / 2.0 < b);

    let note = render_case(format!(
        "A->>B: Ping\nB->>C: Commit\nNote over A,C: {prose}"
    ));
    let [(a, _), _, (c, _)] = actors_for(&note);
    let note_box = note
        .nodes
        .iter()
        .find(|node| node.id.starts_with("note-"))
        .unwrap();
    assert!(c - a > short_c - short_a + 100.0);
    assert!(note_box.x - note_box.width / 2.0 < a && note_box.x + note_box.width / 2.0 > c);

    let self_call = render_case(format!("A->>B: Start\nB->>B: {prose}\nB->>C: Stored"));
    let [(a, a_width), _, (c, c_width)] = actors_for(&self_call);
    let label = self_call
        .edges
        .iter()
        .find(|edge| edge.id.starts_with("msg-") && edge.from == "B" && edge.to == "B")
        .unwrap()
        .label
        .as_ref()
        .unwrap();
    assert!(label.x - label.width / 2.0 > a + a_width / 2.0);
    assert!(label.x + label.width / 2.0 < c - c_width / 2.0);
}

#[test]
fn studio_sequence_paints_nested_block_backgrounds_over_their_parents() {
    let theme = NativeTheme::new(
        ThemeCompiler::new()
            .compile_preset(BuiltinPreset::Studio, None)
            .unwrap(),
    );
    let svg = render(
        r#"sequenceDiagram
    loop Retry
        rect rgb(237, 18, 8)
            alt Accepted
                rect rgb(8, 150, 70)
                    A->>B: Request
                end
            else Rejected
                B-->>A: Fallback
            end
        end
    end
"#,
        json!({}),
        Some(&theme),
        RenderEnvironment::deterministic(),
    );
    let document = roxmltree::Document::parse(&svg).unwrap();
    let root = document.root_element();
    let frame_class = "merman-sequence-frame-surface";
    let [loop_surface, outer_rect, alt_surface, inner_rect]: [_; 4] = root
        .children()
        .filter(|node| has_class(*node, frame_class) || has_class(*node, "rect"))
        .collect::<Vec<_>>()
        .try_into()
        .expect("four block backgrounds");
    assert!(has_class(loop_surface, frame_class));
    assert_eq!(outer_rect.attribute("fill"), Some("rgb(237, 18, 8)"));
    assert!(has_class(alt_surface, frame_class));
    assert_eq!(inner_rect.attribute("fill"), Some("rgb(8, 150, 70)"));

    let first_message = root
        .children()
        .find(|node| has_class(*node, "messageText"))
        .unwrap();
    let first_message_line = root
        .children()
        .find(|node| has_class(*node, "messageLine0"))
        .unwrap();
    assert!(first_message.range().end <= first_message_line.range().start);
    let mut controls = root
        .children()
        .filter(|node| node.attribute("data-et") == Some("control-structure"));
    for (surface, keyword) in [(alt_surface, "alt"), (loop_surface, "loop")] {
        let control = controls.next().unwrap();
        let border = control
            .children()
            .find(|node| has_class(*node, "loopLine"))
            .unwrap();
        let label = control
            .children()
            .find(|node| has_class(*node, "labelText"))
            .unwrap();
        assert_eq!(label.text(), Some(keyword));
        assert_eq!(surface.attribute("y"), border.attribute("y1"));
        assert!(inner_rect.range().end <= control.range().start);
        assert!(border.range().end <= label.range().start);
        assert!(control.range().end <= first_message.range().start);
    }
}

#[test]
fn earlier_sequence_rect_keeps_priority_over_an_overlapping_sibling() {
    let source = "sequenceDiagram\nrect rgb(237, 18, 8)\nA->>B: First\nend\nrect rgb(8, 150, 70)\nA->>B: Second\nend\n";
    for theme in [None, Some(native_fixture())] {
        let svg = render(
            source,
            json!({"sequence":{"boxMargin":2}}),
            theme.as_ref(),
            RenderEnvironment::deterministic(),
        );
        let document = roxmltree::Document::parse(&svg).unwrap();
        let [second, first]: [_; 2] = document
            .root_element()
            .children()
            .filter(|node| has_class(*node, "rect"))
            .collect::<Vec<_>>()
            .try_into()
            .unwrap();
        assert_eq!(first.attribute("fill"), Some("rgb(237, 18, 8)"));
        assert_eq!(second.attribute("fill"), Some("rgb(8, 150, 70)"));
        assert!(number(first, "y") + number(first, "height") > number(second, "y"));
    }
}
