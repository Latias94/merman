//! Facade label preparation for the Flowchart cylinder bodies.

use crate::node_body::CylinderBody;
#[cfg(feature = "canonical-edge-paint")]
#[cfg(feature = "rough-svg")]
use crate::shapes::FlowchartShape;

use crate::svg::SvgOutput;
use crate::svg::types::{FlowchartRenderCtx, FlowchartRenderDetails};

use super::super::{
    FlowchartNodeGeometry, FlowchartNodeLabelState, FlowchartNodeRenderCommon, helpers,
};
#[cfg(feature = "canonical-edge-paint")]
#[cfg(feature = "rough-svg")]
use super::body_geometry;
use super::body_svg;

pub(in crate::svg::render::node) fn render_cylinder(
    out: &mut impl SvgOutput,
    ctx: &FlowchartRenderCtx<'_>,
    common: &FlowchartNodeRenderCommon<'_>,
    label: &mut FlowchartNodeLabelState<'_>,
    details: &mut FlowchartRenderDetails,
) {
    // Mermaid applies an extra downward label shift of `node.padding / 1.5`.
    label.dy = CylinderBody::vertical_label_offset(ctx.node_padding);
    let cylinder = CylinderBody::vertical(common.layout_node.width, common.layout_node.height);
    cylinder.write(out, body_svg(common, details), ctx.security_level_loose);
}

pub(in crate::svg::render::node) fn render_horizontal_cylinder(
    out: &mut impl SvgOutput,
    ctx: &FlowchartRenderCtx<'_>,
    common: &FlowchartNodeRenderCommon<'_>,
    label: &mut FlowchartNodeLabelState<'_>,
    details: &mut FlowchartRenderDetails,
) {
    let (cylinder, dx) = horizontal_body(ctx, common, label);
    label.dx = dx;
    if !ctx.node_html_labels {
        let node_text_style = helpers::node_source_text_style(
            ctx,
            Some(common.node_id),
            common.node_classes,
            common.node_styles,
        );
        label.dy -= ctx
            .measurer
            .measure_svg_create_text_bbox_y_offset_px(label.text, &node_text_style);
    }

    cylinder.write(out, body_svg(common, details), ctx.security_level_loose);
}

fn horizontal_body(
    ctx: &FlowchartRenderCtx<'_>,
    common: &FlowchartNodeGeometry<'_>,
    label: &FlowchartNodeLabelState<'_>,
) -> (CylinderBody, f64) {
    // Mermaid lays out the tilted cylinder's painted path from the label bbox.
    let metrics = helpers::compute_node_label_metrics(
        ctx,
        common.node_id,
        Some(common.layout_node),
        label.text,
        label.label_type,
        common.node_classes,
        common.node_styles,
    );
    CylinderBody::horizontal(
        metrics.width,
        metrics.height,
        ctx.node_padding,
        common.look_is_neo(),
    )
}

#[cfg(feature = "canonical-edge-paint")]
#[cfg(feature = "rough-svg")]
pub(super) fn advance_rough_geometry(
    ctx: &FlowchartRenderCtx<'_>,
    common: &FlowchartNodeGeometry<'_>,
    label: &FlowchartNodeLabelState<'_>,
    shape: FlowchartShape,
) {
    if !common.canonical_axis || !common.look_is_hand_drawn() {
        return;
    }
    let (w, h) = (common.layout_node.width, common.layout_node.height);
    let cylinder = match shape {
        FlowchartShape::Cylinder => CylinderBody::vertical(w, h),
        FlowchartShape::HorizontalCylinder => horizontal_body(ctx, common, label).0,
        FlowchartShape::LinedCylinder => CylinderBody::lined(w, h).0,
        _ => unreachable!("only cylinder shapes use this geometry"),
    };
    cylinder.advance_rough_geometry(body_geometry(common));
}

pub(in crate::svg::render::node) fn render_lined_cylinder(
    out: &mut impl SvgOutput,
    ctx: &FlowchartRenderCtx<'_>,
    common: &FlowchartNodeRenderCommon<'_>,
    label: &mut FlowchartNodeLabelState<'_>,
    details: &mut FlowchartRenderDetails,
) {
    let (cylinder, dy) = CylinderBody::lined(common.layout_node.width, common.layout_node.height);
    label.dy = dy;
    cylinder.write(out, body_svg(common, details), ctx.security_level_loose);
}
