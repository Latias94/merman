#![cfg(all(feature = "diagram-flowchart", feature = "layout-shoal"))]

use kurbo::{BezPath, Point, Shape};
use merman_core::{MermaidEngine, ParseOptions};
use merman_render::environment::RenderEnvironment;
use merman_render::svg::SvgPipeline;
use merman_render::theme::{Color, NativeTheme};
use merman_render::{LayoutOptions, family};
use merman_theme_contract::v2::ThemeCompiler;
use roxmltree::{Document, Node};

fn render(source: &str, canvas: Color, resvg: bool) -> String {
    render_with_theme(source, canvas, resvg, None)
}

fn render_with_theme(
    source: &str,
    canvas: Color,
    resvg: bool,
    theme: Option<NativeTheme>,
) -> String {
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap()
        .into_presentation();
    let environment = RenderEnvironment::deterministic();
    let session = match theme {
        Some(theme) => environment.begin_session_with_native_theme(theme),
        None => environment.begin_session(),
    }
    .unwrap()
    .with_canvas_background(canvas);
    let rendered = family::prepare(&parsed, &LayoutOptions::headless_svg_defaults(), session)
        .unwrap()
        .render_svg(&Default::default(), &Default::default())
        .unwrap();
    if resvg {
        rendered
            .finalize_resvg(&SvgPipeline::resvg_safe())
            .unwrap()
            .svg()
            .as_str()
            .to_owned()
    } else {
        rendered.svg().to_owned()
    }
}

fn text_content(node: Node<'_, '_>) -> String {
    node.descendants()
        .filter(|node| node.is_text())
        .filter_map(|node| node.text())
        .collect()
}

#[test]
fn cutout_marker_carriers_keep_authored_edge_visibility() {
    let preset = ThemeCompiler::new()
        .compile_preset(merman_theme_contract::v2::BuiltinPreset::Studio, None)
        .unwrap();
    for effect in [
        "opacity:0",
        "filter:opacity(0)",
        "transform:translateX(4px)",
    ] {
        let source = format!(
            "---\nconfig: {{ layout: shoal, htmlLabels: false, flowchart: {{rankSpacing: 24}} }}\n---\nflowchart TD\n\
             A <-->|cap| B\nlinkStyle 0 stroke:red,stroke-width:20px,{effect}\n"
        );
        let svg = render_with_theme(
            &source,
            Color::TRANSPARENT,
            false,
            Some(NativeTheme::new(preset.clone())),
        );
        let document = Document::parse(&svg).unwrap();
        let shaft = document
            .descendants()
            .find(|node| node.attribute("data-edge") == Some("true"))
            .unwrap();
        let carrier = document
            .descendants()
            .find(|node| {
                node.attribute("data-merman-marker-for").is_some()
                    && node.attribute("data-merman-marker-for") == shaft.attribute("id")
            })
            .unwrap_or_else(|| panic!("{effect}: {svg}"));
        assert!(carrier.attribute("marker-start").is_some());
        assert!(carrier.attribute("marker-end").is_some());
        assert_eq!(
            carrier.attribute("style").unwrap().strip_suffix(';'),
            Some(effect)
        );
        assert!(shaft.attribute("style").unwrap().contains(effect));
        assert!(shaft.attribute("clip-path").is_some());
        assert!(carrier.attribute("clip-path").is_none());
        assert_eq!(carrier.attribute("d"), shaft.attribute("d"));
    }
}

#[test]
fn shoal_non_html_labels_decode_once_and_source_css_stays_css() {
    let source = r##"---
config:
  layout: shoal
  htmlLabels: false
  flowchart:
    wrappingWidth: 640
---
flowchart LR
  subgraph G["Title #quot;abc#quot; #333; &lt;group&gt;"]
    A["Text #quot;abc#quot; #333; &lt;tag&gt; &amp;lt;keep&amp;gt;"] e@-->|"url(#evil) #quot;edge#quot; #333;"| B["&lt;/text&gt;&lt;script&gt;literal&lt;/script&gt;"]
  end
  style G fill:#333,stroke:#345,color:#fff,font-family:"a;b"
  style B fill:#FEF2F2,stroke:#DC2626,color:#991B1B
  linkStyle 0 stroke:#0EA5E9,stroke-width:2px,font-family:"a;b"
"##;
    let svg = render(source, Color::rgb(255, 255, 255), false);
    let doc = Document::parse(&svg).unwrap();
    let labels = doc
        .descendants()
        .filter(|node| node.has_tag_name("text"))
        .map(text_content)
        .collect::<Vec<_>>();
    for expected in [
        "Title \"abc\" ō <group>",
        "Text \"abc\" ō <tag> &lt;keep&gt;",
        "url(#evil) \"edge\" ō",
        "</text><script>literal</script>",
    ] {
        assert!(
            labels.iter().any(|label| label == expected),
            "{expected:?} missing from {labels:?}"
        );
    }
    assert!(!doc.descendants().any(|node| node.has_tag_name("script")));
    let literal_text = doc
        .descendants()
        .find(|node| {
            node.has_tag_name("text") && text_content(*node) == "</text><script>literal</script>"
        })
        .unwrap();
    assert!(
        literal_text
            .attribute("style")
            .is_some_and(|style| style.contains("fill:#991B1B !important"))
    );
    assert!(!doc.descendants().any(|node| {
        node.is_element()
            && node
                .attributes()
                .any(|attribute| attribute.value().contains("url(#evil)"))
    }));
    let cluster_style = doc
        .descendants()
        .find(|node| {
            node.has_tag_name("rect")
                && node
                    .parent()
                    .is_some_and(|parent| parent.attribute("data-id") == Some("G"))
        })
        .unwrap()
        .attribute("style")
        .unwrap();
    assert!(
        cluster_style.contains("fill:#333 !important;stroke:#345 !important"),
        "{cluster_style}"
    );
    let edge_style = doc
        .descendants()
        .find(|node| node.attribute("data-edge") == Some("true"))
        .unwrap()
        .attribute("style")
        .unwrap();
    assert_eq!(
        edge_style.matches("stroke:#0EA5E9").count(),
        1,
        "{edge_style}"
    );
    assert!(edge_style.contains("font-family:\"a;b\""), "{edge_style}");
    assert!(!edge_style.contains(";;;"), "{edge_style}");
    for caption in ["Title \"abc\" ō <group>", "url(#evil) \"edge\" ō"] {
        let style = doc
            .descendants()
            .find(|node| node.has_tag_name("text") && text_content(*node) == caption)
            .and_then(|text| text.attribute("style"))
            .unwrap();
        assert!(style.contains("font-family:\"a;b\","), "{style}");
        assert!(style.contains("sans-serif !important"), "{style}");
    }
}

#[test]
fn shoal_svg_preserves_bare_angle_text_and_only_authored_breaks_make_rows() {
    let source = r##"---
config:
  layout: shoal
  htmlLabels: false
  flowchart:
    wrappingWidth: 640
---
flowchart LR
  subgraph G["Container <group>"]
    A["A & B <tag> #quot;quoted#quot; #333;<BR />Second &lt;br&gt; &amp;lt;"] e@-->|"<edge>"| B["</text><script>literal</script>"]
  end
"##;
    for resvg in [false, true] {
        let svg = render(source, Color::TRANSPARENT, resvg);
        let doc = Document::parse(&svg).unwrap();
        let text = doc
            .descendants()
            .filter(|node| node.has_tag_name("text"))
            .collect::<Vec<_>>();
        for expected in [
            "Container <group>",
            "<edge>",
            "</text><script>literal</script>",
        ] {
            assert!(
                text.iter().any(|node| text_content(*node) == expected),
                "missing {expected}"
            );
        }
        let multiline = text
            .iter()
            .find(|node| text_content(**node).starts_with("A & B"))
            .unwrap();
        assert_eq!(
            multiline
                .children()
                .filter(|node| node.has_tag_name("tspan"))
                .map(text_content)
                .collect::<Vec<_>>(),
            ["A & B <tag> \"quoted\" ō", "Second <br> &lt;"]
        );
        assert!(!doc.descendants().any(|node| {
            ["tag", "edge", "script"]
                .iter()
                .any(|name| node.has_tag_name(*name))
        }));
        assert!(
            svg.contains("-label-cutout"),
            "the recovered edge label is measured"
        );
    }
}

#[test]
fn shoal_text_projection_respects_the_backend_and_effective_label_mode() {
    for (backend, config, node_literal, edge_literal) in [
        ("shoal", "htmlLabels: false", true, true),
        ("shoal", "htmlLabels: true", false, false),
        ("shoal", "flowchart:\n    htmlLabels: false", false, true),
        #[cfg(feature = "layout-dagre")]
        ("dagre", "htmlLabels: false", false, false),
        #[cfg(feature = "layout-elk")]
        ("elk", "htmlLabels: false", false, false),
    ] {
        let source = format!(
            "---\nconfig:\n  layout: {backend}\n  {config}\n---\n\
             flowchart LR\nsubgraph G[\"Group <title-token>\"]\n\
             A[\"Node <node-token>\"] -->|\"Edge <edge-token>\"| B\nend\n"
        );
        let svg = render(&source, Color::TRANSPARENT, false);
        let doc = Document::parse(&svg).unwrap();
        let text = text_content(doc.root_element());
        for (token, expected) in [
            ("<node-token>", node_literal),
            ("<edge-token>", edge_literal),
            ("<title-token>", edge_literal),
        ] {
            assert_eq!(
                text.contains(token),
                expected,
                "{backend}: {config}: {token}"
            );
        }
    }
}

#[test]
fn shoal_transparent_edge_labels_cut_their_shaft_in_svg_and_resvg() {
    for html_labels in [false, true] {
        let source = format!(
            "---\nconfig:\n  layout: shoal\n  htmlLabels: {html_labels}\n---\n\
             flowchart LR\nA e@-->|Caption| B\n"
        );
        for resvg in [false, true] {
            let svg = render(&source, Color::TRANSPARENT, resvg);
            assert_label_cutout(&svg);
        }
        assert!(!render(&source, Color::rgb(255, 255, 255), false).contains("-label-cutout"));
    }
}

#[test]
fn shoal_auto_labels_keep_light_text_legible_on_an_exterior_transparent_canvas() {
    use merman_render::theme::Appearance;
    use merman_render_core::mermaid_style::visit_parsed_style_declarations;
    use merman_theme_contract::v2::BuiltinPreset;

    let theme = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, Some(Appearance::Dark))
        .unwrap();
    for html_labels in [false, true] {
        let source = format!(
            "---\nconfig:\n  layout: shoal\n  htmlLabels: {html_labels}\n---\n\
             flowchart LR\nA outside@-->|Outside| B\n\
             subgraph Transparent\nC inside@-->|Inside| D\nend\nstyle Transparent fill:none\n"
        );
        let svg = render_with_theme(
            &source,
            Color::TRANSPARENT,
            false,
            Some(NativeTheme::new(theme.clone())),
        );
        let doc = Document::parse(&svg).unwrap();
        let id = doc.root_element().attribute("id").unwrap();
        let css = doc
            .descendants()
            .find(|node| node.has_tag_name("style"))
            .and_then(|node| node.text())
            .unwrap();
        let selector = format!("#{id} .label text,#{id} span{{");
        let (_, ink_rule) = css.split_once(&selector).unwrap();
        let (ink_rule, _) = ink_rule.split_once('}').unwrap();
        let property = if html_labels { "color" } else { "fill" };
        let read_ink = |css: &str| {
            let mut ink = None;
            visit_parsed_style_declarations(css, |declaration| {
                if declaration.property() == property {
                    ink = Some(Color::parse(declaration.value()).unwrap());
                }
            });
            ink
        };
        let inherited_ink = read_ink(ink_rule).unwrap();
        let plates: Vec<_> = doc
            .descendants()
            .filter(|node| node.attribute("class") == Some("merman-edge-label-background"))
            .collect();
        assert_eq!(plates.len(), 2);
        for (plate, caption) in plates.into_iter().zip(["Outside", "Inside"]) {
            let label = plate.next_sibling_element().unwrap();
            assert_eq!(text_content(label), caption);
            let text = label
                .descendants()
                .find(|node| {
                    node.has_tag_name(if html_labels { "p" } else { "tspan" })
                        && node.text() == Some(caption)
                })
                .unwrap();
            let ink = text
                .ancestors()
                .take_while(|node| *node != label)
                .find_map(|node| node.attribute("style").and_then(read_ink))
                .unwrap_or(inherited_ink);
            let fill = Color::parse(plate.attribute("fill").unwrap()).unwrap();
            assert_eq!(fill, theme.roles().canvas.first_color());
            let opacity = plate.attribute("fill-opacity").unwrap().parse().unwrap();
            assert_eq!(opacity, 0.88);
            assert!(plate.attribute("rx").unwrap().parse::<f64>().unwrap() <= 10.0);
            let light_host = Color::rgb(255, 255, 255);
            assert!(ink.contrast(fill.composite(light_host, opacity)) >= 4.5);
        }
    }
}

#[test]
fn shoal_light_auto_labels_keep_the_transparent_canvas_and_authored_colors() {
    use merman_render::theme::Appearance;
    use merman_theme_contract::v2::BuiltinPreset;

    let theme = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, Some(Appearance::Light))
        .unwrap();
    for html_labels in [false, true] {
        let source = format!(
            "---\nconfig:\n  layout: shoal\n  htmlLabels: {html_labels}\n---\n\
             flowchart LR\nA e@-->|Caption| B\nlinkStyle 0 stroke:#2563EB,color:#3730A3\n"
        );
        let svg = render_with_theme(
            &source,
            Color::TRANSPARENT,
            false,
            Some(NativeTheme::new(theme.clone())),
        );
        assert_label_cutout(&svg);
        let doc = Document::parse(&svg).unwrap();
        let plate = doc
            .descendants()
            .find(|node| node.attribute("class") == Some("merman-edge-label-background"))
            .unwrap();
        assert_eq!(plate.attribute("fill-opacity"), Some("0.88"));
        let fill = Color::parse(plate.attribute("fill").unwrap()).unwrap();
        assert_eq!(fill, theme.roles().canvas.first_color());
        let authored_ink = Color::parse("#3730A3").unwrap();
        assert!(authored_ink.contrast(fill.composite(Color::rgb(0, 0, 0), 0.88)) >= 4.5);
        let edge = doc
            .descendants()
            .find(|node| node.attribute("data-edge") == Some("true"))
            .unwrap();
        assert!(edge.attribute("style").unwrap().contains("stroke:#2563EB"));
        let marker_id = edge
            .attribute("marker-end")
            .unwrap()
            .trim_start_matches("url(#")
            .trim_end_matches(')');
        let marker = doc
            .descendants()
            .find(|node| node.attribute("id") == Some(marker_id))
            .unwrap();
        assert_eq!(
            marker.first_element_child().unwrap().attribute("stroke"),
            Some("#2563EB")
        );
        let label = doc
            .descendants()
            .find(|node| {
                node.has_tag_name(if html_labels { "span" } else { "text" })
                    && text_content(*node) == "Caption"
            })
            .unwrap();
        let property = if html_labels { "color" } else { "fill" };
        assert!(
            label
                .attribute("style")
                .unwrap()
                .contains(&format!("{property}:#3730A3"))
        );
    }
}

#[test]
fn shoal_native_flow_caption_css_leaves_opaque_backing_to_the_svg_plate() {
    for html in [false, true] {
        let opaque = Color::rgb(223, 231, 240);
        for (mode, canvas, expected) in [
            ("auto", opaque, Some("#DFE7F0")),
            ("canvas", opaque, Some("#DFE7F0")),
            ("pill", Color::TRANSPARENT, Some("#6C347B")),
            ("transparent", opaque, None),
        ] {
            let theme = serde_json::json!({
                "schema_version": 2,
                "extends": "studio",
                "roles": {"surface.node": "#6C347B"},
                "form": {"edge_label_bg": mode},
            });
            let theme = ThemeCompiler::new()
                .compile_json(theme.to_string().as_bytes(), None)
                .unwrap();
            let source = format!(
                "---\nconfig:\n  layout: shoal\n  htmlLabels: {html}\n---\nflowchart LR\nA -->|Caption| B\n"
            );
            let svg = render_with_theme(&source, canvas, false, Some(NativeTheme::new(theme)));
            let doc = Document::parse(&svg).unwrap();
            let css = doc
                .descendants()
                .find(|node| node.has_tag_name("style"))
                .unwrap()
                .text()
                .unwrap();
            assert!(css.contains(".labelBkg{background-color:#00000000;}"));
            assert!(css.contains(".edgeLabel p{background-color:#00000000;}"));
            let plate = doc
                .descendants()
                .find(|node| node.attribute("class") == Some("merman-edge-label-background"));
            assert_eq!(plate.and_then(|plate| plate.attribute("fill")), expected);
            assert!(
                plate
                    .and_then(|plate| plate.attribute("fill-opacity"))
                    .is_none()
            );
            assert_eq!(svg.contains("-label-cutout"), expected.is_none());
        }
    }
}

#[test]
fn shoal_projected_flow_captions_share_the_transparent_canvas_paint() {
    let theme = ThemeCompiler::new()
        .compile_json(br#"{"schema_version":2,"extends":"studio"}"#, None)
        .unwrap();
    for (kind, body) in [
        ("flowchart", "A -->|Caption| B"),
        #[cfg(feature = "diagram-agentflow")]
        ("agentflow-beta", "A -->|Caption| B"),
        #[cfg(feature = "diagram-swimlane")]
        ("swimlane-beta", "subgraph Lane\nA -->|Caption| B\nend"),
    ] {
        for html in [false, true] {
            let source = format!(
                "---\nconfig:\n  layout: shoal\n  htmlLabels: {html}\n---\n{kind} LR\n{body}\n"
            );
            let svg = render_with_theme(
                &source,
                Color::TRANSPARENT,
                false,
                Some(NativeTheme::new(theme.clone())),
            );
            let doc = Document::parse(&svg).unwrap();
            let plate = doc
                .descendants()
                .find(|node| node.attribute("class") == Some("merman-edge-label-background"))
                .unwrap_or_else(|| panic!("missing {kind} caption backing"));
            assert_eq!(plate.attribute("fill-opacity"), Some("0.88"));
            assert_eq!(
                text_content(plate.next_sibling_element().unwrap()),
                "Caption"
            );
            assert_label_cutout(&svg);
        }
    }
}

#[test]
fn shoal_explicitly_transparent_edge_labels_get_a_cutout_on_an_opaque_canvas() {
    let theme = ThemeCompiler::new()
        .compile_json(
            br#"{"schema_version":2,"extends":"studio",
                 "form":{"edge_label_bg":"transparent","elevation":"flat"}}"#,
            None,
        )
        .unwrap();
    let canvas = Color::rgb(255, 255, 255);
    for keyword in [
        "flowchart",
        #[cfg(feature = "diagram-swimlane")]
        "swimlane-beta",
    ] {
        for html_labels in [false, true] {
            let source = format!(
                "---\nconfig:\n  layout: shoal\n  htmlLabels: {html_labels}\n---\n\
                 {keyword} LR\nA e@-->|Caption| B\n"
            );
            for resvg in [false, true] {
                let svg = render_with_theme(
                    &source,
                    canvas,
                    resvg,
                    Some(NativeTheme::new(theme.clone())),
                );
                assert!(!svg.contains("merman-edge-label-background"));
                assert_label_cutout(&svg);
            }
            #[cfg(feature = "layout-dagre")]
            {
                let dagre = render_with_theme(
                    &source.replace("layout: shoal", "layout: dagre"),
                    canvas,
                    false,
                    Some(NativeTheme::new(theme.clone())),
                );
                assert!(!dagre.contains("-label-cutout"));
            }
        }
    }
}

#[test]
fn shoal_flowchart_a_fully_transparent_pill_still_cuts_the_shaft() {
    let theme = ThemeCompiler::new()
        .compile_json(
            br##"{"schema_version":2,"extends":"studio",
                  "roles":{"surface.node":"#00000000","stroke.border":"#00000000"},
                  "form":{"edge_label_bg":"pill","elevation":"flat"}}"##,
            None,
        )
        .unwrap();
    let source = "---\nconfig: {layout: shoal, htmlLabels: false}\n---\n\
                  flowchart LR\nA e@-->|Caption| B\n";
    for resvg in [false, true] {
        let svg = render_with_theme(
            source,
            Color::rgb(255, 255, 255),
            resvg,
            Some(NativeTheme::new(theme.clone())),
        );
        assert!(!svg.contains("merman-edge-label-background"), "{svg}");
        assert_label_cutout(&svg);
    }
}

#[test]
fn shoal_flowchart_keeps_the_backplate_when_only_the_pill_border_is_visible() {
    let theme = ThemeCompiler::new()
        .compile_json(
            br##"{"schema_version":2,"extends":"studio",
                  "roles":{"surface.node":"#00000000","stroke.border":"#0f172a"},
                  "form":{"edge_label_bg":"pill","elevation":"flat"}}"##,
            None,
        )
        .unwrap();
    let source = "---\nconfig: {layout: shoal, htmlLabels: false}\n---\n\
                  flowchart LR\nA e@-->|Caption| B\n";
    let svg = render_with_theme(
        source,
        Color::rgb(255, 255, 255),
        false,
        Some(NativeTheme::new(theme)),
    );
    let doc = Document::parse(&svg).unwrap();
    let plate = doc
        .descendants()
        .find(|node| node.attribute("class") == Some("merman-edge-label-background"))
        .unwrap();
    assert!(plate.attribute("stroke").is_some());
    let edge = doc
        .descendants()
        .find(|node| node.attribute("data-edge") == Some("true"))
        .unwrap();
    assert!(edge.attribute("clip-path").is_none());
}

fn assert_label_cutout(svg: &str) {
    let doc = Document::parse(svg).unwrap();
    let edge = doc
        .descendants()
        .find(|node| node.attribute("data-edge") == Some("true"))
        .unwrap();
    let clip_id = edge
        .attribute("clip-path")
        .unwrap()
        .strip_prefix("url(#")
        .unwrap()
        .strip_suffix(')')
        .unwrap();
    assert_eq!(
        doc.descendants()
            .filter(|node| node.attribute("id") == Some(clip_id))
            .count(),
        1
    );
    let clip = doc
        .descendants()
        .find(|node| node.has_tag_name("clipPath") && node.attribute("id") == Some(clip_id))
        .unwrap()
        .first_element_child()
        .unwrap();
    assert_eq!(clip.attribute("clip-rule"), Some("evenodd"));
    let geometry = BezPath::from_svg(clip.attribute("d").unwrap()).unwrap();
    let center = doc
        .descendants()
        .find(|node| {
            (node.attribute("class") == Some("edgeLabel")
                || node.attribute("data-et") == Some("edge-label"))
                && node.attribute("transform").is_some()
        })
        .unwrap()
        .attribute("transform")
        .unwrap();
    let (x, y) = center
        .strip_prefix("translate(")
        .unwrap()
        .strip_suffix(')')
        .unwrap()
        .split_once(',')
        .unwrap();
    let center = Point::new(x.trim().parse().unwrap(), y.trim().parse().unwrap());
    assert_eq!(
        geometry.winding(center) % 2,
        0,
        "label center is in the cutout"
    );
    let shaft = BezPath::from_svg(edge.attribute("d").unwrap()).unwrap();
    assert_eq!(
        geometry.winding(shaft.bounding_box().origin()) % 2,
        1,
        "shaft remains visible outside its label"
    );
}
