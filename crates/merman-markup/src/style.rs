//! Shared structural CSS predicates used by source and output owners.
//!
//! These checks remain independent of `cssparser`. SVG compatibility values additionally use
//! the stricter token-aware policy owned by `merman-render-core::mermaid_style`.

/// Parses one Mermaid CSS declaration after applying the structural policy used by source-style
/// evidence.
pub fn parse_safe_style_decl(s: &str) -> Option<(&str, &str)> {
    let s = trim_style_whitespace(trim_style_whitespace(s).trim_end_matches(';'));
    if s.is_empty() {
        return None;
    }
    let (key, value) = s.split_once(':')?;
    let key = trim_style_whitespace(key);
    let value = trim_style_whitespace(value);
    if !is_safe_css_property_name(key) || !is_safe_css_declaration_value(value) {
        return None;
    }
    Some((key, value))
}

/// Returns whether a font-family value is structurally safe for Mermaid's source-style lane.
pub fn is_safe_css_font_family_value(value: &str) -> bool {
    is_safe_css_declaration_value(value) && !value.contains(':')
}

/// Returns whether a declaration belongs to the paint-only subset used by source-style evidence.
pub fn is_safe_paint_declaration(s: &str) -> bool {
    let Some((property, value)) = parse_safe_style_decl(s) else {
        return false;
    };
    match property.trim().to_ascii_lowercase().as_str() {
        "color" | "fill" | "fill-opacity" | "opacity" | "stroke" | "stroke-dasharray"
        | "stroke-linecap" | "stroke-linejoin" | "stroke-opacity" | "stroke-width" => true,
        "mix-blend-mode" => {
            value.eq_ignore_ascii_case("normal") || value.eq_ignore_ascii_case("multiply")
        }
        _ => false,
    }
}

/// Returns whether a declaration belongs to the layout-affecting typography subset.
pub fn is_safe_typography_declaration(s: &str) -> bool {
    let Some((property, _)) = parse_safe_style_decl(s) else {
        return false;
    };
    matches!(
        property.trim().to_ascii_lowercase().as_str(),
        "font-family"
            | "font-size"
            | "font-style"
            | "font-weight"
            | "letter-spacing"
            | "text-transform"
    )
}

fn is_safe_css_property_name(key: &str) -> bool {
    !key.is_empty()
        && !key.eq_ignore_ascii_case("-moz-binding")
        && key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

/// Returns whether a value satisfies Mermaid's source-style structural policy.
///
/// This checks the value without parsing a property name or normalizing trailing delimiters.
pub fn is_safe_css_declaration_value(value: &str) -> bool {
    let value = trim_style_whitespace(value);
    if value.is_empty() {
        return false;
    }

    let lower = value.to_ascii_lowercase();
    if [
        "url(",
        "src(",
        "image(",
        "image-set(",
        "-webkit-image-set(",
        "cross-fade(",
        "-webkit-cross-fade(",
        "expression(",
    ]
    .iter()
    .any(|function| lower.contains(function))
        || value.contains("/*")
        || value.contains("*/")
    {
        return false;
    }

    value.chars().all(|ch| {
        !ch.is_control()
            && !matches!(
                ch,
                '<' | '>' | '{' | '}' | ';' | '@' | '\\' | '\u{fffe}' | '\u{ffff}'
            )
    })
}

fn trim_style_whitespace(value: &str) -> &str {
    // Keep non-XML whitespace visible to the structural character check.
    value.trim_matches(|ch: char| ch.is_whitespace() && !matches!(ch, '\x0b' | '\x0c'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paint_declarations_share_renderer_safety_and_exclude_typography() {
        assert!(is_safe_paint_declaration("fill: #123456"));
        assert!(!is_safe_paint_declaration("fill: url(javascript:alert(1))"));
        assert!(!is_safe_paint_declaration("font-size: 24px"));
        assert!(is_safe_typography_declaration("font-size: 24px"));
        assert!(!is_safe_typography_declaration("fill: #123456"));
        assert!(is_safe_paint_declaration("mix-blend-mode: normal"));
        assert!(is_safe_paint_declaration("mix-blend-mode: MULTIPLY"));
        assert!(!is_safe_paint_declaration("mix-blend-mode: screen"));
        assert!(!is_safe_paint_declaration("mix-blend-mode: difference"));
        assert!(!is_safe_paint_declaration("mix-blend-mode: "));
    }

    #[test]
    fn style_values_reject_non_xml_characters_including_at_trim_boundaries() {
        for value in ["\u{b}blue", "blue\u{c}", "bl\u{fffe}ue", "blue\u{ffff}"] {
            assert!(!is_safe_css_declaration_value(value), "{value:?}");
            assert!(
                parse_safe_style_decl(&format!("fill: {value}")).is_none(),
                "{value:?}"
            );
        }
        assert_eq!(
            parse_safe_style_decl("fill: \tblue\r\n;"),
            Some(("fill", "blue"))
        );
    }
}
