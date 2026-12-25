use std::sync::Arc;

use merman_model::{
    family::DiagramFamilyId, presentation::RenderSemanticModel, runtime::RuntimePolicy,
};
use merman_render_core::{
    resources::RenderResourcePolicy, root_svg::RootViewportContext, svg_css::SvgId,
    text::DeterministicTextMeasurer,
};

use super::*;

fn render(source: &str, html: bool, shoal: bool) -> Result<String> {
    let parsed = merman_core::MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, merman_core::ParseOptions::strict())
        .unwrap()
        .unwrap()
        .into_presentation();
    let RenderSemanticModel::Block(model) = parsed.model() else {
        panic!("expected Block");
    };
    let config = crate::block::test_presentation_config(serde_json::json!({"htmlLabels": html}));
    let work = Arc::new(OperationWorkMeter::new(
        RenderResourcePolicy::unbounded_for_trusted_input(),
    ));
    let measurer = DeterministicTextMeasurer::default();
    let (layout, labels, theme) =
        crate::block::prepare_block_layout(model, &config, None, &measurer, &work)?;
    let diagram_id = SvgId::new("block-compact").unwrap();
    let operation = RuntimePolicy::deterministic().begin_operation().unwrap();
    let options = BlockSvgContext {
        diagram_id,
        viewport: RootViewportContext::new(DiagramFamilyId::BLOCK, diagram_id),
        work_meter: &work,
        text_measurer: &measurer,
        operation: &operation,
        canvas_background: None,
        shoal,
    };
    #[cfg(feature = "layout-shoal")]
    let (routes, shafts) = {
        use crate::block::BlockOrthogonalRoute;
        use merman_render_core::{Bounds, LayoutPoint};
        let refs = [70.0, 110.0].map(|x| LayoutPoint { x, y: -10.0 });
        let routes = [shoal.then(|| BlockOrthogonalRoute {
            path: "M70,-10L95,-30L110,-10".into(),
            bounds: Bounds {
                min_x: 70.0,
                min_y: -30.0,
                max_x: 110.0,
                max_y: -10.0,
            },
            marker_refs: refs,
            markers: Default::default(),
        })];
        let shafts = [vec![
            kurbo::PathSeg::Line(kurbo::Line::new((70.0, -10.0), (95.0, -30.0))),
            kurbo::PathSeg::Line(kurbo::Line::new((95.0, -30.0), (110.0, -10.0))),
        ]];
        (routes, shafts)
    };
    let paint_routes = if shoal {
        #[cfg(feature = "layout-shoal")]
        {
            BlockSvgRoutes::new(&routes).with_shafts(&shafts)
        }
        #[cfg(not(feature = "layout-shoal"))]
        unreachable!()
    } else {
        BlockSvgRoutes::empty()
    };
    with_block_compact_scene(
        &layout,
        model,
        paint_routes,
        &theme,
        &labels,
        &config,
        &options,
        true,
        |scene| {
            assert!(
                scene
                    .groups
                    .iter()
                    .any(|group| matches!(group.role, SceneRole::Cluster))
            );
            assert!(
                scene
                    .groups
                    .iter()
                    .any(|group| matches!(group.role, SceneRole::EdgeLabel))
            );
            assert_eq!(scene.markers.len(), 1);
            if shoal {
                assert!(
                    scene
                        .groups
                        .iter()
                        .flat_map(|group| group.items)
                        .any(|item| matches!(
                            item,
                            SceneItem::Path(ScenePath {
                                commands: [
                                    ScenePathCommand::MoveTo([70.0, -10.0]),
                                    ScenePathCommand::LineTo([95.0, -30.0]),
                                    ScenePathCommand::LineTo([110.0, -10.0])
                                ],
                                end_marker: Some(_),
                                ..
                            })
                        ))
                );
            }
            write_svg(scene, diagram_id, &work)
        },
    )
}

#[test]
fn projects_nested_grid_shapes_and_caption() {
    let svg = render(PLAIN, false, false).unwrap();
    let document = roxmltree::Document::parse(&svg).unwrap();
    assert!(
        document
            .descendants()
            .any(|node| node.has_tag_name("circle"))
    );
    assert!(
        document
            .descendants()
            .any(|node| node.text() == Some("done"))
    );
    assert!(!svg.contains("foreignObject"));
}

const PLAIN: &str = "block\n  columns 3\n  block:outer\n    A[\"Start\"]\n  end\n  space\n  B((\"End\"))\n  A -- \"done\" --> B\n";

#[cfg(feature = "layout-shoal")]
#[test]
fn projects_prepared_shoal_shaft_and_marker() {
    render(PLAIN, false, true).unwrap();
}

#[test]
fn rejects_html_and_math() {
    for (source, html, reason) in [
        ("block\nA[\"Start\"]\n", true, "block HTML labels"),
        ("block\nA[\"$$x$$\"]\n", false, "block rich or math label"),
    ] {
        assert!(
            matches!(render(source, html, false), Err(Error::UnsupportedSvgOutputProfile { reason: actual, .. }) if actual == reason)
        );
    }
}
