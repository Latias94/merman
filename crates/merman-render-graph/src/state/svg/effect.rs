use super::*;

pub(super) fn render_state_node_shadows(
    out: &mut impl SvgOutput,
    ctx: &StateRenderCtx<'_>,
    leaves: &[(usize, &str)],
    origin: (f64, f64),
    viewport: &mut StateViewport<'_>,
) -> Result<()> {
    if let Some(elevation) = ctx.native_elevation {
        use kurbo::{Rect, RoundedRect, Shape};

        for &(index, id) in leaves {
            ctx.work_meter.charge_emit_work(1)?;
            let (Some(node), Some(layout)) =
                (ctx.nodes_by_id.get(id), ctx.layout_nodes_by_id.get(id))
            else {
                continue;
            };
            if !matches!(node.shape.as_str(), "rect" | "rectWithTitle") {
                continue;
            }
            let bounds = Rect::from_center_size((0.0, 0.0), (layout.width, layout.height));
            let radius = ctx
                .style_plan
                .node(id)
                .and_then(crate::state::StateNodeStylePlan::radius_override)
                .unwrap_or(ctx.style_plan.compatibility().rect_radius);
            let center = (layout.x - origin.0, layout.y - origin.1);
            let offset = state_svg_offset(center.0, center.1);
            #[cfg(feature = "native-compact")]
            if viewport.scene.is_some() {
                viewport.include_elevation(bounds + offset, elevation)?;
            }
            #[cfg(feature = "native-compact")]
            if let Some((scene, origin)) = viewport.scene_origin() {
                use super::compact;
                use merman_render_core::theme_svg::elevation::HardShadows;
                let shadows = HardShadows::resolve(elevation)
                    .ok_or_else(|| compact::unsupported("state-native-material"))?;
                let items = shadows
                    .rectangles(compact::scene_box(bounds), radius)
                    .map(compact::Item::Rect)
                    .collect();
                scene.push(
                    ctx,
                    Some(id),
                    compact::SceneRole::Depth,
                    origin + offset,
                    items,
                    None,
                )?;
                continue;
            }
            let outline = RoundedRect::from_rect(bounds, radius).to_path(0.1);
            viewport.include_elevation(outline.bounding_box() + offset, elevation)?;
            let shadow_id = format!("{}-state-{index}", ctx.diagram_id);
            let _ = viewport
                .depth_filters_mut()
                .write_depth(out, elevation, &shadow_id, &outline, center);
            out.checkpoint()?;
        }
        return Ok(());
    }
    Ok(())
}
