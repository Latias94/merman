#![cfg(all(feature = "diagram-agentflow", feature = "layout-shoal"))]

use kurbo::{Line, PathSeg, Point, Rect, Shape};
use merman_core::presentation::SourcePresentationConfig;
use merman_core::{MermaidEngine, ParseOptions};
use merman_render::environment::RenderEnvironment;
use merman_render::model::{FlowchartLayout, LayoutEdge};
use merman_render::theme::{Appearance, NativeTheme};
use merman_render::{LayoutOptions, family};
use merman_theme_contract::v2::{BuiltinPreset, ThemeCompiler};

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
    let doc = roxmltree::Document::parse(&svg).unwrap();
    let shape_style = |doc: &roxmltree::Document<'_>, id, tag| {
        doc.descendants()
            .find(|node| {
                node.attribute("data-et") == Some("node") && node.attribute("data-id") == Some(id)
            })
            .unwrap()
            .children()
            .find(|node| node.has_tag_name(tag))
            .unwrap()
            .attribute("style")
            .unwrap_or_default()
            .to_owned()
    };
    for (id, tag, fill, stroke) in [
        ("W1", "polygon", "#BFDBFE", "#2563EB"),
        ("P1", "polygon", "#DDD6FE", "#7C3AED"),
        ("V1", "rect", "#99F6E4", "#0F766E"),
    ] {
        let style = shape_style(&doc, id, tag);
        assert!(
            style.contains(&format!("fill:{fill};stroke:{stroke}")),
            "{id}: {style}"
        );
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
    let doc = roxmltree::Document::parse(&svg).unwrap();
    assert!((input_height(&layout) - explicit - 5.0).abs() < 1e-6);
    for (id, expected) in [("W1", "stroke:#123abc"), ("W2", "stroke:#a12345")] {
        let style = shape_style(&doc, id, "polygon");
        assert!(style.contains(expected), "{id}: {style}");
        assert!(!style.contains("stroke:#2563EB"), "{id}: {style}");
    }

    let css = ".node.af-kind-tool polygon { stroke: #345678; }";
    let (_, svg) = render_with_css(source, true, Some(css));
    let doc = roxmltree::Document::parse(&svg).unwrap();
    assert!(svg.contains("#345678"));
    assert!(!shape_style(&doc, "W1", "polygon").contains("stroke:"));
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
