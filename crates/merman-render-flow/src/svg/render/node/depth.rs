//! Native node elevation reuses the prepared shape geometry.

use super::*;
use crate::node_body::{native_node_silhouette, write_native_node_depth};

pub(in crate::svg) fn native_silhouette(
    ctx: &FlowchartRenderCtx<'_>,
    node: &LayoutNode,
) -> Option<kurbo::BezPath> {
    let native = ctx.native?;
    use merman_theme_contract::v2::Elevation;
    // A hard shadow can be part of an ordered stack with a blurred backing layer.
    if matches!(native.elevation, Elevation::Flat)
        || (ctx.compatibility.look.is_hand_drawn()
            && !(ctx.layout.route_contract.is_canonical_axis()
                && matches!(&native.elevation, Elevation::Shadows { layers }
                    if layers.iter().any(|layer| layer.blur == 0.0))))
    {
        return None;
    }
    let info = helpers::resolve_node_render_info(ctx, &node.id)?;
    let prepared = ctx.prepared_nodes.node(&node.id)?;
    if prepared.source.has_source_filter() {
        return None;
    }
    native_node_silhouette(
        node,
        info.shape,
        &prepared.selection,
        ctx.svg_label_sidecar,
        ctx.swimlane_layout.is_some(),
    )
}

pub(in crate::svg) fn render_flowchart_node_depth(
    out: &mut impl crate::svg::SvgOutput,
    ctx: &FlowchartRenderCtx<'_>,
    node_id: &str,
    origin_x: f64,
    origin_y: f64,
    filters: &mut merman_render_core::theme_svg::elevation::DepthFilters,
) -> merman_render_core::Result<()> {
    let Some(native) = ctx.native else {
        return Ok(());
    };
    if let Some(node) = ctx.layout_nodes_by_id.get(node_id)
        && let Some(silhouette) = native_silhouette(ctx, node)
        && let Some(id) = ctx.document_ids().node(node_id)
    {
        let center = (node.x + ctx.tx - origin_x, node.y + ctx.ty - origin_y);
        if ctx.layout.route_contract.is_canonical_axis() {
            ctx.work_meter.charge(silhouette.elements().len())?;
            let _ =
                filters.write_depth(out, &native.elevation, &id.to_string(), &silhouette, center);
        } else {
            write_native_node_depth(
                out,
                &native.elevation,
                id,
                &silhouette,
                center,
                ctx.work_meter,
            )?;
        }
    }
    out.checkpoint()
}
