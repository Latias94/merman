//! Flowchart v2 icon square shape.

use crate::shape_geometry::details::{asset_icon_size, asset_label_band, icon_rect_extent};

use std::fmt::Write as _;

use crate::svg::escape_attr;
use crate::svg::fmt;

use super::super::helpers;

fn rounded_rect_path_d(x: f64, y: f64, w: f64, h: f64, r: f64) -> String {
    // Port of Mermaid `createRoundedRectPathD(...)` (`roundedRectPath.ts`).
    let mut out = String::new();
    let _ = write!(
        &mut out,
        "M {} {} H {} A {} {} 0 0 1 {} {} V {} A {} {} 0 0 1 {} {} H {} A {} {} 0 0 1 {} {} V {} A {} {} 0 0 1 {} {} Z",
        fmt(x + r),
        fmt(y),
        fmt(x + w - r),
        fmt(r),
        fmt(r),
        fmt(x + w),
        fmt(y + r),
        fmt(y + h - r),
        fmt(r),
        fmt(r),
        fmt(x + w - r),
        fmt(y + h),
        fmt(x + r),
        fmt(r),
        fmt(r),
        fmt(x),
        fmt(y + h - r),
        fmt(y + r),
        fmt(r),
        fmt(r),
        fmt(x + r),
        fmt(y),
    );
    out
}

pub(in crate::svg::render::node) fn render_icon_square(
    out: &mut impl crate::svg::SvgOutput,
    ctx: &crate::svg::types::FlowchartRenderCtx<'_>,
    common: &super::super::FlowchartNodeRenderCommon<'_>,
    label: &super::super::FlowchartNodeLabelState<'_>,
    details: &mut crate::svg::types::FlowchartRenderDetails,
) -> merman_render_core::Result<()> {
    render_icon_rect_frame(out, ctx, common, label, details, 0.1, None)
}

pub(in crate::svg::render::node) fn render_icon_rounded(
    out: &mut impl crate::svg::SvgOutput,
    ctx: &crate::svg::types::FlowchartRenderCtx<'_>,
    common: &super::super::FlowchartNodeRenderCommon<'_>,
    label: &super::super::FlowchartNodeLabelState<'_>,
    details: &mut crate::svg::types::FlowchartRenderDetails,
) -> merman_render_core::Result<()> {
    render_icon_rect_frame(out, ctx, common, label, details, 5.0, Some("icon-shape2"))
}

fn render_icon_rect_frame(
    out: &mut impl crate::svg::SvgOutput,
    ctx: &crate::svg::types::FlowchartRenderCtx<'_>,
    common: &super::super::FlowchartNodeRenderCommon<'_>,
    label: &super::super::FlowchartNodeLabelState<'_>,
    details: &mut crate::svg::types::FlowchartRenderDetails,
    corner_radius: f64,
    frame_class: Option<&str>,
) -> merman_render_core::Result<()> {
    let (
        top_label,
        icon_size,
        _width,
        label_bbox_w,
        label_bbox_h,
        outer_w,
        outer_h,
        icon_dy,
        rounded_rect,
        hand_drawn,
    ) = prepare_icon_rect_frame_geometry(ctx, common, label, corner_radius);
    let icon_name = common.node_icon.filter(|icon| !icon.trim().is_empty());
    #[cfg(feature = "rough-svg")]
    let frame_paths = if hand_drawn {
        helpers::hand_drawn_path_pair_with_stroke(
            true,
            common.timing,
            details,
            &rounded_rect,
            1.3,
            "0 0",
            common.work_meter,
            common.hand_drawn_seed,
        )
    } else {
        super::super::helpers::timed_node_roughjs(common.timing, details, || {
            super::super::roughjs::roughjs_paths_for_svg_path_single_set(
                &rounded_rect,
                1.3,
                "0 0",
                common.work_meter,
                common.hand_drawn_seed,
            )
        })
    };
    #[cfg(not(feature = "rough-svg"))]
    let frame_paths = Some((rounded_rect.clone(), rounded_rect.clone()));
    let raw_hand_drawn_frame = hand_drawn && frame_paths.is_none();
    let (fill_d, stroke_d) = match frame_paths {
        Some(v) => v,
        None if hand_drawn => (rounded_rect.clone(), rounded_rect.clone()),
        None => {
            return Err(merman_render_core::Error::InvalidModel {
                message: "Flowchart icon frame generation failed".to_string(),
            });
        }
    };

    // Icon border/background (RoughJS `rc.path(...)`) — emitted before labels and outer bbox.
    // Mermaid uses `translate(0,18)` without a space after the comma.
    if let Some(frame_class) = frame_class {
        let _ = write!(
            out,
            r#"<g class="{}" transform="translate(0,{})"{}>"#,
            escape_attr(frame_class),
            fmt(icon_dy),
            if hand_drawn {
                format!(
                    r#" style="{}""#,
                    escape_attr(helpers::hand_drawn_group_style(common))
                )
            } else {
                String::new()
            }
        );
    } else {
        let _ = write!(
            out,
            r#"<g transform="translate(0,{})"{}>"#,
            fmt(icon_dy),
            if hand_drawn {
                format!(
                    r#" style="{}""#,
                    escape_attr(helpers::hand_drawn_group_style(common))
                )
            } else {
                String::new()
            }
        );
    }
    if raw_hand_drawn_frame {
        let _ = write!(
            out,
            r#"<path d="{}" fill="{}" stroke="{}" stroke-width="1.3" style="{}"/>"#,
            escape_attr(&rounded_rect),
            escape_attr(common.fill_color),
            escape_attr(common.fill_color),
            escape_attr(&helpers::grouped_shape_child_style(common)),
        );
    } else if hand_drawn {
        helpers::write_hand_drawn_hachure(out, common, &rounded_rect, &fill_d, 4.0);
        let _ = write!(
            out,
            r#"<path d="{}" stroke="{}" stroke-width="1.3" fill="none" stroke-dasharray="0 0"/>"#,
            escape_attr(&stroke_d),
            escape_attr(common.fill_color),
        );
    } else {
        let _ = write!(
            out,
            r#"<path d="{}" stroke="none" stroke-width="0" fill="{}"/>"#,
            escape_attr(&fill_d),
            escape_attr(common.fill_color),
        );
        let _ = write!(
            out,
            r#"<path d="{}" stroke="{}" stroke-width="1.3" fill="none" stroke-dasharray="0 0"/>"#,
            escape_attr(&stroke_d),
            escape_attr(common.fill_color),
        );
    }
    out.push_str("</g>");

    let outer_x0 = -outer_w / 2.0;
    let outer_y0 = -outer_h / 2.0;
    let outer_path = format!(
        "M{} {} L{} {} L{} {} L{} {}",
        fmt(outer_x0),
        fmt(outer_y0),
        fmt(outer_x0 + outer_w),
        fmt(outer_y0),
        fmt(outer_x0 + outer_w),
        fmt(outer_y0 + outer_h),
        fmt(outer_x0),
        fmt(outer_y0 + outer_h)
    );
    let label_y = if top_label {
        -outer_h / 2.0
    } else {
        outer_h / 2.0 - label_bbox_h
    };
    common.label_emission.write_special_html_label(
        out,
        ctx,
        common,
        label,
        details,
        -label_bbox_w / 2.0,
        label_y,
        label_bbox_w,
        label_bbox_h,
    );

    // Outer bbox helper node (transparent fill, no stroke) — emitted after the label group.
    let _ = write!(
        out,
        r#"<g><path d="{}" stroke="none" stroke-width="0" fill="transparent"/></g>"#,
        escape_attr(&outer_path)
    );

    if let Some(icon_name) = icon_name {
        let icon_tx = -icon_size / 2.0;
        let icon_ty = icon_dy - icon_size / 2.0;
        let icon_svg = super::super::helpers::icon_svg_or_placeholder(
            ctx,
            common.node_id,
            icon_name,
            icon_size,
        )?;
        let _ = write!(
            out,
            r#"<g transform="translate({},{})" style="color: {};"><g>{}</g></g>"#,
            fmt(icon_tx),
            fmt(icon_ty),
            escape_attr(common.stroke_color),
            icon_svg,
        );
    }

    out.push_str("</g>");
    if common.wrapped_in_a {
        out.push_str("</a>");
    }
    Ok(())
}

fn prepare_icon_rect_frame_geometry(
    ctx: &crate::svg::types::FlowchartRenderCtx<'_>,
    common: &super::super::FlowchartNodeGeometry<'_>,
    label: &super::super::FlowchartNodeLabelState<'_>,
    corner_radius: f64,
) -> (bool, f64, f64, f64, f64, f64, f64, f64, String, bool) {
    // Port of Mermaid `iconSquare.ts` and `iconRounded.ts` (`icon-shape default`).
    let has_label = !label.text.is_empty();
    let top_label = common.node_pos == Some("t");
    let (icon_size, width, height, rounded_rect) = icon_frame_geometry(ctx, common, corner_radius);
    let metrics = common.label_metrics(ctx, label);
    let (label_box, label_padding, icon_dy) =
        asset_label_band((metrics.width, metrics.height).into(), has_label, top_label);
    let label_bbox_w = label_box.width;
    let label_bbox_h = label_box.height;

    let outer_w = width.max(label_bbox_w);
    let outer_h = height + label_bbox_h + label_padding;

    let hand_drawn = common.look_is_hand_drawn();

    (
        top_label,
        icon_size,
        width,
        label_bbox_w,
        label_bbox_h,
        outer_w,
        outer_h,
        icon_dy,
        rounded_rect,
        hand_drawn,
    )
}

#[cfg(feature = "rough-svg")]
pub(super) fn advance_rough_geometry(
    ctx: &crate::svg::types::FlowchartRenderCtx<'_>,
    common: &super::super::FlowchartNodeGeometry<'_>,
    _label: &super::super::FlowchartNodeLabelState<'_>,
    corner_radius: f64,
) {
    let (_, _, _, path) = icon_frame_geometry(ctx, common, corner_radius);
    if common.look_is_hand_drawn() {
        let _ = super::super::roughjs::roughjs_prepare_paths_for_hand_drawn_svg_path(
            super::super::roughjs::RoughGeometryTarget::Query,
            &path,
            1.3,
            "0 0",
            common.work_meter,
            common.hand_drawn_seed,
        );
    } else {
        let _ = super::super::roughjs::roughjs_prepare_paths_for_svg_path_single_set(
            super::super::roughjs::RoughGeometryTarget::Query,
            &path,
            1.3,
            "0 0",
            common.work_meter,
            common.hand_drawn_seed,
        );
    }
}

fn icon_frame_geometry(
    ctx: &crate::svg::types::FlowchartRenderCtx<'_>,
    common: &super::super::FlowchartNodeGeometry<'_>,
    corner_radius: f64,
) -> (f64, f64, f64, String) {
    let icon_size = asset_icon_size(common.node_asset_width, common.node_asset_height);
    let width = icon_rect_extent(icon_size, ctx.node_padding);
    let height = width;
    (
        icon_size,
        width,
        height,
        rounded_rect_path_d(-width / 2.0, -height / 2.0, width, height, corner_radius),
    )
}
