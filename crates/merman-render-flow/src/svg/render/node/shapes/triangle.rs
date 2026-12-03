//! Flowchart v2 triangle (Extract).

use crate::shape_geometry::details::TriangleGeometry;
use crate::svg::escape_attr;
use crate::svg::util;

use super::super::geom::path_from_points;
use super::super::helpers;
use super::super::roughjs::{roughjs_paths_for_hand_drawn_svg_path, roughjs_paths_for_svg_path};

pub(in crate::svg::render::node) fn render_triangle_extract(
    out: &mut impl crate::svg::SvgOutput,
    ctx: &crate::svg::types::FlowchartRenderCtx<'_>,
    common: &super::super::FlowchartNodeRenderCommon<'_>,
    label: &mut super::super::FlowchartNodeLabelState<'_>,
    details: &mut crate::svg::types::FlowchartRenderDetails,
) {
    let (label_height, triangle) = prepare_triangle_extract_geometry(ctx, common, label);
    let w = triangle.width;
    let h = triangle.height;
    let path_data = path_from_points(&triangle.points);
    if common.look_is_hand_drawn() {
        let rough_paths = helpers::timed_node_roughjs(common.timing, details, || {
            roughjs_paths_for_hand_drawn_svg_path(
                &path_data,
                common.stroke_width,
                common.stroke_dasharray,
                common.work_meter,
                common.hand_drawn_seed,
            )
        });
        if let Some((fill_d, stroke_d)) =
            rough_paths.filter(|(fill_d, stroke_d)| !fill_d.is_empty() && !stroke_d.is_empty())
        {
            let _ = write!(
                out,
                r#"<g transform="translate({},{})" class="outer-path" style="{}">"#,
                util::fmt(-w / 2.0),
                util::fmt(h / 2.0),
                escape_attr(helpers::hand_drawn_group_style(common)),
            );
            helpers::write_hand_drawn_path_pair(out, common, &path_data, &fill_d, &stroke_d);
            out.push_str("</g>");
        } else {
            // Keep the complete classic geometry when RoughJS admission fails, without
            // emitting a partial hand-drawn shape with empty paths.
            let _ = write!(
                out,
                r#"<path d="{}" class="outer-path" transform="translate({}, {})" style="{}"/>"#,
                escape_attr(&path_data),
                util::fmt(-w / 2.0),
                util::fmt(h / 2.0),
                escape_attr(common.style),
            );
        }
    } else if let Some((fill_d, stroke_d)) =
        helpers::timed_node_roughjs(common.timing, details, || {
            roughjs_paths_for_svg_path(
                &path_data,
                common.stroke_width,
                common.stroke_dasharray,
                common.work_meter,
                common.hand_drawn_seed,
            )
        })
        .filter(|(fill_d, stroke_d)| !fill_d.is_empty() && !stroke_d.is_empty())
    {
        let body = super::body_svg(common, details);
        let styles = body.path_layer_styles();
        let _ = write!(
            out,
            r#"<g transform="translate({},{})" class="outer-path"{}>"#,
            util::fmt(-w / 2.0),
            util::fmt(h / 2.0),
            styles.group_attr(),
        );
        body.write_solid_path_layers(out, (&fill_d, &stroke_d), &styles, false);
        out.push_str("</g>");
    } else {
        let _ = write!(
            out,
            r#"<path d="{}" class="outer-path" transform="translate({}, {})" style="{}"/>"#,
            escape_attr(&path_data),
            util::fmt(-w / 2.0),
            util::fmt(h / 2.0),
            escape_attr(common.style),
        );
    }

    let node_text_style = helpers::node_source_text_style(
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
        false,
    );
}

fn prepare_triangle_extract_geometry(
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
        TriangleGeometry::from_dimensions(
            common.layout_node.width,
            common.layout_node.height,
            false,
        )
    } else {
        TriangleGeometry::new(
            (metrics.width, metrics.height).into(),
            ctx.node_padding,
            common.look_is_neo(),
            false,
        )
    };
    (metrics.height, triangle)
}

pub(super) fn advance_triangle_extract_rough_geometry(
    ctx: &crate::svg::types::FlowchartRenderCtx<'_>,
    common: &super::super::FlowchartNodeGeometry<'_>,
    label: &mut super::super::FlowchartNodeLabelState<'_>,
) {
    let (_, triangle) = prepare_triangle_extract_geometry(ctx, common, label);
    let path_data = path_from_points(&triangle.points);
    let target = super::super::roughjs::RoughGeometryTarget::Query;
    let _ = helpers::prepare_node_path(common, &path_data, target);
}
