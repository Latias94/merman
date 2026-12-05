//! Small entity decoding helpers used by a few render paths.
//!
//! This intentionally matches the current "minimal" decoding behavior and does not aim to be a
//! fully compliant HTML entity decoder.

use std::borrow::Cow;
use std::ops::Range;

#[cfg(test)]
thread_local! {
    static SVG_ENTITY_SCAN_BYTES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Decodes Mermaid's preprocessor placeholders before text is emitted or measured.
pub fn decode_mermaid_entities_for_render_text(text: &str) -> Cow<'_, str> {
    if !text.contains('\u{fb02}') && !text.contains('\u{00b6}') && !text.contains('#') {
        return Cow::Borrowed(text);
    }
    merman_model::text::decode_mermaid_entities_to_unicode(text)
}

/// Mirrors Mermaid `createText.ts::decodeHTMLEntities` for SVG text nodes.
///
/// SVG labels are assigned through `textContent`, so Mermaid decodes only the entities introduced
/// by its sanitizer. Other spellings such as `&nbsp;`, `&#160;`, and unknown entities remain
/// literal text and must continue to participate in text measurement with that spelling.
pub fn decode_svg_text_content_entities(text: &str) -> Cow<'_, str> {
    let mut matches = svg_text_content_matches(text).peekable();
    if matches.peek().is_none() {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    for (range, decoded) in matches {
        out.push_str(&text[cursor..range.start]);
        out.push(decoded);
        cursor = range.end;
    }
    out.push_str(&text[cursor..]);
    Cow::Owned(out)
}

fn svg_text_content_matches(text: &str) -> impl Iterator<Item = (Range<usize>, char)> {
    #[cfg(test)]
    SVG_ENTITY_SCAN_BYTES.with(|bytes| bytes.set(bytes.get() + text.len()));
    text.match_indices('&').filter_map(move |(start, _)| {
        let tail = &text.as_bytes()[start..];
        let (len, decoded) = match tail {
            [b'&', b'l', b't', b';', ..] => (4, '<'),
            [b'&', b'g', b't', b';', ..] => (4, '>'),
            [b'&', b'a', b'm', b'p', b';', ..] => (5, '&'),
            _ => return None,
        };
        Some((start..start + len, decoded))
    })
}

#[cfg(all(feature = "lean-text-layout", feature = "svg-parse"))]
mod svg_word;
#[cfg(all(feature = "lean-text-layout", feature = "svg-parse"))]
pub(crate) use svg_word::SvgWordEntityView;
#[cfg(all(feature = "lean-text-layout", feature = "svg-parse"))]
mod html_word;
#[cfg(all(feature = "lean-text-layout", feature = "svg-parse"))]
pub(crate) use html_word::HtmlWordEntityView;
#[cfg(all(
    feature = "lean-text-layout",
    feature = "svg-parse",
    feature = "test-support"
))]
#[doc(hidden)]
pub use html_word::html_word_entity_scan_bytes;

/// Decodes a minimal subset of entities used by Mermaid labels.
///
/// This matches the historical replacement order used in this repo:
/// - `&lt;` / `&gt;` first
/// - `&amp;` next
/// - `&quot;` / `&#39;` last
///
/// The replacement order matters: for example `&amp;quot;` becomes `"` (two-step), while
/// `&amp;lt;` stays as `&lt;` (one-step).
pub fn decode_entities_minimal(text: &str) -> String {
    merman_model::text::decode_entities_minimal(text)
}

pub fn decode_entities_minimal_cow(text: &str) -> Cow<'_, str> {
    if !text.contains('&') {
        return Cow::Borrowed(text);
    }
    Cow::Owned(decode_entities_minimal(text))
}

#[cfg(test)]
mod tests {
    use super::{
        decode_entities_minimal, decode_mermaid_entities_for_render_text,
        decode_svg_text_content_entities,
    };

    #[cfg(all(feature = "lean-text-layout", feature = "svg-parse"))]
    #[test]
    fn markdown_word_wrap_decodes_entity_rich_source_once() {
        use crate::text::inline_html::{MermaidMarkdownWordType, SvgTextEntityMode};
        use crate::text::{
            TextMeasurer, TextMetrics, TextStyle, WrapMode, wrap_markdown_word_lines,
        };

        struct ByteWidth;

        impl TextMeasurer for ByteWidth {
            fn measure(&self, text: &str, _: &TextStyle) -> TextMetrics {
                TextMetrics {
                    width: text.len() as f64,
                    height: 0.0,
                    line_count: 1,
                }
            }
        }

        for count in [512, 2_048] {
            let word = "&amp;&lt;🧾&gt;X".repeat(count);
            let expected_bytes = word.len();
            super::SVG_ENTITY_SCAN_BYTES.set(0);
            let rows = wrap_markdown_word_lines(
                &ByteWidth,
                &[vec![(word.clone(), MermaidMarkdownWordType::Normal)]],
                &TextStyle::default(),
                Some(3.0),
                WrapMode::SvgLike,
                true,
                SvgTextEntityMode::CreateTextSource,
            );
            let scanned = super::SVG_ENTITY_SCAN_BYTES.get();
            assert!(rows.len() > count);
            assert_eq!(
                rows.into_iter()
                    .flatten()
                    .map(|(text, _)| text)
                    .collect::<String>(),
                word
            );
            assert_eq!(scanned, expected_bytes, "decoded {scanned} source bytes");
        }
    }

    #[test]
    fn mermaid_placeholders_share_one_render_text_decoder() {
        assert_eq!(
            decode_mermaid_entities_for_render_text(
                "left \u{fb02}\u{00b0}lt\u{00b6}\u{00df} right"
            ),
            "left < right"
        );
    }

    #[test]
    fn decode_entities_minimal_direct_entities() {
        assert_eq!(decode_entities_minimal("&lt;"), "<");
        assert_eq!(decode_entities_minimal("&gt;"), ">");
        assert_eq!(decode_entities_minimal("&amp;"), "&");
        assert_eq!(decode_entities_minimal("&quot;"), "\"");
        assert_eq!(decode_entities_minimal("&#39;"), "'");
    }

    #[test]
    fn decode_entities_minimal_preserves_unknown_entities() {
        assert_eq!(decode_entities_minimal("&unknown;"), "&unknown;");
        assert_eq!(decode_entities_minimal("a&b"), "a&b");
    }

    #[test]
    fn decode_entities_minimal_order_matters_like_replace_chain() {
        assert_eq!(decode_entities_minimal("&amp;quot;"), "\"");
        assert_eq!(decode_entities_minimal("&amp;#39;"), "'");
        assert_eq!(decode_entities_minimal("&amp;lt;"), "&lt;");
        assert_eq!(decode_entities_minimal("&amp;gt;"), "&gt;");
    }

    #[test]
    fn decode_entities_minimal_mixed_text() {
        assert_eq!(
            decode_entities_minimal("a &lt; b &amp;&amp; b &gt; c"),
            "a < b && b > c"
        );
    }

    #[test]
    fn svg_text_content_decodes_only_sanitizer_entities() {
        assert_eq!(
            decode_svg_text_content_entities("&amp; &lt; &gt; &nbsp; &#160; &quot; &unknown;"),
            "& < > &nbsp; &#160; &quot; &unknown;"
        );
    }
}
