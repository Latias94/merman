use super::color::{
    dot, luminance_gradient, luminance_ratio, normalize_channel, relative_luminance,
};
use super::{Appearance, Color, GradientStop, Paint};
#[cfg(feature = "compile")]
use super::{
    FamilyTheme, PIE_FAMILY_ID, ResolvedThemeV2, ThemeNotice, family_fill_contrast_context,
};

pub(super) const TEXT_CONTRAST: f64 = 4.5;
#[cfg(feature = "compile")]
const AAA_TEXT_CONTRAST: f64 = 7.0;
pub(super) const DARK_INK: Color = Color::rgb(15, 23, 42);
pub(super) const BLACK: Color = Color::rgb(0, 0, 0);
const LIGHT_INK: Color = Color::rgb(248, 250, 252);
const WHITE: Color = Color::rgb(255, 255, 255);

const CONTRAST_ACCURACY: f64 = 0.001;
const MAX_SUBDIVISIONS_PER_CELL: usize = 64;
// Covers the rounding of the sRGB transfer function's splice point and floating-point arithmetic.
const LUMINANCE_EPSILON: f64 = 1e-8;

type Rgb = [f64; 3];

/// Summary WCAG contrast grade for a compiled theme.
#[cfg(feature = "compile")]
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub enum ContrastGrade {
    /// At least one checked pair missed WCAG AA.
    #[serde(rename = "warning")]
    Warning,
    /// All checked pairs passed WCAG AA, and at least one text pair is below AAA (7:1).
    #[serde(rename = "AA")]
    Aa,
    /// All checked pairs passed WCAG AA and every checked text pair meets AAA (7:1).
    #[serde(rename = "AAA")]
    Aaa,
}

/// A measured foreground/background pair in a theme's authoring report.
#[cfg(feature = "compile")]
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
#[non_exhaustive]
pub struct ContrastRow {
    /// Semantic foreground role or data slot.
    pub foreground: &'static str,
    /// Semantic background role or data slot.
    pub background: &'static str,
    /// Unrounded minimum WCAG contrast ratio.
    pub ratio: f64,
}

#[cfg(feature = "compile")]
impl ResolvedThemeV2 {
    /// Classifies the resolved theme's overall contrast grade using the same compositor
    /// and gradient lower-bound solver as compilation notices.
    pub fn contrast_grade(&self) -> ContrastGrade {
        if self
            .notices()
            .iter()
            .any(|notice| matches!(notice, ThemeNotice::LowContrast { .. }))
        {
            return ContrastGrade::Warning;
        }
        let mode_backdrop = backdrop(self.appearance());
        let family_meets_aaa = |family_id: Option<&str>, family: &FamilyTheme| -> bool {
            let roles = &family.roles;
            let text_ok =
                contrast_over_paint(roles.text_primary, &roles.canvas, 1.0, mode_backdrop)
                    >= AAA_TEXT_CONTRAST
                    && contrast_over_surface(
                        roles.text_primary,
                        roles.surface_node,
                        1.0,
                        &roles.canvas,
                        mode_backdrop,
                    ) >= AAA_TEXT_CONTRAST
                    && contrast_over_surface(
                        roles.text_primary,
                        roles.surface_container,
                        1.0,
                        &roles.canvas,
                        mode_backdrop,
                    ) >= AAA_TEXT_CONTRAST
                    && contrast_over_paint(roles.text_muted, &roles.canvas, 1.0, mode_backdrop)
                        >= AAA_TEXT_CONTRAST
                    && contrast_over_surface(
                        roles.text_muted,
                        roles.surface_node,
                        1.0,
                        &roles.canvas,
                        mode_backdrop,
                    ) >= AAA_TEXT_CONTRAST
                    && contrast_over_paint(roles.text_title, &roles.canvas, 1.0, mode_backdrop)
                        >= AAA_TEXT_CONTRAST
                    && contrast_over_surface(
                        roles.text_title,
                        roles.surface_container,
                        1.0,
                        &roles.canvas,
                        mode_backdrop,
                    ) >= AAA_TEXT_CONTRAST
                    && contrast_over_surface(
                        roles.text_callout,
                        roles.surface_callout,
                        1.0,
                        &roles.canvas,
                        mode_backdrop,
                    ) >= AAA_TEXT_CONTRAST
                    && contrast_over_surface(
                        roles.text_on_emphasis,
                        roles.surface_emphasis,
                        1.0,
                        &roles.canvas,
                        mode_backdrop,
                    ) >= AAA_TEXT_CONTRAST;
            if !text_ok {
                return false;
            }
            let (fill_opacity, _) = family_fill_contrast_context(family_id, &family.form);
            let fills_at = |opacity: f64| {
                family.data.fill.iter().enumerate().all(|(index, &fill)| {
                    contrast_over_surface(
                        family.data.fill_ink(index),
                        fill,
                        opacity,
                        &roles.canvas,
                        mode_backdrop,
                    ) >= AAA_TEXT_CONTRAST
                })
            };
            fills_at(fill_opacity)
                && (family_id.is_some()
                    || self.family_overrides.contains_key(PIE_FAMILY_ID)
                    || fills_at(family.form.chart.pie_opacity))
        };

        let all_aaa = family_meets_aaa(None, &self.base)
            && self
                .family_overrides
                .iter()
                .all(|(id, family)| family_meets_aaa(Some(id.as_str()), family));
        if all_aaa {
            ContrastGrade::Aaa
        } else {
            ContrastGrade::Aa
        }
    }

    /// Measures the authoring report's ordered shared roles and the first data slot.
    ///
    /// The final row uses Pie's actual fill, opacity, and canvas. [`Self::notices`]
    /// covers additional slots and family overrides.
    pub fn contrast_rows(&self) -> [ContrastRow; 13] {
        let roles = self.roles();
        let appearance = self.appearance();
        let pie = self.family(PIE_FAMILY_ID);
        let mode_backdrop = backdrop(appearance);
        let on_canvas = |foreground, color| ContrastRow {
            foreground,
            background: "canvas",
            ratio: contrast_over_paint(color, &roles.canvas, 1.0, mode_backdrop),
        };
        let on_surface = |foreground, color, background, surface| ContrastRow {
            foreground,
            background,
            ratio: contrast_over_surface(color, surface, 1.0, &roles.canvas, mode_backdrop),
        };
        [
            on_canvas("text.primary", roles.text_primary),
            on_surface(
                "text.primary",
                roles.text_primary,
                "surface.node",
                roles.surface_node,
            ),
            on_surface(
                "text.primary",
                roles.text_primary,
                "surface.container",
                roles.surface_container,
            ),
            on_canvas("text.muted", roles.text_muted),
            on_surface(
                "text.muted",
                roles.text_muted,
                "surface.node",
                roles.surface_node,
            ),
            on_canvas("text.title", roles.text_title),
            on_surface(
                "text.title",
                roles.text_title,
                "surface.container",
                roles.surface_container,
            ),
            on_surface(
                "text.callout",
                roles.text_callout,
                "surface.callout",
                roles.surface_callout,
            ),
            on_surface(
                "text.on_emphasis",
                roles.text_on_emphasis,
                "surface.emphasis",
                roles.surface_emphasis,
            ),
            on_canvas("stroke.connector", roles.stroke_connector),
            on_canvas("data.ink[0]", self.data().ink(0)),
            on_surface(
                "data.fill_ink[0]",
                self.data().fill_ink(0),
                "data.fill",
                self.data().fill(0),
            ),
            ContrastRow {
                foreground: "data.fill_ink[0]",
                background: "pie.data.fill",
                ratio: contrast_over_surface(
                    pie.data.fill_ink(0),
                    pie.data.fill(0),
                    pie.form.chart.pie_opacity,
                    &pie.roles.canvas,
                    mode_backdrop,
                ),
            },
        ]
    }
}

impl Paint {
    /// Estimates the minimum WCAG contrast of this paint over `background`.
    ///
    /// Use paints with validated gradient stops. The background is composited at the given
    /// opacity over the optional canvas, with a white or black backdrop for light or dark
    /// appearances. The calculation follows each SVG sRGB gradient segment and allows
    /// independently positioned gradients to overlap at any phase. For gradients it returns a
    /// lower bound, refined to within 0.001 of an observed ratio when the budget permits.
    pub fn minimum_contrast_over(
        &self,
        background: &Self,
        background_opacity: f64,
        canvas: Option<&Self>,
        appearance: Appearance,
    ) -> f64 {
        self.minimum_contrast_over_backdrop(
            background,
            background_opacity,
            canvas,
            backdrop(appearance),
        )
    }

    fn minimum_contrast_over_backdrop(
        &self,
        background: &Self,
        background_opacity: f64,
        canvas: Option<&Self>,
        backdrop: Color,
    ) -> f64 {
        let opacity = background_opacity.clamp(0.0, 1.0);
        let transparent = Self::Solid(Color::TRANSPARENT);
        let canvas = canvas
            .filter(|_| !is_opaque(background, opacity))
            .unwrap_or(&transparent);
        match (self, background, canvas) {
            (Self::Solid(foreground), Self::Solid(background), Self::Solid(canvas)) => {
                solid_contrast(*foreground, *background, opacity, *canvas, backdrop)
            }
            // In Theme v2, `Roles::canvas` is the only gradient-capable role; foreground inks
            // and non-canvas surfaces are guaranteed solid `Color`s. Use a 1D single-gradient
            // search whenever at most one layer varies.
            (Self::Solid(foreground), Self::Solid(background), Self::LinearGradient(_)) => {
                minimum_contrast_1d(
                    segments(canvas, 1.0),
                    SingleGradientLayer::Underlay {
                        underlay: Rgba::new(backdrop, 1.0).rgb,
                        surface: Rgba::new(*background, opacity),
                        foreground: Rgba::new(*foreground, 1.0),
                    },
                )
            }
            (Self::Solid(foreground), Self::LinearGradient(_), Self::Solid(canvas)) => {
                let underlay = Rgba::new(*canvas, 1.0).over(Rgba::new(backdrop, 1.0).rgb);
                minimum_contrast_1d(
                    segments(background, opacity),
                    SingleGradientLayer::Underlay {
                        underlay,
                        surface: Rgba::TRANSPARENT,
                        foreground: Rgba::new(*foreground, 1.0),
                    },
                )
            }
            (Self::LinearGradient(_), Self::Solid(background), Self::Solid(canvas)) => {
                let underlay = Rgba::new(*canvas, 1.0).over(Rgba::new(backdrop, 1.0).rgb);
                let background_rgb = Rgba::new(*background, opacity).over(underlay);
                minimum_contrast_1d(
                    segments(self, 1.0),
                    SingleGradientLayer::Foreground {
                        background: background_rgb,
                        background_luminance: relative_luminance(background_rgb),
                    },
                )
            }
            _ => minimum_contrast_over_multi_gradient(self, background, opacity, canvas, backdrop),
        }
    }
}

fn solid_contrast(
    foreground: Color,
    background: Color,
    opacity: f64,
    canvas: Color,
    backdrop: Color,
) -> f64 {
    let background = background.composite(canvas.composite(backdrop, 1.0), opacity);
    foreground.composite(background, 1.0).contrast(background)
}

#[cfg(feature = "compile")]
fn contrast_over_paint(
    foreground: Color,
    background: &Paint,
    opacity: f64,
    backdrop: Color,
) -> f64 {
    let opacity = opacity.clamp(0.0, 1.0);
    match background {
        Paint::Solid(bg) => solid_contrast(foreground, *bg, opacity, Color::TRANSPARENT, backdrop),
        Paint::LinearGradient(_) => minimum_contrast_1d(
            segments(background, opacity),
            SingleGradientLayer::Underlay {
                underlay: Rgba::new(backdrop, 1.0).rgb,
                surface: Rgba::TRANSPARENT,
                foreground: Rgba::new(foreground, 1.0),
            },
        ),
    }
}

fn contrast_over_surface(
    foreground: Color,
    surface: Color,
    opacity: f64,
    canvas: &Paint,
    backdrop: Color,
) -> f64 {
    let opacity = opacity.clamp(0.0, 1.0);
    if opacity == 1.0 && surface.channels()[3] == 255 {
        return solid_contrast(foreground, surface, 1.0, Color::TRANSPARENT, backdrop);
    }
    match canvas {
        Paint::Solid(canvas) => solid_contrast(foreground, surface, opacity, *canvas, backdrop),
        Paint::LinearGradient(_) => minimum_contrast_1d(
            segments(canvas, 1.0),
            SingleGradientLayer::Underlay {
                underlay: Rgba::new(backdrop, 1.0).rgb,
                surface: Rgba::new(surface, opacity),
                foreground: Rgba::new(foreground, 1.0),
            },
        ),
    }
}

pub(super) const fn backdrop(appearance: Appearance) -> Color {
    match appearance {
        Appearance::Light => WHITE,
        Appearance::Dark => BLACK,
    }
}

pub(super) fn automatic_fill_ink_over(
    fill: Color,
    canvas: &Paint,
    opacity: f64,
    backdrop: Color,
) -> Color {
    select_fill_ink(|ink| contrast_over_surface(ink, fill, opacity, canvas, backdrop))
}

fn select_fill_ink(contrast: impl Fn(Color) -> f64) -> Color {
    let dark = contrast(DARK_INK);
    let light = contrast(LIGHT_INK);
    if dark.max(light) >= TEXT_CONTRAST {
        return if dark >= light { DARK_INK } else { LIGHT_INK };
    }
    if contrast(BLACK) >= contrast(WHITE) {
        BLACK
    } else {
        WHITE
    }
}

#[cfg(feature = "compile")]
pub(super) fn surface_ink(
    surface: Color,
    canvas: &Paint,
    [first, second]: [Color; 2],
    appearance: Appearance,
) -> Color {
    let mode_backdrop = backdrop(appearance);
    let contrast = |ink| contrast_over_surface(ink, surface, 1.0, canvas, mode_backdrop);
    let first_ratio = contrast(first);
    let second_ratio = contrast(second);
    let (preferred, ratio) = if first_ratio >= second_ratio {
        (first, first_ratio)
    } else {
        (second, second_ratio)
    };
    if ratio >= TEXT_CONTRAST {
        return preferred;
    }
    let fallback = select_fill_ink(contrast);
    if contrast(fallback) > ratio {
        fallback
    } else {
        preferred
    }
}

pub(super) fn is_opaque(paint: &Paint, opacity: f64) -> bool {
    opacity == 1.0
        && match paint {
            Paint::Solid(color) => color.channels()[3] == 255,
            Paint::LinearGradient(gradient) => {
                !gradient.stops.is_empty()
                    && gradient
                        .stops
                        .iter()
                        .all(|stop| stop.opacity == 1.0 && stop.color.channels()[3] == 255)
            }
        }
}

#[derive(Clone, Copy, PartialEq)]
struct Rgba {
    rgb: Rgb,
    alpha: f64,
}

impl Rgba {
    const TRANSPARENT: Self = Self {
        rgb: [0.0; 3],
        alpha: 0.0,
    };

    fn new(color: Color, opacity: f64) -> Self {
        let [r, g, b, a] = color.channels().map(normalize_channel);
        Self {
            rgb: [r, g, b],
            alpha: a * opacity,
        }
    }

    fn over(self, background: Rgb) -> Rgb {
        std::array::from_fn(|index| {
            self.rgb[index] * self.alpha + background[index] * (1.0 - self.alpha)
        })
    }

    fn midpoint(self, other: Self) -> Self {
        Self {
            rgb: midpoint(self.rgb, other.rgb),
            alpha: self.alpha.midpoint(other.alpha),
        }
    }
}

fn midpoint(a: Rgb, b: Rgb) -> Rgb {
    std::array::from_fn(|index| a[index].midpoint(b[index]))
}

#[derive(Clone, Copy)]
struct Segment(Rgba, Rgba);

impl Segment {
    fn solid(color: Rgba) -> Self {
        Self(color, color)
    }

    fn midpoint(self) -> Rgba {
        self.0.midpoint(self.1)
    }

    fn variation(self) -> f64 {
        self.0
            .rgb
            .into_iter()
            .zip(self.1.rgb)
            .map(|(a, b)| (a - b).abs())
            .fold((self.0.alpha - self.1.alpha).abs(), f64::max)
    }

    fn endpoints(self) -> impl Iterator<Item = Rgba> {
        std::iter::once(self.0).chain((self.0 != self.1).then_some(self.1))
    }

    fn control_colors(self, background: Rgb) -> impl Iterator<Item = Rgb> {
        let Self(start, end) = self;
        // SVG interpolates straight sRGB and opacity independently. Compositing multiplies the
        // two linear functions, so the resulting RGB follows a quadratic Bézier curve.
        let rest = (start != end).then(|| {
            let cross_start = Rgba {
                alpha: end.alpha,
                ..start
            };
            let cross_end = Rgba {
                alpha: start.alpha,
                ..end
            };
            [
                midpoint(cross_start.over(background), cross_end.over(background)),
                end.over(background),
            ]
        });
        std::iter::once(start.over(background)).chain(rest.into_iter().flatten())
    }
}

fn segments(paint: &Paint, opacity: f64) -> impl Iterator<Item = Segment> + '_ {
    let rgba = move |stop: &GradientStop| Rgba::new(stop.color, stop.opacity * opacity);
    let (first, stops, last) = match paint {
        Paint::Solid(color) => (Rgba::new(*color, opacity), &[][..], None),
        Paint::LinearGradient(gradient) => (
            gradient
                .stops
                .first()
                .map_or(Rgba::new(Color::TRANSPARENT, 1.0), rgba),
            gradient.stops.as_slice(),
            gradient.stops.last().map(rgba),
        ),
    };
    // Pad with the end colors and skip zero-width intervals at hard stops.
    std::iter::once(Segment::solid(first))
        .chain(
            stops
                .windows(2)
                .filter(|pair| pair[0].offset < pair[1].offset)
                .map(move |pair| Segment(rgba(&pair[0]), rgba(&pair[1]))),
        )
        .chain(last.map(Segment::solid))
}

struct LuminanceBounds {
    slope: Rgb,
    intercept: f64,
    minimum: f64,
    maximum: f64,
}

impl LuminanceBounds {
    fn new(rgb: Rgb, luminance: f64) -> Self {
        let slope = luminance_gradient(rgb);
        Self {
            slope,
            intercept: luminance - dot(rgb, slope),
            minimum: luminance,
            maximum: luminance,
        }
    }

    fn constant(luminance: f64) -> Self {
        Self {
            slope: [0.0; 3],
            intercept: luminance,
            minimum: luminance,
            maximum: luminance,
        }
    }

    fn include(&mut self, control: Rgb) {
        // Composited RGB stays inside the control colors' convex hull, including when the
        // underlay varies. Luminance is convex, so a tangent bounds it below and the brightest
        // control color bounds it above.
        self.minimum = self.minimum.min(self.intercept + dot(control, self.slope));
        self.maximum = self.maximum.max(relative_luminance(control));
    }

    fn contrast_lower_bound(fg: &Self, bg: &Self) -> f64 {
        let bound = |lighter: &Self, darker: &Self| {
            luminance_ratio(
                (lighter.minimum - LUMINANCE_EPSILON).max(0.0),
                darker.maximum + LUMINANCE_EPSILON,
            )
        };
        bound(fg, bg).max(bound(bg, fg)).max(1.0)
    }
}

struct RatioTracker {
    smallest_ratio: f64,
    greatest_ratio: f64,
    splits_left: usize,
}

impl RatioTracker {
    fn new() -> Self {
        Self {
            smallest_ratio: 21.0,
            greatest_ratio: 1.0 / 21.0,
            splits_left: MAX_SUBDIVISIONS_PER_CELL,
        }
    }

    fn observe(&mut self, foreground: f64, background: f64) {
        let ratio = luminance_ratio(foreground, background);
        self.smallest_ratio = self.smallest_ratio.min(ratio);
        self.greatest_ratio = self.greatest_ratio.max(ratio);
    }

    fn observed_minimum(&self) -> f64 {
        // If the lighter paint changes inside this continuous cell, the luminances coincide.
        self.smallest_ratio
            .max(self.greatest_ratio.recip())
            .max(1.0)
    }

    fn stop_refining(&self, lower: f64) -> Option<f64> {
        let observed = self.observed_minimum();
        if observed == 1.0 {
            Some(observed)
        } else if lower + CONTRAST_ACCURACY >= observed || self.splits_left == 0 {
            Some(lower.min(observed))
        } else {
            None
        }
    }
}

#[derive(Clone, Copy)]
enum SingleGradientLayer {
    /// Varying gradient underlay/background composited over `underlay`, optionally under a solid
    /// `surface` (transparent when the gradient is itself the background), under solid `foreground`.
    Underlay {
        underlay: Rgb,
        surface: Rgba,
        foreground: Rgba,
    },
    /// Varying gradient foreground over resolved solid background.
    Foreground {
        background: Rgb,
        background_luminance: f64,
    },
}

fn minimum_contrast_1d(segments: impl Iterator<Item = Segment>, layer: SingleGradientLayer) -> f64 {
    let mut minimum: f64 = 21.0;
    for segment in segments {
        let mut search = SingleGradientSearch {
            layer,
            tracker: RatioTracker::new(),
        };
        search.measure_endpoints(segment);
        let observed = search.tracker.observed_minimum();
        if observed == 1.0 {
            return observed;
        }
        if segment.0 == segment.1 {
            minimum = minimum.min(observed);
            continue;
        }
        let lower = search.measure_bounds(segment);
        if lower < minimum {
            minimum = minimum.min(search.refine(segment, lower));
        }
        if minimum == 1.0 {
            return minimum;
        }
    }
    minimum
}

struct SingleGradientSearch {
    layer: SingleGradientLayer,
    tracker: RatioTracker,
}

impl SingleGradientSearch {
    fn measure_endpoints(&mut self, segment: Segment) {
        for point in segment.endpoints() {
            let (fg, bg) = match self.layer {
                SingleGradientLayer::Underlay {
                    underlay,
                    surface,
                    foreground,
                } => {
                    let bg = surface.over(point.over(underlay));
                    let fg = foreground.over(bg);
                    (relative_luminance(fg), relative_luminance(bg))
                }
                SingleGradientLayer::Foreground {
                    background,
                    background_luminance,
                } => (
                    relative_luminance(point.over(background)),
                    background_luminance,
                ),
            };
            self.tracker.observe(fg, bg);
        }
    }

    fn measure_bounds(&mut self, segment: Segment) -> f64 {
        let mid = segment.midpoint();
        match self.layer {
            SingleGradientLayer::Underlay {
                underlay,
                surface,
                foreground,
            } => {
                let bg = surface.over(mid.over(underlay));
                let fg = foreground.over(bg);
                let bg_luminance = relative_luminance(bg);
                let fg_luminance = relative_luminance(fg);
                self.tracker.observe(fg_luminance, bg_luminance);
                let mut bg_bounds = LuminanceBounds::new(bg, bg_luminance);
                let opaque_fg = foreground.alpha == 1.0;
                let mut fg_bounds = if opaque_fg {
                    LuminanceBounds::constant(fg_luminance)
                } else {
                    LuminanceBounds::new(fg, fg_luminance)
                };
                for point in segment.control_colors(underlay) {
                    let bg_control = surface.over(point);
                    bg_bounds.include(bg_control);
                    if !opaque_fg {
                        fg_bounds.include(foreground.over(bg_control));
                    }
                }
                LuminanceBounds::contrast_lower_bound(&fg_bounds, &bg_bounds)
            }
            SingleGradientLayer::Foreground {
                background,
                background_luminance,
            } => {
                let fg = mid.over(background);
                let fg_luminance = relative_luminance(fg);
                self.tracker.observe(fg_luminance, background_luminance);
                let bg_bounds = LuminanceBounds::constant(background_luminance);
                let mut fg_bounds = LuminanceBounds::new(fg, fg_luminance);
                for fg_control in segment.control_colors(background) {
                    fg_bounds.include(fg_control);
                }
                LuminanceBounds::contrast_lower_bound(&fg_bounds, &bg_bounds)
            }
        }
    }

    fn refine(&mut self, span: Segment, lower: f64) -> f64 {
        if let Some(done) = self.tracker.stop_refining(lower) {
            return done;
        }
        self.tracker.splits_left -= 1;
        let middle = span.midpoint();
        let left = Segment(span.0, middle);
        let right = Segment(middle, span.1);
        let mut first = (left, self.measure_bounds(left));
        let mut second = (right, self.measure_bounds(right));
        if first.1 > second.1 {
            std::mem::swap(&mut first, &mut second);
        }
        let refined = self
            .refine(first.0, first.1)
            .min(self.refine(second.0, second.1));
        lower.max(refined).min(self.tracker.observed_minimum())
    }
}

fn minimum_contrast_over_multi_gradient(
    foreground: &Paint,
    background: &Paint,
    opacity: f64,
    canvas: &Paint,
    backdrop: Color,
) -> f64 {
    let backdrop = Rgba::new(backdrop, 1.0).rgb;
    let mut minimum: f64 = 21.0;
    for canvas_segment in segments(canvas, 1.0) {
        for background_segment in segments(background, opacity) {
            for foreground_segment in segments(foreground, 1.0) {
                let cell = [canvas_segment, background_segment, foreground_segment];
                let mut search = ContrastSearch {
                    backdrop,
                    tracker: RatioTracker::new(),
                };
                search.measure_endpoints(cell);
                let observed = search.tracker.observed_minimum();
                if observed == 1.0 {
                    return observed;
                }
                if cell.iter().all(|span| span.0 == span.1) {
                    minimum = minimum.min(observed);
                    continue;
                }
                let lower = search.measure_bounds(cell);
                if lower < minimum {
                    minimum = minimum.min(search.refine(cell, lower));
                }
                if minimum == 1.0 {
                    return minimum;
                }
            }
        }
    }
    minimum
}

struct ContrastSearch {
    backdrop: Rgb,
    tracker: RatioTracker,
}

impl ContrastSearch {
    fn measure_endpoints(&mut self, [canvas, background, foreground]: [Segment; 3]) {
        for canvas in canvas.endpoints() {
            for background in background.endpoints() {
                let background = background.over(canvas.over(self.backdrop));
                let background_luminance = relative_luminance(background);
                for foreground in foreground.endpoints() {
                    self.tracker.observe(
                        relative_luminance(foreground.over(background)),
                        background_luminance,
                    );
                }
            }
        }
    }

    fn measure_bounds(&mut self, [canvas, background, foreground]: [Segment; 3]) -> f64 {
        let bg = background
            .midpoint()
            .over(canvas.midpoint().over(self.backdrop));
        let fg = foreground.midpoint().over(bg);
        let bg_luminance = relative_luminance(bg);
        let fg_luminance = relative_luminance(fg);
        self.tracker.observe(fg_luminance, bg_luminance);
        let mut bg_bounds = LuminanceBounds::new(bg, bg_luminance);
        let mut fg_bounds = LuminanceBounds::new(fg, fg_luminance);
        for canvas in canvas.control_colors(self.backdrop) {
            for background in background.control_colors(canvas) {
                bg_bounds.include(background);
                for foreground in foreground.control_colors(background) {
                    fg_bounds.include(foreground);
                }
            }
        }
        LuminanceBounds::contrast_lower_bound(&fg_bounds, &bg_bounds)
    }

    fn refine(&mut self, cell: [Segment; 3], lower: f64) -> f64 {
        if let Some(done) = self.tracker.stop_refining(lower) {
            return done;
        }
        let Some((axis, span)) = cell
            .into_iter()
            .enumerate()
            .max_by(|(_, a), (_, b)| a.variation().total_cmp(&b.variation()))
        else {
            return lower;
        };
        self.tracker.splits_left -= 1;
        let middle = span.midpoint();
        let mut first = cell;
        let mut second = cell;
        first[axis] = Segment(span.0, middle);
        second[axis] = Segment(middle, span.1);
        let mut first = (first, self.measure_bounds(first));
        let mut second = (second, self.measure_bounds(second));
        if first.1 > second.1 {
            std::mem::swap(&mut first, &mut second);
        }
        let refined = self
            .refine(first.0, first.1)
            .min(self.refine(second.0, second.1));
        lower.max(refined).min(self.tracker.observed_minimum())
    }
}

#[cfg(all(test, feature = "compile"))]
mod tests {
    use super::*;

    #[test]
    fn single_gradient_1d_search_matches_general_three_axis_search() {
        let gradient: Paint = serde_json::from_str(
            r##"{
                "kind": "linear_gradient",
                "angle_deg": 45.0,
                "stops": [
                    {"offset": 0.1, "color": "#142850B4", "opacity": 0.9},
                    {"offset": 0.6, "color": "#DCD2B4DC", "opacity": 0.85},
                    {"offset": 1.0, "color": "#0C121E", "opacity": 1.0}
                ]
            }"##,
        )
        .expect("parse gradient");
        let solid_fg = Paint::Solid(Color::rgba(248, 250, 252, 230));
        let opaque_fg = Paint::Solid(Color::rgb(15, 23, 42));
        let translucent_surface = Paint::Solid(Color::rgba(90, 120, 180, 160));
        let solid_canvas = Paint::Solid(Color::rgba(30, 40, 60, 200));

        for appearance in [Appearance::Light, Appearance::Dark] {
            let mode_backdrop = backdrop(appearance);
            for (fg, bg, opacity, canvas) in [
                (&solid_fg, &translucent_surface, 0.7, &gradient),
                (&opaque_fg, &translucent_surface, 0.6, &gradient),
                (&solid_fg, &gradient, 0.85, &solid_canvas),
                (
                    &opaque_fg,
                    &gradient,
                    1.0,
                    &Paint::Solid(Color::TRANSPARENT),
                ),
                (&gradient, &translucent_surface, 0.75, &solid_canvas),
            ] {
                let fast =
                    fg.minimum_contrast_over_backdrop(bg, opacity, Some(canvas), mode_backdrop);
                let general =
                    minimum_contrast_over_multi_gradient(fg, bg, opacity, canvas, mode_backdrop);
                assert!(
                    (fast - general).abs() < 1e-12,
                    "1D search ({fast}) diverged from 3-axis reference ({general})"
                );
            }
        }
    }
}
