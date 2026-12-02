use std::{
    borrow::Cow,
    fmt::{self, Write},
};

use merman_theme_contract::v2::{Color, EdgeLabelBackground, FamilyTheme, Paint};

use super::{best_ink, canvas::write_color, parse_css_to_color};
use crate::number_format::canonical_number;

/// Resolves a literal SVG paint to the color visible behind a label.
pub fn literal_fill(paint: &str) -> Option<Color> {
    let paint = paint.trim();
    if paint.eq_ignore_ascii_case("none") {
        return Some(Color::TRANSPARENT);
    }
    parse_css_to_color(paint)
}

pub fn literal_opacity(value: &str) -> Option<f64> {
    let value = value.trim();
    let (number, scale) = value
        .strip_suffix('%')
        .map_or((value, 1.0), |percent| (percent, 0.01));
    let opacity = number.parse::<f64>().ok()? * scale;
    opacity.is_finite().then(|| opacity.clamp(0.0, 1.0))
}

/// Returns a high-contrast foreground hex color when `default_ink` fails WCAG AA (4.5:1)
/// against an opaque `backdrop` (for example, a dark or light styled container fill).
pub fn adaptive_text_ink(backdrop: Color, default_ink: Color) -> Option<&'static str> {
    const MINIMUM_CONTRAST: f64 = 4.5;
    const WHITE: Color = Color::rgb(255, 255, 255);
    const SLATE: Color = Color::rgb(15, 23, 42);
    const BLACK: Color = Color::rgb(0, 0, 0);
    if backdrop.channels()[3] != u8::MAX
        || default_ink.composite(backdrop, 1.0).contrast(backdrop) >= MINIMUM_CONTRAST
    {
        return None;
    }
    let candidates = if WHITE.contrast(backdrop) >= SLATE.contrast(backdrop) {
        [WHITE, SLATE, BLACK]
    } else {
        [SLATE, WHITE, BLACK]
    };
    let chosen = best_ink(backdrop, None, &candidates, MINIMUM_CONTRAST);
    Some(match chosen {
        WHITE => "#FFFFFF",
        SLATE => "#0F172A",
        _ => "#000000",
    })
}

/// Applies a resolved foreground to the text element that owns its paint.
#[doc(hidden)]
pub fn text_ink_style<'a>(style: &'a str, ink: Option<&str>, html: bool) -> Cow<'a, str> {
    let Some(ink) = ink else {
        return Cow::Borrowed(style);
    };
    let style = style.trim_end().trim_end_matches(';');
    let delimiter = if style.is_empty() { "" } else { ";" };
    let property = if html { "color" } else { "fill" };
    Cow::Owned(format!("{style}{delimiter}{property}:{ink} !important"))
}

const PILL_BORDER_WIDTH: f64 = 0.75;

/// The automatic Shoal caption backing on a nonopaque canvas.
#[derive(Clone, Copy, Debug)]
pub struct TransparentCanvasCaption {
    fill: Color,
    surface: Color,
}

impl TransparentCanvasCaption {
    const OPACITY: f64 = 0.88;

    /// Gets the theme tone before any render-time canvas override.
    pub fn theme_surface(theme: &FamilyTheme) -> Color {
        let canvas = theme.roles.canvas.first_color();
        if canvas.channels()[3] == 0 {
            theme.roles.surface_node
        } else {
            canvas
        }
    }

    /// Resolves a caption without a container backdrop, using the effective canvas paint.
    pub fn for_theme(theme: &FamilyTheme, canvas_override: Option<Color>) -> Option<Self> {
        let canvas = canvas_override.or(match &theme.roles.canvas {
            Paint::Solid(color) => Some(*color),
            Paint::LinearGradient(_) => None,
        })?;
        Self::resolve(
            theme.form.edge_label_bg,
            canvas,
            canvas,
            Self::theme_surface(theme),
        )
    }

    /// Uses the local surface tone when present, with the unoverridden theme as a fallback.
    pub fn resolve(
        mode: EdgeLabelBackground,
        canvas: Color,
        surface: Color,
        theme_surface: Color,
    ) -> Option<Self> {
        if mode != EdgeLabelBackground::Auto || canvas.channels()[3] == u8::MAX {
            return None;
        }
        let [r, g, b, _] = theme_surface.channels();
        Some(
            Self {
                fill: Color::rgb(r, g, b),
                surface: Color::TRANSPARENT,
            }
            .with_surface(surface),
        )
    }

    /// Uses a sampled container surface above the canvas.
    pub fn with_surface(self, surface: Color) -> Self {
        let [r, g, b, alpha] = surface.channels();
        if alpha == 0 {
            return self;
        }
        Self {
            fill: Color::rgb(r, g, b),
            surface,
        }
    }

    /// Returns the paint envelope in the caller's caption coordinate space.
    pub fn footprint(self, label_bounds: kurbo::Rect) -> kurbo::Rect {
        backplate_footprint(label_bounds, EdgeLabelBackground::Auto)
    }

    /// Estimates the lowest contrast backdrop across light and dark embedding surfaces.
    pub fn text_backdrop(self, ink: Color) -> Color {
        let [dark, light] = [Color::rgb(0, 0, 0), Color::rgb(255, 255, 255)].map(|host| {
            self.fill
                .composite(self.surface.composite(host, 1.0), Self::OPACITY)
        });
        if ink.contrast(dark) <= ink.contrast(light) {
            dark
        } else {
            light
        }
    }

    /// Paints the backplate as a sibling of the label text or foreign object.
    pub fn write(self, out: &mut impl Write, label_bounds: kurbo::Rect) -> fmt::Result {
        if let Some(backplate) = self.prepare(label_bounds) {
            backplate.write(out)?;
        }
        Ok(())
    }

    pub fn prepare(self, label_bounds: kurbo::Rect) -> Option<EdgeLabelBackplate> {
        self.prepare_footprint(self.footprint(label_bounds))
    }

    /// Uses a family-measured footprint when the caption includes multiple text roles.
    pub fn write_footprint(
        self,
        out: &mut impl Write,
        bounds: kurbo::Rect,
        class: &str,
    ) -> fmt::Result {
        if let Some(backplate) = self.prepare_footprint(bounds) {
            backplate.write_with_class(out, class)?;
        }
        Ok(())
    }

    fn prepare_footprint(self, bounds: kurbo::Rect) -> Option<EdgeLabelBackplate> {
        let width = bounds.width();
        let height = bounds.height();
        if !bounds.is_finite()
            || !width.is_finite()
            || !height.is_finite()
            || width <= 0.0
            || height <= 0.0
        {
            return None;
        }
        Some(EdgeLabelBackplate {
            bounds,
            radius: (height.min(width) / 2.0).min(10.0),
            fill: self.fill,
            fill_opacity: Self::OPACITY,
            stroke: None,
        })
    }
}

fn backplate_rect(label_bounds: kurbo::Rect) -> kurbo::Rect {
    label_bounds.inflate(4.0, 2.0)
}

/// Returns the label's full paint envelope, allowing for a backplate in the given mode.
/// `Auto` reserves its backplate before the eventual surface opacity is known.
pub fn backplate_footprint(label_bounds: kurbo::Rect, mode: EdgeLabelBackground) -> kurbo::Rect {
    if mode == EdgeLabelBackground::Transparent
        || label_bounds.width() <= 0.0
        || label_bounds.height() <= 0.0
    {
        return label_bounds;
    }
    let bounds = backplate_rect(label_bounds);
    if mode == EdgeLabelBackground::Pill {
        bounds.inflate(PILL_BORDER_WIDTH / 2.0, PILL_BORDER_WIDTH / 2.0)
    } else {
        bounds
    }
}

/// Paints a label's measured box in the edge coordinate space.
pub fn write_backplate(
    out: &mut impl Write,
    label_bounds: kurbo::Rect,
    mode: EdgeLabelBackground,
    fill: Color,
    border: Color,
) -> fmt::Result {
    if let Some(backplate) = prepare_backplate(label_bounds, mode, fill, border) {
        backplate.write(out)?;
    }
    Ok(())
}

/// A resolved native label backplate before it is projected to SVG or a scene.
#[derive(Debug, Clone, Copy)]
pub struct EdgeLabelBackplate {
    pub bounds: kurbo::Rect,
    pub radius: f64,
    pub fill: Color,
    pub fill_opacity: f64,
    pub stroke: Option<(Color, f64)>,
}

pub fn prepare_backplate(
    label_bounds: kurbo::Rect,
    mode: EdgeLabelBackground,
    fill: Color,
    border: Color,
) -> Option<EdgeLabelBackplate> {
    let pill = mode == EdgeLabelBackground::Pill;
    // Auto samples an already painted surface. Repainting a translucent sample changes it.
    if mode == EdgeLabelBackground::Transparent
        || (mode == EdgeLabelBackground::Auto && fill.channels()[3] != u8::MAX)
        || (fill.channels()[3] == 0 && (!pill || border.channels()[3] == 0))
        || label_bounds.width() <= 0.0
        || label_bounds.height() <= 0.0
    {
        return None;
    }
    let bounds = backplate_rect(label_bounds);
    Some(EdgeLabelBackplate {
        bounds,
        radius: if pill { bounds.height() / 2.0 } else { 4.0 },
        fill,
        fill_opacity: 1.0,
        stroke: pill.then_some((border, PILL_BORDER_WIDTH)),
    })
}

impl EdgeLabelBackplate {
    pub fn paint_bounds(self) -> kurbo::Rect {
        let outset = self.stroke.map_or(0.0, |(_, width)| width / 2.0);
        self.bounds.inflate(outset, outset)
    }

    pub fn write(self, out: &mut impl Write) -> fmt::Result {
        self.write_with_class(out, "merman-edge-label-background")
    }

    fn write_with_class(self, out: &mut impl Write, class: &str) -> fmt::Result {
        let bounds = self.bounds;
        let radius = canonical_number(self.radius);
        write!(
            out,
            r#"<rect class="{}" x="{}" y="{}" width="{}" height="{}" rx="{radius}" ry="{radius}" "#,
            crate::xml::escape_attr_display(class),
            canonical_number(bounds.x0),
            canonical_number(bounds.y0),
            canonical_number(bounds.width()),
            canonical_number(bounds.height()),
        )?;
        write_color(out, "fill", self.fill, self.fill_opacity)?;
        if let Some((border, width)) = self.stroke {
            write!(out, r#" stroke-width="{width}" "#)?;
            write_color(out, "stroke", border, 1.0)?;
        } else if self.fill_opacity < 1.0 {
            out.write_str(r#" stroke="none""#)?;
        }
        out.write_str("/>")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::Rect;

    #[test]
    fn adaptive_text_keeps_preferred_inks_and_meets_aa_on_every_gray() {
        for channel in 0..=255 {
            let gray = Color::rgb(channel, channel, channel);
            let ink = adaptive_text_ink(gray, gray).unwrap();
            assert!(
                Color::parse(ink).unwrap().contrast(gray) >= 4.5,
                "{gray}: {ink}"
            );
        }
        let middle_gray = Color::rgb(119, 119, 119);
        assert_eq!(
            adaptive_text_ink(middle_gray, Color::TRANSPARENT),
            Some("#000000")
        );
        assert_eq!(adaptive_text_ink(Color::TRANSPARENT, middle_gray), None);
    }

    #[test]
    fn automatic_transparent_caption_uses_theme_tone_and_a_bounded_radius() {
        let dark = Color::rgb(23, 31, 51);
        let light = Color::rgb(241, 238, 226);
        let exposed = TransparentCanvasCaption::resolve(
            EdgeLabelBackground::Auto,
            Color::TRANSPARENT,
            Color::TRANSPARENT,
            dark,
        )
        .unwrap();
        let translucent = Color::rgba(241, 238, 226, 128);
        let on_translucent_canvas = TransparentCanvasCaption::resolve(
            EdgeLabelBackground::Auto,
            translucent,
            translucent,
            dark,
        )
        .unwrap();
        for (plate, width, rx, fill) in [
            (exposed, 6.0, "7", "#171F33"),
            (exposed.with_surface(light), 50.0, "10", "#F1EEE2"),
            (on_translucent_canvas, 50.0, "10", "#F1EEE2"),
        ] {
            let bounds = Rect::new(0.0, 0.0, width, 62.0);
            assert_eq!(
                plate.footprint(bounds),
                Rect::new(-4.0, -2.0, width + 4.0, 64.0)
            );
            let mut svg = String::new();
            plate.write(&mut svg, bounds).unwrap();
            let doc = roxmltree::Document::parse(&svg).unwrap();
            let rect = doc.root_element();
            assert_eq!(rect.attribute("rx"), Some(rx));
            assert_eq!(rect.attribute("ry"), Some(rx));
            assert_eq!(rect.attribute("fill"), Some(fill));
            assert_eq!(rect.attribute("fill-opacity"), Some("0.88"));
            assert_eq!(rect.attribute("stroke"), Some("none"));
        }
        for (mode, canvas) in [
            (EdgeLabelBackground::Auto, light),
            (EdgeLabelBackground::Canvas, Color::TRANSPARENT),
            (EdgeLabelBackground::Pill, Color::TRANSPARENT),
            (EdgeLabelBackground::Transparent, Color::TRANSPARENT),
        ] {
            assert!(TransparentCanvasCaption::resolve(mode, canvas, dark, dark).is_none());
        }
        let mut svg = String::new();
        for invalid in [
            Rect::ZERO,
            Rect::new(3.0, 0.0, 1.0, 2.0),
            Rect::new(0.0, 0.0, f64::INFINITY, 30.0),
            Rect::new(-f64::MAX, 0.0, f64::MAX, 30.0),
        ] {
            exposed.write(&mut svg, invalid).unwrap();
            assert!(svg.is_empty());
        }
    }

    #[test]
    fn literal_fill_supports_rebeccapurple_and_css_color_4_percent_alpha() {
        assert_eq!(
            literal_fill("rebeccapurple"),
            Some(Color::rgb(0x66, 0x33, 0x99))
        );
        assert_eq!(
            literal_fill("ReBeCcApUrPlE"),
            Some(Color::rgb(0x66, 0x33, 0x99))
        );
        assert_eq!(
            literal_fill("rgba(255, 0, 128, 50%)"),
            Some(Color::rgb(255, 0, 128).composite(Color::TRANSPARENT, 0.5))
        );
        assert_eq!(
            literal_fill("rgb(255, 0, 128, 100%)"),
            Some(Color::rgb(255, 0, 128))
        );
        assert_eq!(
            literal_fill("rgb(255 0 128 / 50%)"),
            Some(Color::rgb(255, 0, 128).composite(Color::TRANSPARENT, 0.5))
        );
        assert_eq!(
            literal_fill("rgba(100% 0% 50% / 25%)"),
            Some(Color::rgb(255, 0, 128).composite(Color::TRANSPARENT, 0.25))
        );
        assert_eq!(literal_fill("rgb(10 20 30 / 0%)"), Some(Color::TRANSPARENT));
        assert_eq!(literal_fill("rgb(10, 20, 30 / 50%)"), None);
        assert_eq!(literal_fill("rgb(10 20 30 / 50% / 10%)"), None);
        assert_eq!(literal_fill("rgb(10 20)"), None);
    }
}
