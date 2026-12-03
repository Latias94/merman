use indexmap::IndexMap;
use kurbo::{Point, Rect, RoundedRect, Shape};
use rustc_hash::FxBuildHasher;

use super::*;
use crate::state::{
    StateContainment, StateNodeKind, StateNodeStylePlan, StateTerminalPaintProperty,
    containment::allocation_failed,
};
use merman_render_core::theme_svg::{
    canvas::write_color,
    edge_label_background::{adaptive_text_ink, literal_fill},
};
use merman_theme_contract::v2::Color;

pub(super) type StateCompositePaints<'a> = IndexMap<&'a str, StateCompositePaint, FxBuildHasher>;

#[derive(Clone, Copy)]
struct Fill {
    color: Color,
    opacity: Option<f64>,
}

impl Fill {
    fn is_opaque(self) -> bool {
        self.color.channels()[3] == 255 && self.opacity == Some(1.0)
    }

    fn composite(self, backdrop: Color) -> Color {
        match self.opacity {
            Some(opacity) => self.color.composite(backdrop, opacity),
            None if self.color.channels()[3] == 0 => backdrop,
            // An unresolved CSS opacity cannot supply a solid automatic label backplate.
            None => Color::TRANSPARENT,
        }
    }
}

pub(super) struct StateCompositePaint {
    outer: RoundedRect,
    inner: RoundedRect,
    header: Option<Fill>,
    body: Option<Fill>,
    canonical: bool,
    #[cfg(feature = "layout-shoal")]
    authored: bool,
    pub(super) adaptive_title_ink: Option<&'static str>,
}

pub(super) fn authored_label_ink(
    ctx: &StateRenderCtx<'_>,
    style: Option<&StateNodeStylePlan>,
    foreground: &str,
) -> Option<&'static str> {
    let style = style?;
    if !ctx.uses_native_paint() || style.has_label_ink() || style.fill_opacity()? != 1.0 {
        return None;
    }
    adaptive_text_ink(
        literal_fill(style.fill_override()?)?,
        literal_fill(foreground)?,
    )
}

pub(super) fn composite_body_geometry(
    cluster: &LayoutCluster,
    outer_y: f64,
    origin_y: f64,
    canonical: bool,
) -> (f64, f64) {
    let title_height = cluster.title_label.height.max(0.0);
    if canonical {
        let title_y = cluster.title_label.y - title_height / 2.0 - origin_y;
        let inner_y = title_y + title_height + 1.0;
        (inner_y, (outer_y + cluster.height - inner_y).max(1.0))
    } else {
        (
            outer_y + title_height + 2.0,
            (cluster.height - title_height - 6.0).max(1.0),
        )
    }
}

pub(super) fn prepare_composite_paints<'a>(
    ctx: &StateRenderCtx<'a>,
    containment: &StateContainment,
) -> Result<StateCompositePaints<'a>> {
    if ctx.layout_clusters_by_id.is_empty() {
        return Ok(StateCompositePaints::default());
    }
    let compatibility = ctx.style_plan.compatibility();
    let canonical = ctx.uses_canonical_routes();
    let authored_header_fill = ctx.uses_native_paint();
    let default_title_ink = if authored_header_fill {
        literal_fill(
            compatibility
                .composite_title_foreground
                .as_deref()
                .unwrap_or(if ctx.html_labels {
                    &compatibility.state_label_color
                } else {
                    &compatibility.text_color
                }),
        )
    } else {
        None
    };
    let mut buckets = DepthBuckets::new();
    for &id in &ctx.node_order {
        ctx.work_meter.charge_emit_work(id.len().max(1))?;
        let (Some(&node), Some(&cluster)) =
            (ctx.nodes_by_id.get(id), ctx.layout_clusters_by_id.get(id))
        else {
            continue;
        };
        if !node.is_group
            || matches!(node.shape.as_str(), "noteGroup" | "divider")
            || state_is_hidden(ctx, id)
        {
            continue;
        }

        let depth = containment
            .paint_depth(id)
            .expect("checked State node identity");
        let Some(surface) = compatibility.node_shape_surface(node, StateNodeKind::Composite) else {
            continue;
        };
        let body_css = compatibility.terminal_paint_css(
            surface,
            StateTerminalPaintProperty::Fill,
            ctx.diagram_id,
        );
        let header_css = compatibility.terminal_paint_css(
            compatibility.composite_header_surface(),
            StateTerminalPaintProperty::Fill,
            ctx.diagram_id,
        );
        let style = ctx.style_plan.node(id);
        let fill_override = style.and_then(StateNodeStylePlan::fill_override);
        let opacity = style.map_or(Some(1.0), StateNodeStylePlan::fill_opacity);
        let fill = |color| (canonical || opacity.is_some()).then_some(Fill { color, opacity });
        let body = literal_fill(fill_override.unwrap_or(&body_css)).and_then(fill);
        // In SVG text mode Mermaid's assigned class also targets the outer rect. In HTML mode
        // under native themes, apply an authored fill override to the header band too so dark
        // or tinted composite classes never paint light title ink onto a default white header.
        let header_css =
            if authored_header_fill || !ctx.html_labels && !compatibility.is_hand_drawn() {
                fill_override.unwrap_or(&header_css)
            } else {
                &header_css
            };
        let header = literal_fill(header_css).and_then(fill);
        let adaptive_title_ink =
            if fill_override.is_some() && !style.is_some_and(StateNodeStylePlan::has_label_ink) {
                header
                    .filter(|header| header.is_opaque())
                    .zip(default_title_ink)
                    .and_then(|(header, foreground)| adaptive_text_ink(header.color, foreground))
            } else {
                None
            };

        let x = cluster.x - cluster.width / 2.0;
        let y = cluster.y - cluster.height / 2.0;
        let width = cluster.width.max(1.0);
        let (inner_y, inner_height) = composite_body_geometry(cluster, y, 0.0, canonical);
        let body_radius = style
            .and_then(StateNodeStylePlan::radius_override)
            .unwrap_or(0.0);
        let header_radius = style
            .and_then(StateNodeStylePlan::composite_outer_radius_override)
            .unwrap_or(0.0);
        let radius = |radius| {
            if compatibility.is_hand_drawn() {
                0.0
            } else {
                radius
            }
        };
        buckets.push(
            ctx.work_meter,
            depth,
            (
                id,
                StateCompositePaint {
                    outer: Rect::from_origin_size((x, y), (width, cluster.height.max(1.0)))
                        .to_rounded_rect(radius(header_radius)),
                    inner: Rect::from_origin_size((x, inner_y), (width, inner_height))
                        .to_rounded_rect(radius(body_radius)),
                    header,
                    body,
                    canonical,
                    #[cfg(feature = "layout-shoal")]
                    authored: fill_override.is_some() || opacity != Some(1.0),
                    adaptive_title_ink,
                },
            ),
        )?;
    }
    ctx.work_meter.charge_emit_work(buckets.len)?;
    let mut paints = StateCompositePaints::default();
    paints
        .try_reserve(buckets.len)
        .map_err(|_| allocation_failed())?;
    buckets.emit(ctx.work_meter, |(id, paint)| {
        ctx.work_meter.charge_emit_work(id.len().max(1))?;
        paints.insert(id, paint);
        Ok(())
    })?;
    Ok(paints)
}

struct DepthBuckets<T> {
    rows: Vec<Vec<T>>,
    len: usize,
}

impl<T> DepthBuckets<T> {
    fn new() -> Self {
        Self {
            rows: Vec::new(),
            len: 0,
        }
    }

    fn push(&mut self, work: &OperationWorkMeter, depth: usize, value: T) -> Result<()> {
        if depth >= self.rows.len() {
            let slots = depth + 1;
            let additional = slots - self.rows.len();
            work.charge_emit_work(additional)?;
            self.rows
                .try_reserve(additional)
                .map_err(|_| allocation_failed())?;
            self.rows.resize_with(slots, Vec::new);
        }
        work.charge_emit_work(1)?;
        let bucket = &mut self.rows[depth];
        bucket.try_reserve(1).map_err(|_| allocation_failed())?;
        bucket.push(value);
        self.len += 1;
        Ok(())
    }

    fn emit(self, work: &OperationWorkMeter, mut paint: impl FnMut(T) -> Result<()>) -> Result<()> {
        for bucket in self.rows {
            work.charge_emit_work(1)?;
            for value in bucket {
                work.charge_emit_work(1)?;
                paint(value)?;
            }
        }
        Ok(())
    }
}

#[cfg(feature = "layout-shoal")]
pub(super) fn prepare_transition_surfaces<'a>(
    ctx: &StateRenderCtx<'a>,
) -> Result<Option<merman_render_core::theme_svg::contrast::SurfaceStack<'a>>> {
    use kurbo::RoundedRectRadii;
    use merman_render_core::theme_svg::contrast::{Backdrop, SurfaceStack};

    let Some(canvas) = ctx.style_plan.transition_canvas.filter(|_| {
        ctx.uses_canonical_routes()
            && ctx.include_edges
            && !ctx.style_plan.compatibility().is_hand_drawn()
    }) else {
        return Ok(None);
    };
    ctx.work_meter
        .charge_emit_work(ctx.composite_paints.len())?;
    if !ctx.composite_paints.values().any(|paint| paint.authored) {
        return Ok(None);
    }
    let mut stack = SurfaceStack::new(Backdrop::new(canvas, false), ctx.work_meter);
    let mut scratch = Vec::new();
    for paint in ctx.composite_paints.values() {
        let mut header = paint.outer;
        if paint.header_stops_at_body() {
            let mut rect = header.rect();
            rect.y1 = paint.inner.rect().y0.min(rect.y1);
            let radii = header.radii();
            if rect.area() > 0.0 {
                header = rect.to_rounded_rect(RoundedRectRadii::new(
                    radii.top_left,
                    radii.top_right,
                    0.0,
                    0.0,
                ));
            }
        }
        for (surface, fill) in [(header, paint.header), (paint.inner, paint.body)] {
            ctx.work_meter.charge_emit_work(1)?;
            if let Some((color, opacity)) = fill.and_then(|fill| Some((fill.color, fill.opacity?)))
            {
                stack.push_fill_or_unknown(
                    surface,
                    color,
                    opacity,
                    paint.authored,
                    &mut scratch,
                )?;
            } else {
                // Keep contrast adaptation active for unrelated composites; mark this region unknown.
                stack.push_unknown(surface, paint.authored)?;
            }
        }
    }
    Ok(Some(stack))
}

impl StateCompositePaint {
    pub(super) fn header_stops_at_body(&self) -> bool {
        self.body.is_some_and(|body| !body.is_opaque()) && self.header.is_some()
    }

    pub(super) fn composite_at(&self, point: Point, backdrop: Color) -> Color {
        let mut backdrop = backdrop;
        if self.outer.contains(point)
            && (!self.header_stops_at_body() || point.y < self.inner.rect().y0)
            && let Some(header) = self.header
        {
            backdrop = header.composite(backdrop);
        }
        if self.inner.contains(point)
            && let Some(body) = self.body
        {
            backdrop = body.composite(backdrop);
        }
        backdrop
    }

    pub(super) fn write_header_fill(
        &self,
        out: &mut impl SvgOutput,
        diagram_id: SvgDiagramId<'_>,
        ordinal: usize,
        outer_y: f64,
        inner_y: f64,
    ) -> Option<String> {
        let header = self.header.filter(|_| self.header_stops_at_body())?;
        let id = format!("{diagram_id}-merman-state-composite-header-{ordinal}");
        // Draw the original rounded outline, with the header fill stopping where the body
        // begins. Otherwise translucent bodies would pick up their own header fill.
        // The canonical writer applies authored opacity to the shape or its enclosing group.
        let stop_alpha = if self.canonical { 1.0 } else { header.opacity? };
        let _ = write!(
            out,
            r#"<defs><linearGradient id="{id}" gradientUnits="userSpaceOnUse" x1="0" x2="0" y1="{}" y2="{}">"#,
            fmt(outer_y),
            fmt(inner_y)
        );
        for (offset, opacity) in [(0, 1.0), (1, 1.0), (1, 0.0)] {
            let _ = write!(out, r#"<stop offset="{offset}" "#);
            let _ = write_color(out, "stop-color", header.color, opacity * stop_alpha);
            out.push_str("/>");
        }
        out.push_str("</linearGradient></defs>");
        Some(format!("url(#{id})"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use merman_model::{OperationLedgerError, OperationPhase};
    use merman_render_core::resources::{RenderResourcePolicy, ResourceLimitId};

    #[test]
    fn composite_depth_buckets_are_stable_and_charge_linear_emit_work() {
        const DEPTHS: usize = 512;
        const WORK: usize = 6 * DEPTHS;
        for limit in [WORK, WORK - 1] {
            let policy = RenderResourcePolicy::constrained()
                .with_limit(ResourceLimitId::MaxLayoutWorkUnits, limit)
                .unwrap();
            let meter = OperationWorkMeter::new(policy);
            let mut buckets = DepthBuckets::new();
            for depth in (0..DEPTHS).rev() {
                buckets.push(&meter, depth, (depth, "first")).unwrap();
                buckets.push(&meter, depth, (depth, "second")).unwrap();
            }
            let mut emitted = Vec::new();
            let result = buckets.emit(&meter, |paint| {
                emitted.push(paint);
                Ok(())
            });
            assert_eq!(meter.used(), limit);
            if limit == WORK {
                result.unwrap();
                let expected = (0..DEPTHS)
                    .flat_map(|depth| [(depth, "first"), (depth, "second")])
                    .collect::<Vec<_>>();
                assert_eq!(emitted, expected);
            } else {
                assert!(matches!(
                    result,
                    Err(merman_render_core::Error::ResourceLimitExceeded(_))
                ));
                assert!(matches!(
                    meter.control().terminal_checkpoint_at(OperationPhase::Emit),
                    Err(OperationLedgerError::ResourceLimitExceeded(error))
                        if error.phase == OperationPhase::Emit
                ));
            }
        }
    }
}
