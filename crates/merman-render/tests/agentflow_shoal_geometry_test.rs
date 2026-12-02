#![cfg(all(feature = "diagram-agentflow", feature = "layout-shoal"))]

use kurbo::{Line, PathSeg, Point, Rect, Shape};
use merman_core::presentation::SourcePresentationConfig;
use merman_core::{MermaidEngine, ParseOptions};
use merman_render::environment::RenderEnvironment;
use merman_render::model::{FlowchartLayout, LayoutEdge};
use merman_render::theme::{Appearance, NativeTheme};
use merman_render::{LayoutOptions, family};
use merman_theme_contract::v2::{BuiltinPreset, ThemeCompiler};
use roxmltree::{Document, Node};

fn node_shape<'a, 'input>(doc: &'a Document<'input>, id: &str, tag: &str) -> Node<'a, 'input> {
    doc.descendants()
        .find(|node| {
            node.attribute("data-et") == Some("node") && node.attribute("data-id") == Some(id)
        })
        .unwrap()
        .children()
        .find(|node| node.has_tag_name(tag))
        .unwrap()
}

fn stylesheet<'a>(doc: &'a Document<'_>) -> &'a str {
    doc.descendants()
        .find(|node| node.has_tag_name("style"))
        .and_then(|node| node.text())
        .unwrap()
}

fn assert_palette_border(shape: Node<'_, '_>, color: &str) -> usize {
    let wrapper = shape.parent_element().unwrap();
    assert_eq!(
        wrapper.attribute("data-merman-agentflow-border"),
        Some(color)
    );
    assert!(
        !shape
            .attribute("style")
            .unwrap_or_default()
            .contains("stroke:")
    );
    let doc = shape.document();
    let svg_id = doc.root_element().attribute("id").unwrap();
    let look = if wrapper.attribute("data-look") == Some("neo") {
        r#"[data-look="neo"]"#
    } else {
        ""
    };
    let tag = shape.tag_name().name();
    let selector = format!(r##"#{svg_id} {look}[data-merman-agentflow-border="{color}"]>{tag}"##);
    let css = stylesheet(doc);
    let rule = css.find(&selector).unwrap();
    let declarations = css[rule..].split_once('}').unwrap().0;
    assert!(declarations.ends_with(&format!("{{stroke:{color};")));
    rule
}

#[test]
fn studio_agentflow_uses_semantic_borders_and_balanced_input_padding() {
    use merman_theme_contract::v2::Color;

    let source = include_str!(
        "../../../fixtures/_verification/shoal-stress/mmd/S63_agentflow_dense_parallel_tokyo.mmd"
    );
    let studio = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, None)
        .unwrap();
    let render_with_css = |source: &str, native: bool, css: Option<&str>| {
        let mut engine = MermaidEngine::new();
        if let Some(css) = css {
            engine = engine.with_site_config(SourcePresentationConfig::from_value(
                serde_json::json!({"themeCSS": css}),
            ));
        }
        let parsed = engine
            .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
            .unwrap()
            .unwrap();
        let environment = RenderEnvironment::deterministic().with_trusted_theme_css(css.is_some());
        let session = if native {
            environment.begin_session_with_native_theme(NativeTheme::new(studio.clone()))
        } else {
            environment.begin_session()
        }
        .unwrap();
        let artifact =
            family::prepare(parsed.presentation(), &LayoutOptions::default(), session).unwrap();
        let layout: FlowchartLayout = serde_json::from_value(
            artifact.layout_geometry_json().unwrap()["layout"]["AgentflowDiagram"].clone(),
        )
        .unwrap();
        let rendered = artifact
            .render_svg(&Default::default(), &Default::default())
            .unwrap();
        (layout, rendered.svg().to_owned())
    };
    let render = |source: &str, native| render_with_css(source, native, None);
    let input_height = |layout: &FlowchartLayout| {
        layout
            .nodes
            .iter()
            .find(|node| node.id == "P1")
            .unwrap()
            .height
    };
    let (layout, svg) = render(source, true);
    let doc = Document::parse(&svg).unwrap();
    for (id, tag, fill, stroke) in [
        ("W1", "polygon", "#BFDBFE", "#2563EB"),
        ("P1", "polygon", "#DDD6FE", "#7C3AED"),
        ("V1", "rect", "#99F6E4", "#0F766E"),
    ] {
        let shape = node_shape(&doc, id, tag);
        let style = shape.attribute("style").unwrap();
        assert!(style.contains(&format!("fill:{fill}")), "{id}: {style}");
        assert_palette_border(shape, stroke);
        assert!(
            Color::parse(fill)
                .unwrap()
                .contrast(Color::parse(stroke).unwrap())
                >= 3.0
        );
    }
    let with_padding = |padding| {
        source.replace(
            "  htmlLabels: false",
            &format!("  htmlLabels: false\n  flowchart: {{padding: {padding}}}"),
        )
    };
    let natural = input_height(&layout);
    let baseline = with_padding(15);
    let explicit = input_height(&render(&baseline, true).0);
    assert!((natural - explicit - 15.0).abs() < 1e-6);
    assert!(
        (input_height(&render(source, false).0) - input_height(&render(&baseline, false).0)).abs()
            < 1e-6
    );

    let authored = with_padding(20);
    let authored = format!(
        "{authored}\nclassDef toolInk stroke:#123abc,stroke-width:3px\nclass W1 toolInk\nstyle W2 stroke:#a12345\n"
    );
    let (layout, svg) = render(&authored, true);
    let doc = Document::parse(&svg).unwrap();
    assert!((input_height(&layout) - explicit - 5.0).abs() < 1e-6);
    for (id, expected) in [("W1", "stroke:#123abc"), ("W2", "stroke:#a12345")] {
        let shape = node_shape(&doc, id, "polygon");
        let style = shape.attribute("style").unwrap();
        assert!(style.contains(expected), "{id}: {style}");
        assert_eq!(
            shape
                .parent_element()
                .unwrap()
                .attribute("data-merman-agentflow-border"),
            None,
            "{id}"
        );
    }

    for look in ["classic", "neo"] {
        let source = source.replace(
            "  layout: shoal",
            &format!("  layout: shoal\n  look: {look}"),
        );
        for (selector, color) in [
            (r#".node.af-kind-tool[data-id="W1"] polygon"#, "#345678"),
            (".edgePaths path", "#786543"),
        ] {
            let css = format!("{selector} {{ stroke: {color}; }}");
            let (_, svg) = render_with_css(&source, true, Some(&css));
            let doc = Document::parse(&svg).unwrap();
            let override_rule = stylesheet(&doc).find(selector).unwrap();
            for (id, tag, stroke) in [
                ("W1", "polygon", "#2563EB"),
                ("W2", "polygon", "#2563EB"),
                ("P1", "polygon", "#7C3AED"),
                ("V1", "rect", "#0F766E"),
            ] {
                assert!(assert_palette_border(node_shape(&doc, id, tag), stroke) < override_rule);
            }
        }
    }
}

#[test]
fn studio_agentflow_resolves_tool_fill_and_semantic_border_independently() {
    let studio = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, None)
        .unwrap();
    for look in ["classic", "neo"] {
        let source = format!(
            "---\nconfig: {{layout: shoal, look: {look}, htmlLabels: false}}\n---\n\
             agentflow-beta TB\nT[Tool]@{{shape: tool}}\nU[Tool]@{{shape: tool}}\n\
             style T fill:#ffcccc\nstyle U stroke:#123abc\n"
        );
        let parsed = MermaidEngine::new()
            .parse_diagram_for_render_model_sync(&source, ParseOptions::strict())
            .unwrap()
            .unwrap();
        let session = RenderEnvironment::deterministic()
            .begin_session_with_native_theme(NativeTheme::new(studio.clone()))
            .unwrap();
        let rendered = family::prepare(parsed.presentation(), &LayoutOptions::default(), session)
            .unwrap()
            .render_svg(&Default::default(), &Default::default())
            .unwrap();
        let doc = Document::parse(rendered.svg()).unwrap();
        let authored_fill = node_shape(&doc, "T", "polygon");
        assert!(
            authored_fill
                .attribute("style")
                .unwrap()
                .contains("fill:#ffcccc")
        );
        assert_palette_border(authored_fill, "#2563EB");

        let authored_stroke = node_shape(&doc, "U", "polygon");
        let style = authored_stroke.attribute("style").unwrap();
        assert!(style.contains("stroke:#123abc"));
        assert!(style.contains("fill:#BFDBFE"));
        assert!(
            authored_stroke
                .parent_element()
                .unwrap()
                .attribute("data-merman-agentflow-border")
                .is_none()
        );
    }
}

#[test]
fn agentflow_keeps_a_separate_return_lane_at_the_verifier_title() {
    let source = include_str!(
        "../../../fixtures/_verification/shoal-stress/mmd/S63_agentflow_dense_parallel_tokyo.mmd"
    );
    // Narrow nodes reproduce the crowded native-font approach with deterministic measurement.
    let source = source.replace(
        "  htmlLabels: false",
        "  htmlLabels: false\n  agentflow: { minNodeWidth: 130 }",
    );
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(&source, ParseOptions::strict())
        .unwrap()
        .unwrap();
    let theme = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Tokyo, Some(Appearance::Dark))
        .unwrap();
    let session = RenderEnvironment::deterministic()
        .begin_session_with_native_theme(NativeTheme::new(theme))
        .unwrap();
    let artifact = family::prepare(parsed.presentation(), &LayoutOptions::default(), session)
        .expect("Shoal Agentflow layout");
    let geometry = artifact.layout_geometry_json().unwrap();
    let layout: FlowchartLayout =
        serde_json::from_value(geometry["layout"]["AgentflowDiagram"].clone()).unwrap();
    let verifier = layout
        .clusters
        .iter()
        .find(|group| group.id == "Critic")
        .unwrap();
    let top = verifier.y - verifier.height / 2.0;
    let port = |edge: &LayoutEdge| {
        edge.points
            .iter()
            .find(|point| (point.y - top).abs() < 1e-6)
            .unwrap()
            .x
    };
    let feedback = layout
        .edges
        .iter()
        .find(|edge| edge.from == "V2" && edge.to == "P1")
        .unwrap();
    let incoming: Vec<_> = layout.edges.iter().filter(|edge| edge.to == "V1").collect();
    assert_eq!(incoming.len(), 3);
    let pitch = merman_layout_shoal::Spacing::default().port_pitch;
    for edge in &incoming {
        assert!(
            (port(edge) - port(feedback)).abs() >= pitch - 1e-6,
            "{} crowds the feedback lane at the verifier boundary",
            edge.id
        );
    }

    let title = &verifier.title_label;
    let ink = Rect::from_center_size((title.x, title.y), (title.width, title.height));
    let outline = ink.to_path(0.0);
    for edge in incoming.into_iter().chain([feedback]) {
        for segment in edge.points.windows(2) {
            let start = Point::new(segment[0].x, segment[0].y);
            let end = Point::new(segment[1].x, segment[1].y);
            let shaft = PathSeg::Line(Line::new(start, end));
            assert!(
                !ink.contains(start) && !ink.contains(end),
                "{} crosses the title",
                edge.id
            );
            assert!(
                outline.segments().all(|side| match side {
                    PathSeg::Line(side) => shaft.intersect_line(side).is_empty(),
                    _ => unreachable!("rectangle sides are straight"),
                }),
                "{} crosses the title",
                edge.id
            );
        }
    }
}
