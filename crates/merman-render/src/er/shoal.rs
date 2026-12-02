use super::{ErLayoutSettings, ErPreparedLabels, ErRoutes, ErSubgraph, er_marker_id};
use crate::graph_layout::canonical::{CanonicalRoutes, CaptionClearance, theme_routing_style};
use crate::graph_layout::contour::{ShapePortProfile, shoal_contour};
use crate::graph_layout::ir::{
    Direction, Endpoint, Marker, MeasuredEdge, MeasuredGraph, MeasuredGroup, MeasuredNode, Rect,
    RoutingStyle, Side, Size, SolvedGraph, TitlePosition, direction_from_rank,
};
use crate::graph_layout::placement::layered as placement;
use crate::layout_work::OperationLayoutWorkControl;
use crate::model::{
    Bounds, ErDiagramLayout, LayoutCluster, LayoutEdge, LayoutLabel, LayoutNode, LayoutPoint,
};
use crate::text::TextMeasurer;
use crate::{Error, Result};
use kurbo::Insets;
use merman_model::families::er::ErDiagramModel;
use merman_render_graph::er::ErEndpointAliases;
use merman_theme_contract::v2::EdgeStyle;
use rustc_hash::FxHashMap;
use std::sync::Arc;

mod routes;

const GROUP_PADDING: f64 = 8.0;
const ROUGH_MARKER_CLEARANCE: f64 = 4.0;

struct MeasuredEr<'a> {
    graph: MeasuredGraph,
    entity_ids: Vec<&'a str>,
    groups: Vec<&'a ErSubgraph>,
    edge_ids: Vec<String>,
    profiles: Vec<ShapePortProfile>,
}

pub(super) fn layout(
    model: &ErDiagramModel,
    measurer: &dyn TextMeasurer,
    settings: &ErLayoutSettings,
    prepared_labels: Arc<ErPreparedLabels>,
    neo: bool,
    execution: Option<&crate::LayoutExecution<'_>>,
    work: &mut OperationLayoutWorkControl,
) -> Result<(ErDiagramLayout, ErRoutes)> {
    let native = execution.and_then(crate::LayoutExecution::native_family_theme);
    let edge_style = native.map(|theme| theme.form.edge_style);
    // Straight and Sketch share a polyline layout. Both reserve the marker room needed by
    // Sketch so changing only the shaft paint keeps the same terminals and label seats.
    let sketch_room = matches!(edge_style, Some(EdgeStyle::Straight | EdgeStyle::Sketch))
        || execution
            .and_then(|execution| execution.presentation_config)
            .is_some_and(|config| crate::config::config_diagram_look(config).is_hand_drawn());
    let marker = |card: &str, start| {
        let mut marker = crate::svg::er_canonical_marker(card, start, neo);
        if sketch_room && marker.width > 0.0 {
            // Leave room for the sketch strokes without changing the longitudinal marker tip.
            marker.width += ROUGH_MARKER_CLEARANCE;
        }
        marker
    };
    let mut input = measure(
        model,
        measurer,
        settings,
        &prepared_labels,
        marker,
        theme_routing_style(edge_style),
        work,
    )?;
    let group_order = parent_first_groups(&input, work)?;
    let radius = native.map_or(0.0, |theme| theme.form.radius);
    let levels = group_levels(&input.graph, &group_order, work)?;
    routes::reserve_caption_space(&mut input.graph, &levels, work)?;
    work.charge_adapter(input.graph.nodes.len())?;
    let mut face_demands =
        work.try_filled(input.graph.nodes.len(), [MarkerDemand::default(); 4])?;
    reserve_marker_faces(&mut input, &levels, None, &mut face_demands, radius, work)?;
    let (mut solved, placement) = loop {
        let (solved, placement) = placement::solve(
            &input.graph,
            input.entity_ids.iter().copied(),
            input.groups.iter().map(|group| group.id.as_str()),
            execution,
            placement::Constraints {
                allow_turn: true,
                ..Default::default()
            },
            work,
        )?;
        // Ranking can reverse an edge, and compound routing can dock on another face.
        // Only a growing reservation can trigger another solve on the same work budget.
        if !reserve_marker_faces(
            &mut input,
            &levels,
            Some(&solved),
            &mut face_demands,
            radius,
            work,
        )? {
            break (solved, placement);
        }
    };
    let shaft_width = native.map_or_else(
        || {
            execution
                .filter(|_| neo)
                .and_then(|execution| execution.presentation_config)
                .and_then(|config| {
                    merman_render_core::config::config_f64_css_px(
                        config,
                        &["themeVariables", "strokeWidth"],
                    )
                })
                .filter(|width| width.is_finite())
                .unwrap_or(1.0)
                .max(0.0)
        },
        |theme| theme.form.connector_width,
    );
    let shaft_outset = shaft_width / 2.0 + if sketch_room { 0.75 } else { 0.0 };
    routes::finish(
        &input.graph,
        &mut solved,
        &prepared_labels,
        shaft_outset,
        work,
    )?;
    let mut canonical_routes = CanonicalRoutes::from_solved(
        &input.graph,
        &solved,
        &input.profiles,
        |_| 0.0,
        input.edge_ids.iter().map(String::as_str),
        CaptionClearance::Avoid,
        work,
    )?;
    canonical_routes.placement = placement;
    Ok((
        project(model, input, solved, group_order, prepared_labels, work)?,
        ErRoutes::Canonical(Box::new(canonical_routes)),
    ))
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
    model: &'a ErDiagramModel,
    measurer: &dyn TextMeasurer,
    settings: &ErLayoutSettings,
    prepared_labels: &ErPreparedLabels,
    marker: impl Fn(&str, bool) -> Marker,
    routing: RoutingStyle,
    work: &mut OperationLayoutWorkControl,
) -> Result<MeasuredEr<'a>> {
    let group_count = model.subgraphs.len();
    let entity_count = model.entities.len();
    let edge_count = model.relationships.len();
    let endpoint_count = work.checked_add(group_count, entity_count)?;
    let index = |index: usize, work: &OperationLayoutWorkControl| {
        u32::try_from(index).map_err(|_| Error::from(work.record_arithmetic_overflow()))
    };
    let mut graph = MeasuredGraph {
        direction: settings.direction,
        routing,
        node_spacing: settings.node_spacing,
        rank_spacing: settings.rank_spacing,
        component_spacing: settings.node_spacing.max(settings.rank_spacing),
        inherit_crossed_group_direction: false,
        nodes: work.try_vec_with_capacity(entity_count)?,
        groups: work.try_vec_with_capacity(group_count)?,
        edges: work.try_vec_with_capacity(edge_count)?,
    };
    let mut endpoints: FxHashMap<_, _> = work.try_hash_map(endpoint_count)?;
    let mut groups = work.try_vec_with_capacity(group_count)?;
    groups.extend(model.subgraphs.iter().rev());
    for (ordinal, subgraph) in groups.iter().enumerate() {
        work.charge_adapter(subgraph.title.len())?;
        let seq = index(ordinal, work)?;
        if endpoints
            .insert(subgraph.id.as_str(), Endpoint::Group(seq))
            .is_some()
        {
            return Err(Error::InvalidModel {
                message: format!("duplicate ER subgraph {}", subgraph.id),
            });
        }
        let metrics = super::er_subgraph_title_metrics(
            subgraph,
            measurer,
            &settings.label_style,
            settings.relationship_html_labels,
        );
        work.charge_adapter(0)?;
        let title = (metrics.width > 0.0 && metrics.height > 0.0).then_some(Size {
            width: metrics.width,
            height: metrics.height,
        });
        graph.groups.push(MeasuredGroup {
            seq,
            parent: None,
            direction: subgraph.dir.as_deref().map(direction_from_rank),
            padding: Insets::new(
                GROUP_PADDING,
                title.map_or(GROUP_PADDING, |size| size.height + 2.0 * GROUP_PADDING),
                GROUP_PADDING,
                GROUP_PADDING,
            ),
            min_size: Size {
                width: 2.0 * GROUP_PADDING,
                height: 2.0 * GROUP_PADDING,
            },
            title,
            title_position: TitlePosition::TopCenter,
        });
    }

    let mut entity_ids = work.try_vec_with_capacity(entity_count)?;
    let mut profiles = work.try_vec_with_capacity(entity_count)?;
    let mut entity_by_name: FxHashMap<_, _> = work.try_hash_map(entity_count)?;
    let (face, perpendicular) = match settings.direction {
        Direction::Down | Direction::Up => (Side::Top, Side::Left),
        Direction::Right | Direction::Left => (Side::Left, Side::Top),
    };
    for (name, entity) in &model.entities {
        work.charge_adapter(0)?;
        if matches!(endpoints.get(name.as_str()), Some(Endpoint::Group(_))) {
            continue;
        }
        let node = index(graph.nodes.len(), work)?;
        if endpoints
            .insert(entity.id.as_str(), Endpoint::Node(node))
            .is_some()
        {
            return Err(Error::InvalidModel {
                message: format!("duplicate ER endpoint {}", entity.id),
            });
        }
        let measure = prepared_labels
            .entity(&entity.id)
            .ok_or_else(|| Error::InvalidModel {
                message: format!("ER prepared labels are missing entity {}", entity.id),
            })?;
        let size = Size {
            width: measure.width.max(1.0),
            height: measure.height.max(1.0),
        };
        let profile = ShapePortProfile::rectangle(size.width, size.height);
        let seq = index(work.checked_add(group_count, graph.nodes.len())?, work)?;
        graph.nodes.push(MeasuredNode {
            size,
            contour: shoal_contour(&profile, size),
            seq,
            parent: None,
            port_span: Some(profile.port_span(face)),
            perpendicular_port_span: Some(profile.port_span(perpendicular)),
            anchor_y: None,
        });
        profiles.push(profile);
        entity_ids.push(entity.id.as_str());
        entity_by_name.insert(name.as_str(), node);
    }

    let mut group_child_counts = vec![0usize; graph.groups.len()];
    for (ordinal, subgraph) in groups.iter().enumerate() {
        let parent = index(ordinal, work)?;
        for member in &subgraph.nodes {
            work.charge_adapter(0)?;
            if let Some(&Endpoint::Group(child)) = endpoints.get(member.as_str()) {
                if child == parent || graph.groups[child as usize].parent == Some(parent) {
                    continue;
                }
                let mut creates_cycle = false;
                if group_child_counts[child as usize] > 0 {
                    let mut cursor = graph.groups[parent as usize].parent;
                    let mut steps = 0usize;
                    while let Some(current) = cursor {
                        work.charge_adapter(1)?;
                        if current == child {
                            creates_cycle = true;
                            break;
                        }
                        steps += 1;
                        if steps > graph.groups.len() {
                            break;
                        }
                        cursor = graph.groups[current as usize].parent;
                    }
                }
                if !creates_cycle {
                    if let Some(old_parent) = graph.groups[child as usize].parent.replace(parent) {
                        group_child_counts[old_parent as usize] =
                            group_child_counts[old_parent as usize].saturating_sub(1);
                    }
                    group_child_counts[parent as usize] += 1;
                }
            } else if let Some(&child) = entity_by_name.get(member.as_str()) {
                graph.nodes[child as usize].parent = Some(parent);
            }
        }
    }

    let mut edge_ids = work.try_vec_with_capacity(edge_count)?;
    let aliases = ErEndpointAliases::new(model, |units| work.charge_adapter(units))?;
    for (index, relationship) in model.relationships.iter().enumerate() {
        work.charge_adapter(0)?;
        let [Some(&source), Some(&target)] = aliases.ends(relationship).map(|id| endpoints.get(id))
        else {
            return Err(Error::InvalidModel {
                message: format!(
                    "relationship references missing ER nodes: {} -> {}",
                    relationship.entity_a, relationship.entity_b
                ),
            });
        };
        let (width, height) = prepared_labels
            .relationship(index)
            .map(super::ErPreparedRelationshipLabel::dimensions)
            .unwrap_or_default();
        graph.edges.push(MeasuredEdge {
            source,
            target,
            min_rank_span: 1,
            weight: 1.0,
            label: (width > 0.0 && height > 0.0).then_some(Size { width, height }),
            start_label: None,
            end_label: None,
            start_marker: marker(&relationship.rel_spec.card_b, true),
            end_marker: marker(&relationship.rel_spec.card_a, false),
        });
        edge_ids.push(format!("er-rel-{index}"));
    }
    Ok(MeasuredEr {
        graph,
        entity_ids,
        groups,
        edge_ids,
        profiles,
    })
}

#[derive(Clone, Copy, Default)]
struct MarkerDemand {
    count: usize,
    max_width: f64,
    loop_ends: usize,
}

#[derive(Clone, Copy, Default)]
struct FaceReservation {
    span: f64,
    inset: f64,
    length: f64,
}

impl FaceReservation {
    fn shared_span(self, other: Self, length: f64, fallback: f64) -> f64 {
        let span = self.span.max(other.span);
        if span > 0.0 {
            (length - 2.0 * self.inset.max(other.inset)).max(span)
        } else {
            fallback
        }
    }
}

impl MarkerDemand {
    fn reservation(self, radius: f64, spacing: &merman_layout_shoal::Spacing) -> FaceReservation {
        if self.count < 2 || self.max_width <= 0.0 {
            return FaceReservation::default();
        }
        let pitch = spacing.port_pitch.max(self.max_width + 4.0);
        let span = (self.count - 1) as f64 * pitch;
        let inset = radius.max(spacing.corner_clearance) + self.max_width / 2.0;
        // Shoal's single self-loop places the two contacts at +/- one-quarter of the face.
        let loop_length = if self.loop_ends == 2 {
            2.0 * pitch
        } else {
            0.0
        };
        FaceReservation {
            span,
            inset,
            length: (span + 2.0 * inset).max(loop_length),
        }
    }
}

#[derive(Clone, Copy)]
struct GroupLevel {
    direction: Direction,
    depth: usize,
}

fn group_levels(
    graph: &MeasuredGraph,
    group_order: &[usize],
    work: &mut OperationLayoutWorkControl,
) -> Result<Vec<GroupLevel>> {
    work.charge_adapter(graph.groups.len())?;
    let root = GroupLevel {
        direction: graph.direction,
        depth: 0,
    };
    let mut levels = work.try_filled(graph.groups.len(), root)?;
    for &index in group_order {
        work.charge_adapter(0)?;
        let group = &graph.groups[index];
        let parent = group.parent.map_or(root, |parent| levels[parent as usize]);
        levels[index] = GroupLevel {
            direction: group.direction.unwrap_or(parent.direction),
            depth: parent.depth + 1,
        };
    }
    Ok(levels)
}

fn flow_faces(direction: Direction) -> (Side, Side) {
    match direction {
        Direction::Down => (Side::Bottom, Side::Top),
        Direction::Up => (Side::Top, Side::Bottom),
        Direction::Right => (Side::Right, Side::Left),
        Direction::Left => (Side::Left, Side::Right),
    }
}

fn reserve_marker_faces(
    input: &mut MeasuredEr<'_>,
    levels: &[GroupLevel],
    solved: Option<&SolvedGraph>,
    reservations: &mut [[MarkerDemand; 4]],
    radius: f64,
    work: &mut OperationLayoutWorkControl,
) -> Result<bool> {
    let graph = &mut input.graph;
    let spacing = merman_layout_shoal::Spacing::default();
    work.charge_adapter(graph.nodes.len())?;
    let mut demands = work.try_filled(graph.nodes.len(), [MarkerDemand::default(); 4])?;
    for (index, edge) in graph.edges.iter().enumerate() {
        work.charge_adapter(0)?;
        let self_loop = edge.source == edge.target;
        if self_loop && solved.is_none() {
            // Faces for loop contacts are chosen by the solver.
            continue;
        }
        let assigned = solved.map(|solved| &solved.edges[index]);
        for (endpoint, marker, start) in [
            (
                assigned.map_or(edge.source, |edge| edge.source),
                edge.start_marker,
                true,
            ),
            (
                assigned.map_or(edge.target, |edge| edge.target),
                edge.end_marker,
                false,
            ),
        ] {
            if let Endpoint::Node(index) = endpoint {
                let index = index as usize;
                let sides = assigned.map_or_else(
                    || {
                        let direction = graph.nodes[index]
                            .parent
                            .map_or(graph.direction, |parent| levels[parent as usize].direction);
                        flow_faces(direction)
                    },
                    |edge| edge.ports,
                );
                let side = if start { sides.0 } else { sides.1 };
                let face = match side {
                    Side::Top => 0,
                    Side::Bottom => 1,
                    Side::Left => 2,
                    Side::Right => 3,
                };
                let demand = &mut demands[index][face];
                demand.count = work.checked_add(demand.count, 1)?;
                demand.max_width = demand.max_width.max(marker.width);
                if self_loop {
                    demand.loop_ends = work.checked_add(demand.loop_ends, 1)?;
                }
            }
        }
    }
    let mut geometry_changed = false;
    for (index, (node, profile)) in graph.nodes.iter_mut().zip(&mut input.profiles).enumerate() {
        work.charge_adapter(0)?;
        let retained = &mut reservations[index];
        for (face, demand) in retained.iter_mut().zip(demands[index]) {
            face.count = face.count.max(demand.count);
            face.loop_ends = face.loop_ends.max(demand.loop_ends);
            face.max_width = face.max_width.max(demand.max_width);
        }
        let [top, bottom, left, right] =
            retained.map(|demand| demand.reservation(radius, &spacing));
        let size = node.size;
        node.size.width = size.width.max(top.length.max(bottom.length));
        node.size.height = size.height.max(left.length.max(right.length));
        if node.size != size {
            geometry_changed = true;
            *profile = ShapePortProfile::rectangle(node.size.width, node.size.height);
            node.contour = shoal_contour(profile, node.size);
        }
        let horizontal_face =
            top.shared_span(bottom, node.size.width, profile.port_span(Side::Top));
        let vertical_face =
            left.shared_span(right, node.size.height, profile.port_span(Side::Left));
        let (main, perpendicular) = match graph.direction {
            Direction::Down | Direction::Up => (horizontal_face, vertical_face),
            Direction::Right | Direction::Left => (vertical_face, horizontal_face),
        };
        geometry_changed |=
            node.port_span != Some(main) || node.perpendicular_port_span != Some(perpendicular);
        node.port_span = Some(main);
        node.perpendicular_port_span = Some(perpendicular);
    }
    Ok(geometry_changed)
}

fn parent_first_groups(
    input: &MeasuredEr<'_>,
    work: &mut OperationLayoutWorkControl,
) -> Result<Vec<usize>> {
    let groups = &input.graph.groups;
    work.charge_adapter(work.checked_mul(groups.len(), 3)?)?;
    let mut order = work.try_vec_with_capacity(groups.len())?;
    let mut children = work.try_filled(groups.len(), Vec::new())?;
    for (index, group) in groups.iter().enumerate() {
        work.charge_adapter(0)?;
        if let Some(parent) = group.parent {
            children[parent as usize].push(index);
        } else {
            order.push(index);
        }
    }
    let mut next = 0;
    while let Some(&parent) = order.get(next) {
        work.charge_adapter(0)?;
        order.extend_from_slice(&children[parent]);
        next += 1;
    }
    if order.len() != groups.len() {
        return Err(Error::InvalidModel {
            message: "ER parent cycle in subgraphs".into(),
        });
    }
    Ok(order)
}

fn layout_node(id: &str, rect: Rect, is_cluster: bool) -> LayoutNode {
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
    model: &ErDiagramModel,
    input: MeasuredEr<'_>,
    solved: SolvedGraph,
    group_order: Vec<usize>,
    prepared_labels: Arc<ErPreparedLabels>,
    work: &mut OperationLayoutWorkControl,
) -> Result<ErDiagramLayout> {
    let node_count = work.checked_add(input.entity_ids.len(), input.groups.len())?;
    work.charge_adapter(work.checked_add(node_count, input.edge_ids.len())?)?;
    let mut nodes = work.try_vec_with_capacity(node_count)?;
    for (&id, rect) in input.entity_ids.iter().zip(solved.nodes) {
        work.charge_adapter(id.len())?;
        nodes.push(layout_node(id, rect, false));
    }
    let mut clusters = work.try_vec_with_capacity(input.groups.len())?;
    for index in group_order {
        let subgraph = input.groups[index];
        work.charge_adapter(work.checked_add(subgraph.id.len(), subgraph.title.len())?)?;
        let group = &solved.groups[index];
        let node = layout_node(&subgraph.id, group.rect, true);
        let title_label = group.title.clone().unwrap_or(LayoutLabel {
            x: node.x,
            y: group.rect.y + GROUP_PADDING,
            width: 0.0,
            height: 0.0,
        });
        clusters.push(LayoutCluster {
            id: node.id.clone(),
            x: node.x,
            y: node.y,
            width: node.width,
            height: node.height,
            diff: (title_label.width - node.width) / 2.0 - GROUP_PADDING / 2.0,
            offset_y: title_label.height - GROUP_PADDING / 2.0,
            title: subgraph.title.clone(),
            title_label,
            requested_dir: subgraph.dir.clone(),
            effective_dir: direction_name(group.direction).to_owned(),
            padding: GROUP_PADDING,
            title_margin_top: 0.0,
            title_margin_bottom: 0.0,
        });
        nodes.push(node);
    }
    let mut edges = work.try_vec_with_capacity(input.edge_ids.len())?;
    let endpoint_id = |end| match end {
        Endpoint::Node(node) => input.entity_ids[node as usize],
        Endpoint::Group(group) => input.groups[group as usize].id.as_str(),
    };
    for (((id, relationship), measured), edge) in input
        .edge_ids
        .into_iter()
        .zip(&model.relationships)
        .zip(input.graph.edges)
        .zip(solved.edges)
    {
        let from = endpoint_id(measured.source);
        let to = endpoint_id(measured.target);
        work.charge_adapter(
            work.checked_add(edge.points.len(), work.checked_add(from.len(), to.len())?)?,
        )?;
        let mut points = work.try_vec_with_capacity(edge.points.len())?;
        points.extend(edge.points.into_iter().map(|point| LayoutPoint {
            x: point.x,
            y: point.y,
        }));
        edges.push(LayoutEdge {
            id,
            from: from.to_owned(),
            to: to.to_owned(),
            from_cluster: matches!(measured.source, Endpoint::Group(_)).then(|| from.to_owned()),
            to_cluster: matches!(measured.target, Endpoint::Group(_)).then(|| to.to_owned()),
            points,
            label: edge.label,
            start_label_left: None,
            start_label_right: None,
            end_label_left: None,
            end_label_right: None,
            start_marker: er_marker_id(&relationship.rel_spec.card_b, "START"),
            end_marker: er_marker_id(&relationship.rel_spec.card_a, "END"),
            stroke_dasharray: (relationship.rel_spec.rel_type == "NON_IDENTIFYING")
                .then(|| "8,8".into()),
        });
    }
    let bounds = (!nodes.is_empty()).then_some(Bounds {
        min_x: 0.0,
        min_y: 0.0,
        max_x: solved.bounds.width,
        max_y: solved.bounds.height,
    });
    Ok(ErDiagramLayout::from_shoal_parts(
        nodes,
        edges,
        clusters,
        bounds,
        prepared_labels,
    ))
}
