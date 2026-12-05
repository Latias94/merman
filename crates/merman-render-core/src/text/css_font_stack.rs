//! Source-owned CSS font decisions.

use super::{
    GenericFontFamily,
    fonts::{MAX_FONT_STACK_ENTRIES, validate_font_stack_families},
};
#[cfg(feature = "css-style")]
use cssparser::Parser;
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedCssFontStack {
    families: Vec<String>,
    generic_families: BTreeMap<usize, GenericFontFamily>,
}

impl ParsedCssFontStack {
    fn generic_family(&self, index: usize) -> Option<GenericFontFamily> {
        self.generic_families.get(&index).copied()
    }

    #[cfg(feature = "lean-paint-scene")]
    #[doc(hidden)]
    pub fn resolved_families(
        &self,
    ) -> impl ExactSizeIterator<Item = (&str, Option<GenericFontFamily>)> + '_ {
        self.families
            .iter()
            .enumerate()
            .map(|(index, name)| (name.as_str(), self.generic_family(index)))
    }

    pub fn as_css(&self) -> String {
        let mut out = String::new();
        for (index, family) in self.families.iter().enumerate() {
            if index > 0 {
                out.push_str(", ");
            }
            if self.generic_family(index).is_some() {
                out.push_str(family);
            } else {
                super::serialize_font_family_name(family, &mut out)
                    .expect("serializing a CSS string into String cannot fail");
            }
        }
        out
    }
}

#[cfg(feature = "css-style")]
pub fn parse_css_font_stack(value: &str) -> Option<ParsedCssFontStack> {
    let mut parser = Parser::new(value);
    let mut families = Vec::new();
    let mut generic_families = BTreeMap::new();

    while !parser.is_exhausted() {
        let family_index = families.len();
        let family = if let Ok(value) = parser.try_parse(|input| input.expect_string_cloned()) {
            value.to_string()
        } else {
            let first = parser.expect_ident_cloned().ok()?;
            let mut components = vec![first.to_string()];
            while let Ok(component) = parser.try_parse(|input| input.expect_ident_cloned()) {
                components.push(component.to_string());
            }
            if components.iter().any(|component| {
                matches!(
                    component.to_ascii_lowercase().as_str(),
                    "inherit" | "initial" | "revert" | "revert-layer" | "unset"
                )
            }) {
                return None;
            }
            if components.len() == 1
                && let Some(generic) = GenericFontFamily::from_css_keyword(&components[0])
            {
                generic_families.insert(family_index, generic);
            }
            components.join(" ")
        };
        families.push(family);
        if parser.is_exhausted() {
            break;
        }
        parser.expect_comma().ok()?;
        if parser.is_exhausted() {
            return None;
        }
    }

    Some(ParsedCssFontStack {
        families: validate_font_stack_families(families).ok()?,
        generic_families,
    })
}

/// Resolves the static subset used by plain labels without CSS tokenization.
/// Quoted names and unquoted identifier sequences are supported. Browser-dependent tokens and
/// CSS comments are rejected instead of being interpreted as part of a logical family name.
#[doc(hidden)]
pub fn parse_plain_font_stack(mut value: &str) -> Option<ParsedCssFontStack> {
    let mut families = Vec::new();
    let mut generic_families = BTreeMap::new();
    loop {
        value = value.trim_start();
        let index = families.len();
        let name = if let Some(quote @ ('\'' | '"')) = value.chars().next() {
            let mut name = String::new();
            let mut chars = value[1..].chars();
            loop {
                match chars.next()? {
                    character if character == quote => break,
                    '\\' => match chars.next()? {
                        character @ ('\\' | '\'' | '"') => name.push(character),
                        _ => return None,
                    },
                    character if character.is_control() => return None,
                    character => name.push(character),
                }
            }
            value = chars.as_str();
            name
        } else {
            let (name, tail) = value
                .split_once(',')
                .map_or((value, ""), |(name, _)| (name, &value[name.len()..]));
            value = tail;
            let components: Vec<_> = name.split_ascii_whitespace().collect();
            if components.is_empty()
                || components
                    .iter()
                    .any(|part| !plain_identifier(part) || super::is_css_wide_keyword(part))
            {
                return None;
            }
            if components.len() == 1
                && let Some(generic) = GenericFontFamily::from_css_keyword(components[0])
            {
                generic_families.insert(index, generic);
            }
            components.join(" ")
        };
        families.push(name);
        if families.len() > MAX_FONT_STACK_ENTRIES {
            return None;
        }
        value = value.trim_start();
        if value.is_empty() {
            break;
        }
        value = value.strip_prefix(',')?;
    }
    Some(ParsedCssFontStack {
        families: validate_font_stack_families(families).ok()?,
        generic_families,
    })
}

#[cfg(not(feature = "css-style"))]
pub use parse_plain_font_stack as parse_css_font_stack;

fn plain_identifier(value: &str) -> bool {
    let mut chars = value.chars();
    let first = chars.next().unwrap_or_default();
    let starts_name =
        |character: char| character.is_alphabetic() || character == '_' || !character.is_ascii();
    if first == '-' {
        if !chars
            .next()
            .is_some_and(|character| character == '-' || starts_name(character))
        {
            return false;
        }
    } else if !starts_name(first) {
        return false;
    }
    chars.all(|character| starts_name(character) || character.is_ascii_digit() || character == '-')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_fonts_distinguish_quoted_names_and_generic_fallbacks() {
        let stack = parse_plain_font_stack(r#""monospace", Open Sans, monospace"#).unwrap();
        assert_eq!(stack.as_css(), r#""monospace", "Open Sans", monospace"#);
        assert_eq!(stack.generic_family(0), None);
        assert_eq!(stack.generic_family(2), Some(GenericFontFamily::Monospace));
    }

    #[test]
    fn plain_fonts_reject_dynamic_and_incomplete_values() {
        for value in [
            "var(--font)",
            "serif /* comment */",
            "sans-serif !important",
            "inherit",
            "serif,",
            "serif,,monospace",
            "'Unclosed",
        ] {
            assert!(parse_plain_font_stack(value).is_none(), "{value}");
        }
    }
}

/// User-agent font defaults for the inline HTML elements modeled by label measurement.
/// Author declarations override these values; relative values use the element's parent.
pub fn xhtml_font_default(element: &str, property: &str) -> Option<&'static str> {
    match (element, property) {
        ("strong" | "b", "font-weight") => Some("bolder"),
        ("cite" | "dfn" | "em" | "i" | "var", "font-style") => Some("italic"),
        ("code" | "kbd" | "samp" | "tt", "font-family") => Some("monospace"),
        ("big", "font-size") => Some("1.2em"),
        ("small", "font-size") => Some("0.8333333333333334em"),
        ("sub" | "sup", "font-size") => Some("0.8em"),
        _ => None,
    }
}
