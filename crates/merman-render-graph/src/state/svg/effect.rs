use super::*;
use merman_render_core::theme_svg::elevation as elevation_svg;

pub(super) fn render_state_node_shadows(
    out: &mut impl SvgOutput,
    ctx: &StateRenderCtx<'_>,
    root: Option<&str>,
    origin: (f64, f64),
    viewport: &mut StateViewport<'_>,
) -> Result<()> {
    if let Some(elevation) = ctx.native_elevation {
        use kurbo::{Rect, RoundedRect, Shape};

        for (index, &id) in ctx.node_order.iter().enumerate() {
            ctx.work_meter.charge_emit_work(1)?;
            let (Some(node), Some(layout)) =
                (ctx.nodes_by_id.get(id), ctx.layout_nodes_by_id.get(id))
            else {
                continue;
            };
            if layout.is_cluster
                || !matches!(node.shape.as_str(), "rect" | "rectWithTitle")
                || state_is_hidden(ctx, id)
                || state_leaf_context(ctx, id) != root
            {
                continue;
            }
            let bounds = Rect::from_center_size((0.0, 0.0), (layout.width, layout.height));
            let radius = ctx
                .style_plan
                .node(id)
                .and_then(crate::state::StateNodeStylePlan::radius_override)
                .unwrap_or(ctx.style_plan.compatibility().rect_radius);
            let outline = RoundedRect::from_rect(bounds, radius).to_path(0.1);
            let center = (layout.x - origin.0, layout.y - origin.1);
            viewport.include_elevation(
                outline.bounding_box() + state_svg_offset(center.0, center.1),
                elevation,
            )?;
            let shadow_id = format!("{}-state-{index}", ctx.diagram_id);
            let _ = elevation_svg::write_depth(out, elevation, &shadow_id, &outline, center);
            out.checkpoint()?;
        }
        return Ok(());
    }
    Ok(())
}
