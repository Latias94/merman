//! Static font configuration for resolved, plain-text rendering.

pub use crate::text::{HtmlTextSpacing, font_family_css};

pub fn resolve_mermaid_absolute_font_size_px(raw: &str) -> Option<f64> {
    parse_absolute_length(raw, true)
}

pub fn resolve_explicit_css_absolute_font_size_px(raw: &str) -> Option<f64> {
    parse_absolute_length(raw, false)
}

pub fn css_font_size_is_zero(raw: &str) -> bool {
    parse_absolute_length(raw, true) == Some(0.0)
}

fn parse_absolute_length(raw: &str, unitless: bool) -> Option<f64> {
    let raw = raw.trim().to_ascii_lowercase();
    let value = [
        ("px", 1.0),
        ("cm", 96.0 / 2.54),
        ("mm", 96.0 / 25.4),
        ("q", 96.0 / 101.6),
        ("in", 96.0),
        ("pt", 96.0 / 72.0),
        ("pc", 16.0),
    ]
    .into_iter()
    .find_map(|(unit, scale)| raw.strip_suffix(unit).map(|number| (number, scale)))
    .or_else(|| unitless.then_some((raw.as_str(), 1.0)))?;
    let pixels = value.0.parse::<f64>().ok()? * value.1;
    (pixels.is_finite() && pixels >= 0.0).then_some(pixels)
}
