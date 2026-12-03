use merman_render_core::{Error, Result};

pub(crate) fn svg_number(value: f64) -> bool {
    value.abs() <= f64::from(f32::MAX)
}

pub(crate) fn nonnegative_svg_number(value: f64) -> bool {
    value >= 0.0 && svg_number(value)
}

#[cfg(any(feature = "diagram-pie", feature = "diagram-wardley"))]
pub(crate) fn svg_bounds(bounds: &merman_render_core::Bounds) -> bool {
    [bounds.min_x, bounds.min_y, bounds.max_x, bounds.max_y]
        .into_iter()
        .all(svg_number)
        && nonnegative_svg_number(bounds.max_x - bounds.min_x)
        && nonnegative_svg_number(bounds.max_y - bounds.min_y)
}

pub(crate) fn require_geometry(valid: bool, field: &str) -> Result<()> {
    if valid {
        Ok(())
    } else {
        Err(Error::InvalidModel {
            message: format!("Invalid SVG geometry for {field}"),
        })
    }
}

#[cfg(any(
    feature = "diagram-pie",
    feature = "diagram-quadrant-chart",
    feature = "diagram-wardley"
))]
pub(crate) fn invalid_literal_length(css: &str) -> bool {
    literal_length_value(css).is_some_and(|value| !nonnegative_svg_number(value))
}

#[cfg(feature = "diagram-wardley")]
pub(crate) fn invalid_signed_literal_length(css: &str) -> bool {
    literal_length_value(css).is_some_and(|value| !svg_number(value))
}

#[cfg(any(
    feature = "diagram-pie",
    feature = "diagram-quadrant-chart",
    feature = "diagram-wardley"
))]
fn literal_length_value(css: &str) -> Option<f64> {
    let css = css.trim();
    if let Ok(value) = css.parse::<f64>() {
        return Some(value);
    }
    let coefficient =
        css.trim_end_matches(|character: char| character.is_ascii_alphabetic() || character == '%');
    let value = coefficient.parse::<f64>().ok()?;
    let unit = &css[coefficient.len()..];
    let scale = if unit.eq_ignore_ascii_case("in") {
        96.0
    } else if unit.eq_ignore_ascii_case("cm") {
        96.0 / 2.54
    } else if unit.eq_ignore_ascii_case("mm") {
        96.0 / 25.4
    } else if unit.eq_ignore_ascii_case("pt") {
        96.0 / 72.0
    } else if unit.eq_ignore_ascii_case("pc") {
        16.0
    } else if unit.eq_ignore_ascii_case("q") {
        96.0 / 101.6
    } else {
        1.0
    };
    Some(value * scale)
}
