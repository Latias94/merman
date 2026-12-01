#![cfg(all(feature = "diagram-agentflow", feature = "layout-shoal"))]

use kurbo::{Line, PathSeg, Point, Rect, Shape};
use merman_core::{MermaidEngine, ParseOptions};
use merman_render::environment::RenderEnvironment;
use merman_render::model::{FlowchartLayout, LayoutEdge};
use merman_render::theme::{Appearance, NativeTheme};
use merman_render::{LayoutOptions, family};
use merman_theme_contract::v2::{BuiltinPreset, ThemeCompiler};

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
