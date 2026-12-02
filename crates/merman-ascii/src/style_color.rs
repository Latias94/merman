use crate::color::{AsciiColorRole, AsciiColorTheme, AsciiRgb};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CssColor {
    Rgb(AsciiRgb),
    Transparent,
}

fn default_backdrop() -> AsciiRgb {
    AsciiColorTheme::default().color_for(AsciiColorRole::Surface)
}

fn composite_over(foreground: AsciiRgb, alpha: f64, backdrop: AsciiRgb) -> AsciiRgb {
    let alpha = alpha.clamp(0.0, 1.0);
    let inv = 1.0 - alpha;
    let blend = |fg: u8, bg: u8| -> u8 {
        (fg as f64 * alpha + bg as f64 * inv)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    AsciiRgb::new(
        blend(foreground.r, backdrop.r),
        blend(foreground.g, backdrop.g),
        blend(foreground.b, backdrop.b),
    )
}

pub(crate) fn parse_css_color(value: &str) -> Option<AsciiRgb> {
    parse_css_color_with_backdrop(value, default_backdrop())
}

pub(crate) fn parse_css_color_with_backdrop(value: &str, backdrop: AsciiRgb) -> Option<AsciiRgb> {
    match parse_css_color_value_with_backdrop(value, backdrop)? {
        CssColor::Rgb(color) => Some(color),
        CssColor::Transparent => None,
    }
}

pub(crate) fn parse_css_color_value(value: &str) -> Option<CssColor> {
    parse_css_color_value_with_backdrop(value, default_backdrop())
}

pub(crate) fn parse_css_color_value_with_backdrop(
    value: &str,
    backdrop: AsciiRgb,
) -> Option<CssColor> {
    let value = value.trim().trim_end_matches(';').trim();
    if value.eq_ignore_ascii_case("transparent") || value.eq_ignore_ascii_case("none") {
        return Some(CssColor::Transparent);
    }
    let rgba = merman_model::css_color::parse(value)?.rgba;
    if !rgba.alpha.is_finite() {
        return None;
    }
    if rgba.alpha <= 0.0 {
        return Some(CssColor::Transparent);
    }
    let [r, g, b, _] = rgba.to_rgba8();
    let rgb = AsciiRgb::new(r, g, b);
    if rgba.alpha >= 1.0 {
        Some(CssColor::Rgb(rgb))
    } else {
        Some(CssColor::Rgb(composite_over(rgb, rgba.alpha, backdrop)))
    }
}

pub(crate) fn parse_border_color(value: &str) -> Option<AsciiRgb> {
    parse_border_color_with_backdrop(value, default_backdrop())
}

pub(crate) fn parse_border_color_with_backdrop(
    value: &str,
    backdrop: AsciiRgb,
) -> Option<AsciiRgb> {
    if let Some(color) = parse_css_color_with_backdrop(value, backdrop) {
        return Some(color);
    }
    // Split top-level whitespace outside parentheses so functional colors like
    // `2px solid rgb(10, 20, 30)` remain intact.
    let mut tokens = Vec::new();
    let mut depth = 0usize;
    let mut token_start = None;
    for (byte_index, ch) in value.char_indices() {
        if ch == '(' {
            depth = depth.saturating_add(1);
            token_start.get_or_insert(byte_index);
        } else if ch == ')' {
            depth = depth.saturating_sub(1);
            token_start.get_or_insert(byte_index);
        } else if depth == 0 && ch.is_whitespace() {
            if let Some(start) = token_start.take() {
                tokens.push(&value[start..byte_index]);
            }
        } else {
            token_start.get_or_insert(byte_index);
        }
    }
    if let Some(start) = token_start {
        tokens.push(&value[start..]);
    }
    tokens
        .into_iter()
        .rev()
        .find_map(|token| parse_css_color_with_backdrop(token, backdrop))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hex_named_and_opaque_rgb_colors() {
        assert_eq!(
            parse_css_color("#abc"),
            Some(AsciiRgb::from_hex24(0xaabbcc))
        );
        assert_eq!(
            parse_css_color("#112233"),
            Some(AsciiRgb::from_hex24(0x112233))
        );
        assert_eq!(
            parse_css_color("green"),
            Some(AsciiRgb::from_hex24(0x008000))
        );
        assert_eq!(
            parse_css_color("rgb(1, 2, 3)"),
            Some(AsciiRgb::new(1, 2, 3))
        );
        assert_eq!(
            parse_css_color("rgba(1, 2, 3, 1)"),
            Some(AsciiRgb::new(1, 2, 3))
        );
        assert_eq!(
            parse_css_color("hsl(120, 100%, 25%)"),
            Some(AsciiRgb::from_hex24(0x008000))
        );
        assert_eq!(
            parse_css_color("hsla(240, 100%, 50%, 1)"),
            Some(AsciiRgb::from_hex24(0x0000ff))
        );
        assert_eq!(
            parse_css_color("hsl(-300, 50%, 50%)"),
            Some(AsciiRgb::from_hex24(0xbfbf40))
        );
        for cyan in [
            "cyan",
            "aqua",
            "hsl(0.5TURN, 100%, 50%)",
            "hsl(200gRaD 100% 50%)",
        ] {
            assert_eq!(parse_css_color(cyan), Some(AsciiRgb::from_hex24(0x00ffff)));
        }
        assert_eq!(
            parse_css_color("RGB(1, 2, 3)"),
            Some(AsciiRgb::new(1, 2, 3))
        );
    }

    #[test]
    fn composites_translucent_colors_over_backdrop_and_preserves_transparent() {
        assert_eq!(
            parse_css_color_value("transparent"),
            Some(CssColor::Transparent)
        );
        assert_eq!(
            parse_css_color_value("rgba(1, 2, 3, 0)"),
            Some(CssColor::Transparent)
        );
        assert_eq!(
            parse_css_color_value("hsla(120, 100%, 25%, 0)"),
            Some(CssColor::Transparent)
        );
        assert_eq!(
            parse_css_color_with_backdrop("rgba(255, 0, 0, 0.5)", AsciiRgb::new(255, 255, 255)),
            Some(AsciiRgb::new(255, 128, 128))
        );
        assert_eq!(
            parse_css_color_with_backdrop("rgba(255, 0, 0, 0.5)", AsciiRgb::new(0, 0, 0)),
            Some(AsciiRgb::new(128, 0, 0))
        );
        assert_eq!(
            parse_css_color_with_backdrop(
                "hsla(120, 100%, 25%, 0.5)",
                AsciiRgb::new(255, 255, 255),
            ),
            Some(AsciiRgb::new(128, 192, 128))
        );
        assert_eq!(
            parse_border_color("2px solid rgb(10, 20, 30)"),
            Some(AsciiRgb::new(10, 20, 30))
        );
    }
}
