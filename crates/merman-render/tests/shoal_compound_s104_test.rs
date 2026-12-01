#![cfg(all(feature = "diagram-flowchart", feature = "layout-shoal"))]

use kurbo::{BezPath, Line, ParamCurve, PathEl, PathSeg, Point, Rect, Shape, flatten};
use merman_core::{MermaidEngine, ParseOptions};
use merman_render::environment::RenderEnvironment;
use merman_render::model::FlowchartLayout;
use merman_render::theme::{Appearance, NativeTheme};
use merman_render::{LayoutOptions, family};
use merman_theme_contract::v2::{BuiltinPreset, ThemeCompiler};

#[test]
fn s104_nested_boundary_shafts_do_not_braid_or_strike_titles() {
    let source = include_str!(
        "../../../fixtures/_verification/shoal-stress/mmd/S104_flow_cluster_4deep_parent_child.mmd"
    );
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap();
    let theme = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, Some(Appearance::Light))
        .unwrap();
    let session = RenderEnvironment::deterministic()
        .begin_session_with_native_theme(NativeTheme::new(theme))
        .unwrap();
    let artifact =
        family::prepare(parsed.presentation(), &LayoutOptions::default(), session).unwrap();
    let geometry = artifact.layout_geometry_json().unwrap();
    let layout: FlowchartLayout = serde_json::from_value(geometry["layout"]["FlowchartV2"].clone())
        .expect("S104 flowchart layout");
    let svg = artifact
        .render_svg(&Default::default(), &Default::default())
        .unwrap();
    let doc = roxmltree::Document::parse(svg.svg()).unwrap();
    assert!(
        !doc.descendants()
            .any(|n| n.attribute("data-merman-title-struck") == Some("true"))
    );
    let shafts: Vec<_> = doc
        .descendants()
        .filter(|n| n.has_tag_name("path") && n.attribute("data-et") == Some("edge"))
        .map(|n| {
            let id = n.attribute("data-id").unwrap();
            let path = BezPath::from_svg(n.attribute("d").unwrap()).unwrap();
            (id, path)
        })
        .collect();
    assert_eq!(shafts.len(), 9);

    let lines = |path: &BezPath| {
        let mut lines = Vec::new();
        let mut at = Point::ORIGIN;
        flatten(path.iter(), 0.02, |element| match element {
            PathEl::MoveTo(p) => at = p,
            PathEl::LineTo(p) => {
                lines.push(Line::new(at, p));
                at = p;
            }
            _ => unreachable!("edge shafts flatten to open polylines"),
        });
        lines
    };
    let polylines: Vec<_> = shafts.iter().map(|(id, path)| (*id, lines(path))).collect();
    for (i, (id, a)) in polylines.iter().enumerate() {
        for (peer, b) in &polylines[i + 1..] {
            assert!(
                a.iter().all(|&a| {
                    b.iter()
                        .all(|&b| PathSeg::Line(a).intersect_line(b).is_empty())
                }),
                "S104 shafts {id} and {peer} cross\n{}\n{}",
                shafts[i].1.to_svg(),
                shafts
                    .iter()
                    .find(|(name, _)| name == peer)
                    .unwrap()
                    .1
                    .to_svg(),
            );
        }
    }

    assert_eq!(layout.clusters.len(), 4);
    for group in &layout.clusters {
        let title = &group.title_label;
        let rect =
            Rect::from_center_size((title.x, title.y), (title.width, title.height)).inset(-0.01);
        let outline = rect.to_path(0.0);
        for (id, path) in &shafts {
            assert!(
                path.segments().all(|segment| {
                    !rect.contains(segment.start())
                        && !rect.contains(segment.end())
                        && outline.segments().all(|side| match side {
                            PathSeg::Line(side) => segment.intersect_line(side).is_empty(),
                            _ => unreachable!("rectangle sides are straight"),
                        })
                }),
                "S104 shaft {id} overlaps the title of {}",
                group.id
            );
        }
    }

    let group = |id| layout.clusters.iter().find(|g| g.id == id).unwrap();
    for (parent, child, limit) in [("L1", "L2", 80.0), ("L2", "L3", 50.0), ("L3", "L4", 180.0)] {
        let title = &group(parent).title_label;
        let rect = group(child);
        let clearance = (rect.y - rect.height / 2.0) - (title.y + title.height / 2.0);
        assert!(
            (0.0..=limit).contains(&clearance),
            "S104 {parent} title to {child} gap: {clearance}px (expected up to {limit}px)"
        );
    }
}
