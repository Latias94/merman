use std::borrow::Cow;

use kurbo::{BezPath, PathEl, Shape, Vec2};
use merman_model::{
    OperationPhase,
    families::flowchart::{FlowEdgeStroke, FlowEdgeVisibility},
};
use merman_render_core::{
    Error, Result, SwimlaneDirection,
    entities::decode_mermaid_entities_for_render_text,
    math::{NativeMathFallbackPolicy, contains_delimited_math},
    mermaid_style::parse_svg_number_or_px,
    paint_scene::{positioned::*, *},
    resources::OperationWorkMeter,
    svg_css::SvgId,
    text::{TextMeasurer, TextStyle},
};
use merman_theme_contract::v2::{EdgeStyle, Elevation, MarkerStyle, Paint, Texture};

use crate::{
    cluster_shell::swimlane_terminal_geometry,
    graph::FlowchartHierarchyPlan,
    markers::{
        FlowchartMarkerBase, flowchart_edge_marker_end_base, flowchart_edge_marker_start_base,
        flowchart_marker_shape_spec,
    },
    projection::FlowchartRenderEdge,
    shapes::FlowchartShape,
    svg::{
        FlowchartSvgModelRequest, FlowchartSvgServices,
        cluster_geometry::painted_cluster_frame,
        edge_label_cutout,
        navigation::resolve_node_navigation,
        paint::{FlowchartEdgeLabels, prepare_edge_routes, with_flowchart_paint_context_in_phase},
        render::cluster::lane_color_slot,
        types::FlowchartRenderCtx,
    },
};

/// Visits the scene of a prepared Swimlane, including layouts delegated to a Flowchart provider.
pub fn with_swimlane_compact_scene<T>(
    request: FlowchartSvgModelRequest<'_>,
    services: &FlowchartSvgServices<'_>,
    standard_debug: bool,
    trusted_theme_css: bool,
    include_interactions: bool,
    _math_policy: NativeMathFallbackPolicy,
    visit: impl FnOnce(&PaintScene<'_>, SceneEdgeLayers<'_>, SvgId<'_>) -> Result<T>,
) -> Result<T> {
    #[cfg(not(feature = "rough-svg"))]
    super::super::paint::check_rough_svg(request)?;
    let meter = services.work_meter;
    meter.checkpoint(OperationPhase::Emit)?;
    let canvas = admit(
        request,
        services,
        standard_debug,
        trusted_theme_css,
        include_interactions,
    )?;
    with_flowchart_paint_context_in_phase(
        request,
        services,
        OperationPhase::Emit,
        |ctx, edges, hierarchy| {
            project(
                request,
                ctx,
                edges,
                hierarchy,
                services,
                canvas,
                include_interactions,
                visit,
            )
        },
    )
}

fn admit(
    request: FlowchartSvgModelRequest<'_>,
    services: &FlowchartSvgServices<'_>,
    standard_debug: bool,
    trusted_theme_css: bool,
    include_interactions: bool,
) -> Result<Option<SceneColor>> {
    let meter = services.work_meter;
    if !standard_debug {
        return Err(unsupported("swimlane diagnostics"));
    }
    let config = request.render_config;
    if config.node_html_labels
        || config.edge_html_labels
        || request.swimlane_layout.is_some() && config.swimlane_title_html_labels
    {
        return Err(unsupported("swimlane HTML labels"));
    }
    if request.prepared_theme.compatibility.look.as_str() != "classic" {
        return Err(unsupported("swimlane look"));
    }
    if let Some(css) = request.effective_config.get_str("themeCSS") {
        meter.charge_emit_work(css.len().div_ceil(32))?;
        if !matches!(css.trim(), "" | "{ /* ERROR: Unbalanced CSS */ }") {
            return Err(if trusted_theme_css {
                unsupported("swimlane authored CSS")
            } else {
                Error::UntrustedThemeCss
            });
        }
    }
    if !request.model.class_defs.is_empty()
        || request
            .model
            .edge_defaults
            .as_ref()
            .is_some_and(|defaults| !defaults.style.is_empty())
    {
        return Err(unsupported("swimlane authored CSS"));
    }
    if request.diagram_title.is_some_and(|title| !title.is_empty()) {
        return Err(unsupported("swimlane diagram title"));
    }
    if !include_interactions && !request.model.tooltips.is_empty() {
        return Err(unsupported("swimlane interaction"));
    }
    for node in &request.model.nodes {
        meter.charge_emit_work(1)?;
        if !include_interactions && (node.link.is_some() || node.have_callback) {
            return Err(unsupported("swimlane interaction"));
        }
        if !node.styles.is_empty() || node.img.is_some() || node.icon.is_some() {
            return Err(unsupported("swimlane authored CSS or node asset"));
        }
        if let Some(owner) = request
            .svg_label_sidecar
            .node_owner(&node.id, request.swimlane_layout.is_some())
            && let Some(source) = request.render_context.render_node_label(node)
            && request
                .svg_label_sidecar
                .compact_math(owner, source)
                .is_some()
        {
            return Err(unsupported("swimlane math label"));
        }
    }
    for (index, group) in request.model.subgraphs.iter().enumerate() {
        meter.charge_emit_work(1)?;
        let (_, styles) = request
            .model
            .subgraph_vertex_styles
            .effective_subgraph_css(index, group);
        if !styles.is_empty() {
            return Err(unsupported("swimlane authored CSS"));
        }
    }
    if services.native_family_theme.is_some_and(|theme| {
        !matches!(theme.elevation, Elevation::Flat) || theme.form.edge_style == EdgeStyle::Sketch
    }) {
        return Err(unsupported("swimlane native material or sketch"));
    }
    let canvas = match (services.canvas_background, services.native_family_theme) {
        (Some(color), _) => Some(ink(&color.to_string())?),
        (None, Some(theme)) => match &theme.roles.canvas {
            Paint::Solid(color) => Some(ink(&color.to_string())?),
            _ => return Err(unsupported("swimlane canvas paint")),
        },
        _ => None,
    };
    if canvas.is_none_or(|color| color.alpha > 0.0)
        && services.native_canvas.is_some_and(|canvas| {
            canvas
                .textures
                .iter()
                .any(|texture| !matches!(texture, Texture::None))
        })
    {
        return Err(unsupported("swimlane canvas texture"));
    }
    Ok(canvas)
}

#[allow(clippy::too_many_arguments)]
fn project<T>(
    request: FlowchartSvgModelRequest<'_>,
    ctx: &FlowchartRenderCtx<'_>,
    edges: &[FlowchartRenderEdge<'_>],
    hierarchy: &FlowchartHierarchyPlan<'_>,
    services: &FlowchartSvgServices<'_>,
    canvas: Option<SceneColor>,
    include_interactions: bool,
    visit: impl FnOnce(&PaintScene<'_>, SceneEdgeLayers<'_>, SvgId<'_>) -> Result<T>,
) -> Result<T> {
    let work = ctx.work_meter;
    let mut groups = Vec::new();
    let mut bounds = None;
    let mut painted_ink = None;
    work.charge_emit_work(request.layout.clusters.len())?;
    let clusters = hierarchy.painted_clusters();
    let palette_borders = request
        .effective_config
        .get("themeVariables")
        .and_then(|variables| variables.get("borderColorArray"))
        .and_then(serde_json::Value::as_array);
    let mut cluster_text = Vec::new();
    for cluster in clusters.iter() {
        let source = ctx.subgraphs_by_id.get(cluster.id.as_str());
        let raw = source
            .zip(ctx.subgraph_indices_by_id.get(cluster.id.as_str()))
            .map_or(cluster.title.as_str(), |(source, index)| {
                ctx.model.subgraph_title_for_render(*index, source)
            });
        cluster_text.push(plain(
            raw,
            source.and_then(|source| source.label_type.as_deref()),
            work,
        )?);
    }
    for (cluster, text) in clusters.iter().zip(&cluster_text) {
        work.charge_emit_work(1)?;
        let mut group = PositionedGroup::new(cluster.id.as_str(), SceneRole::Cluster);
        let terminal = ctx.prepared_nodes.cluster(&cluster.id)?;
        let slot = lane_color_slot(ctx, &cluster.id);
        let palette_fill = slot.and_then(|slot| ctx.palette.background_color(slot));
        let palette_stroke = slot
            .zip(palette_borders)
            .and_then(|(slot, borders)| borders.get(slot))
            .and_then(serde_json::Value::as_str);
        let fill = palette_fill.unwrap_or(&terminal.fill);
        let stroke_width = ctx.native.map_or(1.0, |native| native.form.stroke_width);
        let (at, angle) = if super::is_lane_or_pool_cluster(ctx, &cluster.id)
            && let Some(lane) = ctx.swimlane_lanes_by_id.get(cluster.id.as_str())
            && let Some(direction) = ctx.swimlane_direction
        {
            let canonical = request
                .swimlane_layout
                .is_some_and(|layout| layout.has_canonical_routes);
            let geometry = swimlane_terminal_geometry(lane, direction, canonical);
            let (body, header) = geometry.frame_parts((lane.x, lane.y), direction, canonical);
            let stroke = ctx.native.map(|native| native.guide.to_string());
            let body_fill = ctx.native.map(|native| native.container.to_string());
            let header_fill = ctx.native.map(|native| native.emphasis.to_string());
            let stroke = palette_stroke
                .or(stroke.as_deref())
                .unwrap_or(&terminal.stroke);
            add_rect(
                &mut group,
                &mut bounds,
                &mut painted_ink,
                body,
                0.0,
                paint(
                    palette_fill.or(body_fill.as_deref()).unwrap_or("none"),
                    stroke,
                    stroke_width,
                )?,
            );
            add_rect(
                &mut group,
                &mut bounds,
                &mut painted_ink,
                header,
                0.0,
                paint(
                    palette_fill.or(header_fill.as_deref()).unwrap_or(fill),
                    stroke,
                    stroke_width,
                )?,
            );
            let angle = (direction == SwimlaneDirection::Lr
                || canonical && direction == SwimlaneDirection::Rl)
                .then_some(-90.0);
            (
                Point::new(geometry.title_label.x, geometry.title_label.y),
                angle,
            )
        } else {
            let frame = painted_cluster_frame(ctx, cluster).bounds();
            let radius = ctx
                .native
                .map_or(0.0, |native| native.form.container_radius);
            add_rect(
                &mut group,
                &mut bounds,
                &mut painted_ink,
                frame,
                radius,
                paint(
                    fill,
                    palette_stroke.unwrap_or(&terminal.stroke),
                    stroke_width,
                )?,
            );
            (
                Point::new(cluster.title_label.x, cluster.title_label.y),
                None,
            )
        };
        let font = &terminal.title_text_style;
        let title_color = ctx.native.map(|native| native.on_emphasis.to_string());
        let color = ink(title_color
            .as_deref()
            .unwrap_or(&ctx.compatibility.title_color))?;
        let title_id = format!("{}-title", cluster.id);
        groups.push(group);
        let mut title = PositionedGroup::new(title_id, SceneRole::Annotation);
        if let Some(angle) = angle {
            let (effects, _) = rotation(at, angle)?;
            title.effects = Some(effects);
        }
        add_label(
            &mut title,
            &mut bounds,
            text,
            at,
            font,
            color,
            services.measurer,
            angle,
        )?;
        if !text.is_empty() {
            groups.push(title);
        }
    }

    let mut edge_text = Vec::new();
    for edge in edges {
        work.charge_emit_work(1)?;
        if !edge.edge.style.is_empty()
            || edge.edge.animate.is_some()
            || edge.edge.animation.is_some()
        {
            return Err(unsupported("swimlane authored edge paint"));
        }
        let raw = ctx
            .model
            .edge_label_for_render(edge.key.semantic_index(), &edge.edge)
            .unwrap_or("");
        edge_text.push(plain(raw, edge.edge.label_type.as_deref(), work)?);
    }
    let routes = prepare_edge_routes(ctx, edges, hierarchy, false)?;
    let labels = FlowchartEdgeLabels::prepare(ctx, hierarchy, &routes)?;
    if edge_text.iter().any(|text| !text.is_empty()) && edge_label_cutout::applies(ctx, services) {
        return Err(unsupported("swimlane edge label cutout"));
    }
    let line = ink(&ctx.compatibility.line_color)?;
    let arrow = ink(&ctx.compatibility.arrowhead_color)?;
    let width = parse_svg_number_or_px(&ctx.compatibility.normal_edge_css_width())
        .filter(|width| *width > 0.0)
        .ok_or_else(|| unsupported("swimlane stroke width"))?;
    let mut markers = Vec::new();
    let mut marker_ids = rustc_hash::FxHashMap::default();
    let mut captions = Vec::new();
    for (edge, text) in edges.iter().zip(&edge_text) {
        work.charge_emit_work(1)?;
        if edge.edge.visibility == FlowEdgeVisibility::Invisible {
            continue;
        }
        let Some(route) = routes.get(&edge.key) else {
            continue;
        };
        work.charge_emit_work(1 + route.geom.d.len().div_ceil(16))?;
        let mut path =
            BezPath::from_svg(route.geom.d).map_err(|_| unsupported("swimlane edge path"))?;
        path.apply_affine(Affine::translate(Vec2::new(
            route.origin_x - ctx.tx,
            route.origin_y - ctx.ty,
        )));
        if path.elements().len() < 2 {
            continue;
        }
        let mut refs = [None; 2];
        for (reference, kind) in refs.iter_mut().zip([
            flowchart_edge_marker_start_base(&edge.edge),
            flowchart_edge_marker_end_base(&edge.edge),
        ]) {
            if let Some(kind) = kind {
                #[cfg(any(feature = "canonical-edge-paint", test))]
                let marker_width = ctx.edge_style_plan.point_marker_width_for(
                    edge.key,
                    &edge.edge,
                    ctx.marker_style(),
                )?;
                #[cfg(not(any(feature = "canonical-edge-paint", test)))]
                let marker_width = Default::default();
                let key = (kind, marker_width);
                if let Some(&previous) = marker_ids.get(&key) {
                    *reference = Some(previous);
                } else {
                    let index = SceneMarkerRef(markers.len());
                    markers.push(marker(
                        kind,
                        arrow,
                        ctx.marker_style(),
                        ctx.layout.route_contract.is_canonical_axis(),
                        marker_width,
                    )?);
                    marker_ids.insert(key, index);
                    *reference = Some(index);
                }
            }
        }
        let mut stroke = SceneStroke::new(
            line,
            if edge.edge.stroke_kind == FlowEdgeStroke::Thick {
                3.5
            } else {
                width
            },
        );
        stroke.dash = (edge.edge.stroke_kind == FlowEdgeStroke::Dotted).then_some([2.0, 2.0]);
        let outset = if refs.iter().any(Option::is_some) {
            8.0
        } else {
            stroke.width / 2.0
        };
        let path_box = path.bounding_box();
        include(&mut bounds, path_box);
        include(&mut painted_ink, path_box.inflate(outset, outset));
        let mut group = PositionedGroup::new(edge.edge.id.as_str(), SceneRole::Edge);
        group.path_with_markers(
            path.elements().iter().map(scene_command).collect(),
            ScenePaint {
                fill: None,
                stroke: Some(stroke),
            },
            refs[0],
            refs[1],
        );
        groups.push(group);
        if !text.is_empty()
            && let Some(at) = labels.position(edge.key)
        {
            let mut caption =
                PositionedGroup::new(format!("{}-label", edge.edge.id), SceneRole::EdgeLabel);
            let font = ctx.edge_style_plan.terminal_label_text_style(edge.key)?;
            let at = Point::new(at.x, at.y);
            let style =
                StyledLabelStyle::from_text_style(font, ink(&ctx.compatibility.text_color)?)?;
            if let Some(text) = label_styled(
                text,
                at,
                SceneTextAnchor::Middle,
                LabelBaseline::Middle,
                style,
                services.measurer,
            )? {
                let backplate = text.bounds().inflate(2.0, 2.0);
                add_rect(
                    &mut caption,
                    &mut bounds,
                    &mut painted_ink,
                    backplate,
                    0.0,
                    ScenePaint {
                        fill: fill(&ctx.compatibility.edge_label_background)?,
                        stroke: None,
                    },
                );
                caption.push_label(text);
                captions.push(caption);
            }
        }
    }
    let mut node_text = Vec::new();
    let mut node_hrefs = Vec::new();
    let security = ctx.root.navigation_security();
    for node in request.layout.nodes {
        work.charge_emit_work(1)?;
        let authored = ctx.node_by_id(node.id.as_str());
        let raw = authored
            .and_then(|node| ctx.model.node_label_for_render(node))
            .unwrap_or(&node.id);
        node_text.push(plain(
            raw,
            authored.and_then(|node| node.label_type.as_deref()),
            work,
        )?);
        let navigation = if include_interactions {
            if let Some(href) = authored.and_then(|node| node.link.as_deref()) {
                work.charge_emit_work(href.len().div_ceil(32))?;
            }
            authored.and_then(|node| resolve_node_navigation(node, security))
        } else {
            None
        };
        node_hrefs.push(navigation);
    }
    let node_shapes: rustc_hash::FxHashMap<_, _> = if let Some(layout) = request.swimlane_layout {
        work.charge_emit_work(layout.nodes.len())?;
        layout
            .nodes
            .iter()
            .filter(|node| !node.is_edge_label)
            .map(|node| (node.id.as_str(), node.shape.as_str()))
            .collect()
    } else {
        Default::default()
    };
    for ((node, text), navigation) in request.layout.nodes.iter().zip(&node_text).zip(&node_hrefs) {
        work.charge_emit_work(1)?;
        if node.is_cluster {
            continue;
        }
        let authored = ctx.node_by_id(node.id.as_str());
        let shape = node_shapes
            .get(node.id.as_str())
            .copied()
            .or_else(|| authored.and_then(|node| node.layout_shape.as_deref()))
            .unwrap_or("rect");
        let shape =
            FlowchartShape::resolve(shape).ok_or_else(|| unsupported("swimlane node shape"))?;
        let terminal = ctx
            .prepared_nodes
            .node(&node.id)
            .ok_or_else(|| unsupported("swimlane node terminal"))?;
        let node_colors = ctx.native.and_then(|native| {
            native.node_colors(
                Some(shape),
                ctx.dom_ordinal(node.id.as_str()),
                authored.map_or(&[], |node| node.classes.as_slice()),
            )
        });
        let node_fill = node_colors.map(|(fill, _)| fill.to_string());
        let node_text = node_colors.map(|(_, text)| text.to_string());
        let paint = paint(
            node_fill.as_deref().unwrap_or(&ctx.compatibility.main_bkg),
            ctx.node_border_color,
            f64::from(terminal.selection.stroke_width),
        )?;
        let color = ink(node_text
            .as_deref()
            .unwrap_or(&ctx.compatibility.node_text_color))?;
        let mut group = PositionedGroup::new(node.id.as_str(), SceneRole::Node);
        let center = Point::new(node.x, node.y);
        let frame = Rect::from_center_size(center, (node.width, node.height));
        add_node_shape(
            &mut group,
            &mut bounds,
            &mut painted_ink,
            shape,
            frame,
            &terminal.selection,
            paint,
        )?;
        if include_interactions {
            let tooltip = ctx.tooltips.get(node.id.as_str()).map(String::as_str);
            let href = navigation
                .as_ref()
                .and_then(|navigation| navigation.href.as_ref())
                .map(|href| href.as_str());
            let target = navigation.as_ref().and_then(|navigation| navigation.target);
            if href.is_some() || tooltip.is_some() {
                work.charge_emit_work(
                    1 + tooltip.map_or(0, str::len).div_ceil(32)
                        + target.map_or(0, str::len).div_ceil(32),
                )?;
                group.interaction = Some(SceneInteraction {
                    owner_id: &node.id,
                    href,
                    target,
                    tooltip,
                });
            }
        }
        add_label(
            &mut group,
            &mut bounds,
            text,
            center,
            &terminal.source_text_style,
            color,
            services.measurer,
            None,
        )?;
        groups.push(group);
    }
    groups.extend(captions);
    let bounds = bounds.ok_or_else(|| unsupported("swimlane empty scene"))?;
    let padding = request.render_config.diagram_padding;
    let padded = bounds.inflate(padding, padding);
    let final_bounds = painted_ink.map_or(padded, |ink| padded.union(ink));
    let viewport = viewport(final_bounds, &services.root_viewport, canvas)?;
    let title = plain(request.model.acc_title.as_deref().unwrap_or(""), None, work)?;
    let description = plain(request.model.acc_descr.as_deref().unwrap_or(""), None, work)?;
    let metadata = SceneMetadata {
        title: (!title.is_empty()).then_some(&title),
        description: (!description.is_empty()).then_some(&description),
    };
    with_scene_and_markers(&groups, &markers, viewport, metadata, work, |scene| {
        visit(scene, SceneEdgeLayers::default(), services.diagram_id)
    })
}

fn add_node_shape(
    group: &mut PositionedGroup<'_>,
    bounds: &mut Option<Rect>,
    painted_ink: &mut Option<Rect>,
    shape: FlowchartShape,
    frame: Rect,
    selection: &crate::style::node::PreparedNodeSelection,
    paint: ScenePaint,
) -> Result<()> {
    match shape {
        FlowchartShape::Process | FlowchartShape::RoundedRectangle | FlowchartShape::Stadium => {
            let radius = match shape {
                FlowchartShape::Stadium => frame.height() / 2.0,
                FlowchartShape::RoundedRectangle => selection
                    .native_radius
                    .map(f64::from)
                    .or(selection.configured_radius)
                    .unwrap_or(5.0),
                _ => selection.native_radius.map_or(0.0, f64::from),
            };
            add_rect(group, bounds, painted_ink, frame, radius, paint);
            return Ok(());
        }
        FlowchartShape::Circle => group.push(SceneItem::Circle(SceneCircle {
            center: [frame.center().x, frame.center().y],
            radius: frame.width().min(frame.height()) / 2.0,
            paint,
        })),
        FlowchartShape::Diamond => {
            let center = frame.center();
            group.polygon(
                vec![
                    [center.x, frame.y0],
                    [frame.x1, center.y],
                    [center.x, frame.y1],
                    [frame.x0, center.y],
                ],
                paint,
            );
        }
        FlowchartShape::Text => return Ok(()),
        _ => return Err(unsupported("swimlane node shape")),
    }
    let outset = paint.stroke.map_or(0.0, |stroke| stroke.width / 2.0);
    include(bounds, frame);
    include(painted_ink, frame.inflate(outset, outset));
    Ok(())
}

fn plain<'a>(text: &'a str, kind: Option<&str>, work: &OperationWorkMeter) -> Result<Cow<'a, str>> {
    work.charge_emit_work(1 + text.len().div_ceil(32))?;
    if kind.is_some_and(|kind| match kind {
        "markdown" => !crate::svg_label::markdown_matches_non_markdown_svg_source(text),
        "text" | "string" | "" => false,
        _ => true,
    }) || text.contains(['\n', '\r'])
        || text.contains('<') && text.contains('>')
        || contains_delimited_math(text)
    {
        return Err(unsupported("swimlane rich or math label"));
    }
    Ok(decode_mermaid_entities_for_render_text(text.trim()))
}

fn include(bounds: &mut Option<Rect>, frame: Rect) {
    *bounds = Some(bounds.map_or(frame, |bounds| bounds.union(frame)));
}

#[cfg(all(test, feature = "native-compact"))]
mod tests;

fn add_rect(
    group: &mut PositionedGroup<'_>,
    bounds: &mut Option<Rect>,
    painted_ink: &mut Option<Rect>,
    frame: Rect,
    radius: f64,
    paint: ScenePaint,
) {
    if frame.is_zero_area() {
        return;
    }
    group.push(SceneItem::Rect(SceneRect {
        bounds: scene_box(frame),
        radius,
        paint,
    }));
    let outset = paint.stroke.map_or(0.0, |stroke| stroke.width / 2.0);
    include(bounds, frame);
    include(painted_ink, frame.inflate(outset, outset));
}

#[allow(clippy::too_many_arguments)]
fn add_label<'a>(
    group: &mut PositionedGroup<'a>,
    bounds: &mut Option<Rect>,
    text: &'a str,
    at: Point,
    font: &'a TextStyle,
    color: SceneColor,
    measurer: &dyn TextMeasurer,
    angle: Option<f64>,
) -> Result<()> {
    let style = StyledLabelStyle::from_text_style(font, color)?;
    if let Some(label) = label_styled(
        text,
        at,
        SceneTextAnchor::Middle,
        LabelBaseline::Middle,
        style,
        measurer,
    )? {
        let frame = label.bounds();
        let frame = if let Some(angle) = angle {
            rotation(at, angle)?.1.transform_rect_bbox(frame)
        } else {
            frame
        };
        include(bounds, frame);
        group.push_label(label);
    }
    Ok(())
}

fn scene_command(element: &PathEl) -> ScenePathCommand {
    match *element {
        PathEl::MoveTo(to) => ScenePathCommand::MoveTo([to.x, to.y]),
        PathEl::LineTo(to) => ScenePathCommand::LineTo([to.x, to.y]),
        PathEl::QuadTo(control, end) => ScenePathCommand::QuadTo {
            control: [control.x, control.y],
            end: [end.x, end.y],
        },
        PathEl::CurveTo(control1, control2, end) => ScenePathCommand::CubicTo {
            control1: [control1.x, control1.y],
            control2: [control2.x, control2.y],
            end: [end.x, end.y],
        },
        PathEl::ClosePath => ScenePathCommand::Close,
    }
}

fn marker(
    kind: FlowchartMarkerBase,
    color: SceneColor,
    style: MarkerStyle,
    canonical: bool,
    width: crate::markers::FlowchartPointMarkerWidth,
) -> Result<SceneMarker<'static>> {
    use ScenePathCommand::*;
    let start = match kind {
        FlowchartMarkerBase::PointStart => true,
        FlowchartMarkerBase::PointEnd => false,
        _ => return Err(unsupported("swimlane edge marker")),
    };
    if canonical && let Some(marker) = crate::markers::themed_point_marker(style, width) {
        return Ok(marker.compact(color));
    }
    if style != MarkerStyle::Classic {
        return Err(unsupported("swimlane edge marker style"));
    }
    let spec = flowchart_marker_shape_spec(kind, false);
    #[cfg(feature = "canonical-edge-paint")]
    let viewport = if canonical {
        spec.viewport_for(width)
    } else {
        spec.viewport
    };
    #[cfg(not(feature = "canonical-edge-paint"))]
    let viewport = spec.viewport;
    let commands: &[_] = if start {
        &[
            MoveTo([0.0, 5.0]),
            LineTo([10.0, 10.0]),
            LineTo([10.0, 0.0]),
            Close,
        ]
    } else {
        &[
            MoveTo([0.0, 0.0]),
            LineTo([10.0, 5.0]),
            LineTo([0.0, 10.0]),
            Close,
        ]
    };
    Ok(SceneMarker {
        view_box: Some(SceneBox {
            x: 0.0,
            y: 0.0,
            width: viewport.view_box[0],
            height: viewport.view_box[1],
        }),
        reference: viewport.reference,
        width: viewport.size[0],
        height: viewport.size[1],
        units: SceneMarkerUnits::UserSpaceOnUse,
        orient: SceneMarkerOrient::Auto,
        round_stroke: false,
        commands,
        paint: ScenePaint {
            fill: Some(color),
            stroke: Some(SceneStroke::new(color, 1.0)),
        },
        extra_parts: &[],
        overflow_visible: Some(false),
    })
}
