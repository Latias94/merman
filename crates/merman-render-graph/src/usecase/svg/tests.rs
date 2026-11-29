use super::*;
use crate::usecase::{UsecaseDiagramLayout, UsecasePreparation, layout};
use kurbo::BezPath;
use merman_model::{
    families::usecase::{UsecaseArrowType, UsecaseNode, UsecaseRelationship},
    family::DiagramFamilyId,
    runtime::RuntimePolicy,
};
use merman_render_core::{
    LayoutPoint, resources::RenderResourcePolicy, text::DeterministicTextMeasurer,
};
use serde_json::json;
use std::sync::Arc;

#[test]
fn usecase_transparent_and_panel_captions_cut_foreign_shafts_with_authored_marker_styles() {
    let model = UsecaseDiagramModel {
        direction: "LR".into(),
        nodes: ["A", "B", "C", "D", "E", "F"]
            .map(|id| UsecaseNode {
                id: id.into(),
                label: id.into(),
                label_type: UsecaseLabelType::Text,
                kind: UsecaseNodeKind::UseCaseRect,
                actor_type: UsecaseActorType::Normal,
                icon: None,
                parent_id: None,
                business: false,
                stereotype: None,
                styles: Vec::new(),
                classes: Vec::new(),
            })
            .into(),
        relationships: [
            ("crossing", "A", "B", None),
            ("middle", "C", "D", Some("middle")),
            ("tip", "E", "F", Some("tip")),
        ]
        .map(|(id, from, to, label)| UsecaseRelationship {
            id: id.into(),
            explicit_id: true,
            source: from.into(),
            target: to.into(),
            relationship_type: UsecaseRelationshipType::Association,
            arrow_type: UsecaseArrowType::Point,
            label: label.map(str::to_owned),
            label_type: Some(UsecaseLabelType::Text),
            dotted: false,
            minlen: 1,
            classes: Vec::new(),
            animate: false,
            animation: None,
            styles: if id == "crossing" {
                ["opacity:0.35", "visibility:hidden", "stroke:#881133"]
                    .map(str::to_owned)
                    .into()
            } else {
                Vec::new()
            },
        })
        .into(),
        boundaries: Vec::new(),
        notes: Vec::new(),
        json_nodes: Vec::new(),
        class_defs: Vec::new(),
        title: None,
        acc_title: None,
        acc_description: None,
    };
    let operation = RuntimePolicy::deterministic().begin_operation().unwrap();
    let diagram_id = SvgId::new("usecase-caption-test").unwrap();
    let measurer = DeterministicTextMeasurer::default();
    for (fill, panels, cutout) in [
        (Some("transparent"), [false; 3], true),
        (None, [false, true, true], true),
        (Some("#ffffff"), [false, true, true], false),
    ] {
        let mut config = json!({"layout":"shoal", "look":"classic", "htmlLabels":false});
        if let Some(fill) = fill {
            config["themeVariables"] = json!({"edgeLabelBackground":fill});
        }
        let config = crate::test_support::presentation_config(config);
        let work = Arc::new(OperationWorkMeter::new(RenderResourcePolicy::constrained()));
        let point = |x, y| LayoutPoint { x, y };
        let routes = [
            [point(0.0, 20.0), point(100.0, 20.0)],
            [point(30.0, 0.0), point(30.0, 40.0)],
            [point(94.0, 0.0), point(94.0, 40.0)],
        ];
        let (prepared, (), ()) = UsecasePreparation {
            model: &model,
            config: &config,
            native_theme: None,
            canvas_background: None,
            measurer: &measurer,
            math_renderer: None,
            work_meter: Arc::clone(&work),
        }
        .prepare_canonical(|_, _, measured, _| {
            let nodes = measured
                .nodes
                .iter()
                .enumerate()
                .map(|(i, plan)| layout::node(plan, 50.0 * i as f64, 75.0, plan.width, plan.height))
                .collect();
            let edges = measured
                .edges
                .iter()
                .zip(&routes)
                .map(|(plan, points)| {
                    let label = plan.label.as_ref().map(|label| LayoutLabel {
                        // Seat the terminal caption's right edge just behind the arrow reference.
                        x: if label.text == "tip" {
                            98.0 - label.metrics.width / 2.0
                        } else {
                            30.0
                        },
                        y: 20.0,
                        width: label.metrics.width,
                        height: label.metrics.height,
                    });
                    layout::edge(plan, points.to_vec(), label)
                })
                .collect();
            Ok((
                UsecaseDiagramLayout {
                    nodes,
                    edges,
                    bounds: None,
                },
                (),
                (),
            ))
        })
        .unwrap();
        let paint = |_: &mut Bounds| {
            let measured = prepared.measured();
            Ok(Some(
                routes
                    .iter()
                    .zip(&measured.edges)
                    .map(|(points, edge)| UsecasePaintedEdge {
                        path: format!(
                            "M{} {}L{} {}",
                            points[0].x, points[0].y, points[1].x, points[1].y
                        ),
                        points: points.to_vec(),
                        markers: [None, measured.marker_for_edge(edge, false)],
                        paint_bounds: Rect::from_points(
                            (points[0].x, points[0].y),
                            (points[1].x, points[1].y),
                        )
                        .inflate(6.0, 6.0),
                    })
                    .collect(),
            ))
        };
        let titles = HashMap::new();
        let options = UsecaseSvgContext::new(
            diagram_id,
            RootViewportContext::new(DiagramFamilyId::USECASE, diagram_id),
            &work,
            &operation,
            None,
            None,
        )
        .with_canonical(UsecaseCanonicalSvg {
            titles: &titles,
            boundary_order: &[],
            panel_captions: &panels,
            paint_edges: &paint,
        });
        let svg =
            render_usecase_diagram_svg_model(&prepared, &model, &config, None, &measurer, &options)
                .unwrap()
                .into_string_for(DiagramFamilyId::USECASE)
                .unwrap();
        let document = roxmltree::Document::parse(&svg).unwrap();
        let shaft = document
            .descendants()
            .find(|node| node.attribute("data-id") == Some("crossing"))
            .unwrap();
        if cutout {
            let id = shaft
                .attribute("clip-path")
                .unwrap()
                .strip_prefix("url(#")
                .unwrap()
                .strip_suffix(')')
                .unwrap();
            let shape = document
                .descendants()
                .find(|node| node.attribute("id") == Some(id))
                .unwrap()
                .first_element_child()
                .unwrap();
            let region = BezPath::from_svg(shape.attribute("d").unwrap()).unwrap();
            for x in [30.0, 97.0] {
                assert_eq!(region.winding((x, 20.0).into()) % 2, 0);
            }
            assert_ne!(region.winding((100.0, 20.0).into()) % 2, 0);
            assert!(shaft.attribute("marker-end").is_none());
            let carrier = shaft.next_sibling_element().unwrap();
            assert_eq!(carrier.attribute("aria-hidden"), Some("true"));
            assert_eq!(carrier.attribute("d"), shaft.attribute("d"));
            assert!(carrier.attribute("marker-end").is_some());
            assert!(carrier.attribute("clip-path").is_none());
            let style = carrier.attribute("style").unwrap();
            assert!(
                style.contains("opacity:0.35 !important;")
                    && style.contains("visibility:hidden !important;")
            );
            assert!(style.ends_with(
                "fill:none !important;stroke:none !important;pointer-events:none !important;"
            ));
        } else {
            assert!(shaft.attribute("clip-path").is_none());
            assert!(shaft.attribute("marker-end").is_some());
        }
    }
}
