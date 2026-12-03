//! Map prepared Swimlane labels and ownership to one shared rank grid.

use super::prepare::{normalize_direction, synthetic_node};
use super::working::{WorkingLayout, WorkingNode, WorkingNodeKind};
use crate::flowchart::{
    FlowchartShape, FlowchartSvgLabelOwner, FlowchartSvgLabelSidecarBuilder,
    resolve_flowchart_shape,
};
use crate::graph_layout::axis_clearance::AxisClearance;
use crate::graph_layout::contour::{ShapePortProfile, shoal_contour};
use crate::graph_layout::ir::{
    Axis, Direction, Endpoint, MeasuredEdge, MeasuredGraph, MeasuredGroup, MeasuredNode,
    RoutePoint, RoutingStyle, Side, Size, SolvedGraph, TitlePosition,
};
use crate::graph_layout::placement::layered as placement;
use crate::graph_layout::route_paint::{
    ObstacleOwner, group_lead_side, marker_bounds, marker_obstacle,
};
use crate::graph_layout::{AxisRoutes, RouteContract, RouteTopology};
use crate::layout_frame::GraphPlacement;
use crate::layout_work::OperationLayoutWorkControl;
use crate::model::{LayoutNode, LayoutPoint, SwimlaneDirection, SwimlaneTitleRect};
use crate::{Error, LayoutAdaptation, LayoutAdaptationObservation, LayoutExecution, Result};
use merman_layout_shoal::RankConstraint;
use merman_model::presentation::PresentationConfig;
#[cfg(test)]
use merman_render_core::graph_layout::contour::Outline;
use merman_render_core::graph_layout::shoal::project_endpoint;
use merman_render_core::route_types::Marker;
use merman_render_flow::cluster_shell::cluster_container_radius;
use merman_render_flow::cluster_shell::swimlane::measure_shell_stroke_outsets;
use merman_render_flow::edge_labels::SwimlaneLabelBacking;
use merman_render_flow::layout_config::FlowchartConfigView;
use merman_render_flow::node_geometry::contour as flow_contour;
use merman_render_flow::projection::{FlowchartEdgeKey, ProjectedFlowchartEdge};
use merman_render_flow::style::FlowchartFitWidthNodeStrokes;
use merman_render_flow::swimlane::CanonicalFlowSwimlaneInput;
use merman_render_flow::theme::FlowchartPreparedTheme;
use merman_theme_contract::v2::MarkerStyle;
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::HashMap;

mod columns;

#[derive(Clone, Debug)]
pub(crate) struct SwimlaneShoal {
    pub(crate) routes: RouteContract,
    pub(crate) placement: GraphPlacement,
}

struct Bindings {
    node_slots: Vec<usize>,
    group_slots: Vec<usize>,
    profiles: Vec<ShapePortProfile>,
    markers: Vec<(Marker, Marker)>,
    shaft_widths: Vec<f64>,
    edge_stroke_outset: f64,
    node_stroke_outsets: Vec<[f64; 2]>,
    shell_stroke_outsets: Vec<f64>,
    flow_relative_nodes: Vec<(usize, Axis)>,
    rank_constraints: Vec<RankConstraint>,
}

struct FitWidthViewport {
    base_insets: [f64; 2],
    canvas_padding: f64,
    trial_outset: f64,
    trial_node_outsets: Vec<[f64; 2]>,
}

impl FitWidthViewport {
    fn new(
        config: &FlowchartConfigView<'_, PresentationConfig>,
        theme: &FlowchartPreparedTheme,
        execution: &LayoutExecution<'_>,
        bindings: &Bindings,
        header: [f64; 2],
        work: &mut OperationLayoutWorkControl,
    ) -> Result<Self> {
        let base_insets = merman_render_flow::document::shoal_viewport_x_insets(
            theme,
            config,
            false,
            bindings.edge_stroke_outset,
        );
        let canvas_padding = execution
            .family
            .session()
            .native_theme()
            .map_or(0.0, |theme| theme.resolved().canvas().padding_px);
        work.charge_adapter(bindings.shell_stroke_outsets.len())?;
        let shell_outset = bindings
            .shell_stroke_outsets
            .iter()
            .copied()
            .fold(0.0, f64::max);
        let trial_insets = [
            base_insets[0].max(shell_outset) + header[0],
            base_insets[1].max(shell_outset) + header[1],
        ];
        let trial_outset = canvas_padding + trial_insets[0].midpoint(trial_insets[1]);
        work.charge_adapter(bindings.node_stroke_outsets.len())?;
        let mut trial_node_outsets = Vec::new();
        for (slot, &[before, after]) in bindings.node_stroke_outsets.iter().enumerate() {
            let residual = [
                (before - trial_insets[0]).max(0.0),
                (after - trial_insets[1]).max(0.0),
            ];
            if residual != [0.0; 2] {
                if trial_node_outsets.is_empty() {
                    trial_node_outsets =
                        work.try_filled(bindings.node_stroke_outsets.len(), [0.0; 2])?;
                }
                trial_node_outsets[slot] = residual;
            }
        }
        Ok(Self {
            base_insets,
            canvas_padding,
            trial_outset,
            trial_node_outsets,
        })
    }

    fn observed_width(
        &self,
        solved: &SolvedGraph,
        [left, right]: [f64; 2],
        bindings: &Bindings,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<f64> {
        if solved.nodes.is_empty() && solved.groups.is_empty() {
            return Ok(0.0);
        }
        let mut left = left - self.base_insets[0];
        let mut right = right + self.base_insets[1];
        work.charge_adapter(bindings.shell_stroke_outsets.len())?;
        for (group, &stroke) in solved.groups.iter().zip(&bindings.shell_stroke_outsets) {
            let rect = group.rect;
            if stroke > 0.0 && rect.width > 0.0 && rect.height > 0.0 {
                left = left.min(rect.x - stroke);
                right = right.max(rect.x + rect.width + stroke);
            }
        }
        work.charge_adapter(bindings.node_stroke_outsets.len())?;
        for (node, &[before, after]) in solved.nodes.iter().zip(&bindings.node_stroke_outsets) {
            left = left.min(node.x - before);
            right = right.max(node.x + node.width + after);
        }
        let width = right - left + 2.0 * self.canvas_padding;
        if !width.is_finite() {
            return Err(work.record_arithmetic_overflow().into());
        }
        Ok(width)
    }
}

type PaintInputs<'a> = (
    Option<&'a FlowchartSvgLabelSidecarBuilder>,
    &'a crate::svg::FlowchartEdgeStylePlan,
    &'a FlowchartPreparedTheme,
);

#[derive(Clone, Copy)]
struct PaintMetrics {
    markers: MarkerStyle,
    container_radius: Option<f64>,
    label_backing: SwimlaneLabelBacking,
}

fn direction(value: SwimlaneDirection) -> Direction {
    match value {
        SwimlaneDirection::Tb => Direction::Down,
        SwimlaneDirection::Bt => Direction::Up,
        SwimlaneDirection::Lr => Direction::Right,
        SwimlaneDirection::Rl => Direction::Left,
    }
}

fn swimlane_direction(value: Direction) -> SwimlaneDirection {
    match value {
        Direction::Down => SwimlaneDirection::Tb,
        Direction::Up => SwimlaneDirection::Bt,
        Direction::Right => SwimlaneDirection::Lr,
        Direction::Left => SwimlaneDirection::Rl,
    }
}

fn index(value: usize, work: &OperationLayoutWorkControl) -> Result<u32> {
    u32::try_from(value).map_err(|_| work.record_arithmetic_overflow().into())
}

fn invalid_endpoint(id: &str) -> Error {
    Error::InvalidModel {
        message: format!("No measured Swimlane endpoint for `{id}`"),
    }
}

pub(super) fn solve(
    input: CanonicalFlowSwimlaneInput<'_, '_>,
    effective_config: &PresentationConfig,
    routing: RoutingStyle,
    execution: &LayoutExecution<'_>,
    paint: PaintInputs<'_>,
    diagram_title: Option<&str>,
) -> Result<SwimlaneShoal> {
    OperationLayoutWorkControl::scope(execution.work_meter(), |work| {
        solve_with_work(
            input,
            effective_config,
            routing,
            execution,
            paint,
            diagram_title,
            work,
        )
    })
}

fn solve_with_work(
    input: CanonicalFlowSwimlaneInput<'_, '_>,
    effective_config: &PresentationConfig,
    routing: RoutingStyle,
    execution: &LayoutExecution<'_>,
    (labels, edge_styles, theme): PaintInputs<'_>,
    diagram_title: Option<&str>,
    work: &mut OperationLayoutWorkControl,
) -> Result<SwimlaneShoal> {
    let native = theme.native.as_ref();
    let config_view = FlowchartConfigView::new(effective_config);
    let fit_width = execution.adaptation == LayoutAdaptation::FitWidth;
    let metrics = PaintMetrics {
        markers: native.map_or(MarkerStyle::Classic, |theme| theme.form.marker_style),
        container_radius: native.map(|theme| theme.form.container_radius),
        label_backing: SwimlaneLabelBacking::resolve(
            native,
            &theme.compatibility.edge_label_background,
            config_view.effective_html_labels(),
        ),
    };
    let (graph, columns, bindings) = measure(
        &input,
        effective_config,
        routing,
        (labels, edge_styles, theme),
        metrics,
        fit_width,
        work,
    )?;
    let CanonicalFlowSwimlaneInput {
        working,
        render_model: view,
        visible_edges,
        spacing,
        ..
    } = input;
    let ids = |&slot: &usize| working.nodes[slot].id.as_str();
    let edge_ports = columns.edge_ports(&graph, work)?;
    let viewport = fit_width
        .then(|| {
            let width = columns.horizontal_header_width;
            let header = match working.direction {
                SwimlaneDirection::Lr => [width, 0.0],
                SwimlaneDirection::Rl => [0.0, width],
                _ => [0.0; 2],
            };
            FitWidthViewport::new(&config_view, theme, execution, &bindings, header, work)
        })
        .transpose()?;
    let (mut solved, mut placement) = placement::solve(
        &graph,
        bindings.node_slots.iter().map(ids),
        bindings.group_slots.iter().map(ids),
        Some(execution),
        placement::Constraints {
            flow_relative_nodes: &bindings.flow_relative_nodes,
            lane_order: &columns.order,
            lane_boundaries: &columns.boundaries,
            edge_ports: &edge_ports,
            edge_shaft_widths: &bindings.shaft_widths,
            rank_constraints: &bindings.rank_constraints,
            resolved_spacing: Some(spacing),
            viewport_x_outset: viewport
                .as_ref()
                .map_or(0.0, |viewport| viewport.trial_outset),
            fit_width_node_outsets: viewport
                .as_ref()
                .map(|viewport| viewport.trial_node_outsets.as_slice())
                .unwrap_or_default(),
            capture_ranks: true,
            // Pool header minima were apportioned to the child columns on the authored axis.
            allow_turn: !columns.has_expanded_shells(),
            ..Default::default()
        },
        work,
    )?;
    drop(graph);
    let extent = columns.restore_shells(&mut solved, work)?;
    if let (Some(observation), Some(viewport)) = (placement.adaptation, viewport) {
        let mut width = viewport.observed_width(&solved, extent, &bindings, work)?;
        if let Some(title) = diagram_title
            .map(str::trim)
            .filter(|title| !title.is_empty())
        {
            let title_style = merman_render_flow::document::diagram_title_style(
                native,
                &config_view.font_family(),
            );
            let title_width = merman_render_flow::document::shoal_title_viewport_width(
                title,
                &title_style,
                observation.requested_width(),
                config_view.render_diagram_padding() + viewport.canvas_padding,
                execution.text_measurer(),
                work,
            )?;
            width = width.max(title_width);
        }
        placement.adaptation = Some(LayoutAdaptationObservation::fit_width(
            observation.requested_width(),
            width,
        ));
    }
    let routes = bindings.project(
        working,
        solved,
        view.edges.len(),
        visible_edges,
        metrics,
        work,
    )?;
    Ok(SwimlaneShoal { routes, placement })
}

fn is_lane_shell(node: &WorkingNode) -> bool {
    matches!(node.shape.as_str(), "pool" | "swimlane") || node.parent_id.is_none()
}

fn measure(
    input: &CanonicalFlowSwimlaneInput<'_, '_>,
    effective_config: &PresentationConfig,
    routing: RoutingStyle,
    (labels, edge_styles, theme): PaintInputs<'_>,
    metrics: PaintMetrics,
    fit_width: bool,
    work: &mut OperationLayoutWorkControl,
) -> Result<(MeasuredGraph, columns::Columns, Bindings)> {
    let working = &*input.working;
    let view = &input.render_model;
    let visible_edges = input.visible_edges;
    let [node_spacing, rank_spacing] = input.spacing.map(|metric| metric.value);
    work.charge_adapter(working.nodes.len())?;
    let flow = direction(working.direction);
    let horizontal = matches!(flow, Direction::Left | Direction::Right);
    let faces = if horizontal {
        [Side::Left, Side::Top]
    } else {
        [Side::Top, Side::Left]
    };
    let mut node_slots = Vec::new();
    let mut group_slots = Vec::new();
    let mut endpoints: FxHashMap<_, _> = work.try_hash_map(working.nodes.len())?;
    for (slot, node) in working.nodes.values().enumerate() {
        let endpoint = match node.kind {
            WorkingNodeKind::Content => {
                let id = index(node_slots.len(), work)?;
                node_slots.push(slot);
                Endpoint::Node(id)
            }
            WorkingNodeKind::Group => {
                let id = index(group_slots.len(), work)?;
                group_slots.push(slot);
                Endpoint::Group(id)
            }
            _ => continue,
        };
        work.charge_adapter(node.id.len())?;
        endpoints.insert(node.id.as_str(), endpoint);
    }
    let group_of = |id: &str| match endpoints.get(id) {
        Some(&Endpoint::Group(group)) => Ok(group),
        _ => Err(invalid_endpoint(id)),
    };
    let parent = |id: Option<&str>| id.map(group_of).transpose();
    let mut authored_order = work.try_filled(group_slots.len(), usize::MAX)?;
    for (ordinal, id) in working.top_lane_order.iter().enumerate() {
        work.charge_adapter(1)?;
        authored_order[group_of(id)? as usize] = ordinal;
    }
    let mut columns =
        columns::Columns::new(&group_slots, working, parent, authored_order, flow, work)?;
    let expanded_shells = columns.has_expanded_shells();
    let mut graph = MeasuredGraph {
        direction: flow,
        routing,
        node_spacing,
        rank_spacing,
        component_spacing: node_spacing,
        inherit_crossed_group_direction: false,
        nodes: work.try_vec_with_capacity(node_slots.len())?,
        groups: work.try_vec_with_capacity(group_slots.len())?,
        edges: work.try_vec_with_capacity(visible_edges.len())?,
    };
    for (id, &slot) in group_slots.iter().enumerate() {
        work.charge_adapter(1)?;
        let node = &working.nodes[slot];
        let is_column = columns.is_column(id);
        let mut title = (node.label_width > 0.0 && node.label_height > 0.0).then_some(Size {
            width: node.label_width,
            height: node.label_height,
        });
        if is_lane_shell(node)
            && horizontal
            && let Some(title) = &mut title
        {
            std::mem::swap(&mut title.width, &mut title.height);
        }
        let padding = node.padding.max(0.0);
        let mut insets = kurbo::Insets::uniform(padding);
        if !is_column && let Some(title) = title {
            insets.y0 += title.height;
        }
        graph.groups.push(MeasuredGroup {
            seq: index(slot, work)?,
            parent: columns.solver_parent(id),
            direction: node
                .requested_dir
                .as_deref()
                .map(|name| direction(normalize_direction(Some(name)))),
            padding: insets,
            min_size: if !is_column || expanded_shells {
                title.map_or_else(Size::default, |title| Size {
                    width: title.width + padding * 2.0,
                    height: title.height + padding * 2.0,
                })
            } else {
                Size::default()
            },
            title,
            title_position: TitlePosition::TopCenter,
        });
    }

    let mut source_nodes: HashMap<_, _> = work.try_hash_map(view.nodes.len())?;
    source_nodes.extend(
        view.nodes
            .iter()
            .enumerate()
            .map(|(ordinal, node)| (node.id.as_str(), (node, ordinal))),
    );
    let mut group_ordinals: HashMap<_, _> = work.try_hash_map(view.subgraphs.len())?;
    group_ordinals.extend(
        view.subgraphs
            .iter()
            .enumerate()
            .rev()
            .map(|(ordinal, group)| (group.id.as_str(), ordinal)),
    );
    let shell_stroke_outsets = if fit_width {
        let sources = group_slots.iter().map(|&slot| {
            let group = &working.nodes[slot];
            is_lane_shell(group).then(|| {
                group_ordinals
                    .get(group.id.as_str())
                    .map(|&ordinal| view.effective_subgraph_css(ordinal, &view.subgraphs[ordinal]))
                    .unwrap_or_default()
            })
        });
        measure_shell_stroke_outsets(view, sources, theme.compatibility.look, work)?
    } else {
        Vec::new()
    };
    let neo = crate::config::mermaid_config_diagram_look(effective_config).is_neo();
    let configured_radius =
        crate::config::config_f64(effective_config, &["themeVariables", "radius"])
            .map(|radius| (radius.max(0.0), radius.max(0.0)));
    let process_radius = (neo
        && effective_config.explicit_config_owns_path("themeVariables.radius"))
    .then_some(configured_radius)
    .flatten();
    let mut node_strokes = fit_width
        .then(|| FlowchartFitWidthNodeStrokes::new(&view.class_defs, &theme.compatibility));
    let mut node_stroke_outsets = Vec::new();
    let mut profiles = work.try_vec_with_capacity(node_slots.len())?;
    let mut flow_relative_nodes = Vec::new();
    for &slot in &node_slots {
        work.charge_adapter(1)?;
        let node = &working.nodes[slot];
        let parent = parent(node.parent_id.as_deref())?;
        let authored = source_nodes.get(node.id.as_str()).copied();
        let owner = if node.shape == "collapsedGroup" {
            group_ordinals
                .get(node.id.as_str())
                .map(|&index| view.nodes.len() + index)
        } else {
            authored.map(|(_, ordinal)| ordinal)
        };
        let mut synthetic;
        let source = if node.shape != "collapsedGroup"
            && let Some((source, _)) = authored
        {
            source
        } else {
            synthetic = synthetic_node(&node.id, &node.label, Some(&node.label_type), &node.shape);
            if fit_width
                && node.shape == "collapsedGroup"
                && let Some(&ordinal) = group_ordinals.get(node.id.as_str())
            {
                let (classes, styles) =
                    view.effective_subgraph_css(ordinal, &view.subgraphs[ordinal]);
                work.charge_adapter(work.checked_add(classes.len(), styles.len())?)?;
                synthetic.classes.extend_from_slice(classes);
                synthetic.styles.extend_from_slice(styles);
            }
            &synthetic
        };
        let geometry = labels.zip(owner).and_then(|(labels, owner)| {
            labels.measured_node_geometry(FlowchartSvgLabelOwner::SwimlaneNode(owner))
        });
        let shape = resolve_flowchart_shape(&node.shape)?;
        if shape == FlowchartShape::ForkJoin {
            let axis = if horizontal {
                Axis::Horizontal
            } else {
                Axis::Vertical
            };
            flow_relative_nodes.try_reserve(1).map_err(|_| {
                work.map_shoal_error(merman_layout_shoal::LayoutError::AllocationLimit)
            })?;
            flow_relative_nodes.push((graph.nodes.len(), axis));
        }
        let radii = match shape {
            FlowchartShape::Process => process_radius,
            FlowchartShape::RoundedRectangle => configured_radius,
            _ => None,
        };
        let profile = if shape == FlowchartShape::Diamond {
            flow_contour::decision(node.width, node.height)
        } else {
            flow_contour::from_paint_metrics(
                source,
                &LayoutNode {
                    id: String::new(),
                    x: 0.0,
                    y: 0.0,
                    width: node.width,
                    height: node.height,
                    is_cluster: false,
                    label_width: Some(node.label_width),
                    label_height: Some(node.label_height),
                },
                node.padding,
                neo,
                geometry,
                radii,
            )?
        };
        let size = Size {
            width: node.width,
            height: node.height,
        };
        if let Some(strokes) = &mut node_strokes
            && let Some(pen) =
                strokes.authored_pen(source, shape, |units| work.charge_adapter(units))?
        {
            if node_stroke_outsets.is_empty() {
                work.charge_adapter(node_slots.len())?;
                node_stroke_outsets = work.try_filled(node_slots.len(), [0.0; 2])?;
            }
            node_stroke_outsets[graph.nodes.len()] = flow_contour::horizontal_stroke_outsets(
                profile.outline(),
                &pen,
                size.width,
                &mut |units| work.charge_adapter(units),
            )?;
        }
        graph.nodes.push(MeasuredNode {
            size,
            contour: if shape == FlowchartShape::Stadium {
                merman_layout_shoal::ShapeContourHint::Stadium
            } else {
                shoal_contour(&profile, size)
            },
            seq: index(slot, work)?,
            parent,
            port_span: Some(profile.port_span(faces[0])),
            perpendicular_port_span: Some(profile.port_span(faces[1])),
            anchor_y: profile.anchor_y(),
        });
        profiles.push(profile);
    }
    columns.reserve_shell_titles(&mut graph, work)?;
    let endpoint = |id: &str| {
        endpoints
            .get(id)
            .copied()
            .ok_or_else(|| invalid_endpoint(id))
    };
    work.charge_adapter(input.rank_edges.len())?;
    let mut rank_constraints = work.try_vec_with_capacity(input.rank_edges.len())?;
    for (_, edge) in input.rank_edges {
        work.charge_adapter(0)?;
        rank_constraints.push(RankConstraint::new(
            project_endpoint(endpoint(edge.from)?),
            project_endpoint(endpoint(edge.to)?),
            index(edge.semantic.length.max(1), work)?,
        ));
    }
    let mut markers = work.try_vec_with_capacity(visible_edges.len())?;
    let mut shaft_widths = work.try_vec_with_capacity(visible_edges.len())?;
    let mut widest_shaft = 0.0_f64;
    let compatibility = &theme.compatibility;
    let edge_clearance = merman_layout_shoal::Spacing::default().edge;
    for ((key, edge), binding) in visible_edges.iter().zip(&working.original_edges) {
        work.charge_adapter(1)?;
        let label = binding.label_node_id.as_ref().map(|id| &working.nodes[id]);
        let paint =
            edge_styles.themed_marker_metrics_for(*key, edge.semantic, neo, metrics.markers)?;
        markers.push(paint);
        let (start_marker, end_marker) =
            edge_styles.reserve_marker_stroke(*key, edge.semantic, neo, paint)?;
        let shaft_outset = edge_styles.stroke_outset_for(*key)?.unwrap_or_default();
        widest_shaft = widest_shaft.max(shaft_outset);
        let width = 2.0 * shaft_outset;
        let classic_width = if compatibility.look.is_hand_drawn() {
            1.0
        } else if edge.semantic.stroke.as_deref() == Some("thick") {
            3.5
        } else {
            f64::from(compatibility.node_stroke_width)
        };
        let use_classic_clearance =
            theme.native.is_none() && width == classic_width && width <= edge_clearance;
        shaft_widths.push(if use_classic_clearance { 0.0 } else { width });
        graph.edges.push(MeasuredEdge {
            source: endpoint(edge.from)?,
            target: endpoint(edge.to)?,
            min_rank_span: index(edge.semantic.length.max(1), work)?,
            weight: 1.0,
            label: label.map(|label| {
                let bounds = metrics
                    .label_backing
                    .footprint(kurbo::Rect::from_origin_size(
                        (0.0, 0.0),
                        (label.label_width, label.label_height),
                    ));
                Size {
                    width: bounds.width(),
                    height: bounds.height(),
                }
            }),
            start_label: None,
            end_label: None,
            start_marker,
            end_marker,
        });
    }
    // Ordinary strokes fit in the lane router's existing edge clearance. A broad shaft
    // needs more room around the caption slot before the lane columns are packed.
    let reserve = (widest_shaft - edge_clearance * 0.5).max(0.0);
    if reserve > 0.0 {
        work.charge_adapter(graph.edges.len())?;
        for label in graph
            .edges
            .iter_mut()
            .filter_map(|edge| edge.label.as_mut())
        {
            label.width += 2.0 * reserve;
            label.height += 2.0 * reserve;
        }
    }
    prefer_lane_chains(&graph.nodes, &mut graph.edges, work)?;
    Ok((
        graph,
        columns,
        Bindings {
            node_slots,
            group_slots,
            profiles,
            markers,
            shaft_widths,
            edge_stroke_outset: widest_shaft,
            node_stroke_outsets,
            shell_stroke_outsets,
            flow_relative_nodes,
            rank_constraints,
        },
    ))
}

fn prefer_lane_chains(
    nodes: &[MeasuredNode],
    edges: &mut [MeasuredEdge],
    work: &mut OperationLayoutWorkControl,
) -> Result<()> {
    let lane_link = |edge: &MeasuredEdge| {
        let (Endpoint::Node(source), Endpoint::Node(target)) = (edge.source, edge.target) else {
            return None;
        };
        let (source, target) = (source as usize, target as usize);
        (source != target && nodes[source].parent == nodes[target].parent)
            .then_some((source, target))
    };
    work.charge_adapter(nodes.len())?;
    let mut counts = work.try_filled(nodes.len(), [0_u8; 2])?;
    for edge in edges.iter() {
        work.charge_adapter(1)?;
        if let Some((source, target)) = lane_link(edge) {
            counts[source][0] = counts[source][0].saturating_add(1);
            counts[target][1] = counts[target][1].saturating_add(1);
        }
    }
    for edge in edges {
        work.charge_adapter(1)?;
        if let Some((source, target)) = lane_link(edge)
            && counts[source][0] == 1
            && counts[target][1] == 1
        {
            // Preserve the lane's unbranched flow when ordering it with cross-lane handoffs.
            edge.weight = 4.0;
        }
    }
    Ok(())
}

impl Bindings {
    fn project(
        self,
        working: &mut WorkingLayout,
        mut solved: SolvedGraph,
        semantic_edge_count: usize,
        visible_edges: &[(FlowchartEdgeKey, ProjectedFlowchartEdge<'_>)],
        metrics: PaintMetrics,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<RouteContract> {
        let Self {
            node_slots,
            group_slots,
            mut profiles,
            markers,
            flow_relative_nodes,
            ..
        } = self;
        let turned = direction(working.direction) != solved.direction;
        working.direction = swimlane_direction(solved.direction);
        let horizontal = matches!(
            working.direction,
            SwimlaneDirection::Lr | SwimlaneDirection::Rl
        );
        work.charge_adapter(flow_relative_nodes.len())?;
        for (index, _) in flow_relative_nodes {
            let rect = solved.nodes[index];
            profiles[index] = flow_contour::fork_join(rect.width, rect.height);
        }
        work.charge_adapter(node_slots.len())?;
        let mut obstacles = work.try_vec_with_capacity(node_slots.len())?;
        for (id, (&slot, bounds)) in node_slots.iter().zip(&solved.nodes).enumerate() {
            work.charge_adapter(1)?;
            let center = bounds.center();
            let node = &mut working.nodes[slot];
            node.x = center.x;
            node.y = center.y;
            node.width = bounds.width;
            node.height = bounds.height;
            node.layer = solved.node_ranks[id] as usize;
            obstacles.push((
                kurbo::Rect::from_origin_size((bounds.x, bounds.y), (bounds.width, bounds.height)),
                ObstacleOwner::Node(id as u32),
            ));
        }
        let mut node_slots = node_slots;
        let order_levels = node_slots.len().checked_ilog2().unwrap_or(0) as usize + 1;
        work.charge_adapter(work.checked_mul(node_slots.len(), order_levels)?)?;
        node_slots.sort_unstable_by(|&a, &b| {
            let across = |node: &WorkingNode| if horizontal { node.y } else { node.x };
            let (one, two) = (&working.nodes[a], &working.nodes[b]);
            one.layer
                .cmp(&two.layer)
                .then_with(|| across(one).total_cmp(&across(two)))
                .then(a.cmp(&b))
        });
        let mut rank = None;
        let mut order = 0;
        for slot in node_slots {
            let node = &mut working.nodes[slot];
            if rank != Some(node.layer) {
                rank = Some(node.layer);
                order = 0;
            }
            node.order = order;
            order += 1;
        }
        let mut group_parents = work.try_vec_with_capacity(solved.groups.len())?;
        group_parents.extend(solved.groups.iter().map(|group| group.parent));
        let mut struck_group_titles = FxHashSet::default();
        for (id, (&slot, group)) in group_slots.iter().zip(&solved.groups).enumerate() {
            work.charge_adapter(1)?;
            let parent_id = group
                .parent
                .map(|parent| working.nodes[group_slots[parent as usize]].id.clone());
            let node = &mut working.nodes[slot];
            let center = group.rect.center();
            node.x = center.x;
            node.y = center.y;
            node.width = group.rect.width;
            node.height = group.rect.height;
            node.parent_id = parent_id;
            node.requested_dir = Some(swimlane_direction(group.direction).as_str().to_owned());
            if let Some(label) = &group.title {
                if group.title_struck {
                    work.charge_adapter(work.checked_add(node.id.len(), 1)?)?;
                    struck_group_titles.try_reserve(1).map_err(|_| {
                        work.map_shoal_error(merman_layout_shoal::LayoutError::AllocationLimit)
                    })?;
                    struck_group_titles.insert(work.try_string(&node.id)?);
                }
                let size = if turned && is_lane_shell(node) {
                    (label.height, label.width)
                } else {
                    (label.width, label.height)
                };
                let rect = kurbo::Rect::from_center_size((label.x, label.y), size);
                node.title_rect = Some(SwimlaneTitleRect {
                    left: rect.x0,
                    right: rect.x1,
                    top: rect.y0,
                    bottom: rect.y1,
                });
                work.charge_adapter(1)?;
                work.try_reserve_vec(&mut obstacles, 1)?;
                obstacles.push((rect, ObstacleOwner::GroupTitle(id as u32)));
            }
        }
        work.charge_adapter(semantic_edge_count)?;
        let mut routes = work.try_filled(semantic_edge_count, None)?;
        for (((binding, route), (owner, _)), (start, end)) in working
            .original_edges
            .iter_mut()
            .zip(solved.edges)
            .zip(visible_edges)
            .zip(markers)
        {
            work.charge_adapter(work.checked_add(route.points.len(), 2)?)?;
            let edge = owner.semantic_index();
            if let [first, .., last] = route.points.as_slice() {
                let terminals = [
                    (route.source, route.ports.0, *first, route.points[1], start),
                    (
                        route.target,
                        route.ports.1,
                        *last,
                        route.points[route.points.len() - 2],
                        end,
                    ),
                ];
                for (endpoint, side, port, neighbor, marker) in terminals {
                    if marker.depth == 0.0 || marker.width == 0.0 {
                        continue;
                    }
                    let (contact, lead) = match endpoint {
                        Endpoint::Node(id) => {
                            let center = solved.nodes[id as usize].center();
                            marker_terminal(
                                &profiles[id as usize],
                                &LayoutPoint {
                                    x: center.x,
                                    y: center.y,
                                },
                                side,
                                port,
                                None,
                            )
                        }
                        Endpoint::Group(id) => {
                            let bounds = solved.groups[id as usize].rect;
                            let radius = cluster_container_radius(
                                metrics.container_radius,
                                false,
                                kurbo::Size::new(bounds.width, bounds.height),
                            );
                            let profile = ShapePortProfile::rounded_rectangle(
                                bounds.width,
                                bounds.height,
                                radius,
                                radius,
                            );
                            let center = bounds.center();
                            marker_terminal(
                                &profile,
                                &LayoutPoint {
                                    x: center.x,
                                    y: center.y,
                                },
                                side,
                                port,
                                Some(neighbor),
                            )
                        }
                    };
                    if let Some(obstacle) =
                        swimlane_marker_obstacle(edge, endpoint, port, contact, lead, marker)
                    {
                        work.charge_adapter(1)?;
                        work.try_reserve_vec(&mut obstacles, 1)?;
                        obstacles.push(obstacle);
                    }
                }
            }
            let (points, knots) = route
                .points
                .into_iter()
                .map(|point| {
                    (
                        LayoutPoint {
                            x: point.x,
                            y: point.y,
                        },
                        (point.axis, point.kind),
                    )
                })
                .unzip();
            binding.points = points;
            binding.reversed_for_layout = route.reversed_for_ranking;
            if let Some((id, label)) = binding.label_node_id.as_ref().zip(route.label) {
                let node = &mut working.nodes[id];
                node.x = label.x;
                node.y = label.y;
                work.charge_adapter(1)?;
                work.try_reserve_vec(&mut obstacles, 1)?;
                obstacles.push((
                    metrics
                        .label_backing
                        .footprint(kurbo::Rect::from_center_size(
                            (label.x, label.y),
                            (node.label_width, node.label_height),
                        )),
                    ObstacleOwner::EdgeLabel(edge),
                ));
            }
            routes[edge] = Some(RouteTopology {
                endpoints: (route.source, route.target),
                ports: route.ports,
                knots,
                corridor_clearance: route.corridor_clearance,
            });
        }
        work.charge_adapter(solved.border_stitches.len())?;
        for stitch in &mut solved.border_stitches {
            stitch.edge = visible_edges[stitch.edge].0.semantic_index();
        }
        Ok(RouteContract::CanonicalAxis(
            AxisRoutes {
                nodes: profiles,
                group_parents,
                struck_group_titles,
                border_stitches: solved.border_stitches,
                clearance: AxisClearance::new(obstacles),
                routes,
                svg_edges: None,
            }
            .into(),
        ))
    }
}

fn marker_terminal(
    profile: &ShapePortProfile,
    center: &LayoutPoint,
    side: Side,
    port: RoutePoint,
    group_neighbor: Option<RoutePoint>,
) -> (RoutePoint, Side) {
    let lead = group_neighbor.map_or(side, |neighbor| group_lead_side(side, port, neighbor));
    (profile.contact(center, side, port), lead)
}

fn swimlane_marker_obstacle(
    edge: usize,
    endpoint: Endpoint,
    port: RoutePoint,
    contact: RoutePoint,
    lead: Side,
    marker: Marker,
) -> Option<(kurbo::Rect, ObstacleOwner)> {
    let (_, owner) = marker_obstacle(edge, endpoint, port, lead, marker)?;
    Some((marker_bounds(contact, lead, marker)?, owner))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swimlane_arrowhead_contacts_follow_shape_contours_and_group_leads() {
        let triangle = ShapePortProfile::new(
            Outline::polygon_at([(0.0, -40.0), (40.0, 40.0), (-40.0, 40.0)], 0.0, 0.0),
            0.0,
            0.0,
        );
        let center = LayoutPoint { x: 0.0, y: 0.0 };
        let raw = RoutePoint::new(40.0, 0.0, Axis::Horizontal);
        let (contact, lead) = marker_terminal(&triangle, &center, Side::Right, raw, None);
        assert_eq!((contact.x, contact.y, lead), (20.0, 0.0, Side::Right));
        let marker = Marker {
            trim: 4.0,
            depth: 8.0,
            width: 8.0,
        };
        let endpoint = Endpoint::Node(0);
        let (obstacle, owner) =
            swimlane_marker_obstacle(0, endpoint, raw, contact, lead, marker).unwrap();
        let (raw_obstacle, raw_owner) = marker_obstacle(0, endpoint, raw, lead, marker).unwrap();
        assert!(obstacle.x1 < raw_obstacle.x0);
        assert_eq!(obstacle, marker_bounds(contact, lead, marker).unwrap());
        assert_eq!(owner, raw_owner);

        let group = ShapePortProfile::rounded_rectangle(80.0, 80.0, 10.0, 10.0);
        let port = RoutePoint::new(40.0, -37.0, Axis::Horizontal);
        let neighbor = RoutePoint::new(30.0, -37.0, Axis::Horizontal);
        let (contact, lead) = marker_terminal(&group, &center, Side::Right, port, Some(neighbor));
        assert!(contact.x < port.x);
        assert_eq!(lead, Side::Left);
    }
}
