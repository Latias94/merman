//! Resolve ink over painted surfaces, including transparent embedding backgrounds.

use std::borrow::Cow;

use super::edge_label_background::{adaptive_text_ink, literal_fill};
use crate::{Error, Result, resources::OperationWorkMeter};
use kurbo::{Point, Rect, RoundedRect, Shape as _};
use merman_model::css_color::{RgbaChannels, hsl_to_rgb, rgb_to_hsl};
use merman_theme_contract::v2::Color;

const BLACK: Color = Color::rgb(0, 0, 0);
const WHITE: Color = Color::rgb(255, 255, 255);
const EXTREME_INKS: [(&str, Color); 2] = [("#000000", BLACK), ("#FFFFFF", WHITE)];
pub const GRAPHIC_CONTRAST: f64 = 3.0;
pub const TEXT_CONTRAST: f64 = 4.5;

/// Adapt graphical ink for one known surface, optionally preserving an authored hue.
pub fn graphic_ink(ink: Color, fill: Color, preserve_hue: bool) -> Color {
    if ink.contrast(fill) >= GRAPHIC_CONTRAST {
        return ink;
    }
    let extreme = if WHITE.contrast(fill) >= BLACK.contrast(fill) {
        WHITE
    } else {
        BLACK
    };
    let [red, green, blue, _] = ink.channels();
    if !preserve_hue || (red == green && green == blue) {
        return extreme;
    }
    let mut hsl = rgb_to_hsl(RgbaChannels {
        red: f64::from(red),
        green: f64::from(green),
        blue: f64::from(blue),
        alpha: 1.0,
    });
    let mut failing = hsl.lightness_percent;
    let mut passing = if extreme == WHITE { 100.0 } else { 0.0 };
    let mut color = extreme;
    // The quantized paint itself must meet the contrast threshold.
    for _ in 0..10 {
        hsl.lightness_percent = failing.midpoint(passing);
        let [r, g, b, _] = hsl_to_rgb(hsl).to_rgba8();
        let candidate = Color::rgb(r, g, b);
        if candidate.contrast(fill) >= GRAPHIC_CONTRAST {
            passing = hsl.lightness_percent;
            color = candidate;
        } else {
            failing = hsl.lightness_percent;
        }
    }
    color
}

/// Preserve a divider's theme ink unless an authored, opaque fill needs more contrast.
pub fn divider_ink<'a>(preferred: &'a str, authored_fill: Option<&str>) -> Cow<'a, str> {
    if let Some(fill) = authored_fill.and_then(literal_fill)
        && fill.channels()[3] == u8::MAX
        && let Some(ink) = literal_fill(preferred)
        && ink.channels()[3] == u8::MAX
        && ink.contrast(fill) < GRAPHIC_CONTRAST
    {
        return Cow::Owned(graphic_ink(ink, fill, false).to_string());
    }
    Cow::Borrowed(preferred)
}

/// The darkest and lightest possible composites of one painted surface.
#[derive(Clone, Copy)]
pub struct Backdrop {
    colors: [Color; 2],
    authored: bool,
}

impl Backdrop {
    pub fn new(fill: Color, authored: bool) -> Self {
        Self {
            colors: [BLACK, WHITE].map(|host| fill.composite(host, 1.0)),
            authored,
        }
    }

    pub fn over(self, fill: Color, opacity: f64, authored: bool) -> Self {
        Self {
            colors: self.colors.map(|under| fill.composite(under, opacity)),
            authored: authored || (self.authored && (fill.channels()[3] < 255 || opacity < 1.0)),
        }
    }

    pub fn is_authored(self) -> bool {
        self.authored
    }

    pub fn opaque_color(self) -> Option<Color> {
        (self.colors[0] == self.colors[1]).then_some(self.colors[0])
    }

    fn contrast(self, ink: Color) -> f64 {
        let [dark, light] = self.colors;
        // An unknown host can produce any luminance between these two composites.
        if dark != light
            && (dark.contrast(BLACK)..=light.contrast(BLACK)).contains(&ink.contrast(BLACK))
        {
            return 1.0;
        }
        ink.contrast(dark).min(ink.contrast(light))
    }

    fn pair_contrast(self, ink: Color, outline: Color) -> f64 {
        let [first, second] = [ink, outline].map(|color| color.contrast(BLACK));
        let [dark, light] = self.colors.map(|color| color.contrast(BLACK));
        let low = first.min(second);
        let high = first.max(second);
        // Contrast against black is proportional to luminance plus the WCAG offset.
        // The lighter ink wins below the geometric mean and the darker ink wins above it.
        let worst = (low * high).sqrt().clamp(dark, light);
        (high / worst).max(worst / low)
    }
}

struct Surface {
    contour: RoundedRect,
    backdrop: Backdrop,
}

/// Surfaces in paint order. Each adapter resolves its own parent fill before adding a surface.
pub struct SurfaceStack<'a> {
    canvas: Backdrop,
    surfaces: Vec<Surface>,
    authored_bounds: Option<Rect>,
    work: &'a OperationWorkMeter,
}

impl<'a> SurfaceStack<'a> {
    pub fn new(canvas: Backdrop, work: &'a OperationWorkMeter) -> Self {
        Self {
            canvas,
            surfaces: Vec::new(),
            authored_bounds: None,
            work,
        }
    }

    pub fn push(&mut self, contour: RoundedRect, backdrop: Backdrop) -> Result<()> {
        self.work.charge_emit_work(1)?;
        self.surfaces
            .try_reserve(1)
            .map_err(|_| surface_storage_error())?;
        if backdrop.is_authored() {
            let rect = contour.rect();
            self.authored_bounds = Some(self.authored_bounds.map_or(rect, |r| r.union(rect)));
        }
        self.surfaces.push(Surface { contour, backdrop });
        Ok(())
    }

    /// Composites a fill over the covered surface. Returns false when the underlay varies across
    /// a translucent contour and one color cannot describe the result.
    pub fn push_fill(
        &mut self,
        contour: RoundedRect,
        fill: Color,
        opacity: f64,
        authored: bool,
        scratch: &mut Vec<Backdrop>,
    ) -> Result<bool> {
        let alpha = fill.channels()[3];
        if opacity == 0.0 || alpha == 0 {
            return Ok(true);
        }
        let backdrop = if alpha == u8::MAX && opacity == 1.0 {
            Backdrop::new(fill, authored)
        } else {
            self.sample_contour(contour, scratch)?;
            let [under] = scratch.as_slice() else {
                return Ok(false);
            };
            under.over(fill, opacity, authored)
        };
        self.push(contour, backdrop)?;
        Ok(true)
    }

    /// Like `push_fill`, but records an unknown authored backdrop instead of failing when
    /// a translucent contour spans multiple underlays.
    pub fn push_fill_or_unknown(
        &mut self,
        contour: RoundedRect,
        fill: Color,
        opacity: f64,
        authored: bool,
        scratch: &mut Vec<Backdrop>,
    ) -> Result<()> {
        if !self.push_fill(contour, fill, opacity, authored, scratch)? {
            self.push_unknown(contour, authored)?;
        }
        Ok(())
    }

    /// Records a surface whose effective paint cannot be resolved statically.
    pub fn push_unknown(&mut self, contour: RoundedRect, authored: bool) -> Result<()> {
        self.push(contour, Backdrop::new(Color::TRANSPARENT, authored))
    }

    /// Fast rejection for a family that only adapts ink over authored surfaces.
    pub fn has_authored_surface(&self, bounds: Rect) -> bool {
        self.canvas.is_authored()
            || self
                .authored_bounds
                .is_some_and(|authored| query_overlaps_rect(bounds, authored))
    }

    /// A caller can refine a candidate hit against a shaft's painted path. The canvas and any
    /// potentially visible overlapping surface contribute unless a contour covers the query.
    pub fn sample(
        &self,
        bounds: Rect,
        samples: &mut Vec<Backdrop>,
        touches: &mut dyn FnMut(Rect) -> Result<bool>,
    ) -> Result<()> {
        self.sample_inner(bounds, None, samples, touches)
    }

    fn sample_contour(&self, contour: RoundedRect, samples: &mut Vec<Backdrop>) -> Result<()> {
        self.sample_inner(contour.rect(), Some(contour), samples, &mut |_| Ok(true))
    }

    #[inline(never)]
    fn sample_inner(
        &self,
        bounds: Rect,
        query_contour: Option<RoundedRect>,
        samples: &mut Vec<Backdrop>,
        touches: &mut dyn FnMut(Rect) -> Result<bool>,
    ) -> Result<()> {
        samples.clear();
        let mut add = |backdrop| {
            samples
                .try_reserve(1)
                .map_err(|_| surface_storage_error())?;
            samples.push(backdrop);
            Ok(())
        };
        for surface in self.surfaces.iter().rev() {
            self.work.charge_emit_work(1)?;
            let rect = surface.contour.rect();
            if !query_overlaps_rect(bounds, rect) {
                continue;
            }
            let overlap = bounds.intersect(rect);
            let center = rect.center();
            if !surface.contour.contains(Point::new(
                center.x.clamp(overlap.x0, overlap.x1),
                center.y.clamp(overlap.y0, overlap.y1),
            )) {
                continue;
            }
            let contains = query_contour.map_or_else(
                || {
                    [bounds.x0, bounds.x1].into_iter().all(|x| {
                        [bounds.y0, bounds.y1]
                            .into_iter()
                            .all(|y| surface.contour.contains(Point::new(x, y)))
                    })
                },
                |inner| rounded_rect_contains_rounded(surface.contour, inner),
            );
            if contains {
                return add(surface.backdrop);
            }
            if touches(rect)? {
                add(surface.backdrop)?;
            }
        }
        add(self.canvas)
    }
}

fn query_overlaps_rect(query: Rect, rect: Rect) -> bool {
    let x_ok = if query.x0 < query.x1 {
        query.x0 < rect.x1 && rect.x0 < query.x1
    } else {
        rect.x0 <= query.x0 && query.x0 <= rect.x1
    };
    let y_ok = if query.y0 < query.y1 {
        query.y0 < rect.y1 && rect.y0 < query.y1
    } else {
        rect.y0 <= query.y0 && query.y0 <= rect.y1
    };
    x_ok && y_ok
}

fn rounded_rect_contains_rounded(outer: RoundedRect, inner: RoundedRect) -> bool {
    let o = outer.rect();
    let i = inner.rect();
    if o.x0 > i.x0 || i.x1 > o.x1 || o.y0 > i.y0 || i.y1 > o.y1 {
        return false;
    }
    let or = outer.radii();
    let ir = inner.radii();
    let corner_ok = |r_out: f64, r_in: f64, dx: f64, dy: f64| -> bool {
        if r_out <= 0.0 || r_in >= r_out {
            return true;
        }
        dx.max(0.0).hypot(dy.max(0.0)) + r_in <= r_out + 1e-9
    };
    let max_r = |r: Rect| (r.width().min(r.height()) * 0.5).max(0.0);
    let o_cap = max_r(o);
    let i_cap = max_r(i);
    let clamp = |v: f64, cap: f64| v.clamp(0.0, cap);

    let (o_tl, i_tl) = (clamp(or.top_left, o_cap), clamp(ir.top_left, i_cap));
    let (o_tr, i_tr) = (clamp(or.top_right, o_cap), clamp(ir.top_right, i_cap));
    let (o_br, i_br) = (clamp(or.bottom_right, o_cap), clamp(ir.bottom_right, i_cap));
    let (o_bl, i_bl) = (clamp(or.bottom_left, o_cap), clamp(ir.bottom_left, i_cap));

    corner_ok(
        o_tl,
        i_tl,
        (o.x0 + o_tl) - (i.x0 + i_tl),
        (o.y0 + o_tl) - (i.y0 + i_tl),
    ) && corner_ok(
        o_tr,
        i_tr,
        (i.x1 - i_tr) - (o.x1 - o_tr),
        (o.y0 + o_tr) - (i.y0 + i_tr),
    ) && corner_ok(
        o_br,
        i_br,
        (i.x1 - i_br) - (o.x1 - o_br),
        (i.y1 - i_br) - (o.y1 - o_br),
    ) && corner_ok(
        o_bl,
        i_bl,
        (o.x0 + o_bl) - (i.x0 + i_bl),
        (i.y1 - i_bl) - (o.y1 - o_bl),
    )
}

/// Scratch storage for resolving several pieces of paint against the same surfaces.
#[derive(Default)]
pub struct InkResolver {
    samples: Vec<Backdrop>,
}

impl InkResolver {
    /// Returns changed paint and leaves the preferred ink to the caller when it is readable.
    pub fn paint<'ink>(
        &mut self,
        surfaces: &SurfaceStack<'_>,
        bounds: Rect,
        preferred: &'ink str,
        minimum: f64,
        touches: &mut dyn FnMut(Rect) -> Result<bool>,
    ) -> Result<Option<(&'ink str, Option<Color>)>> {
        surfaces.work.charge_emit_work(1)?;
        if !surfaces.has_authored_surface(bounds) {
            return Ok(None);
        }
        surfaces.sample(bounds, &mut self.samples, touches)?;
        surfaces.work.charge_emit_work(
            self.samples
                .len()
                .saturating_add(preferred.len().div_ceil(32)),
        )?;
        Ok(resolve(preferred, &self.samples, minimum)
            .filter(|&(ink, outline)| ink != preferred || outline.is_some()))
    }
}

/// Deterministic, fallibly allocated table assigning sequential `<marker>` slots per ink key.
pub struct InkSlotTable<K> {
    keys: Vec<K>,
}

impl<K> Default for InkSlotTable<K> {
    fn default() -> Self {
        Self { keys: Vec::new() }
    }
}

impl<K: PartialEq> InkSlotTable<K> {
    /// Returns `(slot, is_new)` in insertion order without hash-map overhead.
    pub fn intern(&mut self, key: K, work: &OperationWorkMeter) -> Result<(usize, bool)> {
        work.charge_emit_work(self.keys.len().saturating_add(1))?;
        if let Some(slot) = self.keys.iter().position(|existing| *existing == key) {
            return Ok((slot, false));
        }
        let slot = self.keys.len();
        self.keys
            .try_reserve(1)
            .map_err(|_| surface_storage_error())?;
        self.keys.push(key);
        Ok((slot, true))
    }
}

fn surface_storage_error() -> Error {
    Error::LayoutAllocationFailed {
        backend: "paint scene",
    }
}

/// Keeps the default ink when it is readable on every sampled surface. Otherwise tries
/// a single contrasting ink, then a contrasting outline when the path spans both tones.
/// A caller with explicit foreground paint should preserve it without invoking this function.
#[inline(never)]
pub fn resolve<'a>(
    default_ink: &'a str,
    samples: &[Backdrop],
    minimum: f64,
) -> Option<(&'a str, Option<Color>)> {
    if !samples.iter().any(|sample| sample.authored) {
        return None;
    }
    let preferred = literal_fill(default_ink).filter(|color| color.channels()[3] == u8::MAX)?;
    let score = |color| {
        samples
            .iter()
            .map(|sample| sample.contrast(color))
            .fold(f64::INFINITY, f64::min)
    };
    if score(preferred) >= minimum {
        return Some((default_ink, None));
    }

    let worst = samples
        .iter()
        .flat_map(|sample| sample.colors)
        .min_by(|a, b| preferred.contrast(*a).total_cmp(&preferred.contrast(*b)));
    let adaptive = worst
        .and_then(|surface| adaptive_text_ink(surface, preferred))
        .and_then(|color| Color::parse(color).ok().map(|parsed| (color, parsed)));
    for (color, candidate) in adaptive.into_iter().chain(EXTREME_INKS) {
        if score(candidate) >= minimum {
            return Some((color, None));
        }
    }

    for (_, outline) in EXTREME_INKS {
        if preferred.contrast(outline) >= minimum
            && samples
                .iter()
                .all(|sample| sample.pair_contrast(preferred, outline) >= minimum)
        {
            return Some((default_ink, Some(outline)));
        }
    }
    if preferred.contrast(BLACK) >= preferred.contrast(WHITE) {
        Some(("#FFFFFF", Some(BLACK)))
    } else {
        Some(("#000000", Some(WHITE)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn casing_can_keep_the_default_ink_across_unknown_backgrounds() {
        let surface = Backdrop::new(Color::TRANSPARENT, true);
        let preferred = Color::rgb(170, 187, 204);
        assert_eq!(surface.contrast(preferred), 1.0);
        assert!(
            (surface.pair_contrast(preferred, BLACK) - preferred.contrast(BLACK).sqrt()).abs()
                < 1e-12
        );
        assert_eq!(
            resolve("#AABBCC", &[surface], GRAPHIC_CONTRAST),
            Some(("#AABBCC", Some(BLACK)))
        );
        for background in [BLACK, WHITE] {
            let solid = Backdrop::new(background, false);
            assert_eq!(solid.opaque_color(), Some(background));
            assert_eq!(
                solid.pair_contrast(preferred, BLACK),
                preferred
                    .contrast(background)
                    .max(BLACK.contrast(background))
            );
        }
    }

    #[test]
    fn an_overlapping_surface_keeps_canvas_and_other_visible_backdrops() {
        let work = OperationWorkMeter::new(Default::default());
        let mut stack = SurfaceStack::new(Backdrop::new(WHITE, false), &work);
        let panel = Rect::new(0.0, 0.0, 100.0, 100.0);
        stack
            .push(panel.to_rounded_rect(6.0), Backdrop::new(BLACK, true))
            .unwrap();

        let mut samples = Vec::new();
        stack
            .sample(Rect::new(5.0, 5.0, 95.0, 95.0), &mut samples, &mut |_| {
                Ok(true)
            })
            .unwrap();
        assert_eq!(samples.len(), 1);
        assert_eq!(
            resolve("#191919", &samples, TEXT_CONTRAST),
            Some(("#FFFFFF", None))
        );

        let crossing = Rect::new(-5.0, 10.0, 105.0, 90.0);
        stack
            .sample(crossing, &mut samples, &mut |_| Ok(true))
            .unwrap();
        assert_eq!(samples.len(), 2);
        assert!(
            resolve("#191919", &samples, GRAPHIC_CONTRAST)
                .unwrap()
                .1
                .is_some()
        );

        stack
            .sample(crossing, &mut samples, &mut |_| Ok(false))
            .unwrap();
        assert_eq!(samples.len(), 1);
        assert_eq!(samples[0].opaque_color(), Some(WHITE));
    }

    #[test]
    fn translucent_rounded_child_matches_rounded_parent_and_zero_area_lines_sample_surfaces() {
        let work = OperationWorkMeter::new(Default::default());
        let mut stack = SurfaceStack::new(Backdrop::new(WHITE, false), &work);
        let rounded = Rect::new(0.0, 0.0, 100.0, 100.0).to_rounded_rect(8.0);
        stack.push(rounded, Backdrop::new(BLACK, true)).unwrap();

        let mut scratch = Vec::new();
        assert!(
            stack
                .push_fill(
                    rounded,
                    Color::rgba(255, 0, 0, 128),
                    1.0,
                    true,
                    &mut scratch
                )
                .unwrap()
        );
        // Tighter inner radius flush with looser outer corner genuinely pokes outside.
        assert!(
            !stack
                .push_fill(
                    Rect::new(0.0, 0.0, 100.0, 100.0).to_rounded_rect(2.0),
                    Color::rgba(0, 255, 0, 128),
                    1.0,
                    true,
                    &mut scratch
                )
                .unwrap()
        );

        let h_line = Rect::new(10.0, 50.0, 90.0, 50.0);
        assert!(stack.has_authored_surface(h_line));
        stack
            .sample(h_line, &mut scratch, &mut |_| Ok(true))
            .unwrap();
        assert_eq!(scratch.len(), 1);
        assert_eq!(scratch[0].opaque_color(), Some(Color::rgb(128, 0, 0)));
    }
}
