//! Reserve windows in the painted shafts beneath edge captions.

use super::*;
use crate::projection::FlowchartEdgeKey;
use kurbo::{Rect, Vec2};
use merman_render_core::svg_output::cutout;
use merman_render_core::theme_svg::edge_label_background::TransparentCanvasCaption;
use merman_theme_contract::v2::{EdgeLabelBackground, Paint};

// The viewport may exclude off-canvas ink, including markers.
pub(super) const CUTOUT_FRAME_OUTSET: f64 = 32.0;

#[derive(Clone, Copy)]
pub(super) enum FlowchartCaptionClip {
    Shaft,
    SeparateMarkers,
}

pub(super) fn automatic_caption(
    ctx: &FlowchartRenderCtx<'_>,
    surface: Color,
) -> Option<TransparentCanvasCaption> {
    if !ctx.layout.route_contract.is_canonical_axis() {
        return None;
    }
    let native = ctx.native?;
    // Swimlane budgets an Auto backing before the caption has an anchor. For gradient
    // canvases, use the same representative color that seeds container sampling.
    let (mode, canvas) = if ctx.swimlane_layout.is_some() {
        (
            super::swimlane::label_backing(ctx).mode(),
            ctx.canvas.unwrap_or(native.canvas),
        )
    } else {
        (native.form.edge_label_bg, ctx.canvas?)
    };
    TransparentCanvasCaption::resolve(mode, canvas, surface, native.caption_theme_surface)
}

fn stroke_outset(ctx: &FlowchartRenderCtx<'_>, key: FlowchartEdgeKey) -> Result<Option<f64>> {
    #[cfg(any(feature = "canonical-edge-paint", test))]
    return ctx.edge_style_plan.stroke_outset_for(key);
    #[cfg(not(any(feature = "canonical-edge-paint", test)))]
    {
        let _ = (ctx, key);
        Ok(None)
    }
}

pub(super) fn applies(ctx: &FlowchartRenderCtx<'_>, services: &FlowchartSvgServices<'_>) -> bool {
    if !ctx.layout.route_contract.is_canonical_axis() {
        return false;
    }
    if let Some(native) = ctx.native {
        let mode = if ctx.swimlane_layout.is_some() {
            super::swimlane::label_backing(ctx).mode()
        } else {
            native.form.edge_label_bg
        };
        return transparent_backing_needs_cutout(mode, ctx.canvas)
            || automatic_caption(ctx, Color::TRANSPARENT).is_some();
    }
    if ctx.diagram_type == "agentflow" {
        return false;
    }
    if cutout::is_transparent_paint(&ctx.compatibility.edge_label_background) {
        return true;
    }
    services
        .canvas_background
        .or_else(|| match &services.native_family_theme?.roles.canvas {
            Paint::Solid(color) => Some(*color),
            Paint::LinearGradient(_) => None,
        })
        .is_some_and(|canvas| canvas.channels()[3] == 0)
}

fn transparent_backing_needs_cutout(mode: EdgeLabelBackground, canvas: Option<Color>) -> bool {
    mode == EdgeLabelBackground::Transparent
        || (mode == EdgeLabelBackground::Canvas
            && canvas.is_some_and(|canvas| canvas.channels()[3] == 0))
}

pub(super) fn protects_group_titles(ctx: &FlowchartRenderCtx<'_>) -> bool {
    ctx.layout.route_contract.is_canonical_axis() && !ctx.layout.clusters.is_empty()
}

pub(super) fn write_definitions(
    out: &mut impl SvgOutput,
    ctx: &FlowchartRenderCtx<'_>,
    cache: &FxHashMap<FlowchartEdgeKey, FlowchartEdgePathCacheEntry>,
    labels: &super::paint::FlowchartEdgeLabels,
    viewport: Rect,
    cuts_edge_labels: bool,
) -> Result<FxHashMap<FlowchartEdgeKey, FlowchartCaptionClip>> {
    let mut cutouts = FxHashMap::default();
    ctx.work_meter.charge(ctx.edge_order.len())?;
    let label_bounds = |key, cached: &FlowchartEdgePathCacheEntry| {
        let label = ctx.layout_edge(key)?.label()?;
        let position = labels.local_position(key, ctx, cached.origin_x, cached.origin_y)?;
        (label.width > 0.0 && label.height > 0.0)
            .then(|| Rect::from_center_size((position.x, position.y), (label.width, label.height)))
    };
    let origin =
        |cached: &FlowchartEdgePathCacheEntry| Vec2::new(cached.origin_x, cached.abs_top_transform);
    let plate = automatic_caption(ctx, Color::TRANSPARENT);
    let titles = if protects_group_titles(ctx) {
        ctx.layout.clusters
    } else {
        &[]
    };
    ctx.work_meter.charge_emit_work(titles.len())?;
    // Layout tests centerlines. The final shaft can still reach a title after
    // rounding, sketching or increasing the stroke width.
    let titles = titles.iter().filter_map(|cluster| {
        Some(cutout::title_footprint(&cluster.title_label)? + Vec2::new(ctx.tx, ctx.ty))
    });
    let edge_labels = if cuts_edge_labels {
        ctx.edge_order.as_slice()
    } else {
        &[]
    };
    let labels = edge_labels.iter().filter_map(|edge| {
        let cached = cache.get(&edge.key)?;
        let text = ctx.model.edge_label_for_occurrence(edge.key, edge.edge)?;
        if super::label::flowchart_label_is_empty_for_render(text) {
            return None;
        }
        let bounds = label_bounds(edge.key, cached)?;
        Some(plate.map_or(bounds, |plate| plate.footprint(bounds)) + origin(cached))
    });
    let captions = cutout::CaptionCutouts::new(titles.chain(labels), ctx.work_meter)?;
    if captions.is_empty() {
        return Ok(cutouts);
    }
    for edge in &ctx.edge_order {
        let key = edge.key;
        let Some(cached) = cache.get(&key) else {
            continue;
        };
        if edge.edge.visibility == merman_model::families::flowchart::FlowEdgeVisibility::Invisible
        {
            continue;
        }
        let Some(id) = ctx.document_ids().edge(key) else {
            continue;
        };
        ctx.checkpoint_emit()?;
        let path = &cached.geom;
        let painted = path.emitted_d_for_label.as_deref();
        #[cfg(any(feature = "layout-grid", feature = "layout-layered"))]
        let painted = path.after_paint_d.as_deref().or(painted);
        let d = painted.unwrap_or(&path.d);
        let ink = if painted.is_some() {
            ctx.work_meter.charge_emit_work(d.len().div_ceil(16))?;
            path_bounds::svg_path_bounds_from_d(d)
        } else {
            path.pb
        }
        .map(|ink| Rect::new(ink.min_x, ink.min_y, ink.max_x, ink.max_y));
        let stroke_outset = stroke_outset(ctx, key)?.unwrap_or(1.0);
        let origin = origin(cached);
        let Some(ink) = ink else { continue };
        let holes = captions.shaft_holes(d, ink, stroke_outset, origin, ctx.work_meter)?;
        if holes.is_empty() {
            continue;
        }
        let outer = (viewport - origin).union(ink);
        #[cfg(feature = "layout-shoal")]
        let separate_markers = {
            let (start, end) = ctx.marker_metrics(key, edge.edge)?;
            [
                (path.data_points.first(), start),
                (path.data_points.last(), end),
            ]
            .into_iter()
            .any(|(point, marker)| {
                marker.depth > 0.0
                    && point.is_some_and(|point| {
                        cutout::marker_overlaps(
                            &holes,
                            (point.x, point.y).into(),
                            (marker.trim + marker.depth).max(marker.width / 2.0) + stroke_outset,
                        )
                    })
            })
        };
        #[cfg(not(feature = "layout-shoal"))]
        let separate_markers = false;
        if cutouts.is_empty() {
            out.push_str("<defs>");
        }
        cutout::write_definition(
            out,
            format_args!("{id}-label-cutout"),
            outer,
            CUTOUT_FRAME_OUTSET + stroke_outset,
            &holes,
            ctx.work_meter,
        )?;
        cutouts.insert(
            key,
            if separate_markers {
                FlowchartCaptionClip::SeparateMarkers
            } else {
                FlowchartCaptionClip::Shaft
            },
        );
    }
    if !cutouts.is_empty() {
        out.push_str("</defs>");
        out.checkpoint()?;
    }
    Ok(cutouts)
}

pub(crate) fn write_attribute(
    out: &mut impl std::fmt::Write,
    id: super::document_ids::FlowchartDocumentId<'_>,
) {
    cutout::write_reference(out, format_args!("{id}-label-cutout"));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{edge_labels::SwimlaneLabelBacking, theme::FlowchartPreparedTheme};
    use merman_theme_contract::v2::{BuiltinPreset, ThemeCompiler};

    #[test]
    fn a_fully_transparent_swimlane_pill_cuts_the_shaft() {
        let theme = ThemeCompiler::new()
            .compile_preset(BuiltinPreset::Studio, None)
            .unwrap();
        let mut native = FlowchartPreparedTheme::resolve(
            &serde_json::Value::Null,
            Some(theme.family("swimlane")),
            None,
        )
        .native
        .unwrap();
        native.form.edge_label_bg = EdgeLabelBackground::Pill;
        let cuts = |native: &_| {
            let backing = SwimlaneLabelBacking::resolve(Some(native), "", false);
            transparent_backing_needs_cutout(backing.mode(), None)
        };
        let border = native.border;
        native.node = Color::TRANSPARENT;
        assert!(!cuts(&native));
        native.border = Color::TRANSPARENT;
        assert!(cuts(&native));
        native.border = border;
        native.form.edge_label_bg = EdgeLabelBackground::Transparent;
        assert!(cuts(&native));
    }
}
