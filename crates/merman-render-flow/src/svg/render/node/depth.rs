//! Native node elevation reuses the prepared shape geometry.

use super::*;
#[cfg(feature = "canonical-edge-paint")]
use crate::node_body::CanonicalSilhouette;
use crate::node_body::{native_node_silhouette, write_native_node_depth};
use crate::shapes::FlowchartShape;

pub(in crate::svg) fn native_silhouette(
    ctx: &FlowchartRenderCtx<'_>,
    node: &LayoutNode,
) -> Option<kurbo::BezPath> {
    let native = ctx.native?;
    use merman_theme_contract::v2::Elevation;
    let canonical = ctx.layout.route_contract.is_canonical_axis();
    // A hard shadow can be part of an ordered stack with a blurred backing layer.
    if matches!(native.elevation, Elevation::Flat)
        || (ctx.compatibility.look.is_hand_drawn()
            && !(canonical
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
    let shape = FlowchartShape::resolve(info.shape)?;
    #[cfg(feature = "canonical-edge-paint")]
    let geometry = canonical.then(|| {
        let label_size = if matches!(
            shape,
            FlowchartShape::HorizontalCylinder | FlowchartShape::Person
        ) {
            let metrics = helpers::compute_node_label_metrics(
                ctx,
                &node.id,
                Some(node),
                if info.label_text_is_node_id {
                    &node.id
                } else {
                    info.label_text
                },
                info.label_type,
                info.node_classes,
                info.node_styles,
            );
            kurbo::Size::new(metrics.width, metrics.height)
        } else {
            kurbo::Size::new(
                node.label_width.unwrap_or(0.0).max(0.0),
                node.label_height.unwrap_or(0.0).max(0.0),
            )
        };
        CanonicalSilhouette {
            compatibility: ctx.compatibility,
            label_size,
            padding: ctx.node_padding,
            source: ctx.nodes_by_id.get(node.id.as_str()).copied(),
        }
    });
    native_node_silhouette(
        node,
        shape,
        &prepared.selection,
        ctx.svg_label_sidecar,
        ctx.swimlane_layout.is_some(),
        #[cfg(feature = "canonical-edge-paint")]
        geometry,
    )
}

pub(in crate::svg) fn render_flowchart_node_depth(
    out: &mut impl crate::svg::SvgOutput,
    ctx: &FlowchartRenderCtx<'_>,
    node_id: &str,
    origin_x: f64,
    origin_y: f64,
    filters: &mut merman_render_core::theme_svg::elevation::DepthFilters,
    collect_paint: bool,
) -> merman_render_core::Result<Option<kurbo::Rect>> {
    let Some(native) = ctx.native else {
        return Ok(None);
    };
    let mut bounds = None;
    if let Some(node) = ctx.layout_nodes_by_id.get(node_id)
        && let Some(silhouette) = native_silhouette(ctx, node)
        && let Some(id) = ctx.document_ids().node(node_id)
    {
        let center = (node.x + ctx.tx - origin_x, node.y + ctx.ty - origin_y);
        if collect_paint {
            use kurbo::Shape;

            ctx.work_meter
                .charge_emit_work(silhouette.elements().len())?;
            bounds = Some(
                merman_render_core::theme_svg::elevation::bounds(
                    &native.elevation,
                    silhouette.bounding_box(),
                ) + kurbo::Vec2::new(center.0, center.1),
            );
        }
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
    out.checkpoint()?;
    Ok(bounds)
}
