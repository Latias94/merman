//! Bind Flowchart marker inputs from the prepared edge styles and layout paint.

#[cfg(any(feature = "canonical-edge-paint", feature = "rough-svg", test))]
use crate::markers::FlowchartPointMarkerWidth;
use crate::markers::{FlowchartEdgeMarkers, FlowchartMarkerEmissionPlan};
#[cfg(any(feature = "canonical-edge-paint", test))]
use merman_theme_contract::v2::Color;
use merman_theme_contract::v2::MarkerStyle;

use super::edge_fill::FlowchartEdgeFillPlan;
use super::{FlowchartHierarchyPlan, FlowchartRenderCtx, Result};
use crate::projection::FlowchartEdgeKey;

#[cfg(all(
    feature = "native-compact",
    any(feature = "diagram-agentflow", feature = "diagram-flowchart"),
    any(
        feature = "layout-dagre",
        feature = "layout-elk",
        feature = "layout-shoal-flat"
    )
))]
pub(super) fn compact_point_viewport(
    start: bool,
    (style, canonical): (MarkerStyle, bool),
    width: crate::markers::FlowchartPointMarkerWidth,
) -> crate::markers::FlowchartMarkerViewport {
    use crate::markers::{FlowchartMarkerBase, flowchart_marker_shape_spec};

    let base = if start {
        FlowchartMarkerBase::PointStart
    } else {
        FlowchartMarkerBase::PointEnd
    };
    let spec = flowchart_marker_shape_spec(base, false);
    #[cfg(any(feature = "canonical-edge-paint", test))]
    if canonical {
        return spec.viewport_for(width);
    }
    let _ = (style, canonical, width);
    spec.viewport
}

#[cfg(all(
    feature = "native-compact",
    any(feature = "diagram-agentflow", feature = "diagram-flowchart"),
    any(
        feature = "layout-dagre",
        feature = "layout-elk",
        feature = "layout-shoal-flat"
    )
))]
pub(super) fn compact_point_marker(
    color: merman_render_core::paint_scene::SceneColor,
    start: bool,
    mode: (MarkerStyle, bool),
    width: crate::markers::FlowchartPointMarkerWidth,
    native_commands: Option<&[merman_render_core::paint_scene::ScenePathCommand]>,
) -> merman_render_core::paint_scene::SceneMarker<'_> {
    use merman_render_core::paint_scene::{
        SceneBox, SceneMarker, SceneMarkerOrient, SceneMarkerUnits, ScenePaint, ScenePathCommand,
        SceneStroke,
    };

    use crate::markers::CLASSIC_POINT_END_VIEW_BOX;

    if mode.1
        && let Some(marker) = crate::markers::themed_point_marker(mode.0, width)
    {
        return marker.compact(color);
    }

    const WIDTH: f64 = CLASSIC_POINT_END_VIEW_BOX[0];
    const HEIGHT: f64 = CLASSIC_POINT_END_VIEW_BOX[1];
    const END: [ScenePathCommand; 4] = [
        ScenePathCommand::MoveTo([0.0, 0.0]),
        ScenePathCommand::LineTo([WIDTH, HEIGHT / 2.0]),
        ScenePathCommand::LineTo([0.0, HEIGHT]),
        ScenePathCommand::Close,
    ];
    const START: [ScenePathCommand; 4] = [
        ScenePathCommand::MoveTo([0.0, HEIGHT / 2.0]),
        ScenePathCommand::LineTo([WIDTH, HEIGHT]),
        ScenePathCommand::LineTo([WIDTH, 0.0]),
        ScenePathCommand::Close,
    ];
    let classic_commands = if start { &START } else { &END };
    let viewport = compact_point_viewport(start, mode, width);
    let open = mode.0 == MarkerStyle::Open;
    SceneMarker {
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
        round_stroke: open,
        extra_parts: &[],
        overflow_visible: None,
        commands: native_commands.unwrap_or(classic_commands),
        paint: ScenePaint {
            fill: (!open).then_some(color),
            stroke: Some(SceneStroke::new(color, 1.0)),
        },
    }
}

#[cfg(any(feature = "canonical-edge-paint", feature = "rough-svg", test))]
pub(super) fn measure_marker(
    base: Option<crate::markers::FlowchartMarkerBase>,
    setback: Option<f64>,
    margin: bool,
    point_width: FlowchartPointMarkerWidth,
    style: MarkerStyle,
) -> merman_render_core::route_types::Marker {
    use crate::markers::{flowchart_marker_shape_spec, themed_point_marker};

    let Some(base) = base else {
        return Default::default();
    };
    if base.point_start().is_some()
        && let Some(spec) = themed_point_marker(style, point_width)
    {
        return spec.routing();
    }
    let spec = flowchart_marker_shape_spec(base, margin);
    let viewport = if style != MarkerStyle::Classic
        && let Some(viewport) = spec.native_circle_viewport()
    {
        viewport
    } else {
        spec.viewport_for(point_width)
    };
    let front = viewport.point_tip_outset(base);
    let trim = setback.unwrap_or_default() + front - spec.viewport.point_tip_outset(base);
    merman_render_core::route_types::Marker {
        trim,
        depth: viewport.size[0].max(viewport.rotation_radius()),
        width: viewport.size[1],
    }
}

pub(super) fn prepare_flowchart_markers<'a>(
    ctx: &'a FlowchartRenderCtx<'_>,
    hierarchy: &FlowchartHierarchyPlan<'_>,
    fill_plan: &FlowchartEdgeFillPlan,
) -> Result<FlowchartMarkerEmissionPlan<'a>> {
    let look = ctx.compatibility.look;
    let hand_drawn = look.is_hand_drawn();
    let neo = look.is_neo();
    #[cfg(any(feature = "canonical-edge-paint", test))]
    let canonical = ctx.layout.route_contract.is_canonical_axis();
    let marker_style = ctx.marker_style();
    let edges = hierarchy.ordered_edges().iter().copied().map(|edge| {
        bind_marker_path_sources_for(ctx, hierarchy, edge.key)?;
        let style = ctx.edge_style_plan.edge_for(edge.key)?;
        #[cfg(any(feature = "canonical-edge-paint", test))]
        let (source, authored_ink, point_width) = if canonical {
            let source = style.source_edge_stroke(hand_drawn);
            let authored_ink = if let Some(stroke) = source {
                ctx.work_meter.charge(stroke.len().div_ceil(64))?;
                let stroke = stroke.trim();
                if stroke.eq_ignore_ascii_case("none") {
                    Some(Color::TRANSPARENT)
                } else {
                    merman_model::css_color::parse(stroke).map(|color| {
                        let [r, g, b, a] = color.rgba.to_rgba8();
                        Color::rgba(r, g, b, a)
                    })
                }
            } else {
                None
            };
            let point_width =
                ctx.edge_style_plan
                    .point_marker_width_for(edge.key, edge.edge, marker_style)?;
            (source, authored_ink, point_width)
        } else {
            (
                style.edge_marker_color(hand_drawn),
                None,
                Default::default(),
            )
        };
        #[cfg(not(any(feature = "canonical-edge-paint", test)))]
        let (source, authored_ink, point_width) = (
            style.edge_marker_color(hand_drawn),
            None,
            Default::default(),
        );
        let margin = ctx.edge_style_plan.marker_uses_margin_for(edge.key, neo)?;
        Ok(FlowchartEdgeMarkers {
            edge,
            source_color: source,
            adaptive_ink: fill_plan.ink(edge.key).or(authored_ink),
            surfaces: fill_plan.layers(edge.key),
            margin,
            point_width,
        })
    });
    FlowchartMarkerEmissionPlan::prepare_with_themed_geometry(
        ctx.document_ids().scope(),
        ctx.diagram_type,
        ctx.security_level_loose,
        (
            marker_style,
            ctx.layout.route_contract.is_canonical_axis() && marker_style != MarkerStyle::Classic,
        ),
        ctx.work_meter,
        edges,
    )
}

pub(super) fn bind_marker_path_sources_for(
    ctx: &FlowchartRenderCtx<'_>,
    hierarchy: &FlowchartHierarchyPlan<'_>,
    key: FlowchartEdgeKey,
) -> Result<()> {
    if ctx.swimlane_direction.is_some() && ctx.layout.route_contract.is_canonical_axis() {
        return crate::style::bind_swimlane_edge_path_sources(
            ctx.edge_style_plan,
            key,
            ctx.compatibility,
            ctx.work_meter,
        );
    }
    ctx.edge_style_plan.bind_path_sources_for(
        key,
        ctx.compatibility.html_labels,
        ctx.uses_elk_adapter_dom || ctx.swimlane_direction.is_some(),
        hierarchy.edge_root(key)?.is_some(),
        ctx.work_meter,
    )
}
