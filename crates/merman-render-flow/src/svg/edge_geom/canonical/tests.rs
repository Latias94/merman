use super::*;
use crate::{
    node_inventory::FlowchartNodeLayoutView,
    preparation::FlowchartPreparation,
    projection::{FlowchartEdgeKey, FlowchartEdgeOwners, FlowchartRenderModelRef},
    svg::{FlowchartSvgLayout, FlowchartSvgServices, paint::with_flowchart_paint_context},
};
use kurbo::Rect;
use merman_model::{
    OperationPhase,
    families::flowchart::{FlowchartModel, FlowchartRenderContext},
    family::DiagramFamilyId,
    presentation::PresentationMetadata,
    runtime::RuntimePolicy,
};
use merman_render_core::{
    LayoutCluster, LayoutEdge, LayoutLabel, LayoutNode, LayoutPoint,
    resources::{OperationWorkMeter, RenderResourcePolicy},
    root_svg::RootViewportContext,
    route_paint::ObstacleOwner,
    route_types::{Axis, KnotKind},
    svg_css::SvgId,
    svg_output::timing::RenderTiming,
    text::DeterministicTextMeasurer,
};
use merman_theme_contract::v2::{BuiltinPreset, EdgeLabelBackground, ThemeCompiler};
use serde_json::json;
use std::{collections::HashMap, sync::Arc};

fn with_fixture(consume: impl FnOnce(&FlowchartRenderCtx<'_>, &AxisRoutes) -> Result<()>) {
    with_configured_fixture(EdgeLabelBackground::Pill, |_, _, _, _| {}, consume);
}

fn with_configured_fixture(
    backing: EdgeLabelBackground,
    configure: impl FnOnce(
        &mut FlowchartModel,
        &mut Vec<LayoutNode>,
        &mut [LayoutEdge],
        &mut AxisRoutes,
    ),
    consume: impl FnOnce(&FlowchartRenderCtx<'_>, &AxisRoutes) -> Result<()>,
) {
    let mut model: FlowchartModel = serde_json::from_value(json!({
        "keyword": "flowchart", "direction": "LR",
        "nodes": [{"id":"D","label":"Diamond","layoutShape":"diamond"},
                  {"id":"C","label":"Circle","layoutShape":"circle"}],
        "subgraphs": [{"id":"G","title":"","nodes":["C"]},
                      {"id":"T","title":"Title","nodes":[]}],
        "edges": [{"id":"e0","from":"D","to":"C","length":1,"label":"Caption",
                   "type":"double_arrow_point"},
                  {"id":"e1","from":"G","to":"C","length":1,"type":"double_arrow_point"}],
    }))
    .unwrap();
    let metadata = PresentationMetadata {
        diagram_type: "flowchart-v2".into(),
        config: Default::default(),
        effective_config: Default::default(),
        title: None,
    };
    let node = |id: &str, x| LayoutNode {
        id: id.into(),
        x,
        y: 20.0,
        width: 40.0,
        height: 40.0,
        is_cluster: false,
        label_width: Some(20.0),
        label_height: Some(14.0),
    };
    let mut nodes = vec![node("D", 20.0), node("C", 100.0)];
    let label = |x, y, width, height| LayoutLabel {
        x,
        y,
        width,
        height,
    };
    let cluster = |id: &str, title: &str, title_label| LayoutCluster {
        id: id.into(),
        x: 135.0,
        y: 75.0,
        width: 130.0,
        height: 150.0,
        diff: 0.0,
        offset_y: 0.0,
        title: title.into(),
        title_label,
        requested_dir: None,
        effective_dir: "LR".into(),
        padding: 0.0,
        title_margin_top: 0.0,
        title_margin_bottom: 0.0,
    };
    let clusters = [
        cluster("G", "", label(135.0, 0.0, 0.0, 0.0)),
        cluster("T", "Title", label(230.0, 10.0, 24.0, 12.0)),
    ];
    let edge = |index: usize, points: &[(f64, f64)], label| {
        let semantic = &model.edges[index];
        LayoutEdge {
            id: semantic.id.clone(),
            from: semantic.from.clone(),
            to: semantic.to.clone(),
            from_cluster: (index == 1).then(|| "G".into()),
            to_cluster: None,
            points: points.iter().map(|&(x, y)| LayoutPoint { x, y }).collect(),
            label,
            start_label_left: None,
            start_label_right: None,
            end_label_left: None,
            end_label_right: None,
            start_marker: None,
            end_marker: None,
            stroke_dasharray: None,
        }
    };
    let mut edges = [
        edge(
            0,
            &[(40.0, 30.0), (80.0, 32.0)],
            Some(label(60.0, 30.0, 20.0, 10.0)),
        ),
        edge(1, &[(70.0, 75.0), (136.0, 75.0), (120.0, 32.0)], None),
    ];
    let owners = FlowchartEdgeOwners::new((0..edges.len()).map(FlowchartEdgeKey::new).collect());
    let topology = |endpoints, ports, len| {
        Some(RouteTopology {
            endpoints,
            ports,
            knots: vec![(Axis::Horizontal, KnotKind::Free); len],
            corridor_clearance: 0.0,
        })
    };
    let mut axis = AxisRoutes {
        nodes: vec![
            contour::ShapePortProfile::diamond(40.0, 40.0),
            contour::ShapePortProfile::ellipse(40.0, 40.0),
        ],
        group_parents: vec![None; clusters.len()],
        struck_group_titles: Default::default(),
        border_stitches: Vec::new(),
        clearance: Default::default(),
        routes: vec![
            topology(
                (Endpoint::Node(0), Endpoint::Node(1)),
                (Side::Right, Side::Left),
                2,
            ),
            topology(
                (Endpoint::Group(0), Endpoint::Node(1)),
                (Side::Left, Side::Right),
                3,
            ),
        ],
        #[cfg(feature = "layout-shoal-flat")]
        svg_edges: None,
    };
    configure(&mut model, &mut nodes, &mut edges, &mut axis);
    let context = FlowchartRenderContext::from_model(&model);
    let model = merman_model::families::flowchart::render_graph::RenderGraph::from(model);
    let order = HashMap::from([(
        String::new(),
        nodes
            .iter()
            .map(|node| node.id.clone())
            .chain(clusters.iter().map(|cluster| cluster.id.clone()))
            .collect(),
    )]);
    let layout = FlowchartSvgLayout {
        shape_geometries: &[],
        nodes: &nodes,
        edges: &edges,
        edge_owners: &owners,
        clusters: &clusters,
        dom_node_order_by_root: &order,
        route_contract: FlowchartSvgRoute::CanonicalAxis(&axis),
    };
    let theme = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, None)
        .unwrap();
    let mut theme = theme.family("flowchart").clone();
    theme.form.edge_label_bg = backing;
    let measurer = DeterministicTextMeasurer::default();
    let work = Arc::new(OperationWorkMeter::new(
        RenderResourcePolicy::unbounded_for_trusted_input(),
    ));
    let (_, mut prepared) = FlowchartPreparation {
        model: &model,
        render_context: &context,
        effective_config: &metadata.effective_config,
        native_theme: Some(&theme),
        canvas_background: None,
        math_backend: None,
        compact_math: None,
        measurer: &measurer,
        work_meter: &work,
        grid: false,
        swimlane: false,
        prepare_svg_labels: true,
        prepare_node_paint: true,
    }
    .prepare::<FlowchartSvgLayout<'_>, Error>(
        |layout| FlowchartNodeLayoutView::Flowchart {
            nodes: layout.nodes,
            clusters: layout.clusters,
            dom_node_order_by_root: layout.dom_node_order_by_root,
            edge_owners: layout.edge_owners,
            solved_parents: None,
            dom: layout.route_contract.dom(),
            uses_projected_edges: false,
            canonical: true,
        },
        |_, _| Ok(layout),
        |_| Ok(false),
    )
    .unwrap();
    let shapes = prepared.take_shape_geometries();
    let request = prepared
        .svg_request(
            FlowchartRenderModelRef::new(&model, &context),
            &metadata,
            FlowchartSvgLayout {
                shape_geometries: &shapes,
                ..layout
            },
            None,
        )
        .unwrap();
    let diagram_id = SvgId::new("canonical-obstacles").unwrap();
    let operation = RuntimePolicy::deterministic().begin_operation().unwrap();
    let services = FlowchartSvgServices {
        diagram_id,
        root_viewport: RootViewportContext::new(DiagramFamilyId::FLOWCHART, diagram_id),
        operation: &operation,
        work_meter: &work,
        render_seed: operation.seed(),
        timing: RenderTiming::disabled(),
        measurer: &measurer,
        math_renderer: None,
        icon_registry: None,
        defer_palette_stylesheet: false,
        native_canvas: None,
        canvas_background: None,
        native_family_theme: Some(&theme),
        edge_trace: None,
    };
    with_flowchart_paint_context(request, &services, |ctx, _, _| consume(ctx, &axis)).unwrap();
}

fn inventory(ctx: &FlowchartRenderCtx<'_>) -> Result<Vec<(Rect, ObstacleOwner)>> {
    obstacles(
        ctx,
        RoutePaintWork::new(ctx.work_meter, OperationPhase::Layout),
    )
}

#[test]
fn native_pill_obstacle_includes_backplate_padding_and_border() {
    with_fixture(|ctx, _| {
        assert!(inventory(ctx)?.contains(&(
            Rect::new(45.625, 22.625, 74.375, 37.375),
            ObstacleOwner::EdgeLabel(0)
        )));
        Ok(())
    });
}

fn curved_corridor(
    model: &mut FlowchartModel,
    nodes: &mut [LayoutNode],
    edges: &mut [LayoutEdge],
    axis: &mut AxisRoutes,
    corridor_clearance: f64,
) {
    for node in &mut model.nodes {
        node.layout_shape = Some("squareRect".into());
    }
    nodes[1].y = 20.25;
    axis.nodes
        .fill(contour::ShapePortProfile::rectangle(40.0, 40.0));
    let edge = &mut model.edges[1];
    edge.from = "D".into();
    edge.interpolate = Some("basis".into());
    edge.style.push("stroke-width:2px".into());
    let solved = &mut edges[1];
    solved.from.clone_from(&edge.from);
    solved.from_cluster = None;
    solved.points = vec![
        LayoutPoint { x: 40.0, y: 20.0 },
        LayoutPoint { x: 80.0, y: 20.25 },
    ];
    axis.routes[1] = Some(RouteTopology {
        endpoints: (Endpoint::Node(0), Endpoint::Node(1)),
        ports: (Side::Right, Side::Left),
        knots: vec![(Axis::Horizontal, KnotKind::Free); 2],
        corridor_clearance,
    });
}

fn curved_corridor_uses_obstacles(ctx: &FlowchartRenderCtx<'_>, axis: &AxisRoutes) -> Result<bool> {
    let key = FlowchartEdgeKey::new(1);
    assert_eq!(ctx.edge_style_plan.stroke_outset_for(key)?, Some(1.0));
    let mut points = Vec::new();
    let painted = prepare(
        FlowchartEdgePathGeomRequest {
            ctx,
            key,
            edge: &ctx.model.edges[1],
            origin_x: 0.0,
            origin_y: 0.0,
            trace_enabled: false,
        },
        axis,
        &mut points,
        &mut Default::default(),
        RoutePaintWork::new(ctx.work_meter, OperationPhase::Layout),
    )?
    .unwrap();
    assert_eq!(painted.route.style, route_paint::RouteStyle::Curved);
    Ok(painted.route.clearance.is_some())
}

#[test]
fn curved_corridor_accounts_for_foreign_native_label_backplates() {
    use EdgeLabelBackground::{Auto, Canvas, Pill, Transparent};

    for (backing, gap, foreign, guarded) in [
        (Pill, 2.0, true, true),
        (Canvas, 2.0, true, true),
        (Auto, 2.0, true, true),
        (Transparent, 2.0, true, false),
        (Pill, 2.0, false, false),
        (Pill, 8.0, true, false),
    ] {
        with_configured_fixture(
            backing,
            |model, nodes, edges, axis| {
                // Shoal certifies 99% of the gap to the bare text box.
                curved_corridor(model, nodes, edges, axis, gap * 0.99);
                edges[0].label = None;
                edges[usize::from(!foreign)].label = Some(LayoutLabel {
                    x: 60.0,
                    y: 15.0 - gap,
                    width: 20.0,
                    height: 10.0,
                });
            },
            |ctx, axis| {
                assert_eq!(
                    curved_corridor_uses_obstacles(ctx, axis)?,
                    guarded,
                    "{backing:?}, gap {gap}, foreign {foreign}"
                );
                Ok(())
            },
        );
    }
}

#[test]
fn curved_corridor_checks_the_foreign_bucket_bottom_arc() {
    with_configured_fixture(
        EdgeLabelBackground::Transparent,
        |model, nodes, edges, axis| {
            curved_corridor(model, nodes, edges, axis, 5.94);
            edges[0].label = None;
            model.nodes.push(
                serde_json::from_value(json!({"id":"B","label":"Bucket","layoutShape":"bucket"}))
                    .unwrap(),
            );
            nodes.push(LayoutNode {
                id: "B".into(),
                x: 60.0,
                y: -24.0,
                width: 80.0,
                height: 76.0,
                is_cluster: false,
                label_width: Some(20.0),
                label_height: Some(14.0),
            });
            axis.nodes
                .push(contour::ShapePortProfile::rectangle(80.0, 76.0));
        },
        |ctx, axis| {
            assert!(curved_corridor_uses_obstacles(ctx, axis)?);
            let (bucket, _) = inventory(ctx)?
                .into_iter()
                .find(|(_, owner)| *owner == ObstacleOwner::Node(2))
                .unwrap();
            assert!((bucket.y1 - 20.4).abs() < 1e-9, "{bucket:?}");
            assert_eq!((bucket.x0, bucket.y0, bucket.x1), (20.0, -62.0, 100.0));
            Ok(())
        },
    );
}

#[test]
fn marker_obstacles_use_contour_contacts_and_inward_group_leads() {
    with_fixture(|ctx, axis| {
        let boxes = inventory(ctx)?;
        for (index, contacts) in [[(30.0, 30.0), (84.0, 32.0)], [(70.0, 75.0), (116.0, 32.0)]]
            .into_iter()
            .enumerate()
        {
            let key = FlowchartEdgeKey::new(index);
            let edge = &ctx.model.edges[index];
            let mut points = Vec::new();
            let work = RoutePaintWork::new(ctx.work_meter, OperationPhase::Layout);
            let painted = prepare(
                FlowchartEdgePathGeomRequest {
                    ctx,
                    key,
                    edge,
                    origin_x: 0.0,
                    origin_y: 0.0,
                    trace_enabled: false,
                },
                axis,
                &mut points,
                &mut Default::default(),
                work,
            )?
            .unwrap();
            let [start, .., end] = painted.route.points else {
                panic!("missing route contacts")
            };
            assert_eq!([(start.x, start.y), (end.x, end.y)], contacts);
            assert_eq!(painted.route.sides.0, Side::Right);
            let markers = painted.route.markers;
            let endpoints = axis.routes[index].as_ref().unwrap().endpoints;
            let expected = [
                (endpoints.0, *start, Side::Right, markers.0),
                (endpoints.1, *end, painted.route.sides.1, markers.1),
            ]
            .into_iter()
            .filter_map(|(endpoint, point, side, marker)| {
                route_paint::marker_obstacle(index, endpoint, point, side, marker)
            })
            .collect::<Vec<_>>();
            let actual = boxes
                .iter()
                .copied()
                .filter(
                    |(_, owner)| matches!(owner, ObstacleOwner::Marker(edge, _) if *edge == index),
                )
                .collect::<Vec<_>>();
            assert_eq!(actual, expected);
            assert_eq!(actual.len(), 2);
        }
        Ok(())
    });
}

#[test]
fn untitled_cluster_has_no_title_obstacle() {
    with_fixture(|ctx, _| {
        let boxes = inventory(ctx)?;
        assert!(
            boxes
                .iter()
                .all(|(_, owner)| *owner != ObstacleOwner::GroupTitle(0))
        );
        assert!(boxes.contains(&(
            Rect::new(218.0, 4.0, 242.0, 16.0),
            ObstacleOwner::GroupTitle(1)
        )));
        Ok(())
    });
}
