use std::sync::Arc;

use merman_model::{
    MermaidConfig, OperationControl,
    families::flowchart::{FlowchartModel, FlowchartRenderContext},
    family::DiagramFamilyId,
    presentation::PresentationConfig,
    resources::{InputResourcePolicy, ResourceProfile},
    runtime::RuntimePolicy,
};
use merman_render_core::{
    Error, LayoutCluster, LayoutEdge, LayoutLabel, LayoutNode, LayoutPoint,
    resources::RenderResourcePolicy, root_svg::RootViewportContext,
    svg_output::timing::RenderTiming, text::DeterministicTextMeasurer,
};

use super::*;
use crate::{
    class_style::FlowchartClassDefinitions,
    layout_config::prepare_flowchart_render_config,
    node_inventory::{FlowchartNodeLayoutView, FlowchartPreparedNodes},
    projection::FlowchartEdgeOwners,
    style::FlowchartEdgeStylePlan,
    svg::{FlowchartSvgLayout, FlowchartSvgRoute, SwimlaneSvgLayout},
    svg_label::FlowchartSvgLabelSidecar,
    theme::FlowchartPreparedTheme,
};

fn render(html: bool, delegated: bool) -> Result<String> {
    let config = PresentationConfig::from_config_controlled(
        MermaidConfig::from_value(
            serde_json::json!({"htmlLabels": html, "flowchart": {"htmlLabels": html}, "securityLevel": "stricter"}),
        ),
        &InputResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput),
        &OperationControl::new(),
    )
    .unwrap()
    .unwrap();
    let model: FlowchartModel = serde_json::from_value(serde_json::json!({
        "keyword": "swimlane",
        "nodes": [
            {"id": "A", "label": "Start", "layoutShape": "rect", "link": "./start"},
            {"id": "B", "label": "Review", "layoutShape": "rect", "link": "https://example.com"}
        ],
        "edges": [{"id": "A-B", "from": "A", "to": "B", "label": "send", "type": "arrow_point", "length": 1}],
        "subgraphs": [{"id": "lane", "title": "Team", "nodes": ["A", "B"]}]
    })).unwrap();
    let context = FlowchartRenderContext::from_model(&model);
    let model = merman_model::families::flowchart::render_graph::RenderGraph::from(model);
    let classes = FlowchartClassDefinitions::new(&model.class_defs);
    let work = Arc::new(OperationWorkMeter::new(
        RenderResourcePolicy::unbounded_for_trusted_input(),
    ));
    let theme = FlowchartPreparedTheme::resolve(&config, None, None);
    let render_config =
        prepare_flowchart_render_config(&model, &config, &theme.compatibility, false, None);
    let edge_styles = FlowchartEdgeStylePlan::prepare_with_class_definitions(
        &model, &config, !delegated, &classes, &work,
    )?;
    edge_styles.bind_terminal_typography(&render_config.text_style, !delegated)?;
    let measurer = DeterministicTextMeasurer::default();
    #[cfg(feature = "layout-swimlane")]
    let swimlane = if delegated {
        None
    } else {
        Some(crate::swimlane::layout_flow_swimlane(
            crate::swimlane::FlowSwimlaneLayoutRequest {
                model: &model,
                render_context: &context,
                effective_config: &config,
                work_meter: Arc::clone(&work),
                measurer: &measurer,
                math_renderer: None,
                svg_label_sidecar: None,
                edge_style_plan: &edge_styles,
            },
        )?)
    };
    #[cfg(not(feature = "layout-swimlane"))]
    let swimlane: Option<(SwimlaneSvgLayout<'_>, FlowchartEdgeOwners)> = None;
    #[cfg(feature = "layout-swimlane")]
    let swimlane = swimlane.as_ref().map(|layout| SwimlaneSvgLayout {
        direction: layout.parts.0,
        nodes: &layout.parts.1,
        lanes: &layout.parts.2,
        edges: &layout.parts.3,
        edge_owners: &layout.edge_owners,
        has_canonical_routes: false,
    });
    #[cfg(not(feature = "layout-swimlane"))]
    let swimlane = swimlane.map(|(layout, _)| layout);
    assert!(delegated || swimlane.is_some());
    let order = Default::default();
    let fallback_owners = FlowchartEdgeOwners::from_semantic_indices([0]);
    let owners = swimlane
        .as_ref()
        .map_or(&fallback_owners, |layout| layout.edge_owners);
    let (nodes, edges, clusters) = if let Some(layout) = swimlane {
        crate::svg::project_swimlane_layout(
            layout.nodes,
            layout.edges,
            layout.lanes,
            layout.direction,
            false,
        )
    } else {
        let nodes = ["A", "B"]
            .into_iter()
            .enumerate()
            .map(|(index, id)| LayoutNode {
                id: id.into(),
                x: 100.0,
                y: 58.0 + 74.0 * index as f64,
                width: 72.0,
                height: 36.0,
                is_cluster: false,
                label_width: Some(50.0),
                label_height: Some(16.0),
            })
            .collect();
        let label = |y| LayoutLabel {
            x: 100.0,
            y,
            width: 50.0,
            height: 16.0,
        };
        let edges = vec![LayoutEdge {
            id: "A-B".into(),
            from: "A".into(),
            to: "B".into(),
            from_cluster: None,
            to_cluster: None,
            points: [58.0, 95.0, 132.0]
                .map(|y| LayoutPoint { x: 100.0, y })
                .to_vec(),
            label: Some(label(95.0)),
            start_label_left: None,
            start_label_right: None,
            end_label_left: None,
            end_label_right: None,
            start_marker: None,
            end_marker: None,
            stroke_dasharray: None,
        }];
        let clusters = vec![LayoutCluster {
            id: "lane".into(),
            x: 100.0,
            y: 90.0,
            width: 160.0,
            height: 172.0,
            diff: 0.0,
            offset_y: 0.0,
            title: "Team".into(),
            title_label: label(22.0),
            requested_dir: None,
            effective_dir: "TB".into(),
            padding: 8.0,
            title_margin_top: 0.0,
            title_margin_bottom: 0.0,
        }];
        (nodes, edges, clusters)
    };
    let sidecar = FlowchartSvgLabelSidecar::default();
    let route_contract = if swimlane.is_some() {
        FlowchartSvgRoute::Swimlane
    } else {
        FlowchartSvgRoute::Legacy
    };
    let node_view = swimlane.map_or(
        FlowchartNodeLayoutView::Flowchart {
            nodes: &nodes,
            clusters: &clusters,
            dom_node_order_by_root: &order,
            edge_owners: owners,
            solved_parents: None,
            dom: route_contract.dom(),
            uses_projected_edges: false,
            canonical: false,
        },
        |layout| FlowchartNodeLayoutView::Swimlane {
            nodes: layout.nodes,
            lanes: layout.lanes,
            edge_owners: owners,
            direction: layout.direction,
            canonical: false,
        },
    );
    let prepared_nodes = FlowchartPreparedNodes::prepare(
        &model,
        &context,
        &classes,
        node_view,
        &sidecar,
        &config,
        &theme,
        &render_config,
        &work,
        true,
    )?;
    let request = FlowchartSvgModelRequest {
        layout: FlowchartSvgLayout {
            nodes: &nodes,
            shape_geometries: &[],
            edges: &edges,
            edge_owners: owners,
            clusters: &clusters,
            dom_node_order_by_root: &order,
            route_contract,
        },
        swimlane_layout: swimlane,
        model: &model,
        render_context: &context,
        effective_config: &config,
        diagram_type: "swimlane",
        diagram_title: None,
        svg_label_sidecar: &sidecar,
        edge_style_plan: &edge_styles,
        prepared_theme: &theme,
        prepared_nodes: &prepared_nodes,
        render_config: &render_config,
    };
    let diagram_id = SvgId::new("swimlane-compact").unwrap();
    let operation = RuntimePolicy::deterministic().begin_operation().unwrap();
    let services = FlowchartSvgServices {
        diagram_id,
        root_viewport: RootViewportContext::new(DiagramFamilyId::SWIMLANE, diagram_id),
        operation: &operation,
        work_meter: &work,
        render_seed: 0,
        timing: RenderTiming::disabled(),
        measurer: &measurer,
        math_renderer: None,
        icon_registry: None,
        defer_palette_stylesheet: false,
        native_canvas: None,
        canvas_background: None,
        native_family_theme: None,
        edge_trace: None,
    };
    with_swimlane_compact_scene(
        request,
        &services,
        true,
        false,
        true,
        Default::default(),
        |scene, layers, id| {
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
            assert!(scene.groups.iter().any(|group| {
                group
                    .interaction
                    .is_some_and(|interaction| interaction.href == Some("./start"))
            }));
            assert!(!scene.groups.iter().any(|group| {
                group
                    .interaction
                    .is_some_and(|interaction| interaction.owner_id == "B")
            }));
            assert_eq!(scene.markers.len(), 1);
            write_svg_with_edge_layers(scene, id, &work, layers)
        },
    )
}

#[test]
fn paints_plain_delegated_layout_with_relative_navigation() {
    let svg = render(false, true).unwrap();
    assert!(svg.contains("Team") && svg.contains("send"));
    assert!(!svg.contains("foreignObject") && !svg.contains("<a "));
}

#[cfg(feature = "layout-swimlane")]
#[test]
fn paints_plain_native_swimlane_layout() {
    let svg = render(false, false).unwrap();
    assert!(svg.contains("Team") && svg.contains("send"));
    let (_, lane) = svg.split_once("data-scene-role=\"cluster\"").unwrap();
    let (lane, _) = lane.split_once("</g>").unwrap();
    assert_eq!(lane.matches("<rect ").count(), 2);
}

#[test]
fn rejects_html_without_visiting_scene() {
    assert!(matches!(
        render(true, true),
        Err(Error::UnsupportedSvgOutputProfile {
            reason: "swimlane HTML labels",
            ..
        })
    ));
}
