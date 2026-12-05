//! Shared SVG paint emission for resolved diagram themes.

use merman_model::css_color::{self, ColorSourceFormat};
use merman_theme_contract::v2::Color;

use crate::number_format::canonical_number;

#[cfg(feature = "theme-svg")]
pub mod canvas;
#[cfg(feature = "theme-label-background")]
pub mod contrast;
#[cfg(feature = "theme-label-background")]
pub mod edge_label_background;
#[cfg(feature = "theme-elevation-geometry")]
pub mod elevation;
pub mod marker;
#[cfg(feature = "theme-svg")]
pub mod pattern;
pub mod viewport;

#[cfg(feature = "theme-svg")]
pub use canvas::{write_canvas, write_color};
#[cfg(feature = "theme-svg")]
pub use pattern::data_pattern;

/// Mermaid Neo emits a zero-blur shadow translated by this distance on each axis.
pub const NEO_SHADOW_OFFSET_PX: f64 = 4.0;

/// Parses a literal CSS color into a Theme v2 [`Color`] without heap allocation.
pub fn parse_css_to_color(input: &str) -> Option<Color> {
    let [r, g, b, a] = css_color::parse_rgba8(input)?;
    Some(if a == 0 {
        Color::TRANSPARENT
    } else {
        Color::rgba(r, g, b, a)
    })
}

/// Chooses a readable WCAG 2.1 foreground color over `backdrop`.
///
/// Returns `preferred` when its composited contrast meets `min_ratio`. Otherwise inspects
/// `candidates` in order and returns the first meeting `min_ratio`, falling back to the
/// highest-contrast candidate (or white/black when `candidates` is empty).
pub fn best_ink(
    backdrop: Color,
    preferred: Option<Color>,
    candidates: &[Color],
    min_ratio: f64,
) -> Color {
    let score = |ink: Color| ink.composite(backdrop, 1.0).contrast(backdrop);
    if let Some(pref) = preferred
        && score(pref) >= min_ratio
    {
        return pref;
    }
    let mut best: Option<(Color, f64)> = None;
    for &candidate in candidates {
        let ratio = score(candidate);
        if ratio >= min_ratio {
            return candidate;
        }
        if best.is_none_or(|(_, best_ratio)| ratio > best_ratio) {
            best = Some((candidate, ratio));
        }
    }
    if let Some((color, _)) = best {
        return color;
    }
    let white = Color::rgb(255, 255, 255);
    let black = Color::rgb(0, 0, 0);
    if score(white) >= score(black) {
        white
    } else {
        black
    }
}

/// Chooses the first CSS color candidate meeting WCAG 2.1 `min_ratio` over `backdrop`,
/// falling back to `"#ffffff"` / `"#000000"` and selecting the highest-contrast option if none
/// reaches `min_ratio`.
pub fn best_ink_str<'a>(
    backdrop: &str,
    candidates: impl IntoIterator<Item = &'a str>,
    min_ratio: f64,
) -> &'a str {
    let Some(backdrop) = parse_css_to_color(backdrop) else {
        return "#ffffff";
    };
    let mut best = "#ffffff";
    let mut best_ratio = -1.0;
    for candidate in candidates.into_iter().chain(["#ffffff", "#000000"]) {
        if candidate.is_empty() {
            continue;
        }
        let Some(ink) = parse_css_to_color(candidate) else {
            continue;
        };
        let ratio = ink.composite(backdrop, 1.0).contrast(backdrop);
        if ratio >= min_ratio {
            return candidate;
        }
        if ratio > best_ratio {
            best = candidate;
            best_ratio = ratio;
        }
    }
    best
}

pub fn cssom_color_value(value: &str) -> String {
    let value = value.trim();
    let Some(color) = css_color::parse(value) else {
        // Preserve CSS variables and browser-supported syntaxes outside Khroma's parser surface.
        return value.to_string();
    };

    if color.source_format == ColorSourceFormat::Keyword {
        return value.to_ascii_lowercase();
    }

    let red = color.rgba.red.round() as i64;
    let green = color.rgba.green.round() as i64;
    let blue = color.rgba.blue.round() as i64;
    let alpha = color.rgba.alpha;
    if alpha < 1.0 {
        let alpha = (alpha * 1000.0).round() / 1000.0;
        format!("rgba({red}, {green}, {blue}, {})", canonical_number(alpha))
    } else {
        format!("rgb({red}, {green}, {blue})")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_css_to_color_handles_literal_css_formats_without_khroma_wrapper() {
        assert_eq!(
            parse_css_to_color(" #1238 "),
            Some(Color::rgba(0x11, 0x22, 0x33, 0x88))
        );
        assert_eq!(
            parse_css_to_color("rgb(15, 23, 42)"),
            Some(Color::rgb(15, 23, 42))
        );
        assert_eq!(
            parse_css_to_color("hsl(120, 100%, 50%)"),
            Some(Color::rgb(0, 255, 0))
        );
        assert_eq!(parse_css_to_color("transparent"), Some(Color::TRANSPARENT));
        assert_eq!(
            parse_css_to_color("rgba(10, 20, 30, 0)"),
            Some(Color::TRANSPARENT)
        );
        assert_eq!(parse_css_to_color("var(--unknown)"), None);
    }

    #[test]
    fn best_ink_uses_wcag_2_1_contrast_threshold_and_respects_preference() {
        let dark = Color::rgb(15, 23, 42);
        let light = Color::rgb(248, 250, 252);
        let white = Color::rgb(255, 255, 255);
        let black = Color::rgb(0, 0, 0);
        assert_eq!(best_ink(dark, Some(light), &[black, white], 4.5), light);
        assert_eq!(best_ink(dark, Some(dark), &[light, white], 4.5), light);
        assert_eq!(best_ink(light, None, &[], 4.5), black);
        assert_eq!(best_ink(dark, None, &[], 4.5), white);
        assert_eq!(
            best_ink_str("#ffffff", ["#ffffff", "#333333"], 4.5),
            "#333333"
        );
        assert_eq!(
            best_ink_str("#333333", ["#ffffff", "#333333"], 4.5),
            "#ffffff"
        );
    }
}
