use super::render_input::{
    FlowchartRenderEdge, FlowchartRenderEdgeRef, FlowchartRenderInputs,
    prepare_flowchart_render_inputs,
};
use super::svg_emit::FlowchartSvgModelRequest;
use super::*;
use merman_model::OperationPhase;

#[cfg(feature = "rough-svg")]
use merman_render_core::theme_svg::viewport::ViewportSolver;

#[cfg(feature = "layout-shoal-flat")]
use super::swimlane::label_seating as swimlane_label_seating;

#[cfg(not(feature = "rough-svg"))]
pub(super) fn check_rough_svg(request: FlowchartSvgModelRequest<'_>) -> Result<()> {
    let theme = request.prepared_theme;
    let rough = theme.compatibility.look.is_hand_drawn()
        || theme.native.as_ref().is_some_and(|native| {
            merman_render_core::config::is_sketch_edge(native.form.edge_style)
        });
    merman_render_core::require_rough_svg(
        request.diagram_type,
        merman_render_core::config::requests_rough_rendering(
            request.effective_config.get_str("look"),
            request.effective_config.get_str("theme"),
            rough,
        ),
    )
}

pub fn with_flowchart_paint_context<T>(
    request: FlowchartSvgModelRequest<'_>,
    services: &FlowchartSvgServices<'_>,
    consume: impl FnOnce(
        &FlowchartRenderCtx<'_>,
        &[FlowchartRenderEdge<'_>],
        &FlowchartHierarchyPlan<'_>,
    ) -> Result<T>,
) -> Result<T> {
    with_flowchart_paint_context_in_phase(request, services, OperationPhase::Layout, consume)
}

pub(super) fn with_flowchart_paint_context_in_phase<T>(
    request: FlowchartSvgModelRequest<'_>,
    services: &FlowchartSvgServices<'_>,
    work_phase: OperationPhase,
    consume: impl FnOnce(
        &FlowchartRenderCtx<'_>,
        &[FlowchartRenderEdge<'_>],
        &FlowchartHierarchyPlan<'_>,
    ) -> Result<T>,
) -> Result<T> {
    with_flowchart_paint_context_inner(request, services, work_phase, false, consume)
}

#[cfg(all(
    any(feature = "diagram-agentflow", feature = "diagram-flowchart"),
    feature = "native-compact",
    any(
        feature = "layout-dagre",
        feature = "layout-elk",
        feature = "layout-shoal-flat"
    )
))]
pub(super) fn with_flowchart_paint_context_for_compact<T>(
    request: FlowchartSvgModelRequest<'_>,
    services: &FlowchartSvgServices<'_>,
    work_phase: OperationPhase,
    consume: impl FnOnce(
        &FlowchartRenderCtx<'_>,
        &[FlowchartRenderEdge<'_>],
        &FlowchartHierarchyPlan<'_>,
    ) -> Result<T>,
) -> Result<T> {
    with_flowchart_paint_context_inner(request, services, work_phase, true, consume)
}

fn with_flowchart_paint_context_inner<T>(
    request: FlowchartSvgModelRequest<'_>,
    services: &FlowchartSvgServices<'_>,
    work_phase: OperationPhase,
    for_native_compact: bool,
    consume: impl FnOnce(
        &FlowchartRenderCtx<'_>,
        &[FlowchartRenderEdge<'_>],
        &FlowchartHierarchyPlan<'_>,
    ) -> Result<T>,
) -> Result<T> {
    #[cfg(not(feature = "rough-svg"))]
    check_rough_svg(request)?;
    let FlowchartSvgModelRequest {
        render_config,
        prepared_nodes,
        prepared_theme,
        layout,
        swimlane_layout,
        model,
        render_context,
        effective_config,
        diagram_type,
        diagram_title: _,
        svg_label_sidecar,
        edge_style_plan,
    } = request;
    let mut render_model = crate::projection::FlowchartRenderModelRef::new(model, render_context);
    if layout.route_contract.is_canonical_axis() {
        render_model = render_model.with_shoal_svg_text(
            render_config.node_html_labels,
            render_config.edge_html_labels,
        );
    }
    let model = &render_model;
    if model.nodes.iter().any(|node| {
        node.layout_shape.as_deref() == Some("ellipse")
            && model.collapsed_replacement(&node.id).is_none()
            && !model.is_subgraph_collapsed(&node.id)
    }) {
        return Err(merman_render_core::Error::InvalidModel {
            message: "No such shape: ellipse. Please check your syntax.".to_string(),
        });
    }
    #[cfg(feature = "layout-shoal-flat")]
    let svg_edges = layout.route_contract.flowchart_svg_edges();
    let validate_layout_edges = || layout.edge_owners.validate(layout.edges, &model.edges);
    #[cfg(feature = "layout-shoal-flat")]
    let owner_occurrences = match svg_edges {
        Some(edges) => layout
            .edge_owners
            .validate_projected(edges.edges.len(), &model.edges)?,
        None => validate_layout_edges()?,
    };
    #[cfg(not(feature = "layout-shoal-flat"))]
    let owner_occurrences = validate_layout_edges()?;
    #[cfg(feature = "layout-layered")]
    if let FlowchartSvgRoute::Layered(layered) = layout.route_contract
        && layered.edges.len() != layout.edge_owners.len()
    {
        return Err(Error::InvalidModel {
            message: "Flowchart Layered routes do not match the prepared edge owners".to_owned(),
        });
    }

    let hand_drawn_seed = merman_render_core::rough_svg::operation_randomness(
        services.operation,
        prepared_theme
            .compatibility
            .hand_drawn_seed
            .unwrap_or(services.render_seed as f64),
        "render.flowchart.roughjs",
    );

    let diagram_id = services.diagram_id;

    let owners_in_semantic_order = owner_occurrences.is_none();
    let FlowchartRenderInputs {
        mut render_edges,
        extra_nodes,
    } = prepare_flowchart_render_inputs(
        model,
        render_context,
        layout.edge_owners,
        owner_occurrences,
        layout.route_contract.uses_projected_edges(),
    );
    if let Some(swimlane_layout) = swimlane_layout {
        super::swimlane::apply_swimlane_edge_curves(&mut render_edges, swimlane_layout);
    }

    let wrapping_width = render_config.wrapping_width;
    let node_html_labels = render_config.node_html_labels;
    let edge_html_labels = render_config.edge_html_labels;
    let swimlane_title_html_labels = render_config.swimlane_title_html_labels;
    let node_wrap_mode = render_config.node_wrap_mode;
    let edge_wrap_mode = render_config.edge_wrap_mode;
    let node_padding = render_config.node_padding;
    let text_style = &render_config.text_style;
    let html_label_text_style = &render_config.html_label_text_style;
    let default_edge_interpolate = &render_config.default_edge_interpolate;
    let default_edge_style = &render_config.default_edge_style;
    let node_border_color = &render_config.node_border_color;
    let node_stroke_width = render_config.node_stroke_width;
    let edge_corner_radius = render_config.edge_corner_radius;

    // The frozen index covers semantic nodes. Dagre can also supply helper nodes.
    let mut nodes_by_id = FxHashMap::default();
    if model.indexed_endpoints().is_none() {
        nodes_by_id.reserve(model.nodes.len() + extra_nodes.len());
        for node in &model.nodes {
            nodes_by_id.insert(node.id.as_str(), node);
        }
    }
    for n in &extra_nodes {
        let _ = nodes_by_id.entry(n.id.as_str()).or_insert(n);
    }

    // Source-ported ELK should preserve Mermaid's edge emission order, not the layout engine's
    // internal reordering. `render_edges` already reflects the source-backed ordering rules.
    let edge_order: Vec<FlowchartRenderEdgeRef<'_>> =
        render_edges.iter().map(|edge| edge.as_ref()).collect();
    let edge_slots = FlowchartEdgeSlots::bind(
        layout.edge_owners,
        owners_in_semantic_order,
        edge_order.iter().map(|edge| edge.key),
    )?;

    let swimlane_direction = swimlane_layout.map(|layout| layout.direction);
    let swimlane_lanes_by_id: FxHashMap<&str, &merman_render_core::SwimlaneLaneLayout> =
        swimlane_layout
            .into_iter()
            .flat_map(|layout| layout.lanes.iter())
            .map(|lane| (lane.id.as_str(), lane))
            .collect();
    let swimlane_edge_label_edges_by_node_id: FxHashMap<&str, FlowchartRenderEdgeRef<'_>> =
        swimlane_layout
            .into_iter()
            .flat_map(|layout| layout.edges.iter().zip(layout.edge_owners.iter()))
            .filter_map(|(layout_edge, owner)| {
                let label_node_id = layout_edge.label_node_id.as_deref()?;
                let edge = edge_slots.render_edge(owner, &edge_order)?;
                Some((label_node_id, edge))
            })
            .collect();
    let mut subgraphs_by_id: FxHashMap<&str, &merman_model::families::flowchart::FlowSubgraph> =
        FxHashMap::with_capacity_and_hasher(model.subgraphs.len(), Default::default());
    let mut subgraph_index_by_id: FxHashMap<&str, usize> =
        FxHashMap::with_capacity_and_hasher(model.subgraphs.len(), Default::default());
    let mut subgraph_ids_with_children: FxHashSet<&str> = FxHashSet::default();
    for (subgraph_index, sg) in model.subgraphs.iter().enumerate() {
        let id = sg.id.as_str();
        if let std::collections::hash_map::Entry::Vacant(entry) = subgraphs_by_id.entry(id) {
            entry.insert(sg);
            subgraph_index_by_id.insert(id, subgraph_index);
        }
        if swimlane_layout.is_none()
            && !sg.nodes.is_empty()
            && !render_context.is_subgraph_collapsed(id)
            && render_context.collapsed_replacement(id).is_none()
        {
            subgraph_ids_with_children.insert(id);
        }
    }

    let mut parent = if let Some(swimlane) = swimlane_layout {
        match swimlane.edge_owners.swimlane_hierarchy() {
            Some(hierarchy) => hierarchy.project(
                swimlane.nodes,
                swimlane.lanes,
                swimlane.has_canonical_routes,
                &mut subgraph_ids_with_children,
                services.work_meter,
                work_phase,
            )?,
            None if swimlane.nodes.is_empty() && swimlane.lanes.is_empty() => FxHashMap::default(),
            None => {
                return Err(Error::InvalidModel {
                    message: "missing prepared Swimlane hierarchy".into(),
                });
            }
        }
    } else if model.subgraphs.is_empty() && layout.clusters.is_empty() {
        FxHashMap::default()
    } else {
        crate::hierarchy::flowchart_physical_parents(
            *model,
            (layout.nodes, layout.clusters),
            (
                layout.edge_owners.solved_node_parents(),
                layout.route_contract.group_parents(),
            ),
            &mut subgraph_ids_with_children,
            services.work_meter,
            work_phase,
        )?
    };
    for n in &extra_nodes {
        let id = n.id.as_str();
        let Some((base, _)) = id.split_once("---") else {
            continue;
        };
        if let Some(&p) = parent.get(base) {
            parent.insert(id, p);
        }
    }

    // Layout extraction is the source of truth for recursive cluster roots. Recomputing this from
    // semantic edges loses Mermaid 11.16's explicit-direction extraction branch and can make every
    // node inside an extracted cluster disappear from the SVG DOM.
    let recursive_clusters: FxHashSet<&str> = layout
        .dom_node_order_by_root
        .keys()
        .filter(|id| !id.is_empty())
        .map(String::as_str)
        .collect();

    let skip_layout_nodes_map = for_native_compact
        && model.subgraphs.is_empty()
        && layout.clusters.is_empty()
        && layout.route_contract.is_canonical_axis()
        && model.indexed_endpoints().is_some()
        && layout.nodes.len() == model.nodes.len()
        && layout
            .nodes
            .iter()
            .zip(&model.nodes)
            .all(|(layout_node, model_node)| model_node.id == layout_node.id);
    let mut layout_nodes_by_id: FxHashMap<&str, &LayoutNode> = if skip_layout_nodes_map {
        FxHashMap::default()
    } else {
        FxHashMap::with_capacity_and_hasher(layout.nodes.len(), Default::default())
    };
    if !skip_layout_nodes_map {
        for n in layout.nodes {
            layout_nodes_by_id.insert(n.id.as_str(), n);
        }
    }

    let mut layout_clusters_by_id: FxHashMap<&str, &LayoutCluster> =
        FxHashMap::with_capacity_and_hasher(layout.clusters.len(), Default::default());
    for c in layout.clusters {
        layout_clusters_by_id.insert(c.id.as_str(), c);
    }

    // Mermaid flowchart-v2 does not translate the root `.root` group; node/edge coordinates are
    // already in the Dagre coordinate space (including Dagre's fixed `marginx/marginy=8`).
    // `diagramPadding` is applied only when computing the final SVG viewBox.
    let tx = 0.0;
    let ty = 0.0;

    let node_dom_index = if for_native_compact {
        FxHashMap::default()
    } else {
        flowchart_inventory_dom_indices(model, render_context)
    };
    let flowchart_edge_trace = services.edge_trace;
    let mut palette = super::agentflow::ContainerPalette::new(effective_config);
    palette.has_swimlane_shells = swimlane_layout.is_some();
    if prepared_theme.native.is_some() {
        palette = palette.without_theme_colors();
    }
    let synthetic_lane_color_slot = if palette.color_count() > 0 && !swimlane_lanes_by_id.is_empty()
    {
        let work = services.work_meter;
        work.charge_work(swimlane_lanes_by_id.len(), work_phase)?;
        if swimlane_lanes_by_id
            .keys()
            .any(|id| !subgraphs_by_id.contains_key(id))
        {
            work.charge_work(model.subgraphs.len(), work_phase)?;
            crate::cluster_shell::swimlane::synthetic_swimlane_color_slot(model, &palette)
        } else {
            None
        }
    } else {
        None
    };
    let root = merman_render_core::config::ResolvedRootConfig::from_presentation(effective_config);
    let effective_look_is_neo = root.look().is_neo();
    let security_level_loose = root.is_security_level_loose();
    let canvas = render::cluster::resolve_canvas_color(&root, services);
    let min_node_width = crate::node_geometry::configured_min_node_width(effective_config);
    let collapsed_agentflow_stroke_explicit = [
        "themeVariables.flowContainerStroke",
        "themeVariables.secondaryBorderColor",
    ]
    .into_iter()
    .any(|path| effective_config.explicit_config_owns_path(path));
    let mut ctx = FlowchartRenderCtx {
        prepared_nodes,
        edge_slots,
        model,
        diagram_id,
        diagram_type,
        tx,
        ty,
        measurer: services.measurer,
        config: effective_config,
        root,
        min_node_width,
        collapsed_agentflow_stroke_explicit,
        effective_look_is_neo,
        theme_css: effective_config.get_str("themeCSS").unwrap_or_default(),
        compatibility: &prepared_theme.compatibility,
        native: prepared_theme.native.as_ref(),
        canvas,
        container_label_layers: std::cell::OnceCell::new(),
        #[cfg(feature = "canonical-edge-paint")]
        painted_obstacle_bounds: std::cell::OnceCell::new(),
        #[cfg(feature = "canonical-edge-paint")]
        side_reaches: std::cell::OnceCell::new(),
        palette,
        emitted_palette_slots: std::cell::Cell::default(),
        synthetic_lane_color_slot,
        hand_drawn_seed,
        work_meter: services.work_meter,
        work_phase,
        math_renderer: services.math_renderer,
        svg_label_sidecar: Some(svg_label_sidecar),
        icon_registry: services.icon_registry,
        security_level_loose,
        node_html_labels,
        edge_html_labels,
        swimlane_title_html_labels,
        uses_elk_adapter_dom: layout.route_contract.is_elk_parity(),
        class_defs: &model.class_defs,
        edge_style_plan,
        steps: crate::edge_svg::FlowchartSteps::new(model, effective_config),
        document_ids: std::cell::OnceCell::new(),
        layout,
        swimlane_layout,
        node_border_color,
        node_stroke_width,
        edge_corner_radius,
        default_edge_interpolate,
        default_edge_style,
        trace_edge_id: flowchart_edge_trace.map(|(edge_id, _)| edge_id),
        trace_collector: flowchart_edge_trace.map(|(_, collector)| collector),
        edge_order,
        nodes_by_id,
        subgraphs_by_id,
        subgraph_indices_by_id: subgraph_index_by_id,
        subgraph_ids_with_children,
        tooltips: &model.tooltips,
        recursive_clusters,
        parent,
        layout_nodes_by_id,
        layout_clusters_by_id,
        elk_cluster_geometry: FxHashMap::default(),
        swimlane_direction,
        swimlane_lanes_by_id,
        swimlane_edge_label_edges_by_node_id,
        node_dom_index,
        node_padding,
        wrapping_width,
        node_wrap_mode,
        edge_wrap_mode,
        text_style,
        html_label_text_style,
    };

    ctx.elk_cluster_geometry = super::cluster_geometry::prepare_elk_cluster_geometry(&ctx)?;
    let hierarchy_plan = prepare_flowchart_hierarchy(&ctx, prepared_nodes.schedule())?;
    consume(&ctx, &render_edges, &hierarchy_plan)
}

#[inline]
pub(super) fn charged_edge_route_request<'a>(
    ctx: &'a FlowchartRenderCtx<'a>,
    edge: FlowchartRenderEdgeRef<'a>,
    hierarchy: &FlowchartHierarchyPlan<'_>,
) -> Result<(FlowchartEdgePathGeomRequest<'a>, FlowchartRootOffsets)> {
    let root = hierarchy.edge_root(edge.key)?.unwrap_or("");
    let offsets = hierarchy
        .root_offsets(root)
        .unwrap_or(FlowchartRootOffsets {
            origin_x: 0.0,
            origin_y: 0.0,
            abs_top_transform: 0.0,
        });
    let request = FlowchartEdgePathGeomRequest {
        ctx,
        key: edge.key,
        edge: edge.edge,
        origin_x: offsets.origin_x,
        origin_y: offsets.origin_y,
        trace_enabled: false,
    };
    if !ctx.layout.route_contract.is_canonical_axis()
        && let Some(layout_edge) = ctx.layout_edge(edge.key)
    {
        charge_route_request_points(
            ctx.layout.route_contract,
            layout_edge.points().len(),
            ctx.work_meter,
            edge_paint_phase(ctx),
        )?;
    }
    Ok((request, offsets))
}

fn charge_route_request_points(
    route: FlowchartSvgRoute<'_>,
    count: usize,
    work: &merman_render_core::resources::OperationWorkMeter,
    phase: OperationPhase,
) -> Result<()> {
    if !route.is_canonical_axis() {
        work.charge_work(count.max(2), phase)?;
    }
    Ok(())
}

#[cfg(all(test, feature = "canonical-edge-paint"))]
#[test]
fn canonical_route_request_leaves_point_work_to_the_copy() {
    use merman_render_core::resources::{OperationWorkMeter, RenderResourcePolicy};

    let axis = crate::graph::AxisRoutes {
        nodes: Vec::new(),
        group_parents: Vec::new(),
        struck_group_titles: Default::default(),
        border_stitches: Vec::new(),
        clearance: Default::default(),
        routes: Vec::new(),
        #[cfg(feature = "layout-shoal-flat")]
        svg_edges: None,
    };
    let work = OperationWorkMeter::new(RenderResourcePolicy::default());
    charge_route_request_points(
        FlowchartSvgRoute::CanonicalAxis(&axis),
        12,
        &work,
        OperationPhase::Layout,
    )
    .unwrap();
    assert_eq!(work.used(), 0);
    charge_route_request_points(FlowchartSvgRoute::Legacy, 12, &work, OperationPhase::Layout)
        .unwrap();
    assert_eq!(work.used(), 12);
}

/// Prepares one painted shaft under the shared per-edge work debit.
///
/// The caller owns the batch debit and final checkpoint. A missing shaft requires compact
/// rendering to refuse the request.
#[cfg(all(
    any(feature = "diagram-agentflow", feature = "diagram-flowchart"),
    feature = "layout-dagre",
    any(feature = "native-compact", feature = "test-support")
))]
pub fn prepare_dagre_linear_edge_route(
    ctx: &FlowchartRenderCtx<'_>,
    edge: FlowchartRenderEdgeRef<'_>,
    hierarchy: &FlowchartHierarchyPlan<'_>,
    scratch: &mut FlowchartEdgeDataPointsScratch,
) -> Result<Option<edge_geom::LinearPaintedRoute>> {
    let (request, _) = charged_edge_route_request(ctx, edge, hierarchy)?;
    Ok(edge_geom::dagre_linear_painted_route(request, scratch))
}

/// Prepare the ELK batch through terminal straightening and label separation, before curve
/// formatting and line hops. The caller owns the batch debit and final checkpoint.
pub(super) fn prepare_elk_clipped_routes<'a>(
    ctx: &'a FlowchartRenderCtx<'a>,
    render_edges: &'a [FlowchartRenderEdge<'_>],
    hierarchy: &FlowchartHierarchyPlan<'_>,
    scratch: &mut FlowchartEdgeDataPointsScratch,
) -> Result<
    impl Iterator<
        Item = (
            FlowchartEdgePathGeomRequest<'a>,
            FlowchartRootOffsets,
            edge_geom::ClippedEdgeRoute,
        ),
    > + use<'a>,
> {
    let mut routes = Vec::new();
    let mut routed_edges = Vec::new();
    for edge in render_edges {
        let edge = edge.as_ref();
        let (request, offsets) = charged_edge_route_request(ctx, edge, hierarchy)?;
        if let Some(route) = edge_geom::prepare_edge_route(request, scratch) {
            routes.push(route);
            routed_edges.push((edge, offsets));
        }
    }
    if ctx
        .config
        .get("elk")
        .and_then(|value| value.get("straightenEdges"))
        .and_then(serde_json::Value::as_bool)
        != Some(false)
    {
        edge_geom::straighten_edge_terminals(&mut routes, ctx.work_meter, ctx.work_phase)?;
    }
    edge_geom::separate_edge_labels(
        &mut routes,
        routed_edges.iter().map(|(edge, _)| {
            (
                edge.edge.from.as_str(),
                edge.edge.to.as_str(),
                ctx.model
                    .edge_label_for_occurrence(edge.key, edge.edge)
                    .is_some_and(|label| !label.is_empty()),
            )
        }),
        ctx.work_meter,
        ctx.work_phase,
    )?;
    Ok(routed_edges
        .into_iter()
        .zip(routes)
        .map(move |((edge, offsets), route)| {
            let request = FlowchartEdgePathGeomRequest {
                ctx,
                key: edge.key,
                edge: edge.edge,
                origin_x: offsets.origin_x,
                origin_y: offsets.origin_y,
                trace_enabled: false,
            };
            (request, offsets, route)
        }))
}

pub(super) fn edge_paint_phase(ctx: &FlowchartRenderCtx<'_>) -> OperationPhase {
    match ctx.layout.route_contract {
        #[cfg(feature = "layout-grid")]
        FlowchartSvgRoute::Grid(_) => OperationPhase::Emit,
        #[cfg(feature = "layout-layered")]
        FlowchartSvgRoute::Layered(_) => OperationPhase::Emit,
        _ => ctx.work_phase,
    }
}

pub fn prepare_edge_routes(
    ctx: &FlowchartRenderCtx<'_>,
    render_edges: &[FlowchartRenderEdge<'_>],
    hierarchy: &FlowchartHierarchyPlan<'_>,
    measure_neo_length: bool,
) -> Result<FlowchartEdgePathCache> {
    let phase = edge_paint_phase(ctx);
    ctx.work_meter.charge_work(render_edges.len(), phase)?;
    let mut cache = FlowchartEdgePathCache::new(&ctx.edge_slots, render_edges.len())?;
    let mut scratch = FlowchartEdgeDataPointsScratch::default();
    if ctx.uses_elk_adapter_dom {
        for (request, offsets, route) in
            prepare_elk_clipped_routes(ctx, render_edges, hierarchy, &mut scratch)?
        {
            if let Some(geom) = edge_geom::finish_edge_route(request, route, &mut scratch, false) {
                let geometry = cache.arena.append(geom)?;
                cache.insert(request.key, offsets, geometry);
            }
        }
    } else {
        for edge in render_edges {
            let (request, offsets) = charged_edge_route_request(ctx, edge.as_ref(), hierarchy)?;
            #[cfg(feature = "canonical-edge-paint")]
            if let FlowchartSvgRoute::CanonicalAxis(axis) = ctx.layout.route_contract {
                if let Some(geometry) =
                    edge_geom::paint_canonical_into(request, axis, &mut scratch, &mut cache.arena)?
                {
                    cache.insert(request.key, offsets, geometry);
                }
                continue;
            }
            if let Some(geom) =
                flowchart_compute_edge_path_geom(request, &mut scratch, measure_neo_length)?
            {
                let geometry = cache.arena.append(geom)?;
                cache.insert(request.key, offsets, geometry);
            }
        }
    }
    #[cfg(feature = "layout-grid")]
    if let Some(settings) = ctx.layout.route_contract.grid_paint() {
        edge_geom::apply_grid_line_hops(&mut cache, render_edges, settings, ctx.work_meter)?;
        ctx.work_meter.checkpoint(phase)?;
        return Ok(cache);
    }
    #[cfg(feature = "layout-layered")]
    if let FlowchartSvgRoute::Layered(routes) = ctx.layout.route_contract {
        edge_geom::apply_layered_line_hops(ctx, &mut cache, render_edges, routes.routing)?;
        ctx.work_meter.checkpoint(phase)?;
        return Ok(cache);
    }
    let preserve_dash_mask_length = |edge: &FlowchartRenderEdge<'_>| {
        ctx.compatibility.look.is_neo()
            && flowchart_neo_mask_uses_dash_pairs(edge.edge.as_ref())
            && ctx
                .edge_style_plan
                .animation_for(edge.key)
                .is_ok_and(|animation| !animation.is_active())
    };
    let legacy_hops = matches!(ctx.layout.route_contract, FlowchartSvgRoute::Swimlane)
        || ctx.uses_elk_adapter_dom;
    #[cfg(feature = "layout-shoal-flat")]
    if ctx.swimlane_direction.is_some() && ctx.layout.route_contract.is_canonical_axis() {
        super::swimlane::apply_canonical_line_hops(
            &mut cache,
            render_edges,
            ctx,
            preserve_dash_mask_length,
        )?;
        ctx.work_meter.checkpoint(phase)?;
        return Ok(cache);
    }
    if legacy_hops {
        super::swimlane::apply_line_hops_to_edge_geometries(
            &mut cache,
            render_edges,
            ctx.config,
            ctx.work_meter,
            ctx.uses_elk_adapter_dom,
            |edge| {
                if ctx.uses_elk_adapter_dom {
                    Some(edge_geom::elk_edge_curve(ctx, edge))
                } else {
                    edge.interpolate.as_deref()
                }
            },
            preserve_dash_mask_length,
        )?;
    }
    ctx.work_meter
        .checkpoint(merman_model::OperationPhase::Layout)?;
    Ok(cache)
}

#[cfg(feature = "rough-svg")]
pub(super) fn paints_rough_edges_first(
    ctx: &FlowchartRenderCtx<'_>,
    adaptive_edges: bool,
    cutout_labels: bool,
) -> bool {
    #[cfg(feature = "layout-shoal-flat")]
    if swimlane_label_seating::applies(ctx) {
        return true;
    }
    adaptive_edges
        || cutout_labels
        || uses_theme_sketch(ctx)
        || ctx.layout.route_contract.is_canonical_axis()
        || !ctx.hand_drawn_seed.seed().may_use_math_random()
}

#[cfg(feature = "rough-svg")]
pub(super) fn prepare_rough_edge_paths(
    ctx: &FlowchartRenderCtx<'_>,
    edges: &[super::render_input::FlowchartRenderEdgeRef<'_>],
    cache: &mut FlowchartEdgePathCache,
) -> Result<Option<Bounds>> {
    let hand_drawn = ctx.compatibility.look.is_hand_drawn();
    let theme_sketch = uses_theme_sketch(ctx);
    if !hand_drawn && !theme_sketch {
        return Ok(None);
    }
    let canonical = ctx.layout.route_contract.is_canonical_axis();
    let mut viewport = ViewportSolver::new(ctx.work_meter);
    for edge in edges {
        if !hand_drawn && has_authored_curve(ctx, edge.key) {
            continue;
        }
        let Some(entry) = cache.get(&edge.key) else {
            continue;
        };
        if (entry.geom.line_hop_applied && (canonical || !theme_sketch))
            || entry.geom.emitted_d_for_label.is_some()
        {
            continue;
        }
        ctx.work_meter.charge(entry.geom.d.len().max(1))?;
        if theme_sketch || canonical {
            let markers = ctx.marker_metrics(edge.key, edge.edge)?;
            let segment = edge
                .key
                .self_loop_segment_order()
                .map_or(0, |n| u128::from(n) + 1);
            let identity = ((edge.key.semantic_index() as u128) << 16) | segment;
            let randomness = merman_render_core::rough_svg::element_randomness(
                &ctx.hand_drawn_seed,
                "flow.edge",
                identity.to_le_bytes(),
            );
            let paint_shaft = if canonical {
                merman_render_core::rough_svg::constrained_rough_edge_with_geometry
            } else {
                merman_render_core::rough_svg::constrained_rough_edge_with_short_shaft_split
            };
            let (path, shaft) = paint_shaft(entry.geom.d, markers, ctx.work_meter, &randomness)?;
            let bounds = kurbo::Shape::bounding_box(&shaft);
            let outset = ctx
                .edge_style_plan
                .stroke_outset_for(edge.key)?
                .unwrap_or_default();
            viewport.include(
                Bounds {
                    min_x: bounds.x0 + entry.origin_x,
                    min_y: bounds.y0 + entry.abs_top_transform,
                    max_x: bounds.x1 + entry.origin_x,
                    max_y: bounds.y1 + entry.abs_top_transform,
                },
                outset,
            )?;
            let details = cache.details_mut(edge.key).expect("present occurrence");
            details.pb = Some(path_bounds::SvgPathBounds {
                min_x: bounds.x0,
                min_y: bounds.y0,
                max_x: bounds.x1,
                max_y: bounds.y1,
            });
            details.emitted_d_for_label = Some(path);
            continue;
        }
        let path = render::node::roughjs::roughjs_hand_drawn_stroke_path_for_svg_path(
            entry.geom.d,
            0.3,
            ctx.work_meter,
            &ctx.hand_drawn_seed,
        );
        cache
            .details_mut(edge.key)
            .expect("present occurrence")
            .emitted_d_for_label = path;
    }
    Ok(viewport.into_bounds())
}

#[cfg(any(
    feature = "rough-svg",
    feature = "layout-shoal-flat",
    all(
        feature = "native-compact",
        any(feature = "layout-dagre", feature = "layout-elk")
    )
))]
pub(super) fn uses_theme_sketch(ctx: &FlowchartRenderCtx<'_>) -> bool {
    use merman_theme_contract::v2::EdgeStyle;

    matches!(
        ctx.layout.route_contract,
        FlowchartSvgRoute::CanonicalAxis(_)
            | FlowchartSvgRoute::DagreParity
            | FlowchartSvgRoute::ElkParity
    ) && ctx.native.is_some_and(|native| {
        native.form.edge_style == EdgeStyle::Sketch
            && crate::theme::default_curve(native.form.edge_style, ctx.model, ctx.config).is_some()
    })
}

#[cfg(any(
    feature = "rough-svg",
    feature = "layout-shoal-flat",
    all(
        feature = "native-compact",
        any(feature = "layout-dagre", feature = "layout-elk")
    )
))]
pub(super) fn has_authored_curve(
    ctx: &FlowchartRenderCtx<'_>,
    key: crate::projection::FlowchartEdgeKey,
) -> bool {
    ctx.model
        .edges
        .get(key.semantic_index())
        .is_some_and(|edge| {
            edge.interpolate
                .as_ref()
                .is_some_and(|curve| !curve.is_empty())
        })
}

#[derive(Default)]
pub struct FlowchartEdgeLabels {
    positions: FxHashMap<crate::projection::FlowchartEdgeKey, merman_render_core::LayoutPoint>,
    synthetic: FxHashSet<crate::projection::FlowchartEdgeKey>,
}

impl FlowchartEdgeLabels {
    pub fn prepare(
        ctx: &FlowchartRenderCtx<'_>,
        hierarchy: &FlowchartHierarchyPlan<'_>,
        cache: &FlowchartEdgePathCache,
    ) -> Result<Self> {
        let mut result = Self {
            positions: FxHashMap::default(),
            synthetic: hierarchy
                .rendered_node_ids()
                .filter_map(|id| {
                    ctx.swimlane_edge_label_edges_by_node_id
                        .get(id)
                        .map(|edge| edge.key)
                })
                .collect(),
        };
        result.update(ctx, hierarchy, cache, &ctx.edge_order)?;
        #[cfg(feature = "layout-shoal-flat")]
        if swimlane_label_seating::applies(ctx) && !result.positions.is_empty() {
            swimlane_label_seating::reseat(ctx, cache, &mut result.positions)?;
        }
        Ok(result)
    }

    pub(super) fn update(
        &mut self,
        ctx: &FlowchartRenderCtx<'_>,
        hierarchy: &FlowchartHierarchyPlan<'_>,
        cache: &FlowchartEdgePathCache,
        edges: &[super::render_input::FlowchartRenderEdgeRef<'_>],
    ) -> Result<()> {
        ctx.work_meter.charge(edges.len())?;
        for edge in edges {
            let text = ctx
                .model
                .edge_label_for_occurrence(edge.key, edge.edge)
                .unwrap_or_default();
            if ctx.swimlane_direction.is_some() && !self.synthetic.contains(&edge.key) {
                continue;
            }
            // Keep the resolved canonical seat during subsequent root-local paint updates.
            if ctx.swimlane_direction.is_some()
                && ctx.layout.route_contract.is_canonical_axis()
                && self.positions.contains_key(&edge.key)
            {
                continue;
            }
            if ctx.uses_elk_adapter_dom
                && crate::svg::label::flowchart_label_is_empty_for_render(text)
            {
                continue;
            }
            let Some(layout_edge) = ctx.layout_edge(edge.key) else {
                continue;
            };
            let root = hierarchy.edge_root(edge.key)?.unwrap_or("");
            let offsets = hierarchy
                .root_offsets(root)
                .unwrap_or(FlowchartRootOffsets {
                    origin_x: 0.0,
                    origin_y: 0.0,
                    abs_top_transform: 0.0,
                });
            let (origin_x, origin_y) = if ctx.uses_elk_adapter_dom {
                (0.0, 0.0)
            } else {
                (offsets.origin_x, offsets.origin_y)
            };
            let html = if ctx.swimlane_direction.is_some() {
                ctx.node_html_labels
            } else {
                ctx.edge_html_labels
            };
            let label_type = if ctx.swimlane_direction.is_some() {
                "text"
            } else {
                edge.label_type.as_deref().unwrap_or("text")
            };
            let plain = flowchart_label_plain_text(text, label_type, html);
            let empty = crate::svg::label::flowchart_label_text_is_empty_for_mode(&plain, html);
            let position = if let Some(label) = layout_edge.label() {
                if ctx.swimlane_direction.is_none() && !html && empty && text.is_empty() {
                    continue;
                }
                render::resolve_flowchart_edge_label_position(
                    ctx,
                    edge.key,
                    layout_edge,
                    label,
                    origin_x,
                    origin_y,
                    cache,
                    false,
                )
            } else {
                if ctx.swimlane_direction.is_some() || empty {
                    continue;
                }
                fallback_label_position(ctx, layout_edge.points(), origin_x, origin_y)
            };
            self.positions.insert(
                edge.key,
                merman_render_core::LayoutPoint {
                    x: position.x + origin_x - ctx.tx,
                    y: position.y + origin_y - ctx.ty,
                },
            );
        }
        Ok(())
    }

    pub(super) fn local_position(
        &self,
        key: crate::projection::FlowchartEdgeKey,
        ctx: &FlowchartRenderCtx<'_>,
        origin_x: f64,
        origin_y: f64,
    ) -> Option<merman_render_core::LayoutPoint> {
        self.positions
            .get(&key)
            .map(|point| merman_render_core::LayoutPoint {
                x: point.x + ctx.tx - origin_x,
                y: point.y + ctx.ty - origin_y,
            })
    }

    pub(super) fn position(
        &self,
        key: crate::projection::FlowchartEdgeKey,
    ) -> Option<merman_render_core::LayoutPoint> {
        self.positions.get(&key).cloned()
    }
}

fn fallback_label_position(
    ctx: &FlowchartRenderCtx<'_>,
    points: impl Iterator<Item = merman_render_core::LayoutPoint>,
    origin_x: f64,
    origin_y: f64,
) -> merman_render_core::LayoutPoint {
    let points: Vec<_> = points
        .map(|point| merman_render_core::LayoutPoint {
            x: point.x + ctx.tx - origin_x,
            y: point.y + ctx.ty - origin_y,
        })
        .collect();
    merman_render_core::svg_edge_parity::edge_label_geometry::position_edge_label(
        merman_render_core::LayoutPoint {
            x: ctx.tx - origin_x,
            y: ctx.ty - origin_y,
        },
        None,
        &points,
        "",
        true,
    )
}

#[cfg(feature = "rough-svg")]
pub fn prepare_query_rough_paths(
    ctx: &FlowchartRenderCtx<'_>,
    hierarchy: &FlowchartHierarchyPlan<'_>,
    routes: &mut FlowchartEdgePathCache,
    labels: &FlowchartEdgeLabels,
    services: &FlowchartSvgServices<'_>,
) -> Result<bool> {
    if !ctx.compatibility.look.is_hand_drawn() && !uses_theme_sketch(ctx) {
        return Ok(false);
    }
    let mut needed: FxHashSet<_> = ctx
        .edge_order
        .iter()
        .filter_map(|edge| {
            let route = routes.get(&edge.key)?;
            (labels.position(edge.key).is_some()
                && !route.geom.line_hop_applied
                && !route.geom.label_path_was_explicitly_updated
                && !route.geom.label_path_points.is_empty())
            .then_some(edge.key)
        })
        .collect();
    if needed.is_empty() {
        return Ok(false);
    }
    if uses_theme_sketch(ctx)
        || ctx.layout.route_contract.is_canonical_axis()
        || !ctx.hand_drawn_seed.seed().may_use_math_random()
    {
        for edge in hierarchy
            .ordered_edges()
            .iter()
            .filter(|edge| needed.contains(&edge.key))
        {
            prepare_rough_edge_paths(ctx, std::slice::from_ref(edge), routes)?;
        }
        return Ok(true);
    }

    if paints_rough_edges_first(
        ctx,
        super::edge_fill::FlowchartEdgeFillPlan::applies(ctx),
        super::edge_label_cutout::applies(ctx, services),
    ) {
        for edge in hierarchy.ordered_edges() {
            prepare_rough_edge_paths(ctx, std::slice::from_ref(edge), routes)?;
            needed.remove(&edge.key);
            if needed.is_empty() {
                break;
            }
        }
        return Ok(true);
    }

    // Only earlier emitted geometry can advance the fallback stream used by a requested label.
    // Visit the same root-local clusters, edges and DOM nodes as SVG and stop at the last need.
    let mut frames = vec![(None, 0.0, 0.0, false, 0usize)];
    while let Some((root_id, origin_x, origin_y, initialized, next_node)) = frames.pop() {
        ctx.work_meter.charge(1)?;
        let root = hierarchy.root(root_id)?;
        if !initialized {
            for cluster in root.clusters() {
                render::advance_flowchart_cluster_rough_geometry(ctx, cluster, origin_x, origin_y)?;
            }
            for edge in root.edges() {
                prepare_rough_edge_paths(ctx, std::slice::from_ref(edge), routes)?;
                needed.remove(&edge.key);
                if needed.is_empty() {
                    return Ok(true);
                }
            }
        }
        if ctx.uses_elk_adapter_dom {
            return Ok(true);
        }
        let Some(&id) = root.dom_order().get(next_node) else {
            continue;
        };
        frames.push((root_id, origin_x, origin_y, true, next_node + 1));
        if ctx.swimlane_edge_label_edges_by_node_id.contains_key(id) {
            continue;
        }
        if ctx.subgraphs_by_id.contains_key(id)
            && ctx.subgraph_has_children(id)
            && !ctx.is_subgraph_collapsed(id)
        {
            if ctx.recursive_clusters.contains(id) {
                let offsets = hierarchy.root_offsets(id);
                frames.push((
                    Some(id),
                    offsets.map_or(origin_x, |offsets| offsets.origin_x),
                    offsets.map_or(origin_y, |offsets| offsets.origin_y),
                    false,
                    0,
                ));
            }
        } else {
            render::node::advance_rough_geometry(ctx, id)?;
        }
    }
    Ok(true)
}

pub fn edge_geometry(
    request: FlowchartSvgModelRequest<'_>,
    services: &FlowchartSvgServices<'_>,
) -> Result<Vec<merman_render_core::EdgePaintGeometry>> {
    with_flowchart_paint_context(request, services, |ctx, edges, hierarchy| {
        let routes = prepare_edge_routes(ctx, edges, hierarchy, false)?;
        #[cfg(feature = "rough-svg")]
        let mut routes = routes;
        #[cfg(all(feature = "layout-shoal-flat", feature = "rough-svg"))]
        if swimlane_label_seating::applies(ctx) {
            prepare_rough_edge_paths(ctx, hierarchy.ordered_edges(), &mut routes)?;
        }
        let labels = FlowchartEdgeLabels::prepare(ctx, hierarchy, &routes)?;
        #[cfg(feature = "rough-svg")]
        let mut labels = labels;
        #[cfg(feature = "rough-svg")]
        if prepare_query_rough_paths(ctx, hierarchy, &mut routes, &labels, services)? {
            labels.update(ctx, hierarchy, &routes, &ctx.edge_order)?;
        }
        let mut result = Vec::with_capacity(edges.len());
        for edge in edges {
            let points = routes
                .get(&edge.key)
                .map(|entry| {
                    ctx.work_meter.charge(entry.geom.data_points.len())?;
                    Ok::<_, merman_render_core::Error>(
                        entry
                            .geom
                            .data_points
                            .iter()
                            .map(|point| merman_render_core::LayoutPoint {
                                x: point.x + entry.origin_x - ctx.tx,
                                y: point.y + entry.origin_y - ctx.ty,
                            })
                            .collect(),
                    )
                })
                .transpose()?;
            ctx.work_meter
                .checkpoint(merman_model::OperationPhase::Emit)?;
            result.push(merman_render_core::EdgePaintGeometry {
                id: edge.edge.id.to_string(),
                points,
                label_position: labels.position(edge.key),
            });
        }
        Ok(result)
    })
}
