//! NativeCompact projection of prepared Flowchart and Agentflow paint.

use std::{borrow::Cow, ops::Range};

use kurbo::{Rect, Vec2};
use merman_model::{
    OperationPhase,
    families::flowchart::{FlowEdgeMarker, FlowEdgeStroke, FlowEdgeVisibility},
};
#[cfg(any(feature = "layout-dagre", feature = "layout-elk"))]
use merman_render_core::LayoutLabel;
#[cfg(feature = "layout-shoal-flat")]
use merman_render_core::route_paint::{RouteCommand, RoutePaintWork};
use merman_render_core::{
    Error, Result,
    entities::decode_mermaid_entities_for_render_text,
    math::NativeMathFallbackPolicy,
    number_format::canonicalize_number,
    paint_scene::{
        self, PaintScene, SceneBox, SceneClipWindow, SceneColor, SceneEdgeLayer, SceneEdgeLayers,
        SceneFontFamily, SceneInteraction, SceneItem, SceneMarker, SceneMarkerRef, SceneMetadata,
        ScenePaint, ScenePath, ScenePathCommand, SceneRole, SceneStroke, SceneSurfaceClip,
        SceneTextStyle, SceneViewport,
    },
    resources::OperationWorkMeter,
    root_svg,
    svg_css::SvgId,
    svg_output::SvgOutputProfile,
    text::{FontStyle, parse_css_font_stack},
    theme_svg::{elevation::HardShadows, marker::arrow_commands},
    xml::strip_forbidden_xml_1_0_chars_cow_with_checkpoints,
};
use merman_theme_contract::v2::{Color, Elevation, MarkerStyle, Paint, Texture};
use rustc_hash::FxHashMap;

use crate::{
    compact_style::{CompactStyles, color_key},
    graph::FlowchartHierarchyPlan,
    markers::{FlowchartPointMarkerWidth, themed_point_marker},
    projection::{FlowchartRenderEdge, FlowchartRenderEdgeRef},
};

#[cfg(any(feature = "layout-dagre", feature = "layout-elk"))]
use super::edge_geom::LinearPaintedRoute;
#[cfg(feature = "layout-dagre")]
use super::paint::prepare_dagre_linear_edge_route;
use super::{
    FlowchartSvgModelRequest, FlowchartSvgRoute, FlowchartSvgServices,
    defs::{compact_point_marker, compact_point_viewport},
    edge_fill::FlowchartEdgeFillPlan,
    edge_label_cutout,
    paint::with_flowchart_paint_context_in_phase,
    types::{FlowchartEdgeDataPointsScratch, FlowchartRenderCtx},
};
#[cfg(feature = "layout-shoal-flat")]
use super::{
    edge_fill::FillRoute, edge_geom::paint_canonical_edge_commands,
    paint::charged_edge_route_request,
};
#[cfg(feature = "layout-elk")]
use super::{edge_geom::elk_straight_painted_route, paint::prepare_elk_clipped_routes};

mod captions;
mod clusters;
mod layers;
mod nodes;
mod order;
mod text;

use captions::Captions;
use clusters::Clusters;
use layers::{GroupOffsets, LayerItems, scene_group};
use nodes::{NodeItems, PreparedNodes};
use order::ProjectionOrder;

const MAX_TOKEN_BYTES: usize = 8 * 1024;
const DOTTED_DASH: [f64; 2] = [2.0, 2.0];
const SVG_DEFAULT_MITER_LIMIT: f64 = 4.0;

fn unsupported(meter: &OperationWorkMeter, reason: &'static str) -> Error {
    meter.checkpoint(OperationPhase::Emit).err().map_or(
        Error::UnsupportedSvgOutputProfile {
            profile: SvgOutputProfile::NativeCompact,
            reason,
        },
        Into::into,
    )
}

fn invalid(message: &'static str) -> Error {
    Error::InvalidModel {
        message: message.to_owned(),
    }
}

fn admit_token(text: &str, meter: &OperationWorkMeter) -> Result<()> {
    if text.len() > MAX_TOKEN_BYTES {
        return Err(unsupported(meter, "flowchart-token-bytes"));
    }
    meter.charge_emit_work(1 + text.len().div_ceil(32))?;
    Ok(())
}

fn resolved_color(text: &str, meter: &OperationWorkMeter) -> Result<SceneColor> {
    admit_token(text, meter)?;
    let color = merman_model::css_color::parse(text.trim())
        .ok_or_else(|| unsupported(meter, "flowchart-paint"))?
        .rgba;
    meter.checkpoint(OperationPhase::Emit)?;
    Ok(color)
}

fn resolved_fill(text: &str, meter: &OperationWorkMeter) -> Result<Option<SceneColor>> {
    if text.len() <= MAX_TOKEN_BYTES && text.trim().eq_ignore_ascii_case("none") {
        admit_token(text, meter)?;
        return Ok(None);
    }
    resolved_color(text, meter).map(Some)
}

fn css_width(text: &str, meter: &OperationWorkMeter) -> Result<f64> {
    admit_token(text, meter)?;
    text.parse::<f64>()
        .ok()
        .filter(|width| width.is_finite() && *width > 0.0)
        .ok_or_else(|| unsupported(meter, "flowchart-stroke-width"))
}

fn solid_color(color: Color) -> SceneColor {
    let [red, green, blue, alpha] = color.channels().map(f64::from);
    SceneColor {
        red,
        green,
        blue,
        alpha: alpha / 255.0,
    }
}

fn admit_native_paint<'a>(
    services: &FlowchartSvgServices<'a>,
) -> Result<(Option<SceneColor>, HardShadows<'a>)> {
    let meter = services.work_meter;
    let native = services.native_family_theme;
    let background = services.canvas_background.map(Paint::Solid);
    let paint = background
        .as_ref()
        .or_else(|| native.map(|theme| &theme.roles.canvas));
    let transparent = matches!(paint, Some(Paint::Solid(color)) if color.channels()[3] == 0);
    if !transparent
        && let Some(canvas) = services.native_canvas
        && canvas
            .textures
            .iter()
            .any(|texture| !matches!(texture, Texture::None))
    {
        return Err(unsupported(meter, "flowchart-canvas-texture"));
    }
    let elevation = native.map_or(&Elevation::Flat, |theme| &theme.elevation);
    let shadows = HardShadows::resolve(elevation)
        .ok_or_else(|| unsupported(meter, "flowchart-native-material"))?;
    let canvas = match paint {
        None => None,
        Some(Paint::Solid(color)) => (!transparent).then(|| solid_color(*color)),
        Some(_) => return Err(unsupported(meter, "flowchart-canvas-paint")),
    };
    Ok((canvas, shadows))
}

fn admit_request(
    request: FlowchartSvgModelRequest<'_>,
    meter: &OperationWorkMeter,
    standard_debug: bool,
    trusted_theme_css: bool,
    include_interactions: bool,
) -> Result<()> {
    meter.checkpoint(OperationPhase::Emit)?;
    if !standard_debug {
        return Err(unsupported(meter, "flowchart-diagnostics"));
    }
    let model = request.model;
    let config = request.render_config;
    let route = request.layout.route_contract;
    let curve = config.default_edge_interpolate.as_str();
    let (supported_curve, reason) = match route {
        #[cfg(feature = "layout-dagre")]
        FlowchartSvgRoute::DagreParity => (
            curve == "linear",
            "flowchart-requires-classic-dagre-linear-svg-labels",
        ),
        #[cfg(feature = "layout-elk")]
        FlowchartSvgRoute::ElkParity => (
            curve == "rounded",
            "flowchart-requires-classic-elk-rounded-svg-labels",
        ),
        #[cfg(feature = "layout-shoal-flat")]
        FlowchartSvgRoute::CanonicalAxis(_) => (
            merman_render_core::route_paint::RouteStyle::is_known_interpolate(curve),
            "flowchart-requires-classic-shoal-svg-labels-and-supported-curve",
        ),
        _ => {
            return Err(unsupported(
                meter,
                "flowchart-requires-classic-dagre-linear-svg-labels",
            ));
        }
    };
    if request.prepared_theme.compatibility.look.as_str() != "classic"
        || !supported_curve
        || config.node_html_labels
        || config.edge_html_labels
    {
        return Err(unsupported(meter, reason));
    }
    #[cfg(feature = "layout-elk")]
    if route.is_elk_parity() && request.effective_config.get_bool("elk.lineHops") != Some(false) {
        return Err(unsupported(meter, "flowchart-elk-line-hops"));
    }
    if request.swimlane_layout.is_some()
        || model.nodes.is_empty()
        || request.diagram_title.is_some_and(|title| !title.is_empty())
    {
        return Err(unsupported(meter, "flowchart-groups-title-or-empty"));
    }
    if !include_interactions && !model.tooltips.is_empty() {
        return Err(unsupported(meter, "flowchart-interaction"));
    }
    if let Some(css) = request.effective_config.get_str("themeCSS") {
        admit_token(css, meter)?;
        let css = css.trim();
        if !css.is_empty() && css != "{ /* ERROR: Unbalanced CSS */ }" {
            if !trusted_theme_css {
                return Err(Error::UntrustedThemeCss);
            }
            return Err(unsupported(meter, "flowchart-authored-css"));
        }
    }
    Ok(())
}

fn admit_edge(
    ctx: &FlowchartRenderCtx<'_>,
    render_edge: FlowchartRenderEdgeRef<'_>,
) -> Result<usize> {
    let meter = ctx.work_meter;
    meter.checkpoint(OperationPhase::Emit)?;
    let edge = render_edge.edge;
    let marker_count = match (
        edge.edge_type.as_deref(),
        edge.start_marker,
        edge.end_marker,
    ) {
        (Some("arrow_open"), FlowEdgeMarker::None, FlowEdgeMarker::None) => 0,
        (Some("arrow_point"), FlowEdgeMarker::None, FlowEdgeMarker::Point) => 1,
        (Some("double_arrow_point"), FlowEdgeMarker::Point, FlowEdgeMarker::Point) => 2,
        _ => return Err(unsupported(meter, "flowchart-edge-shape-or-style")),
    };
    let valid_stroke = matches!(
        (edge.stroke_kind, edge.stroke.as_deref()),
        (FlowEdgeStroke::Normal, None | Some("normal"))
            | (FlowEdgeStroke::Dotted, Some("dotted"))
            | (FlowEdgeStroke::Thick, Some("thick"))
    );
    let valid_curve = match edge.interpolate.as_deref() {
        None | Some("linear") => true,
        Some("rounded") => {
            ctx.layout.route_contract.is_elk_parity()
                || ctx.layout.route_contract.is_canonical_axis()
        }
        #[cfg(feature = "layout-shoal-flat")]
        Some(curve) if merman_render_core::route_paint::RouteStyle::is_known_interpolate(curve) => {
            ctx.layout.route_contract.is_canonical_axis()
        }
        #[cfg(not(feature = "layout-shoal-flat"))]
        Some("basis") => ctx.layout.route_contract.is_canonical_axis(),
        Some(_) => false,
    };
    if !valid_stroke
        || !valid_curve
        || edge.visibility != FlowEdgeVisibility::Visible
        || edge.from == edge.to
        || render_edge.key.self_loop_segment_order().is_some()
        || edge.is_user_defined_id
        || !edge.classes.is_empty()
        || edge.animate.is_some()
        || edge.animation.is_some()
        || edge.step.is_some()
    {
        return Err(unsupported(meter, "flowchart-edge-shape-or-style"));
    }
    let layout = ctx
        .layout_edge(render_edge.key)
        .ok_or_else(|| invalid("missing Flowchart layout edge"))?;
    let materialized = layout.materialized();
    let canonical_axis = ctx.layout.route_contract.is_canonical_axis();
    if materialized.is_none() && !canonical_axis {
        return Err(invalid("missing Flowchart layout edge"));
    }
    if ctx
        .edge_style_plan
        .animation_for(render_edge.key)?
        .is_active()
        || materialized.is_some_and(|layout| {
            layout.start_label_left.is_some()
                || layout.start_label_right.is_some()
                || layout.end_label_left.is_some()
                || layout.end_label_right.is_some()
                || layout.start_marker.is_some()
                || layout.end_marker.is_some()
                || layout.stroke_dasharray.is_some()
        })
    {
        return Err(unsupported(meter, "flowchart-edge-style"));
    }
    Ok(marker_count)
}

fn reserve(items: &mut Vec<impl Sized>, additional: usize) -> Result<()> {
    items
        .try_reserve(additional)
        .map_err(|_| invalid("Flowchart compact scene capacity"))
}

fn scene_box(bounds: Rect) -> SceneBox {
    SceneBox {
        x: bounds.x0,
        y: bounds.y0,
        width: bounds.width(),
        height: bounds.height(),
    }
}

fn contain_painted_bounds(mut view: root_svg::DiagramBounds, ink: Rect) -> root_svg::DiagramBounds {
    let max_x = view.min_x + view.width;
    if ink.x0 < view.min_x || ink.x1 > max_x {
        view.min_x = view.min_x.min(ink.x0);
        view.width = max_x.max(ink.x1) - view.min_x;
    }
    let max_y = view.min_y + view.height;
    if ink.y0 < view.min_y || ink.y1 > max_y {
        view.min_y = view.min_y.min(ink.y0);
        view.height = max_y.max(ink.y1) - view.min_y;
    }
    view
}

struct EdgeSpan {
    commands: Range<usize>,
    #[cfg(feature = "layout-shoal-flat")]
    tips: [Option<kurbo::Point>; 2],
    stroke: SceneStroke,
    authored_stroke_color: Option<SceneColor>,
    marker_width: FlowchartPointMarkerWidth,
    marker_ink: [Option<Rect>; 2],
    shaft: Rect,
    caption: Option<Rect>,
}

type EdgeMarkerKey = (Option<[u64; 4]>, bool, FlowchartPointMarkerWidth);

struct EdgeMarkers<'a> {
    mode: (MarkerStyle, bool),
    commands: [Option<&'a [ScenePathCommand]>; 2],
    base_color: SceneColor,
    definitions: Vec<SceneMarker<'a>>,
    variants: FxHashMap<EdgeMarkerKey, SceneMarkerRef>,
    recent: [Option<(EdgeMarkerKey, SceneMarkerRef)>; 2],
}

impl<'a> EdgeMarkers<'a> {
    fn new(
        mode: (MarkerStyle, bool),
        commands: [Option<&'a [ScenePathCommand]>; 2],
        base_color: SceneColor,
    ) -> Self {
        Self {
            mode,
            commands,
            base_color,
            definitions: Vec::new(),
            variants: FxHashMap::default(),
            recent: [None; 2],
        }
    }

    fn reference(
        &mut self,
        enabled: bool,
        start: bool,
        width: FlowchartPointMarkerWidth,
        adapted: Option<SceneColor>,
    ) -> Result<Option<SceneMarkerRef>> {
        if !enabled {
            return Ok(None);
        }
        let adapted = adapted.filter(|&color| color != self.base_color);
        let key = (adapted.map(color_key), start, width);
        let recent = &mut self.recent[usize::from(start)];
        if let Some((previous, marker)) = *recent
            && previous == key
        {
            return Ok(Some(marker));
        }
        if let Some(&marker) = self.variants.get(&key) {
            *recent = Some((key, marker));
            return Ok(Some(marker));
        }
        let marker = SceneMarkerRef(self.definitions.len());
        self.variants
            .try_reserve(1)
            .map_err(|_| invalid("compact edge marker capacity"))?;
        reserve(&mut self.definitions, 1)?;
        self.definitions.push(compact_point_marker(
            adapted.unwrap_or(self.base_color),
            start,
            self.mode,
            width,
            self.commands[usize::from(start)],
        ));
        self.variants.insert(key, marker);
        *recent = Some((key, marker));
        Ok(Some(marker))
    }
}

fn command_endpoint(command: &ScenePathCommand) -> Option<[f64; 2]> {
    match *command {
        ScenePathCommand::MoveTo(point)
        | ScenePathCommand::LineTo(point)
        | ScenePathCommand::QuadTo { end: point, .. }
        | ScenePathCommand::CubicTo { end: point, .. }
        | ScenePathCommand::ArcTo { end: point, .. } => Some(point),
        ScenePathCommand::Close => None,
    }
}

fn compact_marker_ink(
    commands: &[ScenePathCommand],
    start: bool,
    mode: (MarkerStyle, bool),
    width: FlowchartPointMarkerWidth,
) -> Result<Rect> {
    let (terminal, neighbor) = if start {
        (commands.first(), commands.get(1))
    } else {
        (
            commands.last(),
            commands.get(commands.len().saturating_sub(2)),
        )
    };
    let reference = terminal
        .and_then(command_endpoint)
        .ok_or_else(|| invalid("missing Flowchart compact marker position"))?;
    let radius = if mode.1
        && let Some(marker) = themed_point_marker(mode.0, width)
    {
        // Canonical graph edges keep their marker leads straight.
        if let (true, Some(ScenePathCommand::LineTo(lead))) = (start, neighbor)
            && let Some(bounds) = marker
                .at_reference(reference, *lead)
                .and_then(|mark| mark.bounds())
        {
            return Ok(Rect::new(
                bounds.min_x,
                bounds.min_y,
                bounds.max_x,
                bounds.max_y,
            ));
        }
        if !start
            && matches!(terminal, Some(ScenePathCommand::LineTo(_)))
            && let Some(lead) = neighbor.and_then(command_endpoint)
            && let Some(bounds) = marker
                .at_reference(reference, lead)
                .and_then(|mark| mark.bounds())
        {
            return Ok(Rect::new(
                bounds.min_x,
                bounds.min_y,
                bounds.max_x,
                bounds.max_y,
            ));
        }
        marker.rotation_radius()
    } else {
        compact_point_viewport(start, mode, width).rotation_radius()
    };
    Ok(Rect::from_center_size(
        (reference[0], reference[1]),
        (2.0 * radius, 2.0 * radius),
    ))
}

fn mirrored_arrow_commands(
    commands: &[ScenePathCommand],
    width: f64,
    meter: &OperationWorkMeter,
) -> Result<Vec<ScenePathCommand>> {
    meter.charge_emit_work(commands.len())?;
    let mut mirrored = Vec::new();
    reserve(&mut mirrored, commands.len())?;
    for &command in commands {
        mirrored.push(match command {
            ScenePathCommand::MoveTo([left, top]) => ScenePathCommand::MoveTo([width - left, top]),
            ScenePathCommand::LineTo([left, top]) => ScenePathCommand::LineTo([width - left, top]),
            ScenePathCommand::Close => ScenePathCommand::Close,
            _ => return Err(unsupported(meter, "flowchart-start-marker-geometry")),
        });
    }
    Ok(mirrored)
}

#[cfg(any(feature = "layout-dagre", feature = "layout-elk"))]
fn append_linear_route(
    route: LinearPaintedRoute,
    commands: &mut Vec<ScenePathCommand>,
    meter: &OperationWorkMeter,
    translation: Vec2,
) -> Result<(Rect, Option<LayoutLabel>)> {
    meter.charge_emit_work(route.points.len())?;
    reserve(commands, route.points.len())?;
    let project = |x, y| {
        let point = [x + translation.x, y + translation.y];
        if !point.into_iter().all(f64::is_finite) {
            return Err(invalid("non-finite Flowchart compact route point"));
        }
        Ok(point.map(canonicalize_number))
    };
    for (index, point) in route.points.into_iter().enumerate() {
        let point = project(point.x, point.y)?;
        commands.push(if index == 0 {
            ScenePathCommand::MoveTo(point)
        } else {
            ScenePathCommand::LineTo(point)
        });
    }
    let [x0, y0] = project(route.bounds.min_x, route.bounds.min_y)?;
    let [x1, y1] = project(route.bounds.max_x, route.bounds.max_y)?;
    Ok((Rect::new(x0, y0, x1, y1), route.label))
}

#[cfg(feature = "layout-shoal-flat")]
fn append_shoal_command(
    command: RouteCommand,
    commands: &mut Vec<ScenePathCommand>,
    work: RoutePaintWork<'_>,
) -> Result<()> {
    let coordinates = |point: kurbo::Point| [point.x, point.y];
    let command = match command {
        RouteCommand::MoveTo(point) => ScenePathCommand::MoveTo(coordinates(point)),
        RouteCommand::LineTo(point) => ScenePathCommand::LineTo(coordinates(point)),
        RouteCommand::CubicTo {
            control1,
            control2,
            end,
        } => ScenePathCommand::CubicTo {
            control1: coordinates(control1),
            control2: coordinates(control2),
            end: coordinates(end),
        },
        RouteCommand::QuarterArcTo {
            radius,
            clockwise,
            end,
        } => ScenePathCommand::ArcTo {
            x_axis_rotation_deg: 0.0,
            radii: [radius; 2],
            large_arc: false,
            clockwise,
            end: coordinates(end),
        },
    };
    work.try_reserve(commands, 1)?;
    commands.push(command);
    Ok(())
}

fn accessible_text<'a>(
    text: Option<&'a str>,
    meter: &OperationWorkMeter,
) -> Result<Option<Cow<'a, str>>> {
    let Some(text) = text.filter(|text| !text.is_empty()) else {
        return Ok(None);
    };
    meter.charge_emit_work(1 + text.len().div_ceil(32))?;
    let decoded = decode_mermaid_entities_for_render_text(text);
    let text = strip_forbidden_xml_1_0_chars_cow_with_checkpoints(decoded, || {
        meter.checkpoint(OperationPhase::Emit)
    })?;
    // Match XML 1.0 text content when the scene is consumed without an XML parser.
    let text = if text.contains('\r') {
        Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        text
    };
    Ok(Some(text))
}

fn render_scene<T>(
    request: FlowchartSvgModelRequest<'_>,
    ctx: &FlowchartRenderCtx<'_>,
    edges: &[FlowchartRenderEdge<'_>],
    hierarchy: &FlowchartHierarchyPlan<'_>,
    (canvas, shadows, services): (
        Option<SceneColor>,
        HardShadows<'_>,
        &FlowchartSvgServices<'_>,
    ),
    (interactions, math_policy): (&layers::Interactions<'_>, NativeMathFallbackPolicy),
    visit: impl FnOnce(&PaintScene<'_>, SceneEdgeLayers<'_>, SvgId<'_>) -> Result<T>,
) -> Result<T> {
    let meter = ctx.work_meter;
    let styles = CompactStyles::new(request.model, meter, OperationPhase::Emit)?;
    let title = accessible_text(request.model.acc_title.as_deref(), meter)?;
    let description = accessible_text(request.model.acc_descr.as_deref(), meter)?;
    let metadata = SceneMetadata {
        title: title.as_deref(),
        description: description.as_deref(),
    };
    let root = hierarchy.root(None)?;
    let grouped = !request.model.subgraphs.is_empty() || !request.layout.clusters.is_empty();
    let order = grouped
        .then(|| ProjectionOrder::prepare(ctx, hierarchy))
        .transpose()?;
    let ordered_edges = hierarchy.ordered_edges();
    if ordered_edges.len() != edges.len()
        || !grouped && root.dom_order().len() != request.layout.nodes.len()
    {
        return Err(unsupported(meter, "flowchart-nested-or-hidden-geometry"));
    }
    let (node_count, cluster_count) = order.as_ref().map_or((root.dom_order().len(), 0), |order| {
        (order.nodes.len(), order.clusters.len())
    });
    let mut marker_count = 0;
    let theme_sketch = super::paint::uses_theme_sketch(ctx);
    for &edge in ordered_edges {
        marker_count = marker_count.max(admit_edge(ctx, edge)?);
        if theme_sketch && !super::paint::has_authored_curve(ctx, edge.key) {
            return Err(unsupported(meter, "flowchart-shoal-sketch-painted-route"));
        }
    }
    let minimum_item_count = edges
        .len()
        .checked_add(cluster_count)
        .ok_or_else(|| meter.arithmetic_overflow())?;
    let marker_elements = usize::from(marker_count != 0) + 2 * marker_count;
    let single_root_layers = if grouped {
        0
    } else {
        usize::from(node_count != 0) + usize::from(!edges.is_empty())
    };
    let mut element_count = minimum_item_count
        .checked_add(
            1 + usize::from(canvas.is_some())
                + marker_elements
                + single_root_layers
                + usize::from(metadata.title.is_some())
                + usize::from(metadata.description.is_some()),
        )
        .ok_or_else(|| meter.arithmetic_overflow())?;
    meter.preflight_svg_element_count(element_count, OperationPhase::Emit)?;
    meter.charge_emit_work(minimum_item_count)?;
    let mut group_offsets = (grouped || !interactions.is_empty())
        .then(|| GroupOffsets::new(node_count, edges.len(), cluster_count, meter))
        .transpose()?;

    let config = request.render_config;
    admit_token(&config.font_family, meter)?;
    let font = parse_css_font_stack(&config.font_family)
        .ok_or_else(|| unsupported(meter, "flowchart-font-stack"))?;
    let families: Vec<_> = font
        .resolved_families()
        .map(|(name, generic)| {
            generic.map_or(SceneFontFamily::Named(name), SceneFontFamily::Generic)
        })
        .collect();
    let text_style = SceneTextStyle {
        families: &families,
        size: config.font_size,
        weight: Some(ctx.compatibility.root_font_weight.unwrap_or(400)),
        style: FontStyle::Normal,
        fill: resolved_color(&ctx.compatibility.node_text_color, meter)?,
    };
    let line_color = resolved_color(&ctx.compatibility.line_color, meter)?;
    let connector_width = css_width(&ctx.compatibility.normal_edge_css_width(), meter)?;
    let marker_style = ctx.marker_style();
    let marker_mode = (marker_style, ctx.layout.route_contract.is_canonical_axis());
    let start_viewport = compact_point_viewport(true, marker_mode, Default::default());

    let mut clusters = Clusters::new(cluster_count, text_style, math_policy)?;
    let mut prepared_nodes = PreparedNodes::new(
        ctx,
        (node_count, (!grouped).then_some(root.dom_order())),
        math_policy,
        services.work_meter,
    )?;
    let mut node_items = NodeItems::default();
    reserve(
        &mut node_items.foreground,
        node_count.saturating_mul(2).saturating_add(edges.len()),
    )?;
    if let Some((order, offsets)) = order.as_ref().zip(group_offsets.as_mut()) {
        for &(cluster, world_y) in &order.clusters {
            clusters.push(
                ctx,
                cluster,
                world_y,
                services.work_meter,
                &mut element_count,
                interactions.contains_key(cluster.id.as_str()),
            )?;
            offsets.titles.push(clusters.title_count());
        }
        for (slot, &(id, world_y)) in order.nodes.iter().enumerate() {
            offsets.nodes.push(prepared_nodes.push(
                ctx,
                (slot, id, world_y),
                (text_style, shadows, &styles),
                (&mut element_count, &mut node_items),
                interactions.contains_key(id),
            )?);
        }
    } else {
        for (slot, &id) in root.dom_order().iter().enumerate() {
            let ends = prepared_nodes.push(
                ctx,
                (slot, id, 0.0),
                (text_style, shadows, &styles),
                (&mut element_count, &mut node_items),
                interactions.contains_key(id),
            )?;
            if let Some(offsets) = &mut group_offsets {
                offsets.nodes.push(ends);
            }
        }
    }
    let shadow_count = node_items.depth.len();
    if shadow_count != 0 && !grouped {
        element_count = element_count
            .checked_add(1)
            .ok_or_else(|| meter.arithmetic_overflow())?;
        meter.preflight_svg_element_count(element_count, OperationPhase::Emit)?;
    }
    node_items.bind(&prepared_nodes, meter)?;
    let mut items = node_items.foreground;
    let depth_items = node_items.depth;
    let node_bounds = prepared_nodes.extents();
    let edge_layer_start = items.len();
    let mut bounds = clusters
        .geometry()
        .into_iter()
        .chain(node_bounds.map(|bounds| bounds.geometry))
        .reduce(|bounds, next| bounds.union(next))
        .ok_or_else(|| unsupported(meter, "flowchart-empty-node-paint"))?;
    let mut commands = Vec::new();
    reserve(&mut commands, edges.len().saturating_mul(3))?;
    let mut ranges = Vec::new();
    let mut captions = Captions::new(!grouped, text_style, math_policy);
    let mut edge_ink: Option<Rect> = None;
    meter.charge_emit_work(edges.len())?;
    reserve(&mut ranges, edges.len())?;
    let mut scratch = FlowchartEdgeDataPointsScratch::default();
    #[cfg(feature = "layout-elk")]
    let mut elk_routes = if ctx.uses_elk_adapter_dom {
        Some(prepare_elk_clipped_routes(
            ctx,
            edges,
            hierarchy,
            &mut scratch,
        )?)
    } else {
        None
    };
    for &edge in ordered_edges {
        let style = styles.edge(edge.edge)?;
        let start = commands.len();
        #[cfg(feature = "layout-shoal-flat")]
        let tips;
        let (translation, world_y) = if let Some(order) = &order {
            let placement = order.placement(hierarchy.edge_root(edge.key)?)?;
            (
                Vec2::new(placement.translation[0], placement.translation[1]),
                placement.delta_y,
            )
        } else {
            (Vec2::ZERO, 0.0)
        };
        if !ctx.layout.route_contract.is_canonical_axis()
            && let Some(solved) = ctx.layout_edge(edge.key)
            && solved.label().is_some()
        {
            let label_route_work = solved
                .points()
                .len()
                .max(2)
                .checked_mul(8)
                .ok_or_else(|| meter.arithmetic_overflow())?;
            meter.charge_emit_work(label_route_work)?;
        }
        let (shaft, mut label) = match ctx.layout.route_contract {
            #[cfg(feature = "layout-dagre")]
            FlowchartSvgRoute::DagreParity => {
                #[cfg(feature = "layout-shoal-flat")]
                {
                    tips = [None; 2];
                }
                let route = prepare_dagre_linear_edge_route(ctx, edge, hierarchy, &mut scratch)?
                    .ok_or_else(|| unsupported(meter, "flowchart-linear-painted-route"))?;
                append_linear_route(route, &mut commands, meter, translation)?
            }
            #[cfg(feature = "layout-elk")]
            FlowchartSvgRoute::ElkParity => {
                #[cfg(feature = "layout-shoal-flat")]
                {
                    tips = [None; 2];
                }
                let route = elk_routes
                    .as_mut()
                    .and_then(Iterator::next)
                    .filter(|(request, _, _)| request.key == edge.key)
                    .and_then(|(request, _, route)| {
                        elk_straight_painted_route(request, route, &mut scratch)
                    })
                    .ok_or_else(|| unsupported(meter, "flowchart-elk-straight-painted-route"))?;
                append_linear_route(route, &mut commands, meter, translation)?
            }
            #[cfg(feature = "layout-shoal-flat")]
            FlowchartSvgRoute::CanonicalAxis(axis) => {
                let (request, offsets) = charged_edge_route_request(ctx, edge, hierarchy)?;
                // Canonical scopes share one root coordinate space, including grouped diagrams.
                // The route painter has already snapped these points and measured their bounds.
                debug_assert_eq!(translation, Vec2::ZERO);
                let work = RoutePaintWork::new(meter, OperationPhase::Emit);
                let geometry = paint_canonical_edge_commands(
                    request,
                    axis,
                    &mut scratch,
                    &mut commands,
                    |command, commands| append_shoal_command(command, commands, work),
                )?
                .ok_or_else(|| invalid("missing Flowchart canonical route"))?;
                prepared_nodes.admit_shoal_contacts(
                    ctx,
                    axis,
                    edge.key,
                    geometry.tips,
                    Vec2::new(offsets.origin_x - ctx.tx, offsets.origin_y - ctx.ty),
                )?;
                tips = geometry.tips;
                let label = geometry.label.cloned().map(|mut label| {
                    label.x += ctx.tx - offsets.origin_x;
                    label.y += ctx.ty - offsets.origin_y;
                    label
                });
                let bounds = geometry.bounds;
                (
                    Rect::new(bounds.min_x, bounds.min_y, bounds.max_x, bounds.max_y),
                    label,
                )
            }
            _ => return Err(invalid("unadmitted Flowchart compact route contract")),
        };
        if let Some(label) = &mut label {
            label.x += translation.x;
            label.y += translation.y;
        }
        let thick = edge.edge.stroke_kind == FlowEdgeStroke::Thick;
        let stroke_width = if let Some(width) = style.stroke_width() {
            width
        } else if thick {
            ctx.edge_style_plan
                .stroke_outset_for(edge.key)?
                .map(|outset| 2.0 * outset)
                .filter(|width| width.is_finite() && *width > 0.0)
                .ok_or_else(|| unsupported(meter, "flowchart-stroke-width"))?
        } else {
            connector_width
        };
        let stroke = style.stroke(SceneStroke {
            dash: (edge.edge.stroke_kind == FlowEdgeStroke::Dotted).then_some(DOTTED_DASH),
            ..SceneStroke::new(line_color, stroke_width)
        });
        let marker_width = FlowchartPointMarkerWidth::default();
        #[cfg(any(feature = "canonical-edge-paint", test))]
        let marker_width = if marker_mode.1 {
            ctx.edge_style_plan
                .point_marker_width_for(edge.key, edge.edge, marker_style)?
        } else {
            marker_width
        };
        let markers = [edge.edge.start_marker, edge.edge.end_marker]
            .map(|marker| marker == FlowEdgeMarker::Point);
        let marker_bounds = |enabled: bool, at_start| {
            enabled
                .then(|| {
                    compact_marker_ink(&commands[start..], at_start, marker_mode, marker_width)
                })
                .transpose()
        };
        let marker_ink = [
            marker_bounds(markers[0], true)?,
            marker_bounds(markers[1], false)?,
        ];
        bounds = bounds.union(shaft);
        if stroke.color.alpha > 0.0 {
            let miter_outset = canonicalize_number(stroke.width) / 2.0 * SVG_DEFAULT_MITER_LIMIT;
            let ink = marker_ink
                .into_iter()
                .flatten()
                .fold(shaft.inflate(miter_outset, miter_outset), |ink, marker| {
                    ink.union(marker)
                });
            edge_ink = Some(edge_ink.map_or(ink, |bounds| bounds.union(ink)));
        }
        let caption = captions.push(
            ctx,
            hierarchy,
            edge,
            (label, (0.0, -world_y), style.text_color()),
            services.work_meter,
            &mut element_count,
        )?;
        if let Some(offsets) = &mut group_offsets {
            offsets.captions.push(captions.item_count());
        }
        ranges.push(EdgeSpan {
            commands: start..commands.len(),
            #[cfg(feature = "layout-shoal-flat")]
            tips,
            stroke,
            authored_stroke_color: style.stroke_color(),
            marker_width,
            marker_ink,
            shaft,
            caption,
        });
    }
    let cuts_edge_labels = edge_label_cutout::applies(ctx, services);
    let title_cutouts = clusters.title_cutouts();
    let windows = if edge_ink.is_some() && (cuts_edge_labels || !title_cutouts.is_empty()) {
        captions::shaft_windows(
            &ranges,
            &commands,
            (cuts_edge_labels, title_cutouts),
            meter,
            &mut element_count,
        )?
    } else {
        Vec::new()
    };
    #[cfg(feature = "layout-shoal-flat")]
    let fills =
        FlowchartEdgeFillPlan::prepare_with_routes(ctx, hierarchy, services, |index, _| {
            let edge = &ranges[index];
            if edge.authored_stroke_color.is_some() {
                return Ok(None);
            }
            let commands = &commands[edge.commands.clone()];
            let mut elements = Vec::new();
            captions::shaft_elements(commands, &mut elements, meter)?;
            Ok(Some(FillRoute {
                shaft: kurbo::BezPath::from_vec(elements),
                tips: edge.tips,
                layout_offset: Vec2::new(-ctx.tx, -ctx.ty),
            }))
        })?;
    #[cfg(not(feature = "layout-shoal-flat"))]
    let fills = FlowchartEdgeFillPlan::default();
    #[cfg(feature = "layout-shoal-flat")]
    let clips: Vec<_> = fills
        .clips()
        .iter()
        .map(|frame| {
            frame.map(|frame| SceneSurfaceClip {
                bounds: scene_box(frame.rect()),
                radius: frame.radii().top_left,
            })
        })
        .collect();
    #[cfg(not(feature = "layout-shoal-flat"))]
    let clips: Vec<Option<SceneSurfaceClip>> = Vec::new();
    meter.checkpoint(OperationPhase::Emit)?;

    if let Some(ink) = captions.bounds() {
        bounds = bounds.union(ink);
    }
    let mut root_bounds = root_svg::DiagramBounds::from_extents(
        bounds.x0,
        bounds.y0,
        bounds.x1,
        bounds.y1,
        config.diagram_padding,
    );
    if let Some(bounds) = node_bounds {
        root_bounds = contain_painted_bounds(root_bounds, bounds.strokes);
    }
    if let Some(ink) = edge_ink {
        root_bounds = contain_painted_bounds(root_bounds, ink);
    }
    if let Some(ink) = clusters.strokes() {
        root_bounds = contain_painted_bounds(root_bounds, ink);
    }
    let view = services
        .root_viewport
        .plan(
            root_svg::RootViewportSpec::mermaid(root_bounds, config.use_max_width)
                .with_max_width(root_svg::RootMaxWidth::CssSixSignificant(root_bounds.width)),
        )?
        .view_box()
        .ok_or_else(|| invalid("Flowchart compact viewport has no viewBox"))?;

    let end_commands = (!marker_mode.1)
        .then(|| arrow_commands(marker_style))
        .flatten();
    let start_commands = end_commands
        .filter(|_| marker_count == 2)
        .map(|commands| mirrored_arrow_commands(commands, start_viewport.view_box[0], meter))
        .transpose()?;
    let mut markers = EdgeMarkers::new(
        marker_mode,
        [end_commands, start_commands.as_deref()],
        line_color,
    );
    let mut overlays = Vec::new();
    if !clips.is_empty() {
        reserve(&mut overlays, ranges.len())?;
        let clips = clips
            .iter()
            .flatten()
            .count()
            .checked_mul(2)
            .and_then(|count| count.checked_add(usize::from(marker_count == 0)))
            .ok_or_else(|| meter.arithmetic_overflow())?;
        element_count = element_count
            .checked_add(clips)
            .ok_or_else(|| meter.arithmetic_overflow())?;
    }
    reserve(&mut items, ranges.len())?;
    for (index, edge) in ranges.into_iter().enumerate() {
        let key = ordered_edges[index].key;
        let base = edge
            .authored_stroke_color
            .or_else(|| fills.ink(key).map(solid_color));
        let [start_marker, end_marker] = edge.marker_ink.map(|ink| ink.is_some());
        let width = edge.marker_width;
        let path = ScenePath {
            commands: &commands[edge.commands],
            paint: ScenePaint {
                fill: None,
                stroke: Some(SceneStroke {
                    color: base.unwrap_or(edge.stroke.color),
                    ..edge.stroke
                }),
            },
            start_marker: markers.reference(start_marker, true, width, base)?,
            end_marker: markers.reference(end_marker, false, width, base)?,
        };
        let window = windows.get(index).filter(|window| !window.holes.is_empty());
        if !clips.is_empty() {
            let mut layers = Vec::new();
            let colors = fills.layers(key);
            reserve(&mut layers, colors.len())?;
            for layer in colors {
                layers.push(SceneEdgeLayer {
                    clip: layer.clip,
                    color: solid_color(layer.color),
                    start_marker: markers.reference(
                        start_marker,
                        true,
                        width,
                        Some(solid_color(layer.color)),
                    )?,
                    end_marker: markers.reference(
                        end_marker,
                        false,
                        width,
                        Some(solid_color(layer.color)),
                    )?,
                });
            }
            let elements_per_layer =
                2 + usize::from(window.is_some_and(|window| window.separate_markers));
            let extra = layers
                .len()
                .checked_mul(elements_per_layer)
                .ok_or_else(|| meter.arithmetic_overflow())?;
            element_count = element_count
                .checked_add(extra)
                .ok_or_else(|| meter.arithmetic_overflow())?;
            overlays.push(layers);
        }
        let item = if let Some(window) = window {
            let outset = edge_label_cutout::CUTOUT_FRAME_OUTSET + edge.stroke.width / 2.0;
            SceneItem::WindowedPath {
                path,
                window: SceneClipWindow {
                    frame: edge.shaft.inflate(outset, outset),
                    cutouts: &window.holes,
                    circle_cutouts: &[],
                    separate_markers: window.separate_markers,
                },
            }
        } else {
            SceneItem::Path(path)
        };
        items.push(item);
    }
    let extra_markers = (markers.definitions.len() - marker_count)
        .checked_mul(2)
        .ok_or_else(|| meter.arithmetic_overflow())?;
    element_count = element_count
        .checked_add(extra_markers)
        .ok_or_else(|| meter.arithmetic_overflow())?;
    let runs = captions.runs(meter)?;
    let caption_items = captions.items(&runs, text_style, meter)?;
    let title_runs = clusters.runs(meter)?;
    let title_items = clusters.title_items(&title_runs, text_style, meter)?;
    let mut flat_groups = [
        scene_group(SceneRole::Depth, &depth_items),
        scene_group(SceneRole::Edge, &items[edge_layer_start..]),
        scene_group(SceneRole::EdgeLabel, &caption_items),
        scene_group(SceneRole::Node, &items[..edge_layer_start]),
    ];
    let with_depth = ctx.native.is_some_and(|native| native.has_depth());
    let combined_clusters;
    let grouped_layers;
    let groups = if let Some((order, offsets)) = order.as_ref().zip(group_offsets.as_ref()) {
        combined_clusters = if with_depth {
            Vec::new()
        } else {
            layers::interleave_clusters(clusters.shells(), &title_items, &offsets.titles, meter)?
        };
        let layers = LayerItems {
            clusters: if with_depth {
                clusters.shells()
            } else {
                &combined_clusters
            },
            titles: &title_items,
            depth: &depth_items,
            edges: &items[edge_layer_start..],
            captions: &caption_items,
            nodes: &items[..edge_layer_start],
        };
        grouped_layers = layers.grouped(order, offsets, with_depth, interactions, meter)?;
        &grouped_layers[..]
    } else {
        let end = if caption_items.is_empty() {
            flat_groups.swap(2, 3);
            3
        } else {
            flat_groups.len()
        };
        let flat = &flat_groups[usize::from(depth_items.is_empty())..end];
        if let Some(offsets) = group_offsets.as_ref() {
            grouped_layers = layers::with_flat_node_interactions(
                flat,
                root.dom_order(),
                offsets,
                interactions,
                meter,
            )?;
            &grouped_layers
        } else {
            flat
        }
    };
    if grouped {
        let element_count = element_count
            .checked_add(groups.len())
            .ok_or_else(|| meter.arithmetic_overflow())?;
        meter.preflight_svg_element_count(element_count, OperationPhase::Emit)?;
    }
    let scene = PaintScene {
        viewport: SceneViewport {
            view_box: SceneBox {
                x: view.min_x,
                y: view.min_y,
                width: view.width,
                height: view.height,
            },
            width: view.width,
            height: view.height,
            canvas,
        },
        metadata,
        markers: &markers.definitions,
        groups,
    };
    let overlay_paths: Vec<_> = overlays.iter().map(Vec::as_slice).collect();
    meter.checkpoint(OperationPhase::Emit)?;
    visit(
        &scene,
        SceneEdgeLayers {
            clips: &clips,
            paths: &overlay_paths,
        },
        ctx.diagram_id,
    )
}

/// Render an admitted Flowchart or Agentflow diagram with the NativeCompact SVG profile.
pub fn render_native_compact(
    request: FlowchartSvgModelRequest<'_>,
    services: &FlowchartSvgServices<'_>,
    standard_debug: bool,
    trusted_theme_css: bool,
) -> Result<String> {
    with_native_compact_scene(
        request,
        services,
        standard_debug,
        trusted_theme_css,
        false,
        NativeMathFallbackPolicy::Strict,
        |scene, layers, id| {
            paint_scene::write_svg_with_edge_layers(scene, id, services.work_meter, layers)
        },
    )
}

/// Visit the positioned Flowchart or Agentflow scene used by NativeCompact SVG.
///
/// The visitor can project a DrawList with the scene and its edge layers.
pub fn with_native_compact_scene<T>(
    request: FlowchartSvgModelRequest<'_>,
    services: &FlowchartSvgServices<'_>,
    standard_debug: bool,
    trusted_theme_css: bool,
    include_interactions: bool,
    math_policy: NativeMathFallbackPolicy,
    visit: impl FnOnce(&PaintScene<'_>, SceneEdgeLayers<'_>, SvgId<'_>) -> Result<T>,
) -> Result<T> {
    #[cfg(not(feature = "rough-svg"))]
    super::paint::check_rough_svg(request)?;
    admit_request(
        request,
        services.work_meter,
        standard_debug,
        trusted_theme_css,
        include_interactions,
    )?;
    let paint = admit_native_paint(services)?;
    let mut navigation = Vec::new();
    let mut interactions = layers::Interactions::default();
    if include_interactions {
        let meter = services.work_meter;
        let model = request.model;
        for (id, tooltip) in &model.tooltips {
            admit_token(id, meter)?;
            admit_token(tooltip, meter)?;
            interactions.insert(
                id,
                SceneInteraction {
                    owner_id: id,
                    href: None,
                    target: None,
                    tooltip: Some(tooltip),
                },
            );
        }
        let navigation_security =
            merman_render_core::config::ResolvedRootConfig::from_presentation(
                request.effective_config,
            )
            .navigation_security();
        for node in &model.nodes {
            meter.charge_emit_work(1)?;
            if let Some(href) = node.link.as_deref().filter(|href| !href.is_empty()) {
                admit_token(href, meter)?;
                if let Some(target) = node.link_target.as_deref() {
                    admit_token(target, meter)?;
                }
            }
            if let Some(link) =
                super::navigation::resolve_node_navigation(node, navigation_security)
                && link.href.is_some()
            {
                admit_token(&node.id, meter)?;
                navigation.push((node.id.as_str(), link));
            }
        }
        for (id, link) in &navigation {
            let interaction = interactions.entry(id).or_insert(SceneInteraction {
                owner_id: id,
                href: None,
                target: None,
                tooltip: None,
            });
            interaction.href = link.href.as_ref().map(|href| href.as_str());
            interaction.target = link.target;
        }
    }
    with_flowchart_paint_context_in_phase(
        request,
        services,
        OperationPhase::Emit,
        |ctx, edges, hierarchy| {
            let (canvas, shadows) = paint;
            render_scene(
                request,
                ctx,
                edges,
                hierarchy,
                (canvas, shadows, services),
                (&interactions, math_policy),
                visit,
            )
        },
    )
}

#[cfg(all(test, feature = "diagram-agentflow"))]
mod agentflow_tests;

#[cfg(all(test, feature = "layout-shoal-flat"))]
mod tests {
    use super::*;
    use merman_model::OperationLedgerError;
    use merman_render_core::{
        resources::{RenderResourcePolicy, ResourceLimitId},
        route_paint::{
            CurveTerminals, RouteCommandError, RoutePaintMode, RoutePaintRequest, RouteStyle,
        },
        route_types::{Axis, RoutePoint, Side},
    };

    #[test]
    fn shoal_compact_reuses_the_default_marker_for_a_matching_surface_layer() {
        let default = Color::rgb(12, 34, 56);
        let light = Color::rgb(255, 255, 255);
        let mut markers = EdgeMarkers::new(
            (MarkerStyle::Classic, true),
            [None; 2],
            solid_color(default),
        );
        let mut marker = |start, paint| {
            markers
                .reference(true, start, Default::default(), paint)
                .unwrap()
                .unwrap()
                .0
        };
        for start in [false, true] {
            let neutral = marker(start, None);
            assert_eq!(marker(start, Some(solid_color(default))), neutral);
            let adapted = marker(start, Some(solid_color(light)));
            assert_ne!(adapted, neutral);
            assert_eq!(marker(start, Some(solid_color(light))), adapted);
        }
        assert_eq!(markers.definitions.len(), 4);
    }

    #[test]
    fn shoal_compact_charges_each_command_once_and_rolls_back_on_error() {
        let points = [
            RoutePoint::new(0.0, 0.0, Axis::Horizontal),
            RoutePoint::new(64.0, 0.0, Axis::Horizontal),
        ];
        let route = || RoutePaintRequest {
            points: &points,
            sides: (Side::Right, Side::Left),
            style: RouteStyle::Linear,
            markers: Default::default(),
            curve_terminals: CurveTerminals::Smooth,
            stitches: &[],
            clearance: None,
        };
        let render = |meter: &OperationWorkMeter, cancel: bool| {
            let mut commands = Vec::new();
            let work = RoutePaintWork::new(meter, OperationPhase::Emit);
            let result = route().paint_commands(
                &mut Default::default(),
                RoutePaintMode::Solved,
                &mut commands,
                |command, commands| {
                    append_shoal_command(command, commands, work)?;
                    if cancel {
                        meter.control().cancel();
                    }
                    Ok::<_, Error>(())
                },
                work,
            );
            let result = result.map_err(|error| match error {
                RouteCommandError::Geometry(error) => work.map_error(error, None),
                RouteCommandError::Sink(error) => error,
            });
            (result, commands.len())
        };
        let meter = |maximum| {
            OperationWorkMeter::new(
                RenderResourcePolicy::unbounded_for_trusted_input()
                    .with_limit(ResourceLimitId::MaxLayoutWorkUnits, maximum)
                    .unwrap(),
            )
        };

        let exact = meter(4);
        let (result, commands) = render(&exact, false);
        assert!(result.is_ok());
        assert_eq!((commands, exact.used()), (2, 4));

        let limited = meter(3);
        let (result, commands) = render(&limited, false);
        assert!(matches!(
            result,
            Err(Error::ResourceLimitExceeded(limit))
                if limit.limit == "max_layout_work_units" && limit.actual == 4 && limit.max == 3
        ));
        assert_eq!((commands, limited.used()), (0, 3));
        assert!(matches!(
            limited.control().terminal_checkpoint_at(OperationPhase::Layout),
            Err(OperationLedgerError::ResourceLimitExceeded(error))
                if error.phase == OperationPhase::Emit
        ));

        let cancelled = meter(4);
        let (result, commands) = render(&cancelled, true);
        assert!(matches!(
            result,
            Err(Error::Cancelled(error)) if error.phase == OperationPhase::Emit
        ));
        assert_eq!((commands, cancelled.used()), (0, 3));
        assert!(matches!(
            cancelled.control().terminal_checkpoint_at(OperationPhase::Layout),
            Err(OperationLedgerError::Cancelled(error)) if error.phase == OperationPhase::Emit
        ));
    }
}
