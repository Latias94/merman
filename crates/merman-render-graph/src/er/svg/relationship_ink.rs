use kurbo::Rect;
use merman_model::presentation::PresentationConfig;
use merman_render_core::{
    Result,
    resources::OperationWorkMeter,
    svg_css::SvgId,
    svg_edge_parity::edge_path::PaintedShaft,
    svg_output::SvgOutput,
    theme_svg::{
        contrast::{Backdrop, GRAPHIC_CONTRAST, InkResolver, SurfaceStack},
        edge_label_background::{literal_fill, literal_opacity},
    },
};
use merman_theme_contract::v2::Color;
use rustc_hash::FxHashMap;

use super::super::{ErCssBinding, ErEntitySourceStyle, markers::CardinalityPaint};

pub(super) const CASING_OUTSET: f64 = 1.0;
type Paint<'a> = (&'a str, Option<Color>);
type MarkerKey<'a> = (&'a str, &'a str, Option<[u8; 4]>);

pub(super) struct RelationshipInk<'a> {
    surfaces: SurfaceStack<'a>,
    preferred: &'a str,
    preferred_color: Color,
    surface_samples: Vec<Backdrop>,
    resolver: InkResolver,
    markers: FxHashMap<MarkerKey<'a>, usize>,
    work: &'a OperationWorkMeter,
}

impl<'a> RelationshipInk<'a> {
    pub(super) fn new(
        binding: &'a ErCssBinding,
        config: &PresentationConfig,
        canvas: Option<Color>,
        work: &'a OperationWorkMeter,
    ) -> Option<Self> {
        // Trusted CSS may change both the relationship and the surfaces it crosses.
        if config
            .get_str("themeCSS")
            .is_some_and(|css| !css.trim().is_empty())
            || (binding.native.is_none()
                && config.explicit_config_owns_path("themeVariables.lineColor"))
        {
            return None;
        }
        let preferred = &binding.line_color;
        let preferred_color = literal_fill(preferred).filter(|ink| ink.channels()[3] == 255)?;
        let adapt_canvas = canvas.is_some_and(|fill| {
            fill.channels()[3] < 255 || preferred_color.contrast(fill) < GRAPHIC_CONTRAST
        });
        Some(Self {
            surfaces: SurfaceStack::new(
                Backdrop::new(canvas.unwrap_or(Color::TRANSPARENT), adapt_canvas),
                work,
            ),
            preferred,
            preferred_color,
            surface_samples: Vec::new(),
            resolver: InkResolver::default(),
            markers: FxHashMap::default(),
            work,
        })
    }

    pub(super) fn add_surface(
        &mut self,
        rect: Rect,
        fill: &str,
        source: Option<&ErEntitySourceStyle>,
    ) -> Result<()> {
        if !rect.is_finite() || rect.area() <= 0.0 {
            return Ok(());
        }
        let alpha = ["opacity", "fill-opacity"]
            .map(|property| source.and_then(|source| source.rect_value(property)));
        self.work.charge_emit_work(
            1 + fill.len().div_ceil(32)
                + alpha
                    .into_iter()
                    .flatten()
                    .map(|value| value.len().div_ceil(32))
                    .sum::<usize>(),
        )?;
        let contour = rect.to_rounded_rect(0.0);
        let [opacity, fill_opacity] = alpha.map(|value| value.map_or(Some(1.0), literal_opacity));
        let fill = literal_fill(fill);
        if opacity == Some(0.0)
            || fill_opacity == Some(0.0)
            || fill.is_some_and(|fill| fill.channels()[3] == 0)
        {
            return Ok(());
        }
        let (Some(opacity), Some(fill_opacity), Some(fill)) = (opacity, fill_opacity, fill) else {
            // CSS variables and nonuniform paint can obscure the layers already in the stack.
            return self
                .surfaces
                .push(contour, Backdrop::new(Color::TRANSPARENT, true));
        };
        let opacity = opacity * fill_opacity;
        let authored = source.and_then(ErEntitySourceStyle::fill).is_some()
            || opacity < 1.0
            || fill.channels()[3] < 255
            || self.preferred_color.contrast(fill) < GRAPHIC_CONTRAST;
        if !self
            .surfaces
            .push_fill(contour, fill, opacity, authored, &mut self.surface_samples)?
        {
            // A translucent rectangle over several layers may reveal any of those layers.
            self.surfaces.push(
                contour,
                Backdrop::new(Color::TRANSPARENT, false).over(fill, opacity, true),
            )?;
        }
        Ok(())
    }

    pub(super) fn may_adapt(&self, bounds: Rect) -> bool {
        self.surfaces.has_authored_surface(bounds)
    }

    pub(super) fn shaft_paint(
        &mut self,
        shaft: &PaintedShaft<'_>,
        bounds: Rect,
        width: f64,
    ) -> Result<Option<Paint<'a>>> {
        let outset = width / 2.0;
        self.resolver.paint(
            &self.surfaces,
            bounds.inflate(outset, outset),
            self.preferred,
            GRAPHIC_CONTRAST,
            &mut |rect| shaft.touches(rect, outset, self.work),
        )
    }

    pub(super) fn marker_id(
        &mut self,
        out: &mut impl SvgOutput,
        diagram_id: SvgId<'_>,
        marker: &'a str,
        bounds: Rect,
        marker_paint: CardinalityPaint,
    ) -> Result<Option<String>> {
        let Some((color, outline)) = self.resolver.paint(
            &self.surfaces,
            bounds,
            self.preferred,
            GRAPHIC_CONTRAST,
            &mut |_| Ok(true),
        )?
        else {
            return Ok(None);
        };
        let key = (marker, color, outline.map(Color::channels));
        if let Some(slot) = self.markers.get(&key) {
            return Ok(Some(format!("{diagram_id}_er-ink-{slot}")));
        }
        let slot = self.markers.len();
        let id = format!("{diagram_id}_er-ink-{slot}");
        marker_paint.write_ink(out, marker, &id, (color, outline), CASING_OUTSET)?;
        self.markers.insert(key, slot);
        Ok(Some(id))
    }
}
