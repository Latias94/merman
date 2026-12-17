//! Mermaid 11.17 collapsed Flowchart subgraph shape.

use crate::shape_geometry::details::{
    COLLAPSED_AGENTFLOW_RADIUS, COLLAPSED_RADIUS, CollapsedFrame, INDICATOR_RADIUS,
    INDICATOR_ROW_HEIGHT, INDICATOR_X,
};
use crate::svg::escape_attr;
use crate::svg::fmt;
#[cfg(feature = "rough-svg")]
use crate::svg::fmt_display;
use merman_render_core::theme_svg::edge_label_background::{adaptive_text_ink, literal_fill};

use super::super::helpers;
#[cfg(feature = "rough-svg")]
use super::super::roughjs::{
    RoughGeometryTarget, roughjs_paths_for_svg_path_single_set,
    roughjs_prepare_paths_for_svg_path_single_set,
};
#[cfg(feature = "canonical-edge-paint")]
#[cfg(feature = "rough-svg")]
use super::super::roughjs::{roughjs_closed_outline, roughjs_prepare_closed_outline};

#[cfg(feature = "canonical-edge-paint")]
#[cfg(feature = "rough-svg")]
const AGENTFLOW_OUTLINE_OFFSET: f32 = 2.0;

pub(in crate::svg::render::node) struct CollapsedGroupGeometry {
    left: f64,
    width: f64,
    separator_y: f64,
    border: String,
}

#[cfg(feature = "rough-svg")]
fn rounded_rect_path_d(x: f64, y: f64, width: f64, height: f64, radius: f64) -> String {
    let radius = radius.min(width / 2.0).min(height / 2.0).max(0.0);
    format!(
        "M {} {} H {} A {} {} 0 0 1 {} {} V {} A {} {} 0 0 1 {} {} H {} A {} {} 0 0 1 {} {} V {} A {} {} 0 0 1 {} {} Z",
        fmt(x + radius),
        fmt(y),
        fmt(x + width - radius),
        fmt(radius),
        fmt(radius),
        fmt(x + width),
        fmt(y + radius),
        fmt(y + height - radius),
        fmt(radius),
        fmt(radius),
        fmt(x + width - radius),
        fmt(y + height),
        fmt(x + radius),
        fmt(radius),
        fmt(radius),
        fmt(x),
        fmt(y + height - radius),
        fmt(y + radius),
        fmt(radius),
        fmt(radius),
        fmt(x + radius),
        fmt(y),
    )
}

pub(in crate::svg::render::node) fn render_collapsed_group_body(
    out: &mut impl crate::svg::SvgOutput,
    ctx: &crate::svg::types::FlowchartRenderCtx<'_>,
    common: &super::super::FlowchartNodeRenderCommon<'_>,
    label: &mut super::super::FlowchartNodeLabelState<'_>,
    #[cfg_attr(not(feature = "rough-svg"), allow(unused_variables))]
    details: &mut crate::svg::types::FlowchartRenderDetails,
) -> CollapsedGroupGeometry {
    let CollapsedFrame {
        width,
        height,
        left,
        top,
        separator_y,
        label_y,
    } = collapsed_group_geometry(ctx, common, label);
    let is_agentflow_flow = ctx.diagram_type == "agentflow";
    let (radius, fill, border, stroke_width, class) = if is_agentflow_flow {
        (
            COLLAPSED_AGENTFLOW_RADIUS,
            "none",
            ctx.compatibility.collapsed_agentflow_stroke.as_str(),
            0.75,
            "flow-collapsed",
        )
    } else {
        (
            COLLAPSED_RADIUS,
            ctx.compatibility.cluster_bkg.as_str(),
            ctx.compatibility.cluster_border.as_str(),
            common.stroke_width as f64,
            "collapsed-group",
        )
    };

    label.dy = label_y;
    let geometry = CollapsedGroupGeometry {
        left,
        width,
        separator_y,
        border: common
            .collapsed_palette_fill
            .and_then(|fill| {
                if ctx.collapsed_agentflow_stroke_explicit {
                    return None;
                }
                adaptive_text_ink(fill, literal_fill(border)?)
            })
            .unwrap_or(border)
            .to_owned(),
    };

    #[cfg(feature = "canonical-edge-paint")]
    #[cfg(feature = "rough-svg")]
    if common.look_is_hand_drawn() && is_agentflow_flow && common.canonical_axis {
        let path = rounded_rect_path_d(left, top, width, height, radius);
        let outline = helpers::timed_node_roughjs(common.timing, details, || {
            roughjs_closed_outline(
                &path,
                AGENTFLOW_OUTLINE_OFFSET,
                common.work_meter,
                common.hand_drawn_seed,
            )
        })
        .unwrap_or(path);
        let body = super::body_svg(common, details);
        let styles = body.path_layer_styles();
        // Redux and authored styles target the fill layer. Keep the outline's interior empty.
        let outline = escape_attr(&outline);
        let _ = write!(
            out,
            concat!(
                r#"<g class="basic label-container {}"{}>"#,
                r#"<path class="merman-rough-backing" d="{outline}" fill="none" stroke="none" style="{}"/>"#,
                r#"<path class="merman-rough-outline" d="{outline}" fill="none" stroke="{}" stroke-width="{}" stroke-dasharray="{}" style="{}"/></g>"#,
            ),
            class,
            styles.group_attr(),
            escape_attr(styles.fill_style()),
            escape_attr(common.stroke_color),
            fmt_display(f64::from(common.stroke_width)),
            escape_attr(common.stroke_dasharray),
            escape_attr(styles.outline_style()),
            outline = outline,
        );
        return geometry;
    }

    #[cfg(feature = "rough-svg")]
    if common.look_is_hand_drawn() {
        let path = rounded_rect_path_d(left, top, width, height, radius);
        let effective_stroke_width = if is_agentflow_flow {
            stroke_width as f32
        } else {
            common.stroke_width
        };
        if let Some((fill_d, stroke_d)) =
            helpers::timed_node_roughjs(common.timing, details, || {
                roughjs_paths_for_svg_path_single_set(
                    &path,
                    effective_stroke_width,
                    common.stroke_dasharray,
                    common.work_meter,
                    common.hand_drawn_seed,
                )
            })
        {
            let body = super::body_svg(common, details);
            let styles = body.path_layer_styles();
            let _ = write!(
                out,
                r#"<g class="basic label-container {class}"{}>"#,
                styles.group_attr(),
            );
            styles.write(
                out,
                (&fill_d, fill),
                (&stroke_d, border),
                (f64::from(effective_stroke_width), common.stroke_dasharray),
                false,
            );
            out.push_str("</g>");
        } else {
            let _ = write!(
                out,
                r#"<path class="basic label-container {class}" d="{}" fill="{}" stroke="{}" stroke-width="{}" style="{}"/>"#,
                escape_attr(&path),
                escape_attr(fill),
                escape_attr(border),
                fmt_display(stroke_width),
                escape_attr(common.style),
            );
        }
        return geometry;
    }
    let _ = write!(
        out,
        r#"<rect class="basic label-container {class}" style="{}" rx="{}" ry="{}" x="{}" y="{}" width="{}" height="{}" fill="{}" stroke="{}"{} />"#,
        escape_attr(common.style),
        fmt(radius),
        fmt(radius),
        fmt(left),
        fmt(top),
        fmt(width),
        fmt(height),
        escape_attr(fill),
        escape_attr(border),
        if is_agentflow_flow {
            format!(r#" stroke-width="{}px""#, fmt(stroke_width))
        } else {
            String::new()
        },
    );

    geometry
}

pub(in crate::svg::render::node) fn render_collapsed_group_indicators(
    out: &mut impl crate::svg::SvgOutput,
    geometry: CollapsedGroupGeometry,
) {
    let CollapsedGroupGeometry {
        left,
        width,
        separator_y,
        border,
    } = geometry;
    let _ = write!(
        out,
        r#"<line class="collapsed-separator" x1="{}" y1="{}" x2="{}" y2="{}" stroke="{}" stroke-dasharray="3, 3"/>"#,
        fmt(left + 8.0),
        fmt(separator_y),
        fmt(left + width - 8.0),
        fmt(separator_y),
        escape_attr(&border),
    );
    let dot_y = separator_y + INDICATOR_ROW_HEIGHT / 2.0;
    for x in INDICATOR_X {
        let _ = write!(
            out,
            r#"<circle class="collapsed-indicator" cx="{}" cy="{}" r="{}" fill="{}"/>"#,
            fmt(x),
            fmt(dot_y),
            fmt(INDICATOR_RADIUS),
            escape_attr(&border),
        );
    }
}

fn collapsed_group_geometry(
    ctx: &crate::svg::types::FlowchartRenderCtx<'_>,
    common: &super::super::FlowchartNodeGeometry<'_>,
    label: &super::super::FlowchartNodeLabelState<'_>,
) -> CollapsedFrame {
    let metrics = helpers::compute_node_label_metrics(
        ctx,
        common.node_id,
        Some(common.layout_node),
        label.text,
        label.label_type,
        common.node_classes,
        common.node_styles,
    );
    CollapsedFrame::new(
        (common.layout_node.width, common.layout_node.height).into(),
        (metrics.width, metrics.height).into(),
    )
}

#[cfg(feature = "rough-svg")]
pub(super) fn advance_rough_geometry(
    ctx: &crate::svg::types::FlowchartRenderCtx<'_>,
    common: &super::super::FlowchartNodeGeometry<'_>,
    label: &super::super::FlowchartNodeLabelState<'_>,
) {
    if !common.look_is_hand_drawn() {
        return;
    }
    let CollapsedFrame {
        width,
        height,
        left,
        top,
        ..
    } = collapsed_group_geometry(ctx, common, label);
    let agentflow = ctx.diagram_type == "agentflow";
    let path = rounded_rect_path_d(
        left,
        top,
        width,
        height,
        if agentflow {
            COLLAPSED_AGENTFLOW_RADIUS
        } else {
            COLLAPSED_RADIUS
        },
    );
    #[cfg(feature = "canonical-edge-paint")]
    if agentflow && common.canonical_axis {
        let _ = roughjs_prepare_closed_outline(
            RoughGeometryTarget::Query,
            &path,
            AGENTFLOW_OUTLINE_OFFSET,
            common.work_meter,
            common.hand_drawn_seed,
        );
        return;
    }
    let _ = roughjs_prepare_paths_for_svg_path_single_set(
        RoughGeometryTarget::Query,
        &path,
        if agentflow { 0.75 } else { common.stroke_width },
        common.stroke_dasharray,
        common.work_meter,
        common.hand_drawn_seed,
    );
}
