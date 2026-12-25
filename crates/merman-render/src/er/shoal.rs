use super::{ErLayoutSettings, ErPreparedLabels, ErRoutes, ErSubgraph, er_marker_id};
use crate::graph_layout::canonical::{CanonicalRoutes, CaptionClearance, theme_routing_style};
use crate::graph_layout::contour::{ShapePortProfile, shoal_contour};
use crate::graph_layout::ir::{
    Axis, Direction, Endpoint, Marker, MeasuredEdge, MeasuredGraph, MeasuredGroup, MeasuredNode,
    Rect, RoutingStyle, Side, Size, SolvedGraph, TitlePosition, direction_from_rank,
};
use crate::graph_layout::placement::layered as placement;
use crate::layout_work::OperationLayoutWorkControl;
use crate::model::{
    Bounds, ErDiagramLayout, LayoutCluster, LayoutEdge, LayoutLabel, LayoutNode, LayoutPoint,
};
use crate::text::TextMeasurer;
use crate::{Error, LayoutAdaptation, Result};
use kurbo::Insets;
use merman_layout_shoal::PortSideHint;
use merman_model::families::er::ErDiagramModel;
use merman_render_graph::er::ErEndpointAliases;
use merman_theme_contract::v2::EdgeStyle;
use rustc_hash::FxHashMap;
use std::sync::Arc;

mod routes;

const CLASSIC_GROUP_PADDING: f64 = 8.0;
const NATIVE_GROUP_PADDING: f64 = 16.0;
const ROUGH_MARKER_CLEARANCE: f64 = 4.0;
const MARKER_GAP: f64 = 4.0;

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
    let config = execution.and_then(|execution| execution.presentation_config);
    let edge_style = native.map(|theme| theme.form.edge_style);
    // Straight and Sketch share a polyline layout. Both reserve the marker room needed by
    // Sketch so changing only the shaft paint keeps the same terminals and label seats.
    let hand_drawn =
        config.is_some_and(|config| crate::config::config_diagram_look(config).is_hand_drawn());
    let sketch_room =
        matches!(edge_style, Some(EdgeStyle::Straight | EdgeStyle::Sketch)) || hand_drawn;
    let marker = |card: &str, start| {
        let mut marker = crate::svg::er_canonical_marker(card, start, neo);
        if sketch_room && marker.width > 0.0 {
            // Leave room for the sketch strokes without changing the longitudinal marker tip.
            marker.width += ROUGH_MARKER_CLEARANCE;
        }
        marker
    };
    let group_padding = if native.is_some() {
        NATIVE_GROUP_PADDING
    } else {
        CLASSIC_GROUP_PADDING
    };
    let mut input = measure(
        model,
        measurer,
        settings,
        &prepared_labels,
        marker,
        theme_routing_style(edge_style),
        group_padding,
        work,
    )?;
    let group_order = parent_first_groups(&input, work)?;
    let radius = native.map_or(0.0, |theme| theme.form.radius);
    let levels = group_levels(&input.graph, &group_order, work)?;
    routes::reserve_caption_space(&mut input.graph, &levels, native.is_some(), work)?;
    let loop_ports = if native.is_some()
        && execution.is_some_and(|execution| execution.adaptation == LayoutAdaptation::None)
    {
        single_loop_ports(&input.graph, &levels, radius, work)?
    } else {
        Vec::new()
    };
    work.charge_adapter(input.graph.nodes.len())?;
    let mut reservations =
        work.try_filled(input.graph.nodes.len(), [FaceReservation::default(); 4])?;
    reserve_marker_faces(
        &mut input,
        &levels,
        &loop_ports,
        None,
        &mut reservations,
        radius,
        work,
    )?;
    let mut node_outsets = Vec::new();
    let mut viewport_x_outset = 0.0;
    if let Some(execution) = execution.filter(|e| e.adaptation == LayoutAdaptation::FitWidth) {
        viewport_x_outset = execution.svg_viewbox_padding + execution.canvas_padding();
        node_outsets = work.try_vec_with_capacity(input.entity_ids.len())?;
        let scale = if hand_drawn {
            std::f64::consts::FRAC_1_SQRT_2
        } else {
            0.5
        };
        for &id in &input.entity_ids {
            work.charge_adapter(id.len())?;
            let measure = prepared_labels.entity(id).expect("measured ER entity");
            let default_width = native.map_or(1.3, |theme| theme.form.stroke_width);
            node_outsets.push([measure.stroke_width(default_width) * scale; 2]);
        }
    }
    let (mut solved, placement) = placement::with_scratch(
        execution,
        input.graph.groups.len(),
        placement::ScratchMode::Refine,
        |scratch| loop {
            let (solved, placement) = placement::solve_with_scratch(
                &input.graph,
                input.entity_ids.iter().copied(),
                input.groups.iter().map(|group| group.id.as_str()),
                execution,
                placement::Constraints {
                    edge_ports: &loop_ports,
                    adaptive_centered_titles: true,
                    allow_turn: true,
                    viewport_x_outset,
                    fit_width_node_outsets: &node_outsets,
                    ..Default::default()
                },
                scratch,
                work,
            )?;
            // Ranking can reverse an edge, and compound routing can dock on another face.
            // Only a growing reservation can trigger another solve on the same work budget.
            if !reserve_marker_faces(
                &mut input,
                &levels,
                &loop_ports,
                Some(&solved),
                &mut reservations,
                radius,
                work,
            )? {
                break Ok((solved, placement));
            }
        },
    )?;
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
    // The solver can enlarge a rectangular face for loops. Paint terminals on the
    // solved outline so the marker tips stay on the visible entity border.
    for ((profile, node), rect) in input
        .profiles
        .iter_mut()
        .zip(&input.graph.nodes)
        .zip(&solved.nodes)
    {
        work.charge_adapter(1)?;
        if rect.width != node.size.width || rect.height != node.size.height {
            *profile = ShapePortProfile::rectangle(rect.width, rect.height);
        }
    }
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
    canonical_routes
        .record_struck_group_titles(&solved, input.groups.iter().map(|group| group.id.as_str()));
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
    group_padding: f64,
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
            prepared_labels.subgraph_title_style(
                &subgraph.id,
                &settings.label_style,
                settings.relationship_html_labels,
            ),
            settings.relationship_html_labels,
        );
        work.charge_adapter(0)?;
        let title = (metrics.width > 0.0 && metrics.height > 0.0).then_some(Size {
            width: metrics.width,
            height: metrics.height,
        });
        let top = title.map_or(group_padding, |size| size.height + 2.0 * group_padding);
        graph.groups.push(MeasuredGroup {
            seq,
            parent: None,
            direction: subgraph.dir.as_deref().map(direction_from_rank),
            padding: Insets::new(group_padding, top, group_padding, group_padding),
            min_size: Size {
                width: (2.0 * group_padding + title.map_or(0.0, |size| size.width)).max(80.0),
                height: top + group_padding + 24.0,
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

    let mut group_claims = work.try_filled(group_count, None)?;
    for (ordinal, subgraph) in groups.iter().enumerate().rev() {
        let parent = index(ordinal, work)?;
        for member in &subgraph.nodes {
            work.charge_adapter(1)?;
            if let Some(&Endpoint::Group(child)) = endpoints.get(member.as_str()) {
                group_claims[child as usize].get_or_insert(parent);
            } else if let Some(&child) = entity_by_name.get(member.as_str()) {
                graph.nodes[child as usize].parent.get_or_insert(parent);
            }
        }
    }

    let mut has_group_children = work.try_filled(group_count, false)?;
    for (ordinal, subgraph) in groups.iter().enumerate() {
        let parent = index(ordinal, work)?;
        'members: for member in &subgraph.nodes {
            work.charge_adapter(1)?;
            let Some(&Endpoint::Group(child)) = endpoints.get(member.as_str()) else {
                continue;
            };
            let claim = &mut group_claims[child as usize];
            if *claim != Some(parent) {
                continue;
            }
            *claim = None;
            if child == parent {
                continue;
            }
            if has_group_children[child as usize] {
                let mut cursor = graph.groups[parent as usize].parent;
                while let Some(current) = cursor {
                    work.charge_adapter(1)?;
                    if current == child {
                        continue 'members;
                    }
                    cursor = graph.groups[current as usize].parent;
                }
            }
            graph.groups[child as usize].parent = Some(parent);
            has_group_children[parent as usize] = true;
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
    loop_pair_width: f64,
}

#[derive(Clone, Copy, Default)]
struct FaceReservation {
    port_span: f64,
    inset: f64,
    length: f64,
    has_other_contacts: bool,
}

impl FaceReservation {
    fn retain(&mut self, other: Self) {
        self.port_span = self.port_span.max(other.port_span);
        self.inset = self.inset.max(other.inset);
        self.length = self.length.max(other.length);
        self.has_other_contacts |= other.has_other_contacts;
    }

    fn shared_span(self, other: Self, length: f64, fallback: f64) -> f64 {
        let span = self.port_span.max(other.port_span);
        if span == 0.0 {
            fallback
        } else if self.has_other_contacts || other.has_other_contacts {
            (length - 2.0 * self.inset.max(other.inset)).max(span)
        } else {
            // A lone loop needs just enough span for its two markers, even on a tall table.
            span
        }
    }
}

impl MarkerDemand {
    fn reservation(self, radius: f64, spacing: &merman_layout_shoal::Spacing) -> FaceReservation {
        if self.count < 2 || self.max_width <= 0.0 {
            return FaceReservation {
                has_other_contacts: self.count != 0,
                ..FaceReservation::default()
            };
        }
        let single_loop = self.count == 2 && self.loop_pair_width > 0.0;
        let marker_width = if single_loop {
            self.loop_pair_width
        } else {
            self.max_width
        };
        let pitch = spacing.port_pitch.max(marker_width + MARKER_GAP);
        let usable_span = (self.count - 1) as f64 * pitch;
        let inset = radius.max(spacing.corner_clearance) + self.max_width / 2.0;
        // Shoal seats a single loop at +/- one quarter of the port span, capped by the
        // marker and corner inset. Only the separation between contacts needs that inset.
        let port_span = if single_loop {
            2.0 * usable_span
        } else {
            usable_span
        };
        FaceReservation {
            port_span,
            inset,
            length: (usable_span + 2.0 * inset).max(port_span),
            has_other_contacts: !single_loop,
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

fn node_direction(graph: &MeasuredGraph, node: &MeasuredNode, levels: &[GroupLevel]) -> Direction {
    node.parent
        .map_or(graph.direction, |parent| levels[parent as usize].direction)
}

fn single_loop_ports(
    graph: &MeasuredGraph,
    levels: &[GroupLevel],
    radius: f64,
    work: &mut OperationLayoutWorkControl,
) -> Result<Vec<(PortSideHint, PortSideHint)>> {
    work.charge_adapter(graph.edges.len())?;
    if !graph
        .edges
        .iter()
        .any(|edge| edge.source == edge.target && matches!(edge.source, Endpoint::Node(_)))
    {
        return Ok(Vec::new());
    }
    let mut incident = work.try_filled(graph.nodes.len(), 0u8)?;
    work.charge_adapter(work.checked_add(graph.nodes.len(), graph.edges.len())?)?;
    for edge in &graph.edges {
        work.charge_adapter(0)?;
        for endpoint in
            std::iter::once(edge.source).chain((edge.source != edge.target).then_some(edge.target))
        {
            if let Endpoint::Node(index) = endpoint {
                incident[index as usize] = incident[index as usize].saturating_add(1);
            }
        }
    }

    let mut ports = Vec::new();
    let spacing = merman_layout_shoal::Spacing::default();
    for (index, edge) in graph.edges.iter().enumerate() {
        work.charge_adapter(1)?;
        let Endpoint::Node(node) = edge.source else {
            continue;
        };
        let node = node as usize;
        if edge.source != edge.target || incident[node] != 1 {
            continue;
        }
        let demand = MarkerDemand {
            count: 2,
            max_width: edge.start_marker.width.max(edge.end_marker.width),
            loop_pair_width: edge.start_marker.width.midpoint(edge.end_marker.width),
        };
        let minimum = demand.reservation(radius, &spacing).length;
        let body = &graph.nodes[node];
        let side = flow_faces(node_direction(graph, body, levels)).0;
        let (default_length, alternate_length) = match side.axis() {
            Axis::Vertical => (body.size.height, body.size.width),
            Axis::Horizontal => (body.size.width, body.size.height),
        };
        // An isolated loop can use a free rank face if that avoids growing the entity.
        if default_length >= minimum || alternate_length < minimum {
            continue;
        }
        if ports.is_empty() {
            work.charge_adapter(graph.edges.len())?;
            ports = work.try_filled(graph.edges.len(), (PortSideHint::Auto, PortSideHint::Auto))?;
        }
        ports[index] = (PortSideHint::Side(side), PortSideHint::Side(side));
    }
    Ok(ports)
}

fn reserve_marker_faces(
    input: &mut MeasuredEr<'_>,
    levels: &[GroupLevel],
    loop_ports: &[(PortSideHint, PortSideHint)],
    solved: Option<&SolvedGraph>,
    reservations: &mut [[FaceReservation; 4]],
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
        let hinted_side = match loop_ports.get(index) {
            Some((PortSideHint::Side(side), _)) => Some(*side),
            _ => None,
        };
        if self_loop && solved.is_none() && hinted_side.is_none() {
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
                        hinted_side.map_or_else(
                            || flow_faces(node_direction(graph, &graph.nodes[index], levels)),
                            |side| (side, side),
                        )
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
                if self_loop && start && sides.0 == sides.1 {
                    let pair_width = edge.start_marker.width.midpoint(edge.end_marker.width);
                    demand.loop_pair_width = demand.loop_pair_width.max(pair_width);
                }
            }
        }
    }
    let mut geometry_changed = false;
    for (index, (node, profile)) in graph.nodes.iter_mut().zip(&mut input.profiles).enumerate() {
        work.charge_adapter(0)?;
        let retained = &mut reservations[index];
        for (face, demand) in retained.iter_mut().zip(demands[index]) {
            face.retain(demand.reservation(radius, &spacing));
        }
        let [top, bottom, left, right] = *retained;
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
        let padding = group.padding.x0;
        let node = layout_node(&subgraph.id, group.rect, true);
        let title_label = group.title.clone().unwrap_or(LayoutLabel {
            x: node.x,
            y: group.rect.y + padding,
            width: 0.0,
            height: 0.0,
        });
        clusters.push(LayoutCluster {
            id: node.id.clone(),
            x: node.x,
            y: node.y,
            width: node.width,
            height: node.height,
            diff: (title_label.width - node.width) / 2.0 - padding / 2.0,
            offset_y: title_label.height - padding / 2.0,
            title: subgraph.title.clone(),
            title_label,
            requested_dir: subgraph.dir.clone(),
            effective_dir: direction_name(group.direction).to_owned(),
            padding,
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

#[cfg(feature = "parity-svg")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::environment::RenderEnvironment;
    use crate::svg::SvgRenderOptions;
    use crate::theme::{BuiltinPreset, NativeTheme, ThemeCompiler};
    use crate::{LayoutOptions, family};
    use merman_core::{MermaidEngine, ParseOptions};

    fn studio() -> NativeTheme {
        NativeTheme::new(
            ThemeCompiler::new()
                .compile_preset(BuiltinPreset::Studio, None)
                .unwrap(),
        )
    }

    fn render(source: &str, theme: Option<NativeTheme>) -> (ErDiagramLayout, String) {
        let parsed = MermaidEngine::new()
            .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
            .unwrap()
            .unwrap()
            .into_presentation();
        let environment = RenderEnvironment::deterministic();
        let session = match theme {
            Some(theme) => environment.begin_session_with_native_theme(theme),
            None => environment.begin_session(),
        }
        .unwrap();
        let artifact = family::prepare(&parsed, &LayoutOptions::default(), session).unwrap();
        let json = artifact.layout_geometry_json().unwrap();
        let layout = serde_json::from_value(json["layout"]["ErDiagram"].clone()).unwrap();
        let svg = artifact
            .render_svg(&SvgRenderOptions::default(), &Default::default())
            .unwrap();
        (layout, svg.svg().to_owned())
    }

    #[test]
    #[cfg(feature = "parity-svg")]
    fn er_native_min_entity_height_floors_the_prepared_box_and_painted_table() {
        let theme = studio();
        let source = |floor: &str| {
            format!(
                "---\nconfig:\n  layout: shoal\n  look: classic\n  htmlLabels: false\n  er: {{diagramPadding: 6, entityPadding: 6{floor}}}\n---\n\
                 erDiagram\nA\nB {{\n  int id\n}}\n"
            )
        };
        let (default, _) = render(&source(""), Some(theme.clone()));
        for floor in [20, 75, 300] {
            let (layout, svg) = render(
                &source(&format!(", minEntityHeight: {floor}")),
                Some(theme.clone()),
            );
            let dom = crate::xml_dom::Document::parse(&svg).unwrap();
            for (id, outline_class) in [
                ("entity-A-0", "basic label-container"),
                ("entity-B-1", "er-native-outline"),
            ] {
                let node = layout.nodes.iter().find(|node| node.id == id).unwrap();
                let intrinsic = default.nodes.iter().find(|node| node.id == id).unwrap();
                assert!((20.0..75.0).contains(&intrinsic.height));
                assert_eq!(node.height, intrinsic.height.max(f64::from(floor)));

                let card = dom
                    .descendants()
                    .find(|element| {
                        element.has_tag_name("g")
                            && element.attribute("data-et") == Some("node")
                            && element.attribute("data-id") == Some(id)
                    })
                    .unwrap_or_else(|| panic!("missing painted ER entity {id}"));
                let dimensions = |class| {
                    let rect = card
                        .descendants()
                        .find(|element| {
                            element.has_tag_name("rect")
                                && element.attribute("class") == Some(class)
                        })
                        .unwrap_or_else(|| panic!("missing {class} rectangle for {id}"));
                    ["width", "height"]
                        .map(|attribute| rect.attribute(attribute).unwrap().parse::<f64>().unwrap())
                };
                let [width, height] = dimensions(outline_class);
                assert!((width - node.width).abs() < 1e-3, "{id} at {floor}");
                assert!((height - node.height).abs() < 1e-3, "{id} at {floor}");
                if outline_class == "er-native-outline" {
                    let [_, header_height] = dimensions("er-native-header");
                    let [_, row_height] = dimensions("row-rect-odd");
                    assert!((header_height + row_height - height).abs() < 1e-3);
                }
            }
        }

        let (_, classic) = render(&source(""), None);
        let (_, classic_with_floor) = render(&source(", minEntityHeight: 300"), None);
        assert_eq!(classic, classic_with_floor);
    }

    #[test]
    #[cfg(feature = "parity-svg")]
    fn er_self_loop_separates_unequal_markers_on_the_usable_face() {
        let theme = studio();
        for direction in ["TB", "RL"] {
            let source = format!(
                "---\nconfig: {{layout: shoal, look: neo, htmlLabels: false}}\n---\n\
                 erDiagram\ndirection {direction}\nA ||--o{{ A : refers\n"
            );
            let (layout, _) = render(&source, Some(theme.clone()));
            let (unmarked, _) = render(
                &source.replace("A ||--o{ A : refers", "A"),
                Some(theme.clone()),
            );
            let [edge] = layout.edges.as_slice() else {
                panic!("expected one ER self-loop");
            };
            let [start, .., end] = edge.points.as_slice() else {
                panic!("expected two loop contacts");
            };
            let separation = (start.x - end.x).hypot(start.y - end.y);
            // The 18px bar and 36px fork have 27px of combined half-width.
            assert!(separation >= 31.0 - 1e-6, "{direction}: {separation}");
            let node = &layout.nodes[0];
            assert_eq!(node.height, unmarked.nodes[0].height, "{direction}");
            assert_eq!(node.width, unmarked.nodes[0].width, "{direction}");
            assert!((start.y - node.y - node.height / 2.0).abs() < 1e-6);
            assert!((start.y - end.y).abs() < 1e-6);
        }
    }

    #[test]
    #[cfg(feature = "parity-svg")]
    fn er_native_rank_gap_leaves_caption_clear_of_both_markers() {
        let source = "---\nconfig: {layout: shoal, htmlLabels: false, look: neo}\n---\n\
                      erDiagram\nA ||--o{ B : relates\n";
        let (studio, _) = render(source, Some(studio()));
        let (classic, _) = render(source, None);
        let clearances = |layout: &ErDiagramLayout| {
            let edge = &layout.edges[0];
            let label = edge.label.as_ref().unwrap();
            let start = edge.points.first().unwrap();
            let end = edge.points.last().unwrap();
            assert!((start.x - label.x).abs() < 1e-6);
            assert!((end.x - label.x).abs() < 1e-6);
            let start_marker = crate::svg::er_canonical_marker("ONLY_ONE", true, true);
            let end_marker = crate::svg::er_canonical_marker("ZERO_OR_MORE", false, true);
            (
                end.y - start.y,
                label.y - label.height / 2.0 - start.y - start_marker.trim - start_marker.depth,
                end.y - label.y - label.height / 2.0 - end_marker.trim - end_marker.depth,
            )
        };
        let (native_gap, before, after) = clearances(&studio);
        let (classic_gap, _, _) = clearances(&classic);
        assert!(
            before >= 4.0 - 1e-6 && after >= 4.0 - 1e-6,
            "{before}, {after}"
        );
        assert!(native_gap < classic_gap, "{native_gap}, {classic_gap}");
    }
}
