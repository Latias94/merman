//! Flowchart v2 manual input/file shapes.

use crate::{
    shape_geometry::details::{ManualInputGeometry, TriangleGeometry},
    svg::{escape_attr_display, fmt, fmt_display},
};

use super::super::geom::path_from_points;
use super::super::helpers;
use super::super::roughjs::roughjs_paths_for_svg_path;

pub(in crate::svg::render::node) fn render_manual_file(
    out: &mut impl crate::svg::SvgOutput,
    ctx: &crate::svg::types::FlowchartRenderCtx<'_>,
    common: &super::super::FlowchartNodeRenderCommon<'_>,
    label: &mut super::super::FlowchartNodeLabelState<'_>,
    details: &mut crate::svg::types::FlowchartRenderDetails,
) {
    let (label_height, triangle) = prepare_manual_file_geometry(ctx, common, label);
    let w = triangle.width;
    let h = triangle.height;
    let path_data = path_from_points(&triangle.points);
    if let Some((fill_d, stroke_d)) = helpers::hand_drawn_path_pair(common, details, &path_data) {
        let _ = write!(
            out,
            r#"<g transform="translate({},{})" class="outer-path" style="{}">"#,
            fmt_display(-w / 2.0),
            fmt_display(h / 2.0),
            escape_attr_display(helpers::hand_drawn_group_style(common)),
        );
        helpers::write_hand_drawn_path_pair(out, common, &path_data, &fill_d, &stroke_d);
        out.push_str("</g>");
    } else if common.look_is_hand_drawn() {
        let _ = write!(
            out,
            r#"<path d="{}" class="outer-path" transform="translate({}, {})" style="{}"/>"#,
            escape_attr_display(&path_data),
            fmt_display(-w / 2.0),
            fmt_display(h / 2.0),
            escape_attr_display(common.style),
        );
    } else if let Some((fill_d, stroke_d)) =
        super::super::helpers::timed_node_roughjs(common.timing, details, || {
            roughjs_paths_for_svg_path(
                &path_data,
                common.stroke_width,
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
            r#"<g transform="translate({},{})" class="outer-path"{}>"#,
            fmt_display(-w / 2.0),
            fmt_display(h / 2.0),
            styles.group_attr(),
        );
        body.write_solid_path_layers(out, (&fill_d, &stroke_d), &styles, false);
        out.push_str("</g>");
    } else {
        let _ = write!(
            out,
            r#"<path d="{}" class="outer-path" transform="translate({}, {})" style="{}"/>"#,
            escape_attr_display(&path_data),
            fmt_display(-w / 2.0),
            fmt_display(h / 2.0),
            escape_attr_display(common.style),
        );
    }

    let node_text_style = super::super::helpers::node_source_text_style(
        ctx,
        Some(common.node_id),
        common.node_classes,
        common.node_styles,
    );
    let bbox_y_offset = if ctx.node_html_labels {
        0.0
    } else {
        ctx.measurer
            .measure_svg_create_text_bbox_y_offset_px(label.text, &node_text_style)
    };
    label.dy = triangle.label_y(
        label_height,
        ctx.node_padding,
        ctx.node_html_labels,
        bbox_y_offset,
        true,
    );
}

pub(in crate::svg::render::node) fn render_manual_input(
    out: &mut impl crate::svg::SvgOutput,
    ctx: &crate::svg::types::FlowchartRenderCtx<'_>,
    common: &super::super::FlowchartNodeRenderCommon<'_>,
    label: &mut super::super::FlowchartNodeLabelState<'_>,
    details: &mut crate::svg::types::FlowchartRenderDetails,
) {
    let (label_height, geometry) = prepare_manual_input_geometry(ctx, common, label);
    let h = geometry.height;
    let path_data = path_from_points(&geometry.points);
    if let Some((fill_d, stroke_d)) = helpers::hand_drawn_path_pair(common, details, &path_data) {
        let _ = write!(
            out,
            r#"<g class="basic label-container outer-path" transform="translate(0,{})" style="{}">"#,
            fmt(h / 4.0),
            escape_attr_display(helpers::hand_drawn_group_style(common)),
        );
        helpers::write_hand_drawn_path_pair(out, common, &path_data, &fill_d, &stroke_d);
        out.push_str("</g>");
    } else if common.look_is_hand_drawn() {
        let _ = write!(
            out,
            r#"<path d="{}" class="basic label-container outer-path" transform="translate(0,{})" style="{}"/>"#,
            escape_attr_display(&path_data),
            fmt(h / 4.0),
            escape_attr_display(common.style),
        );
    } else if let Some((fill_d, stroke_d)) =
        super::super::helpers::timed_node_roughjs(common.timing, details, || {
            roughjs_paths_for_svg_path(
                &path_data,
                common.stroke_width,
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
            r#"<g class="basic label-container  outer-path" transform="translate(0,{})"{}>"#,
            fmt(h / 4.0),
            styles.group_attr(),
        );
        body.write_solid_path_layers(out, (&fill_d, &stroke_d), &styles, false);
        out.push_str("</g>");
    } else {
        let _ = write!(
            out,
            r#"<path d="{}" class="basic label-container outer-path" transform="translate(0,{})" style="{}"/>"#,
            escape_attr_display(&path_data),
            fmt(h / 4.0),
            escape_attr_display(common.style),
        );
    }

    let node_text_style = super::super::helpers::node_source_text_style(
        ctx,
        Some(common.node_id),
        common.node_classes,
        common.node_styles,
    );
    let bbox_y_offset = if ctx.node_html_labels {
        0.0
    } else {
        ctx.measurer
            .measure_svg_create_text_bbox_y_offset_px(label.text, &node_text_style)
    };
    (label.dx, label.dy) = geometry.label_offset(label_height, ctx.node_padding, bbox_y_offset);
}

fn prepare_manual_file_geometry(
    ctx: &crate::svg::types::FlowchartRenderCtx<'_>,
    common: &super::super::FlowchartNodeGeometry<'_>,
    label: &super::super::FlowchartNodeLabelState<'_>,
) -> (f64, TriangleGeometry) {
    let metrics = helpers::compute_node_label_metrics(
        ctx,
        common.node_id,
        common.canonical_axis.then_some(common.layout_node),
        label.text,
        label.label_type,
        common.node_classes,
        common.node_styles,
    );
    let triangle = if common.canonical_axis {
        TriangleGeometry::from_dimensions(common.layout_node.width, common.layout_node.height, true)
    } else {
        TriangleGeometry::new(
            (metrics.width, metrics.height).into(),
            ctx.node_padding,
            common.look_is_neo(),
            true,
        )
    };
    (metrics.height, triangle)
}

fn prepare_manual_input_geometry(
    ctx: &crate::svg::types::FlowchartRenderCtx<'_>,
    common: &super::super::FlowchartNodeGeometry<'_>,
    label: &super::super::FlowchartNodeLabelState<'_>,
) -> (f64, ManualInputGeometry) {
    let metrics = helpers::compute_node_label_metrics(
        ctx,
        common.node_id,
        Some(common.layout_node),
        label.text,
        label.label_type,
        common.node_classes,
        common.node_styles,
    );
    (
        metrics.height,
        ManualInputGeometry::new(
            (metrics.width, metrics.height).into(),
            ctx.node_padding,
            common.look_is_neo(),
        ),
    )
}

pub(super) fn advance_manual_file_rough_geometry(
    ctx: &crate::svg::types::FlowchartRenderCtx<'_>,
    common: &super::super::FlowchartNodeGeometry<'_>,
    label: &mut super::super::FlowchartNodeLabelState<'_>,
) {
    let (_, triangle) = prepare_manual_file_geometry(ctx, common, label);
    let path_data = path_from_points(&triangle.points);
    let _ = super::super::helpers::prepare_node_path(
        common,
        &path_data,
        super::super::roughjs::RoughGeometryTarget::Query,
    );
}

pub(super) fn advance_manual_input_rough_geometry(
    ctx: &crate::svg::types::FlowchartRenderCtx<'_>,
    common: &super::super::FlowchartNodeGeometry<'_>,
    label: &mut super::super::FlowchartNodeLabelState<'_>,
) {
    let (_, geometry) = prepare_manual_input_geometry(ctx, common, label);
    let path_data = path_from_points(&geometry.points);
    let _ = super::super::helpers::prepare_node_path(
        common,
        &path_data,
        super::super::roughjs::RoughGeometryTarget::Query,
    );
}
