use std::fmt::{self, Write};

use merman_theme_contract::v2::{Color, EdgeLabelBackground};

use super::canvas::write_color;
use crate::number_format::canonical_number;

/// Resolves a literal SVG paint to the color visible behind a label.
pub fn literal_fill(paint: &str) -> Option<Color> {
    let paint = paint.trim();
    if paint.eq_ignore_ascii_case("none") {
        return Some(Color::TRANSPARENT);
    }
    let [r, g, b, a] = merman_model::css_color::parse(paint)?.rgba.to_rgba8();
    Some(if a == 0 {
        Color::TRANSPARENT
    } else {
        Color::rgba(r, g, b, a)
    })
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
    if backdrop.channels()[3] != u8::MAX || default_ink.contrast(backdrop) >= 4.5 {
        return None;
    }
    const LIGHT_INK: Color = Color::rgb(255, 255, 255);
    const DARK_INK: Color = Color::rgb(15, 23, 42);
    Some(
        if LIGHT_INK.contrast(backdrop) >= DARK_INK.contrast(backdrop) {
            "#FFFFFF"
        } else {
            "#0F172A"
        },
    )
}

const PILL_BORDER_WIDTH: f64 = 0.75;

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
        stroke: pill.then_some((border, PILL_BORDER_WIDTH)),
    })
}

impl EdgeLabelBackplate {
    pub fn write(self, out: &mut impl Write) -> fmt::Result {
        let bounds = self.bounds;
        let radius = canonical_number(self.radius);
        write!(
            out,
            r#"<rect class="merman-edge-label-background" x="{}" y="{}" width="{}" height="{}" rx="{radius}" ry="{radius}" "#,
            canonical_number(bounds.x0),
            canonical_number(bounds.y0),
            canonical_number(bounds.width()),
            canonical_number(bounds.height()),
        )?;
        write_color(out, "fill", self.fill, 1.0)?;
        if let Some((border, width)) = self.stroke {
            write!(out, r#" stroke-width="{width}" "#)?;
            write_color(out, "stroke", border, 1.0)?;
        }
        out.write_str("/>")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
