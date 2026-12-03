use super::*;
use crate::usecase::{UsecaseDiagramLayout, UsecasePreparation, layout};
use kurbo::BezPath;
use merman_model::{
    families::usecase::{UsecaseArrowType, UsecaseBoundary, UsecaseNode, UsecaseRelationship},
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
    let stroke_width = |id: &str| if id == "wide" { 8.0 } else { 1.0 };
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
            ("wide", "A", "B", None),
            ("narrow", "A", "B", None),
        ]
        .map(|(id, from, to, label)| UsecaseRelationship {
            id: id.into(),
            explicit_id: true,
            source: from.into(),
            target: to.into(),
            relationship_type: UsecaseRelationshipType::Association,
            arrow_type: if matches!(id, "wide" | "narrow") {
                UsecaseArrowType::Line
            } else {
                UsecaseArrowType::Point
            },
            label: label.map(str::to_owned),
            label_type: Some(UsecaseLabelType::Text),
            dotted: false,
            minlen: 1,
            classes: Vec::new(),
            animate: false,
            animation: None,
            styles: match id {
                "crossing" => ["opacity:0.35", "visibility:hidden", "stroke:#881133"]
                    .map(str::to_owned)
                    .into(),
                "wide" | "narrow" => vec![format!("stroke-width:{}px", stroke_width(id))],
                _ => Vec::new(),
            },
        })
        .into(),
        boundaries: vec![UsecaseBoundary {
            id: "Panel".into(),
            label: "Header".into(),
            label_type: UsecaseLabelType::Text,
            members: Vec::new(),
            package: false,
            classes: Vec::new(),
            styles: Vec::new(),
        }],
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
    let caption_bottom = 22.0;
    // Both centerlines clear the middle caption. Only the wider stroke reaches it.
    let grazing_y = caption_bottom + 2.0;
    for (fill, panels, cutout, title_struck, title_gap) in [
        (Some("transparent"), [None; 5], true, false, None),
        (
            None,
            [None, Some(0), Some(0), None, None],
            true,
            false,
            None,
        ),
        (
            Some("#ffffff"),
            [None, Some(0), Some(0), None, None],
            false,
            false,
            None,
        ),
        (Some("#ffffff"), [None; 5], false, true, Some(0.0)),
        (Some("#ffffff"), [None; 5], false, false, Some(0.25)),
        (Some("#ffffff"), [None; 5], false, false, Some(0.75)),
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
            [point(0.0, grazing_y), point(40.0, grazing_y)],
            [point(0.0, grazing_y), point(40.0, grazing_y)],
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
                .map(|(i, plan)| {
                    if plan.is_boundary {
                        layout::node(plan, 95.0, 40.0, 100.0, 80.0)
                    } else {
                        layout::node(plan, 50.0 * i as f64, 75.0, plan.width, plan.height)
                    }
                })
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
                        y: if label.text == "tip" {
                            20.0
                        } else {
                            caption_bottom - label.metrics.height / 2.0
                        },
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
                        rough_centerline: None,
                        points: points.to_vec(),
                        markers: [None, measured.marker_for_edge(edge, false)],
                        paint_bounds: Rect::from_points(
                            (points[0].x, points[0].y),
                            (points[1].x, points[1].y),
                        )
                        .inflate(6.0, 6.0),
                        stroke_radius: stroke_width(&edge.id) / 2.0,
                    })
                    .collect(),
            ))
        };
        let boundary_index = prepared
            .measured()
            .nodes
            .iter()
            .position(|plan| plan.is_boundary)
            .unwrap();
        let boundary_order = [(0, boundary_index)];
        let title = &prepared.measured().nodes[boundary_index].label;
        let title_y = match title_gap {
            Some(_) if title_struck => 20.0,
            Some(gap) => 20.0 - title.metrics.height / 2.0 - gap,
            None => 50.0,
        };
        let titles = HashMap::from([(
            "Panel".to_owned(),
            (
                LayoutLabel {
                    x: 95.0,
                    y: title_y,
                    width: title.metrics.width,
                    height: title.metrics.height,
                },
                title_struck,
            ),
        )]);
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
            boundary_order: &boundary_order,
            panel_captions: &panels,
            paint_edges: &paint,
        });
        let svg =
            render_usecase_diagram_svg_model(&prepared, &model, &config, None, &measurer, &options)
                .unwrap()
                .into_string_for(DiagramFamilyId::USECASE)
                .unwrap();
        let document = roxmltree::Document::parse(&svg).unwrap();
        let shaft = |id| {
            document
                .descendants()
                .find(|node| node.attribute("data-id") == Some(id))
                .unwrap()
        };
        for (id, cuts_caption) in [("wide", cutout), ("narrow", false)] {
            let path = shaft(id);
            let expected_style = format!("stroke-width:{}px !important;", stroke_width(id));
            assert!(path.attribute("style").unwrap().contains(&expected_style));
            assert_eq!(
                path.attribute("clip-path").is_some(),
                cuts_caption,
                "{id}, {fill:?}"
            );
        }
        let shaft = shaft("crossing");
        let title_clips = title_gap.is_some_and(|gap| gap < stroke_width("crossing") / 2.0);
        if cutout || title_clips {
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
            let clipped_y = if title_clips && !title_struck {
                // The shaft centerline clears the title, but its top quarter pixel grazes it.
                20.0 - stroke_width("crossing") / 2.0 + 0.1
            } else {
                20.0
            };
            assert_eq!(region.winding((97.0, clipped_y).into()) % 2, 0);
            assert_eq!(region.winding((30.0, 20.0).into()) % 2 == 0, cutout);
            let outside = if title_clips { 55.0 } else { 100.0 };
            assert_ne!(region.winding((outside, 20.0).into()) % 2, 0);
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
