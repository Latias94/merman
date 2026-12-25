#![cfg(feature = "diagram-class")]

use kurbo::{BezPath, PathEl, Shape};
use merman_core::{MermaidEngine, ParseOptions, presentation::SourcePresentationConfig};

use merman_render::environment::RenderEnvironment;
use merman_render::family;
use merman_render::svg::{SvgDebugOptions, SvgRenderOptions};
use serde_json::{Value, json};

const SOURCE: &str = "classDiagram\nclass Job\nnote for Job \"Retry on failure\"\n";

const AUTHORED: &str = "#246801";

#[cfg(feature = "layout-shoal")]
#[test]
fn shoal_class_uses_contrasting_text_on_authored_surfaces() {
    let source = "classDiagram\nclass Dark\nclass Custom\n\
        style Dark fill:#161D2E\nstyle Custom fill:#161D2E,color:#34ABCD\n";
    for html in [false, true] {
        let mut options = config(html);
        options["layout"] = json!("shoal");
        let rendered = render(source, options).unwrap();
        let svg = rendered.svg();
        let document = roxmltree::Document::parse(svg).unwrap();
        let tag = if html { "span" } else { "text" };
        let property = if html { "color" } else { "fill" };
        for (text, color) in [("Dark", "#FFFFFF"), ("Custom", "#34ABCD")] {
            let uses_color = |node: roxmltree::Node<'_, '_>| {
                node.descendants().any(|node| {
                    node.attribute("style")
                        .is_some_and(|style| style.contains(&format!("{property}:{color}")))
                })
            };
            assert!(
                document.descendants().any(|node| {
                    node.has_tag_name(tag)
                        && node
                            .descendants()
                            .filter(roxmltree::Node::is_text)
                            .filter_map(|part| part.text())
                            .collect::<String>()
                            == text
                        && uses_color(node)
                }),
                "{tag} {text}: {svg}"
            );
        }
    }
}

fn config(html: bool) -> Value {
    json!({"htmlLabels": html, "class": {"htmlLabels": html}})
}

fn render(source: &str, config: Value) -> merman_render::Result<family::RenderedFamilySvg> {
    let engine =
        MermaidEngine::new().with_site_config(SourcePresentationConfig::from_value(config));
    let parsed = engine
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap()
        .into_presentation();
    let session = RenderEnvironment::deterministic().begin_session().unwrap();
    family::prepare(
        &parsed,
        &merman_render::LayoutOptions::headless_svg_defaults(),
        session,
    )?
    .render_svg(
        &SvgRenderOptions {
            diagram_id: Some("class-note-theme".into()),
            ..SvgRenderOptions::default()
        },
        &SvgDebugOptions::default(),
    )
}

fn has_class(node: roxmltree::Node<'_, '_>, class: &str) -> bool {
    node.attribute("class")
        .is_some_and(|classes| classes.split_ascii_whitespace().any(|value| value == class))
}

fn rough_shell<'a, 'input>(node: roxmltree::Node<'a, 'input>) -> roxmltree::Node<'a, 'input> {
    node.children()
        .find(|child| has_class(*child, "outer-path"))
        .unwrap()
}

fn assert_hatch_is_contained<'a, 'input>(
    shell: roxmltree::Node<'a, 'input>,
) -> (roxmltree::Node<'a, 'input>, roxmltree::Node<'a, 'input>) {
    let paths: Vec<_> = shell
        .children()
        .filter(|child| child.has_tag_name("path"))
        .collect();
    let [backing, hatch, outline] = paths[..] else {
        panic!("expected a backing, hatch and outline");
    };
    assert!(has_class(backing, "merman-rough-backing"));
    assert_eq!(backing.attribute("stroke"), Some("none"));
    assert_eq!(hatch.attribute("fill"), Some("none"));
    assert_eq!(hatch.attribute("stroke-width"), Some("1.5"));
    assert_eq!(outline.attribute("stroke"), hatch.attribute("stroke"));
    let path_data =
        |node: roxmltree::Node<'_, '_>| BezPath::from_svg(node.attribute("d").unwrap()).unwrap();
    let bounds = path_data(backing).bounding_box();
    let path = path_data(hatch);
    // Each subpath draws one stroke without joins. Allow for hundredth-pixel SVG rounding.
    let inner = bounds.inset(-0.994);
    let (strokes, remainder) = path.elements().as_chunks::<2>();
    assert!(!strokes.is_empty());
    assert!(remainder.is_empty());
    for stroke in strokes {
        let [PathEl::MoveTo(start), PathEl::CurveTo(first, second, end)] = stroke else {
            panic!("expected an independent cubic hatch stroke, got {stroke:?}");
        };
        for &point in [start, first, second, end] {
            assert!(
                inner.contains(point),
                "{point:?} is outside the hatch envelope {inner:?}"
            );
        }
    }
    let ink = path.bounding_box().inflate(0.75, 0.75);
    assert_eq!(bounds.union(ink), bounds);
    (backing, hatch)
}

fn note_label<'a, 'input>(
    document: &'a roxmltree::Document<'input>,
) -> roxmltree::Node<'a, 'input> {
    document
        .descendants()
        .find(|node| has_class(*node, "noteLabel"))
        .expect("actual note label")
}

fn assert_note_surface(svg: &str, fill: &str, stroke: &str) {
    let document = roxmltree::Document::parse(svg).unwrap();
    let note = note_label(&document).parent().unwrap();
    let paths = note
        .children()
        .find(|node| has_class(*node, "outer-path"))
        .unwrap()
        .children()
        .filter(|node| node.has_tag_name("path"))
        .collect::<Vec<_>>();
    assert_eq!(paths.len(), 2, "{svg}");
    assert_eq!(paths[0].attribute("fill"), Some(fill), "{svg}");
    assert_eq!(paths[1].attribute("stroke"), Some(stroke), "{svg}");
    for path in paths {
        let style = path.attribute("style").unwrap();
        assert!(style.contains(&format!("fill:{fill} !important")), "{svg}");
        assert!(
            style.contains(&format!("stroke:{stroke} !important")),
            "{svg}"
        );
    }
}

#[cfg(feature = "layout-elk")]
#[test]
fn classic_note_keeps_authored_inline_html_color() {
    let source = format!(
        "classDiagram\nclass Job\nnote for Job \"<span style='color:{AUTHORED}'>Retry on failure</span>\"\n"
    );
    let mut config = config(true);
    config["theme"] = json!("default");
    config["look"] = json!("classic");
    let rendered = render(&source, config).unwrap();
    assert_note_surface(rendered.svg(), "#fff5ad", "#aaaa33");
    let document = roxmltree::Document::parse(rendered.svg()).unwrap();
    assert!(note_label(&document).descendants().any(|node| {
        node.attribute("style")
            .is_some_and(|style| style.contains(&format!("color:{AUTHORED}")))
    }));
}

#[cfg(feature = "layout-elk")]
#[test]
fn classic_notes_keep_their_paints_and_markup_in_both_label_modes() {
    for html in [false, true] {
        let mut config = config(html);
        config["theme"] = json!("default");
        config["look"] = json!("classic");
        let rendered = render(SOURCE, config).unwrap();
        assert_note_surface(rendered.svg(), "#fff5ad", "#aaaa33");
        let document = roxmltree::Document::parse(rendered.svg()).unwrap();
        let label = note_label(&document);
        assert_eq!(
            label
                .descendants()
                .any(|node| node.has_tag_name("foreignObject")),
            html
        );
        let text: String = label
            .descendants()
            .filter(|node| node.is_text())
            .filter_map(|node| node.text())
            .collect();
        assert_eq!(text, "Retry on failure");
    }
}

#[cfg(feature = "layout-shoal")]
#[test]
fn shoal_neo_note_uses_the_dotted_connector_style() {
    let mut config = config(false);
    config["layout"] = json!("shoal");
    config["look"] = json!("neo");
    let rendered = render(SOURCE, config).unwrap();
    let svg = rendered.svg();
    let document = roxmltree::Document::parse(svg).unwrap();
    let note = document
        .descendants()
        .find(|node| node.has_tag_name("path") && node.attribute("data-id") == Some("edgeNote0"))
        .expect("note connector");
    assert_eq!(note.attribute("data-look"), Some("neo"));
    assert!(has_class(note, "edge-pattern-dotted"));
    assert!(svg.contains(".edge-pattern-dotted{stroke-dasharray:2;}"));
    assert_eq!(note.attribute("stroke-dasharray"), None);
    assert!(
        !note
            .attribute("style")
            .unwrap_or_default()
            .contains("stroke-dash")
    );
}

#[cfg(feature = "rough-svg")]
#[test]
fn hand_drawn_class_and_note_have_backings_and_a_single_group_opacity() {
    for layout in [
        None::<&str>,
        #[cfg(feature = "layout-shoal")]
        Some("shoal"),
    ] {
        let mut config = config(false);
        config["theme"] = json!("dark");
        config["look"] = json!("handDrawn");
        config["handDrawnSeed"] = json!(7);
        config["themeVariables"] = json!({"noteTextColor": AUTHORED});
        if let Some(layout) = layout {
            config["layout"] = json!(layout);
        } else {
            config["themeVariables"]["background"] = json!("transparent");
        }
        let source = format!(
            "{SOURCE}Job : +retry()\nstyle Job fill:#eecc8880,fill-opacity:0.6,opacity:0.4\n"
        );
        let rendered = render(&source, config).unwrap();
        let doc = roxmltree::Document::parse(rendered.svg()).unwrap();
        let note = note_label(&doc).parent().unwrap();
        let job = doc
            .descendants()
            .find(|node| node.attribute("id") == Some("class-note-theme-classId-Job-0"))
            .unwrap();
        for (node, expected_opacity) in [(job, 0.15 * 0.6 * 128.0 / 255.0), (note, 0.15)] {
            let (_, hatch) = assert_hatch_is_contained(rough_shell(node));
            let opacity: f64 = hatch.attribute("stroke-opacity").unwrap().parse().unwrap();
            assert!((opacity - expected_opacity).abs() < 1e-8, "{layout:?}");
        }
        let backing = rough_shell(job).first_element_child().unwrap();
        assert_eq!(backing.attribute("fill"), Some("#eecc8880"));
        assert!(
            backing
                .attribute("style")
                .unwrap()
                .contains("fill-opacity:0.6")
        );
        assert_eq!(job.attribute("style"), Some("opacity:0.4"));
        assert!(job.descendants().skip(1).all(|child| {
            !child
                .attribute("style")
                .is_some_and(|css| css.contains("opacity:0.4"))
        }));
        assert!(
            rendered
                .svg()
                .contains(&format!(".noteLabel text{{fill:{AUTHORED};}}"))
        );
    }
}

#[cfg(feature = "rough-svg")]
#[test]
fn backed_hand_drawn_clear_fills_keep_the_backing_and_emit_no_hatch() {
    let mut config = config(false);
    config["theme"] = json!("dark");
    config["look"] = json!("handDrawn");
    config["themeVariables"] = json!({"background": "transparent", "noteBkgColor": "transparent"});
    let source = concat!(
        "classDiagram\nclass Clear\nclass None\nclass ZeroAlpha\nclass ZeroOpacity\n",
        "style Clear fill:transparent\nstyle None fill:none\n",
        "style ZeroAlpha fill:#abcd1200\nstyle ZeroOpacity fill:#abcd12,fill-opacity:0%\n",
        "note for Clear \"A clear note\"\n",
    );
    let rendered = render(source, config).unwrap();
    let doc = roxmltree::Document::parse(rendered.svg()).unwrap();
    for (id, fill) in [
        ("classId-Clear-0", "transparent"),
        ("classId-None-1", "none"),
        ("classId-ZeroAlpha-2", "#abcd1200"),
        ("classId-ZeroOpacity-3", "#abcd12"),
        ("note0", "transparent"),
    ] {
        let dom_id = format!("class-note-theme-{id}");
        let node = doc
            .descendants()
            .find(|node| node.attribute("id") == Some(dom_id.as_str()))
            .unwrap();
        let children: Vec<_> = rough_shell(node)
            .children()
            .filter(roxmltree::Node::is_element)
            .collect();
        let [backing, outline] = children[..] else {
            panic!("unexpected hatch ink for {id}");
        };
        assert!(has_class(backing, "merman-rough-backing"));
        assert_eq!(backing.attribute("fill"), Some(fill));
        assert!(outline.has_tag_name("path"));
        assert_eq!(outline.attribute("stroke-opacity"), None);
    }
}

#[cfg(feature = "rough-svg")]
#[test]
fn class_hatches_keep_authored_namespace_and_html_ids() {
    let mut config = config(true);
    config["look"] = json!("handDrawn");
    config["themeVariables"] = json!({"background": "transparent"});
    let source = concat!(
        "classDiagram\nnamespace class-hatch-0000000000000000 {\n",
        "class Job[\"<span id='class-note-theme_class-hatch-0000000000000000'>Job</span>\"]\n",
        "}\nnote for Job \"<b id='class-note-theme_class-hatch-0000000000000002'>A note</b>\"\n",
    );
    let rendered = render(source, config).unwrap();
    let svg = rendered.svg();
    let session = RenderEnvironment::deterministic().begin_session().unwrap();
    let rebased = merman_render::svg::rebase_svg_ids(svg, "rebased", &session).unwrap();
    for (svg, prefix) in [(svg, ""), (rebased.as_ref(), "rebased-")] {
        let doc = roxmltree::Document::parse(svg).unwrap();
        for (id, tag) in [
            ("class-note-theme-class-hatch-0000000000000000", "g"),
            ("class-note-theme_class-hatch-0000000000000000", "span"),
            ("class-note-theme_class-hatch-0000000000000002", "b"),
        ] {
            let id = format!("{prefix}{id}");
            assert!(doc.descendants().any(|node| node.has_tag_name(tag) && node.attribute("id") == Some(id.as_str())), "missing authored id {id}");
        }
        let shells: Vec<_> = doc
            .descendants()
            .filter(|node| has_class(*node, "outer-path"))
            .collect();
        assert_eq!(shells.len(), 2);
        for shell in shells {
            assert_hatch_is_contained(shell);
        }
    }
}
