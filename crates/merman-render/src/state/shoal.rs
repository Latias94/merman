#[cfg(test)]
mod native_tests;
mod regions;

use super::config::{StateConfigView, state_node_is_effective_group};
use super::measure::{
    edge_label_metrics, state_fork_join_painted_dimensions, state_node_dimensions,
    title_label_metrics,
};
use super::{
    StateCompatibilityPlan, StateDiagramModel, StateLabelOwner, StateLabelSidecarBuilder,
    StateNode, StateNodeStylePlan, StateStylePlan, state_value_to_label_text,
};
use crate::graph_layout::canonical::{CanonicalRoutes, CaptionClearance, theme_routing_style};
use crate::graph_layout::contour::{ShapePortProfile, shoal_contour};
use crate::graph_layout::ir::{
    Axis, Direction, Endpoint, MeasuredEdge, MeasuredGraph, MeasuredGroup, MeasuredNode, Rect,
    RoutePoint, Side, Size, SolvedGraph, TitlePosition, direction_from_rank,
};
use crate::graph_layout::placement::layered;
use crate::graph_layout::shoal_bridge::GroupDirectionHint;
use crate::layout_work::OperationLayoutWorkControl;
use crate::model::{
    Bounds, LayoutCluster, LayoutEdge, LayoutLabel, LayoutNode, LayoutPoint, StateDiagramLayout,
};
use crate::text::TextMeasurer;
use crate::{Error, LayoutAdaptation, LayoutExecution, Result};
use kurbo::Insets;
use merman_layout_shoal::PackingPolicy;
use merman_model::families::state::StateDiagramRenderEdge;
use merman_model::presentation::PresentationConfig;
use merman_render_core::graph_layout::ResolvedMetric;
use merman_render_core::graph_layout::shoal::GroupPackingHint;
use merman_render_graph::state::STATE_VIEWPORT_PADDING;
use rustc_hash::FxHashMap;
use std::collections::HashMap;

const NATIVE_COMPOSITE_PADDING: f64 = 16.0;

struct StateGroup<'a> {
    model_slot: usize,
    node: &'a StateNode,
    title: String,
    requested_direction: Option<Direction>,
}

struct MeasuredState<'a> {
    graph: MeasuredGraph,
    spacing: [ResolvedMetric; 2],
    leaves: Vec<(usize, u32, &'a StateNode)>,
    groups: Vec<StateGroup<'a>>,
    edges: Vec<&'a StateDiagramRenderEdge>,
    profiles: Vec<ShapePortProfile>,
    terminal_nodes: Vec<usize>,
    flow_relative_nodes: Vec<(usize, Axis)>,
    width_turn_groups: Vec<GroupDirectionHint>,
    group_packing: Vec<GroupPackingHint>,
    fixed_group_padding: Vec<u32>,
}

pub(super) fn layout_state_diagram_shoal(
    model: &StateDiagramModel,
    effective_config: &PresentationConfig,
    style_plan: &StateStylePlan,
    label_sidecar: Option<&StateLabelSidecarBuilder>,
    execution: &LayoutExecution<'_>,
    work: &mut OperationLayoutWorkControl,
) -> Result<(StateDiagramLayout, CanonicalRoutes)> {
    let fit_width = execution.adaptation == LayoutAdaptation::FitWidth;
    let mut input = measure(
        model,
        effective_config,
        style_plan,
        label_sidecar,
        execution.text_measurer(),
        (
            fit_width,
            execution
                .native_family_theme()
                .map_or(1.0, |theme| theme.form.density.scales().1),
        ),
        work,
    )?;
    let mut node_outsets = Vec::new();
    if fit_width {
        node_outsets = work.try_vec_with_capacity(input.leaves.len())?;
        for &(_, _, node) in &input.leaves {
            work.charge_adapter(node.id.len())?;
            node_outsets.push([style_plan.node_stroke_outset(node); 2]);
        }
    }
    let (mut solved, placement) = layered::solve(
        &input.graph,
        input.leaves.iter().map(|(_, _, node)| node.id.as_str()),
        input.groups.iter().map(|group| group.node.id.as_str()),
        Some(execution),
        layered::Constraints {
            split_incoming_ports: &input.terminal_nodes,
            flow_relative_nodes: &input.flow_relative_nodes,
            width_turn_groups: &input.width_turn_groups,
            fixed_group_padding: &input.fixed_group_padding,
            group_packing: &input.group_packing,
            resolved_spacing: Some(input.spacing),
            adaptive_centered_titles: true,
            allow_turn: true,
            viewport_x_outset: STATE_VIEWPORT_PADDING + execution.canvas_padding(),
            fit_width_node_outsets: &node_outsets,
            ..Default::default()
        },
        work,
    )?;
    work.charge_adapter(input.flow_relative_nodes.len())?;
    for &(index, _) in &input.flow_relative_nodes {
        let rect = solved.nodes[index];
        input.profiles[index] = ShapePortProfile::rectangle(rect.width, rect.height);
    }
    regions::stretch(&input, &mut solved, work)?;
    let mut routes = CanonicalRoutes::from_solved(
        &input.graph,
        &solved,
        &input.profiles,
        |id| group_corner_radius(input.groups[id as usize].node, style_plan),
        input.edges.iter().map(|edge| edge.id.as_str()),
        CaptionClearance::Avoid,
        work,
    )?;
    routes.placement = placement;
    routes.record_struck_group_titles(
        &solved,
        input.groups.iter().map(|group| group.node.id.as_str()),
    );
    Ok((project(input, solved, work)?, routes))
}

fn direction_name(direction: Direction) -> &'static str {
    match direction {
        Direction::Down => "TB",
        Direction::Up => "BT",
        Direction::Right => "LR",
        Direction::Left => "RL",
    }
}

fn measure<'a>(
    model: &'a StateDiagramModel,
    config: &PresentationConfig,
    style_plan: &StateStylePlan,
    sidecar: Option<&StateLabelSidecarBuilder>,
    measurer: &dyn TextMeasurer,
    (fit_width, density): (bool, f64),
    work: &mut OperationLayoutWorkControl,
) -> Result<MeasuredState<'a>> {
    let containment = style_plan
        .containment()
        .expect("State containment is prepared");
    let hidden = containment.hidden();
    let compatibility = style_plan.compatibility();
    let native = compatibility.native_edge_style().is_some();
    let config_view = StateConfigView::new(config);
    let settings = config_view.layout_settings(&model.direction, compatibility);
    let defaults = merman_layout_shoal::Spacing::default();
    let spacing = config_view.shoal_spacing(
        config,
        [defaults.node, defaults.rank],
        density,
        !native && !fit_width,
    );
    let composite_padding = if config.explicit_config_owns_path("state.padding") {
        settings.state_padding
    } else {
        NATIVE_COMPOSITE_PADDING
    };
    let mut graph = MeasuredGraph {
        direction: settings.direction,
        routing: theme_routing_style(compatibility.native_edge_style()),
        node_spacing: spacing[0].value,
        rank_spacing: spacing[1].value,
        component_spacing: spacing[0].value.max(spacing[1].value),
        inherit_crossed_group_direction: false,
        nodes: Vec::new(),
        groups: Vec::new(),
        edges: Vec::new(),
    };
    let index = |index: usize, work: &OperationLayoutWorkControl| {
        u32::try_from(index).map_err(|_| Error::from(work.record_arithmetic_overflow()))
    };
    // C6: Order state sequence as `stateStart` (`[*]`) first, then first transition appearance
    // order, then declaration order tiebreaker.
    let mut transition_order: FxHashMap<&str, usize> = work.try_hash_map(model.nodes.len())?;
    let mut next_seen = 0usize;
    for edge in &model.edges {
        work.charge_adapter(1)?;
        for id in [edge.start.as_str(), edge.end.as_str()] {
            if !transition_order.contains_key(id) {
                transition_order.insert(id, next_seen);
                next_seen += 1;
            }
        }
    }
    let start_count = model
        .nodes
        .iter()
        .filter(|node| node.shape == "stateStart")
        .count();
    let mut start_seen = 0usize;
    let mut endpoints: FxHashMap<_, _> = work.try_hash_map(model.nodes.len())?;
    let mut slots = work.try_filled(model.nodes.len(), None)?;
    let mut leaves = Vec::new();
    let mut groups = Vec::new();
    let mut fixed_group_padding = Vec::new();
    for (sequence, node) in model.nodes.iter().enumerate() {
        work.charge_adapter(1)?;
        if hidden.is_hidden(&node.id) || containment.canonical_slot(sequence) != sequence {
            continue;
        }
        let ordered_seq = if node.shape == "stateStart" {
            let s = start_seen;
            start_seen += 1;
            s
        } else if let Some(&first_edge_pos) = transition_order.get(node.id.as_str()) {
            start_count + first_edge_pos
        } else {
            start_count + next_seen + sequence
        };
        let seq = index(ordered_seq, work)?;
        let endpoint = if state_node_is_effective_group(node) {
            let ordinal = index(groups.len(), work)?;
            let endpoint = Endpoint::Group(ordinal);
            let style = style_plan.node(&node.id);
            let composite = !matches!(node.shape.as_str(), "divider" | "noteGroup");
            let authored_padding = style.and_then(StateNodeStylePlan::padding_override);
            if fit_width
                && (authored_padding.is_some()
                    || (node.padding.is_some() && !node.padding_is_parser_default))
            {
                work.charge_adapter(1)?;
                fixed_group_padding.try_reserve(1).map_err(|_| {
                    work.map_shoal_error(merman_layout_shoal::LayoutError::AllocationLimit)
                })?;
                fixed_group_padding.push(ordinal);
            }
            let node_padding = if native && composite {
                node.padding
                    .filter(|_| !node.padding_is_parser_default)
                    .unwrap_or(composite_padding)
            } else {
                node.padding.unwrap_or(settings.state_padding)
            };
            let padding = authored_padding.unwrap_or(node_padding).max(0.0);
            let title = node
                .label
                .as_ref()
                .map(state_value_to_label_text)
                .unwrap_or_else(|| node.id.clone());
            let title_size = if !composite || title.trim().is_empty() {
                None
            } else {
                let (width, height) = title_label_metrics(
                    StateLabelOwner::ClusterTitle(&node.id),
                    &title,
                    measurer,
                    style
                        .map(StateNodeStylePlan::resolved_cluster_label_typography)
                        .unwrap_or_else(|| style_plan.composite_label_typography()),
                    settings.wrap_mode,
                    sidecar,
                );
                Some(Size { width, height })
            };
            let top = title_size.map_or(padding, |title| title.height + 2.0 * padding.max(1.0));
            let min_size = if composite {
                Size {
                    width: (2.0 * padding + title_size.map_or(0.0, |t| t.width)).max(80.0),
                    height: top + padding + 24.0,
                }
            } else {
                Size {
                    width: 1.0,
                    height: 1.0,
                }
            };
            work.try_reserve_vec(&mut graph.groups, 1)?;
            graph.groups.push(MeasuredGroup {
                seq,
                parent: None,
                direction: node
                    .dir
                    .as_deref()
                    .filter(|_| node.explicit_dir != Some(false))
                    .map(direction_from_rank),
                padding: Insets::new(padding, top, padding, padding),
                min_size,
                title: title_size,
                title_position: TitlePosition::TopCenter,
            });
            work.try_reserve_vec(&mut groups, 1)?;
            groups.push(StateGroup {
                model_slot: sequence,
                node,
                title,
                requested_direction: None,
            });
            endpoint
        } else {
            let endpoint = Endpoint::Node(index(leaves.len(), work)?);
            work.try_reserve_vec(&mut leaves, 1)?;
            leaves.push((sequence, seq, node));
            endpoint
        };
        slots[sequence] = Some(endpoint);
        endpoints.insert(node.id.as_str(), endpoint);
    }
    for (slot, node) in model.nodes.iter().enumerate() {
        work.charge_adapter(1)?;
        let canonical = containment.canonical_slot(slot);
        if slot != canonical
            && let Some(endpoint) = slots[canonical]
        {
            endpoints.insert(node.id.as_str(), endpoint);
        }
    }

    let group_slot = |slot: usize| match slots[slot] {
        Some(Endpoint::Group(group)) => Some(group),
        _ => None,
    };
    let parent = |slot| containment.parent_slot(slot).and_then(group_slot);
    let owned_wrapper = |slot| containment.owner_wrapper_slot(slot).and_then(group_slot);
    let mut wrappers = work.try_filled(groups.len(), false)?;
    for (slot, endpoint) in slots.iter().enumerate() {
        work.charge_adapter(1)?;
        if endpoint.is_some()
            && let Some(wrapper) = owned_wrapper(slot)
        {
            wrappers[wrapper as usize] = true;
        }
    }
    for (state_group, group) in groups.iter().zip(&mut graph.groups) {
        work.charge_adapter(1)?;
        group.parent = parent(state_group.model_slot);
    }
    let group_packing =
        configure_concurrent_regions(&groups, &mut graph.groups, native && !fit_width, work)?;
    let group_directions = effective_group_directions(
        &graph,
        |group| {
            let measured = &graph.groups[group];
            if let Some(wrapper) = owned_wrapper(groups[group].model_slot) {
                graph.groups[wrapper as usize].parent
            } else {
                measured.parent
            }
        },
        work,
    )?;
    for ((group, measured), &direction) in groups
        .iter_mut()
        .zip(&mut graph.groups)
        .zip(&group_directions)
    {
        work.charge_adapter(0)?;
        group.requested_direction = measured.direction;
        if owned_wrapper(group.model_slot).is_some() {
            // Keep the owner's interior direction when the note group becomes its parent.
            measured.direction = direction;
        }
    }
    let width_turn_candidates =
        fit_width && matches!(graph.direction, Direction::Left | Direction::Right);
    let mut width_turn_groups = Vec::new();
    for (wrapper, _) in wrappers
        .into_iter()
        .enumerate()
        .filter(|&(_, wrapped)| wrapped)
    {
        work.charge_adapter(1)?;
        if width_turn_candidates {
            // The annotation stays beside its owner. Bars inside the wrapper turn with the flow.
            work.try_reserve_vec(&mut width_turn_groups, 1)?;
            width_turn_groups.push(GroupDirectionHint {
                ordinal: index(wrapper, work)?,
                width_turn_direction: Direction::Right,
                flow_relative_children_follow_parent: true,
            });
        }
        // State encodes `left of` as note -> owner and `right of` as owner -> note.
        let wrapper = &mut graph.groups[wrapper];
        let outer = wrapper.parent.map_or(graph.direction, |parent| {
            group_directions[parent as usize].unwrap_or(graph.direction)
        });
        wrapper.direction = Some(
            if native && matches!(outer, Direction::Right | Direction::Left) {
                Direction::Down
            } else {
                Direction::Right
            },
        );
    }
    let endpoint = |id: &str, edge_id: &str| {
        endpoints
            .get(id)
            .copied()
            .ok_or_else(|| Error::InvalidModel {
                message: format!("missing State endpoint `{id}` for edge `{edge_id}`"),
            })
    };
    let html_label_inset = if settings.wrap_mode == crate::text::WrapMode::HtmlLike {
        style_plan.shoal_html_edge_label_inset()
    } else {
        0.0
    };
    work.charge_adapter(leaves.len())?;
    let mut bar_degrees = if leaves.iter().any(|(_, _, node)| is_concurrency_bar(node)) {
        let mut degrees = Vec::new();
        degrees
            .try_reserve_exact(leaves.len())
            .map_err(|_| work.map_shoal_error(merman_layout_shoal::LayoutError::AllocationLimit))?;
        degrees.resize(leaves.len(), [0_u8; 2]);
        degrees
    } else {
        Vec::new()
    };
    let mut edges = work.try_vec_with_capacity(model.edges.len())?;
    graph.edges = work.try_vec_with_capacity(model.edges.len())?;
    for edge in &model.edges {
        work.charge_adapter(0)?;
        if hidden.is_hidden(&edge.id)
            || hidden.is_hidden(&edge.start)
            || hidden.is_hidden(&edge.end)
        {
            continue;
        }
        let source = endpoint(&edge.start, &edge.id)?;
        let target = endpoint(&edge.end, &edge.id)?;
        if source != target && !bar_degrees.is_empty() {
            for (end, terminal) in [source, target].into_iter().enumerate() {
                if let Endpoint::Node(node) = terminal
                    && is_concurrency_bar(leaves[node as usize].2)
                {
                    let other = if end == 0 { target } else { source };
                    if matches!(other, Endpoint::Node(peer) if leaves[peer as usize].2.shape == "note")
                    {
                        continue;
                    }
                    let degree = &mut bar_degrees[node as usize][end];
                    *degree = degree.saturating_add(1);
                }
            }
        }
        let label = edge.label.trim();
        let label = (!label.is_empty()).then(|| {
            let (width, height) = edge_label_metrics(
                &edge.id,
                label,
                measurer,
                style_plan.transition_label_typography(),
                settings.wrap_mode,
                sidecar,
            );
            let width = if width > 0.0 && height > 0.0 {
                width + 2.0 * html_label_inset
            } else {
                width
            };
            Size { width, height }
        });
        graph.edges.push(MeasuredEdge {
            source,
            target,
            min_rank_span: 1,
            weight: 1.0,
            label,
            start_label: None,
            end_label: None,
            start_marker: Default::default(),
            end_marker: crate::svg::state_canonical_marker(&edge.arrow_type_end, compatibility),
        });
        edges.push(edge);
    }
    let mut profiles = work.try_vec_with_capacity(leaves.len())?;
    let mut terminal_nodes = Vec::new();
    let mut flow_relative_nodes = Vec::new();
    let (face, perpendicular) = match graph.direction {
        Direction::Down | Direction::Up => (Side::Top, Side::Left),
        Direction::Right | Direction::Left => (Side::Left, Side::Top),
    };
    graph.nodes = work.try_vec_with_capacity(leaves.len())?;
    for (slot, &(model_slot, seq, node)) in leaves.iter().enumerate() {
        work.charge_adapter(0)?;
        let parent = parent(model_slot);
        let (width, height) = if is_concurrency_bar(node) {
            let mut semantic_parent = parent;
            while let Some(group) = semantic_parent {
                work.charge_adapter(1)?;
                if groups[group as usize].node.shape != "noteGroup" {
                    break;
                }
                semantic_parent = graph.groups[group as usize].parent;
            }
            let direction = semantic_parent.map_or(graph.direction, |group| {
                group_directions[group as usize].unwrap_or(graph.direction)
            });
            if width_turn_candidates {
                work.charge_adapter(1)?;
                flow_relative_nodes.try_reserve(1).map_err(|_| {
                    work.map_shoal_error(merman_layout_shoal::LayoutError::AllocationLimit)
                })?;
                let axis = match direction {
                    Direction::Left | Direction::Right => Axis::Horizontal,
                    Direction::Down | Direction::Up => Axis::Vertical,
                };
                flow_relative_nodes.push((slot, axis));
            }
            let [outgoing, incoming] = bar_degrees[slot];
            let degree = outgoing.max(incoming);
            let (width, height) = state_fork_join_painted_dimensions(direction);
            let span = (40.0 * f64::from(degree) + 16.0).min(320.0);
            if width > height {
                (width.max(span), height)
            } else {
                (width, height.max(span))
            }
        } else {
            state_node_dimensions(node, &settings, style_plan, measurer, sidecar)?
        };
        let size = Size { width, height };
        let profile = port_profile(node, size, style_plan);
        if node.shape == "stateEnd" {
            work.charge_adapter(1)?;
            terminal_nodes.try_reserve(1).map_err(|_| {
                work.map_shoal_error(merman_layout_shoal::LayoutError::AllocationLimit)
            })?;
            terminal_nodes.push(graph.nodes.len());
        }
        graph.nodes.push(MeasuredNode {
            size,
            contour: shoal_contour(&profile, size),
            seq,
            parent,
            port_span: Some(profile.port_span(face)),
            perpendicular_port_span: Some(profile.port_span(perpendicular)),
            anchor_y: profile.anchor_y(),
        });
        profiles.push(profile);
    }

    work.charge_adapter(0)?;
    Ok(MeasuredState {
        graph,
        spacing,
        leaves,
        groups,
        edges,
        profiles,
        terminal_nodes,
        flow_relative_nodes,
        width_turn_groups,
        group_packing,
        fixed_group_padding,
    })
}

fn is_concurrency_bar(node: &StateNode) -> bool {
    matches!(node.shape.as_str(), "fork" | "join")
}

fn configure_concurrent_regions(
    groups: &[StateGroup<'_>],
    measured: &mut [MeasuredGroup],
    strip: bool,
    work: &mut OperationLayoutWorkControl,
) -> Result<Vec<GroupPackingHint>> {
    let mut seen_region = work.try_filled(groups.len(), false)?;
    let mut packing = Vec::new();
    for (region, group) in groups.iter().enumerate() {
        work.charge_adapter(0)?;
        if group.node.shape != "divider" {
            continue;
        }
        let Some(parent) = measured[region].parent else {
            continue;
        };
        let index = parent as usize;
        if std::mem::replace(&mut seen_region[index], true) {
            continue;
        }
        if groups[index].node.explicit_dir == Some(false) && group.node.explicit_dir == Some(true) {
            measured[index].direction = measured[region].direction.take();
        }
        if strip {
            work.charge_adapter(1)?;
            packing.try_reserve(1).map_err(|_| {
                work.map_shoal_error(merman_layout_shoal::LayoutError::AllocationLimit)
            })?;
            packing.push(GroupPackingHint {
                ordinal: parent,
                packing: PackingPolicy::Strip,
            });
        }
    }
    Ok(packing)
}

fn effective_group_directions(
    graph: &MeasuredGraph,
    parent: impl Fn(usize) -> Option<u32>,
    work: &mut OperationLayoutWorkControl,
) -> Result<Vec<Option<Direction>>> {
    let mut directions = work.try_vec_with_capacity(graph.groups.len())?;
    directions.extend(graph.groups.iter().map(|group| group.direction));
    let mut ancestors = work.try_vec_with_capacity(graph.groups.len())?;
    for start in 0..graph.groups.len() {
        work.charge_adapter(0)?;
        let mut next = Some(start);
        let direction = loop {
            let Some(group) = next else {
                break graph.direction;
            };
            if let Some(direction) = directions[group] {
                break direction;
            }
            if ancestors.len() == graph.groups.len() {
                return Err(Error::InvalidModel {
                    message: "State note-group aliases form a parent cycle".into(),
                });
            }
            work.charge_adapter(1)?;
            ancestors.push(group);
            next = parent(group).map(|parent| parent as usize);
        };
        for group in ancestors.drain(..) {
            directions[group] = Some(direction);
        }
    }
    Ok(directions)
}

fn port_profile(node: &StateNode, size: Size, style_plan: &StateStylePlan) -> ShapePortProfile {
    let Size { width, height } = size;
    let radius = style_plan
        .node(&node.id)
        .and_then(StateNodeStylePlan::radius_override);
    match node.shape.as_str() {
        "stateStart" | "stateEnd" => ShapePortProfile::ellipse(width, height),
        "choice" => {
            // A choice can share a face between departures and a return marker. Reserve
            // shoulders past the face midpoints while leaving room at the adjacent tips.
            let tip_gap = merman_layout_shoal::Spacing::default().min_port_pitch / 2.0;
            ShapePortProfile::diamond(width, height)
                .with_port_span(Side::Top, (width - tip_gap).max(0.0))
                .with_port_span(Side::Left, (height - tip_gap).max(0.0))
        }
        "rect" | "rectWithTitle" | "note" => {
            let default_radius = match node.shape.as_str() {
                "rect" if style_plan.compatibility().diagram_look() == "handDrawn" => 5.0,
                "rect" => style_plan.compatibility().rect_radius,
                _ => 0.0,
            };
            let radius = radius
                .unwrap_or(default_radius)
                .min(width.min(height) / 2.0);
            ShapePortProfile::rounded_rectangle(width, height, radius, radius)
        }
        _ => ShapePortProfile::rectangle(width, height),
    }
}

fn group_corner_radius(node: &StateNode, style_plan: &StateStylePlan) -> f64 {
    let compatibility = style_plan.compatibility();
    if node.shape == "noteGroup" || compatibility.diagram_look().trim() == "handDrawn" {
        return 0.0;
    }
    let style = style_plan.node(&node.id);
    if node.shape == "divider" {
        return style
            .and_then(StateNodeStylePlan::radius_override)
            .unwrap_or_default()
            .max(0.0);
    }
    style
        .and_then(StateNodeStylePlan::composite_outer_radius_override)
        .unwrap_or_else(|| {
            if compatibility.serialized_look.trim() == "neo" {
                compatibility.neo_radius
            } else {
                StateCompatibilityPlan::CLASSIC_COMPOSITE_OUTER_RADIUS
            }
        })
        .max(0.0)
}

impl MeasuredState<'_> {
    fn id(&self, endpoint: Endpoint) -> &str {
        match endpoint {
            Endpoint::Node(node) => &self.leaves[node as usize].2.id,
            Endpoint::Group(group) => &self.groups[group as usize].node.id,
        }
    }
}

fn positioned_node(id: &str, rect: Rect, is_cluster: bool) -> LayoutNode {
    let center = rect.center();
    LayoutNode {
        id: id.to_owned(),
        x: center.x,
        y: center.y,
        width: rect.width,
        height: rect.height,
        is_cluster,
        label_width: None,
        label_height: None,
    }
}

fn project(
    input: MeasuredState<'_>,
    solved: SolvedGraph,
    work: &mut OperationLayoutWorkControl,
) -> Result<StateDiagramLayout> {
    let node_count = work.checked_add(solved.nodes.len(), solved.groups.len())?;
    work.charge_adapter(work.checked_add(node_count, solved.edges.len())?)?;
    let mut nodes = work.try_vec_with_capacity(node_count)?;
    for ((_, _, leaf), &rect) in input.leaves.iter().zip(&solved.nodes) {
        nodes.push(positioned_node(&leaf.id, rect, false));
    }
    let mut clusters = work.try_vec_with_capacity(input.groups.len())?;
    for (group, placed) in input.groups.iter().zip(&solved.groups) {
        let node = positioned_node(&group.node.id, placed.rect, true);
        let title_label = placed.title.clone().unwrap_or(LayoutLabel {
            x: node.x,
            y: placed.rect.y,
            width: 0.0,
            height: 0.0,
        });
        clusters.push(LayoutCluster {
            id: node.id.clone(),
            x: node.x,
            y: node.y,
            width: node.width,
            height: node.height,
            diff: 0.0,
            offset_y: 0.0,
            title: group.title.clone(),
            title_margin_top: title_label.y - title_label.height / 2.0 - placed.rect.y,
            title_margin_bottom: 0.0,
            title_label,
            requested_dir: group
                .requested_direction
                .map(direction_name)
                .map(str::to_owned),
            effective_dir: direction_name(placed.direction).to_owned(),
            padding: placed.padding.x0,
        });
        nodes.push(node);
    }

    let mut edges = work.try_vec_with_capacity(input.edges.len())?;
    for ((edge, spec), placed) in input.edges.iter().zip(&input.graph.edges).zip(solved.edges) {
        work.charge_adapter(placed.points.len())?;
        let from = input.id(spec.source).to_owned();
        let to = input.id(spec.target).to_owned();
        edges.push(LayoutEdge {
            id: edge.id.clone(),
            from_cluster: matches!(spec.source, Endpoint::Group(_)).then(|| from.clone()),
            to_cluster: matches!(spec.target, Endpoint::Group(_)).then(|| to.clone()),
            from,
            to,
            // Keep the solver's box waypoints. Canonical painting applies contour contacts.
            points: placed
                .points
                .into_iter()
                .map(|RoutePoint { x, y, .. }| LayoutPoint { x, y })
                .collect(),
            label: placed.label,
            start_label_left: None,
            start_label_right: None,
            end_label_left: None,
            end_label_right: None,
            start_marker: None,
            end_marker: None,
            stroke_dasharray: None,
        });
    }
    Ok(StateDiagramLayout {
        bounds: (!nodes.is_empty()).then_some(Bounds {
            min_x: 0.0,
            min_y: 0.0,
            max_x: solved.bounds.width,
            max_y: solved.bounds.height,
        }),
        nodes,
        edges,
        clusters,
        uses_elk_adapter_dom: false,
        elk_edge_paths: HashMap::new(),
    })
}

#[cfg(all(feature = "parity-svg", feature = "rough-svg"))]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::environment::RenderEnvironment;
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use kurbo::{BezPath, ParamCurve, PathEl};
    use merman_core::{MermaidEngine, ParseOptions};

    fn render_hand_drawn_choice(direction: &str) -> String {
        let source = format!(
            "---\nconfig:\n  layout: shoal\n  look: handDrawn\n  handDrawnSeed: 73\n---\n\
             stateDiagram-v2\ndirection {direction}\n[*] --> Active\nstate Active {{\n\
             [*] --> Ready\n}}\nstate Check <<choice>>\nActive --> Check : shutdown\n\
             Check --> Active : retry\nCheck --> [*]\n"
        );
        let parsed = MermaidEngine::new()
            .parse_diagram_for_render_model_sync(&source, ParseOptions::strict())
            .unwrap()
            .unwrap()
            .into_presentation();
        crate::family::prepare(
            &parsed,
            &crate::LayoutOptions::headless_svg_defaults(),
            RenderEnvironment::deterministic().begin_session().unwrap(),
        )
        .unwrap()
        .render_svg(&Default::default(), &Default::default())
        .unwrap()
        .svg()
        .to_owned()
    }

    #[test]
    #[cfg(feature = "parity-svg")]
    fn hand_drawn_starts_share_one_closed_fill_and_stroke_contour() {
        let svg = render_hand_drawn_choice("TB");
        let document = crate::xml_dom::Document::parse(&svg).unwrap();
        let starts: Vec<_> = document
            .descendants()
            .filter(|node| {
                node.attribute("data-id")
                    .is_some_and(|id| id.ends_with("_start"))
            })
            .collect();
        assert_eq!(starts.len(), 2);
        for node in starts {
            let paths: Vec<_> = node
                .descendants()
                .filter_map(|node| node.attribute("d"))
                .collect();
            assert_eq!(paths.len(), 2);
            assert_eq!(paths[0], paths[1]);
            let path = BezPath::from_svg(paths[0]).unwrap();
            assert_eq!(paths[0].matches('M').count(), 1);
            assert_eq!(path.elements().last(), Some(&PathEl::ClosePath));
            for (x, y) in [(7.0, 0.0), (0.0, 7.0), (-7.0, 0.0), (0.0, -7.0)] {
                assert!(
                    path.segments()
                        .any(|segment| segment.start() == (x, y).into())
                );
            }
        }
    }

    #[test]
    #[cfg(feature = "parity-svg")]
    fn choice_spreads_opposing_transitions_along_the_diamond() {
        for direction in ["TB", "LR"] {
            let svg = render_hand_drawn_choice(direction);
            let document = crate::xml_dom::Document::parse(&svg).unwrap();
            let choice = document
                .descendants()
                .find(|node| node.attribute("data-id") == Some("Check"))
                .unwrap();
            let center: svgtypes::Transform =
                choice.attribute("transform").unwrap().parse().unwrap();
            let points = |id| {
                let path = document
                    .descendants()
                    .find(|node| node.has_tag_name("path") && node.attribute("data-id") == Some(id))
                    .unwrap();
                serde_json::from_slice::<Vec<LayoutPoint>>(
                    &STANDARD
                        .decode(path.attribute("data-points").unwrap())
                        .unwrap(),
                )
                .unwrap()
            };
            let incoming = points("edge2").pop().unwrap();
            let outgoing = points("edge3").remove(0);
            for point in [&incoming, &outgoing] {
                let distance = (point.x - center.e).abs() + (point.y - center.f).abs();
                assert!((distance - 14.0).abs() < 1e-6, "{direction} {point:?}");
            }
            let spread = if direction == "TB" {
                incoming.x - outgoing.x
            } else {
                incoming.y - outgoing.y
            };
            assert!(
                spread.abs() >= 8.0,
                "{direction} choice port separation is {spread}px"
            );
        }
    }

    #[test]
    #[cfg(feature = "parity-svg")]
    fn neo_group_endpoint_and_stitch_reach_the_painted_corner() {
        let source = "\
---
config:
  layout: shoal
  look: neo
  themeVariables:
    radius: 80
---
stateDiagram-v2
state G {
  direction TB
  a --> b
}
G --> b
b --> outside
";
        let parsed = MermaidEngine::new()
            .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
            .unwrap()
            .unwrap()
            .into_presentation();
        let artifact = crate::family::prepare(
            &parsed,
            &crate::LayoutOptions::headless_svg_defaults(),
            RenderEnvironment::deterministic().begin_session().unwrap(),
        )
        .unwrap();
        let layout: StateDiagramLayout = serde_json::from_value(
            artifact.layout_json().unwrap()["layout"]["StateDiagramV2"].clone(),
        )
        .unwrap();
        let svg = artifact
            .render_svg(&Default::default(), &Default::default())
            .unwrap();
        assert!(svg.svg().contains("rect.outer{rx:80px;ry:80px;"));
        let document = crate::xml_dom::Document::parse(svg.svg()).unwrap();
        let outer = document
            .descendants()
            .find(|node| node.has_tag_name("rect") && node.attribute("class") == Some("outer"))
            .unwrap();
        let attr = |name| outer.attribute(name).unwrap().parse::<f64>().unwrap();
        let radius = 80.0_f64.min(attr("width") / 2.0).min(attr("height") / 2.0);
        let (left, top, bottom) = (attr("x"), attr("y"), attr("y") + attr("height"));
        for (from, to, face) in [("G", "b", top), ("b", "outside", bottom)] {
            let edge = layout
                .edges
                .iter()
                .find(|e| e.from == from && e.to == to)
                .unwrap();
            let knot = edge.points.iter().position(|p| p.y == face).unwrap();
            let path = document
                .descendants()
                .find(|node| {
                    node.attribute("data-et") == Some("edge")
                        && node.attribute("data-id") == Some(edge.id.as_str())
                })
                .unwrap();
            let points: Vec<LayoutPoint> = serde_json::from_slice(
                &STANDARD
                    .decode(path.attribute("data-points").unwrap())
                    .unwrap(),
            )
            .unwrap();
            let point = &points[knot];
            assert_eq!(point.x, edge.points[knot].x);
            let across = left + radius - point.x;
            assert!(0.0 < across && across < radius);
            let inset = radius - (radius * radius - across * across).sqrt();
            let expected = if face == top {
                top + inset
            } else {
                bottom - inset
            };
            assert!(
                (point.y - expected).abs() < 1e-9,
                "{} failed to reach {expected}",
                edge.id
            );
            let curves: Vec<_> = BezPath::from_svg(path.attribute("d").unwrap())
                .unwrap()
                .segments()
                .collect();
            let contact = kurbo::Point::new(point.x, point.y);
            if knot == 0 {
                assert_eq!(curves[0].start(), contact);
            } else {
                assert!(
                    curves
                        .windows(2)
                        .any(|pair| pair[0].end() == contact && pair[1].start() == contact)
                );
            }
        }
    }
}
