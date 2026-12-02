//! Flowchart v2 icon shape.

use crate::shape_geometry::details::{asset_icon_size, asset_label_band};
use crate::svg::escape_attr;
use crate::svg::fmt;

pub(in crate::svg::render::node) fn render_icon(
    out: &mut impl crate::svg::SvgOutput,
    ctx: &crate::svg::types::FlowchartRenderCtx<'_>,
    common: &super::super::FlowchartNodeRenderCommon<'_>,
    label: &super::super::FlowchartNodeLabelState<'_>,
    details: &mut crate::svg::types::FlowchartRenderDetails,
) -> merman_render_core::Result<()> {
    // Port of Mermaid `icon.ts` (`icon-shape default`).
    let has_label = !label.text.is_empty();
    let top_label = common.node_pos == Some("t");

    let icon_size = asset_icon_size(common.node_asset_width, common.node_asset_height);

    let height = icon_size;
    let width = icon_size;
    let x = -width / 2.0;
    let y = -height / 2.0;
    let metrics = common
        .label_emission
        .metrics(ctx, Some(common.layout_node), label);
    let (label_box, label_padding, icon_dy) =
        asset_label_band((metrics.width, metrics.height).into(), has_label, top_label);
    let label_bbox_w = label_box.width;
    let label_bbox_h = label_box.height;

    let outer_w = width.max(label_bbox_w);
    let outer_h = height + label_bbox_h + label_padding;

    // Icon border/background (Mermaid uses RoughJS `rc.rectangle(...)` with stroke/fill "none").
    let icon_path = format!(
        "M{} {} L{} {} L{} {} L{} {}",
        fmt(x),
        fmt(y),
        fmt(x + width),
        fmt(y),
        fmt(x + width),
        fmt(y + height),
        fmt(x),
        fmt(y + height)
    );
    let _ = write!(out, r#"<g transform="translate(0,{})">"#, fmt(icon_dy));
    let _ = write!(
        out,
        r#"<path d="{}" stroke="none" stroke-width="0" fill="none"/>"#,
        escape_attr(&icon_path),
    );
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

    if let Some(icon_name) = common.node_icon.filter(|icon| !icon.trim().is_empty()) {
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
