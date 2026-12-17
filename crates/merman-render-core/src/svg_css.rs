//! Shared selector escaping and base styles for Mermaid SVG.

use std::borrow::Cow;
use std::fmt::Write;

#[cfg(feature = "svg-output")]
use crate::{Error, Result, svg_output::SvgOutput};

#[cfg(feature = "svg-css-postprocess")]
mod css_override;
mod id;
#[cfg(any(feature = "svg-identity", feature = "svg-safety"))]
pub(crate) mod id_suffix;
#[cfg(all(feature = "svg-output", feature = "css-style"))]
mod palette;
#[cfg(any(
    feature = "svg-css-postprocess",
    feature = "svg-identity",
    feature = "svg-safety"
))]
pub(crate) mod postprocess;
#[cfg(all(feature = "svg-output", feature = "css-style"))]
mod prepared;
#[cfg(any(feature = "svg-identity", feature = "svg-validation"))]
mod resource_urls;
#[cfg(any(
    feature = "svg-css-postprocess",
    all(feature = "svg-identity", feature = "svg-validation")
))]
mod root_background;
#[cfg(feature = "svg-css-postprocess")]
mod scoped_css;

#[cfg(feature = "svg-css-postprocess")]
pub use css_override::strip_css_important;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CssOverridePolicy {
    #[default]
    Preserve,
    StripExistingImportant,
}

#[cfg(feature = "css-style")]
pub use id::available_local_svg_id;
pub use id::{
    CssSelectorDiagramId, FragmentDiagramId, SvgDiagramIdProjection, SvgId, sanitize_svg_id,
    scoped_drop_shadow, scoped_svg_id, scoped_svg_url,
};
#[cfg(feature = "svg-identity")]
pub use id_suffix::lower_id_suffix_selectors;
#[cfg(all(feature = "svg-output", feature = "css-style"))]
pub use palette::{default_c_scale, default_section_colors};
#[cfg(all(feature = "svg-output", feature = "css-style"))]
mod look_defs;
#[cfg(all(feature = "svg-output", feature = "css-style"))]
pub use look_defs::PreparedLookDefs;

#[cfg(all(feature = "svg-output", feature = "css-style"))]
pub use prepared::{PreparedCommonCss, PreparedCommonNeoCss};
#[cfg(any(feature = "svg-identity", feature = "svg-validation"))]
pub use resource_urls::{CssResourceScanError, CssResourceUrl, visit_css_resource_urls};
#[cfg(any(
    feature = "svg-css-postprocess",
    all(feature = "svg-identity", feature = "svg-validation")
))]
pub use root_background::set_root_background_color;
#[cfg(feature = "svg-css-postprocess")]
pub use scoped_css::apply_scoped_css;

#[cfg(feature = "svg-output")]
/// Emits alternating literal pieces and ordinary `Display` values, in format order.
/// Each literal stands for one nonempty `write!` piece. Values still go through `fmt::Write`.
#[doc(hidden)]
#[macro_export]
macro_rules! write_static_css {
    (@slot $out:ident, [$id:expr]) => {
        $crate::svg_output::SvgOutput::write_css_scope($out, $id)
    };
    (@slot $out:ident, $value:expr) => {
        ::std::fmt::Write::write_fmt($out, ::std::format_args!("{}", $value))
    };
    ($out:expr, $first:literal $(, $value:tt => $following:literal)+ $(,)?) => {{
        (|| -> ::std::fmt::Result {
            let out = &mut *$out;
            $crate::svg_output::SvgOutput::write_static_xml_text(out, const {
                $crate::svg_output::StaticXmlText::new($first)
            })?;
            $(
                $crate::write_static_css!(@slot out, $value)?;
                $crate::svg_output::SvgOutput::write_static_xml_text(out, const {
                    $crate::svg_output::StaticXmlText::new($following)
                })?;
            )+
            Ok(())
        })()
    }};
    ($out:expr, $first:literal $(, $value:expr => $following:literal)+ $(,)?) => {{
        (|| -> ::std::fmt::Result {
            let out = &mut *$out;
            $crate::svg_output::SvgOutput::write_static_xml_text(
                out,
                const { $crate::svg_output::StaticXmlText::new($first) },
            )?;
            $(
                ::std::fmt::Write::write_fmt(out, ::std::format_args!("{}", $value))?;
                $crate::svg_output::SvgOutput::write_static_xml_text(
                    out,
                    const { $crate::svg_output::StaticXmlText::new($following) },
                )?;
            )+
            Ok(())
        })()
    }};
}

/// Escapes one identifier for use in a CSS selector embedded in SVG XML text.
///
/// This follows the CSSOM identifier serialization rules while using hexadecimal escapes for XML
/// text metacharacters. The latter keeps the serialized stylesheet well-formed without changing
/// the identifier CSS resolves after parsing. This boundary is only for CSS identifiers; XML
/// attributes and CSS `url(#fragment)` values use their own escaping paths.
///
/// Borrows the identifier when serialization preserves its spelling.
pub fn escape_css_identifier(identifier: &str) -> Cow<'_, str> {
    let first = identifier.chars().next();
    let mut escaped: Option<String> = None;

    for (index, (byte_index, character)) in identifier.char_indices().enumerate() {
        let code_point = character as u32;
        let is_null = character == '\0';
        let is_control = code_point <= 0x1f || code_point == 0x7f;
        let is_leading_digit =
            character.is_ascii_digit() && (index == 0 || (index == 1 && first == Some('-')));
        let is_xml_text_metacharacter = matches!(character, '&' | '<' | '>');
        let is_hex_escape = is_control || is_leading_digit || is_xml_text_metacharacter;
        let is_single_hyphen = index == 0 && character == '-' && identifier == "-";
        let is_literal = character.is_ascii_alphanumeric()
            || character == '-'
            || character == '_'
            || !character.is_ascii();

        if !is_null && !is_hex_escape && !is_single_hyphen && is_literal {
            if let Some(escaped) = &mut escaped {
                escaped.push(character);
            }
            continue;
        }

        let escaped = escaped.get_or_insert_with(|| {
            let mut escaped = String::with_capacity(identifier.len());
            escaped.push_str(&identifier[..byte_index]);
            escaped
        });
        if is_null {
            escaped.push('\u{fffd}');
        } else if is_hex_escape {
            write!(escaped, "\\{code_point:x} ")
                .expect("writing a CSS identifier escape to String cannot fail");
        } else if is_single_hyphen {
            escaped.push_str("\\-");
        } else {
            escaped.push('\\');
            escaped.push(character);
        }
    }

    match escaped {
        Some(escaped) => Cow::Owned(escaped),
        None => Cow::Borrowed(identifier),
    }
}

/// The semantic text of an ID used in logical CSS, with optional operation admission.
pub trait SvgDiagramIdValue: Copy + std::fmt::Display {
    fn semantic_value(&self) -> &str;

    /// Reuses a checked spelling and its operation projection.
    fn validated_svg_id(&self) -> Option<SvgId<'_>> {
        None
    }
}

impl SvgDiagramIdValue for &str {
    fn semantic_value(&self) -> &str {
        self
    }
}

#[cfg(feature = "svg-output")]
#[derive(Clone, Copy)]
pub struct MermaidBaseCss<'a> {
    pub font_family: &'a str,
    pub font_size_css: &'a str,
    pub normal_edge_stroke_width_css: &'a str,
    pub text_color: &'a str,
    pub line_color: &'a str,
    pub error_bkg: &'a str,
    pub error_text: &'a str,
}

#[cfg(feature = "svg-output")]
/// Restores stylesheet source protected from Mermaid's `#entity;` preprocessing. CSS wants
/// its original `#` and declaration separator regardless of how the text decoder treats it.
pub fn decode_mermaid_css_hash_placeholders<'a>(
    css: &'a str,
    checkpoint: &mut impl FnMut() -> Result<()>,
) -> Result<Cow<'a, str>> {
    const CHECKPOINT_BATCH: usize = 64;
    for (iteration, character) in css.chars().enumerate() {
        if iteration.is_multiple_of(CHECKPOINT_BATCH) {
            checkpoint()?;
        }
        if matches!(character, 'ﬂ' | '¶') {
            let mut decoded = String::new();
            decoded.try_reserve_exact(css.len()).map_err(|error| {
                Error::svg_postprocess(
                    "css-source",
                    format!("failed to allocate decoded CSS: {error}"),
                )
            })?;
            let mut remaining = css;
            let mut iteration = 0usize;
            while let Some(character) = remaining.chars().next() {
                if iteration.is_multiple_of(CHECKPOINT_BATCH) {
                    checkpoint()?;
                }
                iteration += 1;
                if let Some(tail) = remaining
                    .strip_prefix("ﬂ°°")
                    .or_else(|| remaining.strip_prefix("ﬂ°"))
                {
                    decoded.push('#');
                    remaining = tail;
                } else if let Some(tail) = remaining.strip_prefix("¶ß") {
                    decoded.push(';');
                    remaining = tail;
                } else {
                    decoded.push(character);
                    remaining = &remaining[character.len_utf8()..];
                }
            }
            checkpoint()?;
            return Ok(Cow::Owned(decoded));
        }
    }
    checkpoint()?;
    Ok(Cow::Borrowed(css))
}

#[cfg(feature = "svg-output")]
/// Writes logical CSS. Use `XmlTextOutput` when embedding it in a `<style>` element.
pub fn write_mermaid_base_css_prefix<I>(
    out: &mut impl SvgOutput,
    id: I,
    css: MermaidBaseCss<'_>,
) -> Result<()>
where
    I: Copy + std::fmt::Display,
{
    emit_mermaid_base_css_prefix(out, &id, css)
}

#[cfg(feature = "svg-output")]
#[inline(never)]
fn emit_mermaid_base_css_prefix(
    out: &mut dyn SvgOutput,
    id: &dyn std::fmt::Display,
    css: MermaidBaseCss<'_>,
) -> Result<()> {
    let _ = write!(
        out,
        r#"#{}{{font-family:{};font-size:{};fill:{};}}"#,
        id, css.font_family, css.font_size_css, css.text_color
    );
    out.checkpoint()?;
    out.push_str(
        r#"@keyframes edge-animation-frame{from{stroke-dashoffset:0;}}@keyframes dash{to{stroke-dashoffset:0;}}"#,
    );
    out.checkpoint()?;
    let _ = crate::write_static_css!(
        out,
        "#",
        id => " .edge-animation-slow{stroke-dasharray:9,5!important;stroke-dashoffset:900;animation:dash 50s linear infinite;stroke-linecap:round;}#",
        id => " .edge-animation-fast{stroke-dasharray:9,5!important;stroke-dashoffset:900;animation:dash 20s linear infinite;stroke-linecap:round;}",
    );
    out.checkpoint()?;
    let _ = write!(
        out,
        r#"#{} .error-icon{{fill:{};}}#{} .error-text{{fill:{};stroke:{};}}"#,
        id, css.error_bkg, id, css.error_text, css.error_text
    );
    out.checkpoint()?;
    let _ = crate::write_static_css!(
        out,
        "#",
        id => " .edge-thickness-normal{stroke-width:",
        css.normal_edge_stroke_width_css => ";}#",
        id => " .edge-thickness-thick{stroke-width:3.5px;}#",
        id => " .edge-pattern-solid{stroke-dasharray:0;}#",
        id => " .edge-thickness-invisible{stroke-width:0;fill:none;}#",
        id => " .edge-pattern-dashed{stroke-dasharray:3;}#",
        id => " .edge-pattern-dotted{stroke-dasharray:2;}",
    );
    out.checkpoint()?;
    let _ = write!(
        out,
        r#"#{} .marker{{fill:{};stroke:{};}}#{} .marker.cross{{stroke:{};}}"#,
        id, css.line_color, css.line_color, id, css.line_color
    );
    out.checkpoint()?;
    let _ = write!(
        out,
        r#"#{} svg{{font-family:{};font-size:{};}}#{} p{{margin:0;}}"#,
        id, css.font_family, css.font_size_css, id
    );
    out.checkpoint()
}

#[cfg(feature = "svg-output")]
/// Writes a logical CSS rule using a selector ID already formatted for CSS.
pub fn write_mermaid_base_css_root_rule<I>(
    out: &mut impl SvgOutput,
    id: I,
    font_family: &str,
) -> Result<()>
where
    I: Copy + std::fmt::Display,
{
    emit_mermaid_base_css_root_rule(out, &id, font_family)
}

#[cfg(feature = "svg-output")]
#[inline(never)]
fn emit_mermaid_base_css_root_rule(
    out: &mut dyn SvgOutput,
    id: &dyn std::fmt::Display,
    font_family: &str,
) -> Result<()> {
    if font_family.is_empty() {
        return Ok(());
    }
    let _ = write!(
        out,
        r#"#{} :root{{--mermaid-font-family:{};}}"#,
        id, font_family
    );
    out.checkpoint()
}

#[cfg(test)]
mod tests {
    use super::escape_css_identifier;
    use std::borrow::Cow;

    #[test]
    fn css_identifier_escape_handles_selector_and_xml_boundaries() {
        for (identifier, expected) in [
            ("seq:prod", r"seq\:prod"),
            ("1diagram", r"\31 diagram"),
            ("-1diagram", r"-\31 diagram"),
            ("-", r"\-"),
            ("a<b&c>d", r"a\3c b\26 c\3e d"),
            ("diagram\0id", "diagram\u{fffd}id"),
            ("主题:prod", r"主题\:prod"),
            (
                "a\0\u{1}\u{1f}\u{7f}<&>",
                "a\u{fffd}\\1 \\1f \\7f \\3c \\26 \\3e ",
            ),
            ("a b\\c", r"a\ b\\c"),
        ] {
            let escaped = escape_css_identifier(identifier);
            assert_eq!(escaped, expected, "identifier: {identifier:?}");
            assert!(
                matches!(escaped, Cow::Owned(_)),
                "identifier: {identifier:?}"
            );
        }
    }

    #[test]
    fn css_identifier_escape_preserves_the_existing_safe_id_spelling() {
        for identifier in [
            "diagram-1_name",
            "",
            "_1--主题",
            "--1",
            "é1",
            "\u{85}",
            "主题",
            "e\u{301}_💡\u{200f}",
        ] {
            let escaped = escape_css_identifier(identifier);
            assert_eq!(escaped, identifier);
            assert!(
                matches!(escaped, Cow::Borrowed(_)),
                "identifier: {identifier:?}"
            );
        }
    }
}
