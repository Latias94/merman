use super::{
    ClassDiagramModel, ClassPreparedLabels, ClassRenderConfig, class_namespace_label,
    measured::{ShoalMeasurement, measure_for_shoal},
};
use crate::graph_layout::canonical::{CanonicalRoutes, CaptionClearance};
use crate::graph_layout::ir::{Direction, Endpoint};
use crate::graph_layout::placement::layered as placement;
use crate::layout_work::OperationLayoutWorkControl;
use crate::model::{
    Bounds, ClassDiagramLayout, ClassRenderItem, ClassRenderRoot, ClassRenderRootId,
    ClassRenderTree, LayoutCluster, LayoutEdge, LayoutLabel, LayoutNode, LayoutPoint,
};
use crate::{LayoutAdaptation, LayoutExecution, Result};
use merman_model::presentation::PresentationConfig;
use merman_render_graph::class::{ClassNamespaceLayoutIds, ClassNodeVisualPlan};
use merman_theme_contract::v2::EdgeStyle;

mod ports;
mod terminals;

pub(crate) fn layout(
    model: &ClassDiagramModel,
    config: &PresentationConfig,
    execution: &LayoutExecution<'_>,
    render: &ClassRenderConfig,
    visual: &ClassNodeVisualPlan,
    work: &mut OperationLayoutWorkControl,
) -> Result<(ClassDiagramLayout, ClassPreparedLabels, CanonicalRoutes)> {
    let settings = render.layout_settings();
    let theme = execution.native_family_theme();
    let namespace_layout_ids = ClassNamespaceLayoutIds::new(model);
    let (mut measured, labels) = measure_for_shoal(
        model,
        &namespace_layout_ids,
        config,
        execution.text_measurer(),
        execution.math_renderer(),
        render,
        theme.map(|theme| theme.form.edge_style),
        work,
    )?;
    let rough = crate::config::config_diagram_look(config).is_hand_drawn()
        || theme.is_some_and(|theme| theme.form.edge_style == EdgeStyle::Sketch);
    let shaft_outset = render.relation_stroke_width() / 2.0 + if rough { 0.75 } else { 0.0 };
    work.charge_adapter(measured.graph.edges.len())?;
    let edge_shaft_widths = work.try_filled(measured.graph.edges.len(), 2.0 * shaft_outset)?;
    let fit_width = execution.adaptation == LayoutAdaptation::FitWidth;
    let mut node_outsets = Vec::new();
    if fit_width {
        node_outsets = work.try_vec_with_capacity(measured.node_ids.len())?;
        let default_width = theme.map_or(1.3, |theme| theme.form.stroke_width);
        for &id in &measured.node_ids {
            work.charge_adapter(id.len())?;
            node_outsets.push([visual.node_stroke_outset(id, default_width); 2]);
        }
    }
    let viewport_x_outset = render.viewport_padding() + execution.canvas_padding();
    let solve = |measured: &ShoalMeasurement<'_>,
                 edge_ports: &[ports::PortHints],
                 locked_direction: Option<Direction>,
                 scratch: &mut merman_layout_shoal::LayoutScratch,
                 work: &mut OperationLayoutWorkControl| {
        placement::solve_with_scratch(
            &measured.graph,
            measured.node_ids.iter().copied(),
            measured.group_ids.iter().copied(),
            Some(execution),
            placement::Constraints {
                edge_ports,
                edge_shaft_widths: &edge_shaft_widths,
                adaptive_centered_titles: true,
                allow_turn: true,
                viewport_x_outset,
                fit_width_node_outsets: &node_outsets,
                locked_direction,
                ..Default::default()
            },
            scratch,
            work,
        )
    };
    let presized = ports::reserve_dense_terminal_faces(&mut measured, shaft_outset, work)?;
    let has_presized_faces = !presized.is_empty();
    let ((mut solved, seated), placement) = placement::with_scratch(
        Some(execution),
        measured.graph.groups.len(),
        placement::ScratchMode::Refine,
        |scratch| {
            let mut refine_ports = true;
            let (mut solved, mut placement) = match solve(&measured, &[], None, scratch, work) {
                Err(crate::Error::InvalidModel { .. }) if has_presized_faces => {
                    // Presizing may close a compound corridor. Use the second solve for the
                    // original geometry and seat its labels without another port trial.
                    presized.restore(&mut measured, work)?;
                    refine_ports = false;
                    solve(&measured, &[], None, scratch, work)?
                }
                result => result?,
            };
            let mut seated = false;
            if refine_ports {
                let mut edge_ports = ports::parallel_ports(
                    &measured.graph,
                    &measured.profiles,
                    &solved,
                    shaft_outset,
                    work,
                )?;
                let seats = if has_presized_faces && edge_ports.is_empty() {
                    Some(terminals::seat(
                        &measured.graph,
                        &mut solved,
                        shaft_outset,
                        true,
                        work,
                    )?)
                } else {
                    None
                };
                seated = seats.is_some();
                let mut resized = ports::ResizedFaces::default();
                ports::reserve_terminal_faces(
                    &mut measured,
                    &solved,
                    shaft_outset,
                    seats.as_deref(),
                    &mut edge_ports,
                    &mut resized,
                    work,
                )?;
                if !edge_ports.is_empty() {
                    let locked = fit_width.then_some(solved.direction);
                    match solve(&measured, &edge_ports, locked, scratch, work) {
                        Ok(result) => {
                            (solved, placement) = result;
                            seated = false;
                        }
                        Err(crate::Error::InvalidModel { .. }) => {
                            // The accepted route still uses the measurements from the first solve.
                            resized.restore(&mut measured, work)?;
                        }
                        Err(error) => return Err(error),
                    }
                }
            }
            Ok(((solved, seated), placement))
        },
    )?;
    if !seated {
        terminals::seat(&measured.graph, &mut solved, shaft_outset, false, work)?;
    }
    let graph = &measured.graph;
    let mut routes = CanonicalRoutes::from_solved(
        graph,
        &solved,
        &measured.profiles,
        |_| 0.0,
        measured.edge_ids.iter().map(|id| id.as_ref()),
        CaptionClearance::Avoid,
        work,
    )?;
    routes.placement = placement;
    routes.record_struck_group_titles(&solved, measured.group_ids.iter().copied());
    work.charge_adapter(work.checked_add(
        work.checked_add(graph.nodes.len(), graph.groups.len())?,
        work.checked_add(graph.edges.len(), solved.groups.len())?,
    )?)?;
    let mut nodes = work.try_vec_with_capacity(measured.node_ids.len())?;
    for (id, rect) in measured.node_ids.iter().copied().zip(solved.nodes) {
        let center = rect.center();
        let label = labels.node_label_metrics_by_id.get(id);
        nodes.push(LayoutNode {
            id: id.to_owned(),
            x: center.x,
            y: center.y,
            width: rect.width,
            height: rect.height,
            is_cluster: false,
            label_width: label.map(|metrics| metrics.0),
            label_height: label.map(|metrics| metrics.1),
        });
    }
    let mut clusters = work.try_vec_with_capacity(measured.group_ids.len())?;
    for (id, group) in measured.group_ids.iter().copied().zip(solved.groups) {
        let center = group.rect.center();
        let title_label = group.title.unwrap_or(LayoutLabel {
            x: center.x,
            y: group.rect.y,
            width: 0.0,
            height: 0.0,
        });
        clusters.push(LayoutCluster {
            id: id.to_owned(),
            x: center.x,
            y: center.y,
            width: group.rect.width,
            height: group.rect.height,
            diff: 0.0,
            offset_y: 0.0,
            title: class_namespace_label(model, namespace_layout_ids.semantic_id(id)).to_owned(),
            title_margin_top: title_label.y - title_label.height / 2.0 - group.rect.y,
            title_margin_bottom: settings.title_margin_bottom,
            title_label,
            effective_dir: match group.direction {
                Direction::Down => "TB",
                Direction::Up => "BT",
                Direction::Right => "LR",
                Direction::Left => "RL",
            }
            .into(),
            requested_dir: None,
            padding: settings.namespace_padding,
        });
    }
    let mut edges = work.try_vec_with_capacity(graph.edges.len())?;
    for ((id, relation), edge) in measured.edge_ids.iter().zip(&graph.edges).zip(solved.edges) {
        work.charge_adapter(edge.points.len())?;
        let from = measured.endpoint_id(relation.source);
        let to = measured.endpoint_id(relation.target);
        let mut points = work.try_vec_with_capacity(edge.points.len())?;
        points.extend(
            edge.points
                .into_iter()
                .map(|p| LayoutPoint { x: p.x, y: p.y }),
        );
        edges.push(LayoutEdge {
            id: id.to_string(),
            from: from.to_owned(),
            to: to.to_owned(),
            from_cluster: matches!(relation.source, Endpoint::Group(_)).then(|| from.to_owned()),
            to_cluster: matches!(relation.target, Endpoint::Group(_)).then(|| to.to_owned()),
            points,
            label: edge.label,
            start_label_left: None,
            start_label_right: edge.start_label,
            end_label_left: edge.end_label,
            end_label_right: None,
            start_marker: None,
            end_marker: None,
            stroke_dasharray: None,
        });
    }
    let mut cluster_ids = work.try_vec_with_capacity(clusters.len())?;
    cluster_ids.extend(clusters.iter().map(|group| group.id.clone()));
    let mut edge_ids = work.try_vec_with_capacity(edges.len())?;
    edge_ids.extend(edges.iter().map(|edge| edge.id.clone()));
    let mut items = work.try_vec_with_capacity(nodes.len())?;
    items.extend(
        nodes
            .iter()
            .map(|node| ClassRenderItem::Node(node.id.clone())),
    );
    let mut roots = work.try_vec_with_capacity(1)?;
    let mut root = ClassRenderRoot {
        namespace_id: None,
        cluster_ids,
        edge_ids,
        items,
    };
    root.order_namespace_backgrounds(
        |index| graph.groups[index].parent.map(|parent| parent as usize),
        Some(work),
    )?;
    roots.push(root);
    let render_tree = ClassRenderTree {
        roots,
        top: ClassRenderRootId(0),
    };
    let bounds = (!nodes.is_empty() || !clusters.is_empty()).then_some(Bounds {
        min_x: 0.0,
        min_y: 0.0,
        max_x: solved.bounds.width,
        max_y: solved.bounds.height,
    });
    work.finish()?;
    Ok((
        ClassDiagramLayout {
            nodes,
            edges,
            clusters,
            bounds,
            uses_elk_adapter_dom: false,
            class_label_plans_by_id: labels.class_label_plans_by_id,
            render_tree,
        },
        labels.prepared_labels,
        routes,
    ))
}

#[cfg(test)]
mod tests {
    use crate::environment::RenderEnvironment;
    use crate::{LayoutAdaptation, LayoutOptions, RenderResourcePolicy};
    use merman_core::{MermaidEngine, ParseOptions};

    fn parse(source: &str) -> merman_model::presentation::PresentationDiagram {
        MermaidEngine::new()
            .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
            .unwrap()
            .unwrap()
            .into_presentation()
    }

    #[test]
    fn class_shoal_turns_a_wide_lr_chain_below_the_fit_width_breakpoint() {
        let parsed = parse(
            "---\nconfig: {layout: shoal, look: classic}\n---\nclassDiagram\n  direction LR\n  \
             OrderService --> PaymentGateway\n  PaymentGateway --> InventoryService\n  \
             InventoryService --> NotificationClient\n  NotificationClient --> AccountingLedger",
        );
        let layout = |width| {
            let options = LayoutOptions::headless_svg_defaults()
                .with_adaptation(LayoutAdaptation::FitWidth)
                .with_container_size(width, 600.0);
            let session = RenderEnvironment::deterministic().begin_session().unwrap();
            let prepared = crate::family::prepare(&parsed, &options, session).unwrap();
            let geometry = prepared.layout_geometry_json().unwrap();
            let nodes = geometry["layout"]["ClassDiagramV2"]["nodes"]
                .as_array()
                .unwrap();
            let center = |id| {
                let node = nodes.iter().find(|node| node["id"] == id).unwrap();
                (node["x"].as_f64().unwrap(), node["y"].as_f64().unwrap())
            };
            (
                center("OrderService"),
                center("AccountingLedger"),
                prepared.layout_adaptation().unwrap(),
            )
        };
        let ((x1, y1), (x2, y2), _) = layout(900.0);
        assert!(x2 - x1 > (y2 - y1).abs());
        let ((x1, y1), (x2, y2), observation) = layout(320.0);
        assert!(y2 - y1 > (x2 - x1).abs());
        assert!(!observation.overflowed(), "{observation:?}");
    }

    #[test]
    #[cfg(feature = "parity-svg")]
    fn class_shoal_fit_width_port_refinement_avoids_redundant_multi_orientation_solves() {
        // Three labeled parallel relations trigger `ports::parallel_ports` and dense terminal
        // multiplicity labels trigger `ports::reserve_terminal_faces`, exercising the Solve 3
        // port-refinement path under FitWidth.
        let source = r#"---
config:
  layout: shoal
---
classDiagram
  direction TB
  class OrderService {
    +createOrder(userId, items)
    +cancelOrder(orderId)
    +refundOrder(orderId)
  }
  class PaymentGateway {
    +authorize(amount)
    +capture(txId)
    +void(txId)
  }
  class InventoryService {
    +reserve(sku, qty)
    +release(sku, qty)
  }
  class NotificationClient {
    +sendEmail(to, body)
    +sendSms(phone, body)
  }
  OrderService "1" --> "0..*" PaymentGateway : authorize
  OrderService "1" --> "0..*" PaymentGateway : capture
  OrderService "1" --> "0..*" PaymentGateway : refund
  OrderService "1" --> "1..*" InventoryService : reserve
  OrderService "1" --> "0..*" NotificationClient : notify
"#;
        let parsed = parse(source);

        for width in [900.0_f64, 360.0_f64] {
            let session = RenderEnvironment::deterministic()
                .with_resource_policy(RenderResourcePolicy::interactive())
                .begin_session()
                .unwrap();
            let options = LayoutOptions::headless_svg_defaults()
                .with_adaptation(LayoutAdaptation::FitWidth)
                .with_container_size(width, 600.0);
            let prepared = crate::family::prepare(&parsed, &options, session).unwrap();
            let rendered = prepared
                .render_svg(&Default::default(), &Default::default())
                .unwrap();
            let (svg, report) = rendered.into_completion().into_output_and_report();
            assert!(svg.contains("<svg"), "expected valid SVG for width {width}");
            assert!(
                svg.contains("OrderService")
                    && svg.contains("PaymentGateway")
                    && svg.contains("authorize")
                    && svg.contains("refund"),
                "expected class boxes and parallel edge labels for width {width}"
            );
            assert!(report.session_report().layout_work_units() > 0);
        }
    }

    #[test]
    fn locked_direction_fit_width_runs_a_single_shot_solve() {
        use crate::family::FamilyExecutionView;
        use crate::graph_layout::ir::{
            Direction, Endpoint, Marker, MeasuredEdge, MeasuredGraph, MeasuredNode, RoutingStyle,
            Size,
        };
        use crate::graph_layout::placement::layered;
        use crate::layout_backend::GraphLayoutBackend;
        use crate::layout_work::OperationLayoutWorkControl;
        use crate::resources::OperationWorkMeter;
        use crate::{DiagramFamilyId, LayoutExecution};
        use std::sync::Arc;

        let size = Size {
            width: 140.0,
            height: 60.0,
        };
        let graph = MeasuredGraph {
            direction: Direction::Right,
            routing: RoutingStyle::Orthogonal,
            node_spacing: 44.0,
            rank_spacing: 48.0,
            component_spacing: 50.0,
            inherit_crossed_group_direction: true,
            nodes: (0..6)
                .map(|seq| MeasuredNode::new(size, seq, None))
                .collect(),
            groups: Vec::new(),
            edges: (0..5)
                .map(|i| MeasuredEdge {
                    source: Endpoint::Node(i),
                    target: Endpoint::Node(i + 1),
                    min_rank_span: 1,
                    weight: 1.0,
                    label: None,
                    start_label: None,
                    end_label: None,
                    start_marker: Marker::default(),
                    end_marker: Marker::default(),
                })
                .collect(),
        };
        let node_ids = ["N0", "N1", "N2", "N3", "N4", "N5"];

        let run = |locked_direction| {
            let session = RenderEnvironment::deterministic()
                .with_resource_policy(RenderResourcePolicy::unbounded_for_trusted_input())
                .begin_session()
                .unwrap();
            let options = LayoutOptions::headless_svg_defaults()
                .with_adaptation(LayoutAdaptation::FitWidth)
                .with_container_size(320.0, 600.0);
            let family = FamilyExecutionView::for_test(
                &session,
                DiagramFamilyId::CLASS,
                GraphLayoutBackend::Shoal,
            );
            let execution = LayoutExecution::new(&options, family, None);
            let meter = Arc::new(OperationWorkMeter::new(
                RenderResourcePolicy::unbounded_for_trusted_input(),
            ));
            let mut work = OperationLayoutWorkControl::new(Arc::clone(&meter));
            let (solved, placement) = layered::solve(
                &graph,
                node_ids.iter().copied(),
                std::iter::empty(),
                Some(&execution),
                layered::Constraints {
                    allow_turn: true,
                    locked_direction,
                    ..Default::default()
                },
                &mut work,
            )
            .unwrap();
            work.finish().unwrap();
            (solved, placement, meter.used())
        };

        let (adaptive, _, adaptive_work) = run(None);
        let (locked, locked_placement, locked_work) = run(Some(adaptive.direction));
        assert_eq!(locked.direction, adaptive.direction);
        assert!(locked_placement.adaptation.is_some());
        assert!(
            locked_work < adaptive_work,
            "locked single-shot FitWidth ({locked_work}) should spend strictly less work than multi-trial FitWidth ({adaptive_work})"
        );
    }
}
