use super::{
    effective_html_labels, fragment, is_ecmascript_trim_whitespace, is_xml_1_0_char,
    sanitizer_preserves_unformatted_paragraph,
};
use merman_model::MermaidConfig;

/// A borrowed proof for one plain Flowchart label, before layout or word wrapping.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlainLabel<'a> {
    /// The exact text node inside a single sanitized XHTML `p` with no attributes.
    HtmlParagraph(&'a str),
    /// The exact unwrapped SVG text content, with no explicit line breaks or styled words.
    SvgText(&'a str),
}

/// Certifies the plain projection of a short Flowchart label under its effective policy.
///
/// `raw` is the serialized label selected for `createText`, before label tokenization.
/// `decoded` is a candidate visible text slice. The proof checks it against the selected
/// projection. Escape the returned text for the destination without decoding it again.
///
/// Pass the same effective configuration as the fallback, including any security-level defaults,
/// and use this only when the configured `htmlLabels` mode matches the output mode. The caller
/// owns operation accounting, layout whitespace handling, and wrapping.
#[doc(hidden)]
pub fn certify_plain_label<'a>(
    raw: &str,
    decoded: &'a str,
    config: &MermaidConfig,
    markdown: bool,
) -> Option<PlainLabel<'a>> {
    // Bound work on the borrowed slices. Literal tag openers, line breaks, Flowchart escapes,
    // and math delimiters must fall through to the corresponding source tokenizer.
    if raw.len().max(decoded.len()) > fragment::CHUNK_BYTES
        || decoded.is_empty()
        || !decoded
            .chars()
            .all(|ch| !matches!(ch, '\r' | '\n') && is_xml_1_0_char(ch))
        || raw.contains(['<', '\\', '\r', '\n'])
        || raw.contains("$$")
    {
        return None;
    }

    if markdown
        && (!config.get_bool("markdownAutoWrap").unwrap_or(true) || !markdown_text_tokens_only(raw))
    {
        return None;
    }

    if effective_html_labels(config) {
        if raw.starts_with(html_collapsible_whitespace)
            || raw.ends_with(html_collapsible_whitespace)
            || raw.contains(":fa-")
            || !sanitizer_preserves_unformatted_paragraph(config)
        {
            return None;
        }
        if raw.contains('&') {
            // In HTML Data state a reference expands to character tokens, not to source markup.
            (merman_model::text::decode_html_entities_to_unicode(raw) == decoded)
                .then_some(PlainLabel::HtmlParagraph(decoded))
        } else {
            (raw == decoded).then_some(PlainLabel::HtmlParagraph(decoded))
        }
    } else {
        svg_text_matches(raw, decoded).then_some(PlainLabel::SvgText(decoded))
    }
}

fn html_collapsible_whitespace(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\n' | '\r' | '\u{c}')
}

fn markdown_text_tokens_only(input: &str) -> bool {
    let bytes = input.as_bytes();
    // A run of ASCII words separated by spaces has no Markdown block opener or inline
    // delimiter. Alphanumeric endpoints rule out indentation and trailing hard breaks.
    bytes.first().is_some_and(u8::is_ascii_alphanumeric)
        && bytes.last().is_some_and(u8::is_ascii_alphanumeric)
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || *byte == b' ')
}

fn svg_text_matches(raw: &str, decoded: &str) -> bool {
    if raw.contains('>') {
        return false;
    }
    // With no tag or line-break tokens, the SVG tokenizer only separates words at JS
    // whitespace. Both SVG projections decode the sanitizer's three entities after that split
    // when their source ranges do not overlap other authored references.
    let mut words = raw
        .split(is_ecmascript_trim_whitespace)
        .filter(|word| !word.is_empty());
    let Some(first) = words.next() else {
        return false;
    };
    let Some(mut rest) = strip_svg_word(decoded, first) else {
        return false;
    };
    for word in words {
        let Some(next) = rest
            .strip_prefix(' ')
            .and_then(|rest| strip_svg_word(rest, word))
        else {
            return false;
        };
        rest = next;
    }
    rest.is_empty()
}

fn strip_svg_word<'a>(mut decoded: &'a str, word: &str) -> Option<&'a str> {
    for chunk in word.split_inclusive(';') {
        let Some((prefix, entity)) = chunk.split_once('&') else {
            decoded = decoded.strip_prefix(chunk)?;
            continue;
        };
        decoded = decoded.strip_prefix(prefix)?;
        decoded = match entity {
            "lt;" => decoded.strip_prefix('<')?,
            "gt;" => decoded.strip_prefix('>')?,
            "amp;" => decoded.strip_prefix('&')?,
            // The authored-source projection can consume everything through the first semicolon
            // as one unknown reference. The textContent projection tests every ampersand.
            // Only certify an unknown reference when it cannot hide another reference.
            _ if entity.ends_with(';') && entity.contains('&') => return None,
            _ => decoded.strip_prefix('&')?.strip_prefix(entity)?,
        };
    }
    Some(decoded)
}

#[cfg(test)]
mod tests {
    use super::PlainLabel::{HtmlParagraph, SvgText};
    use super::certify_plain_label;
    use crate::sanitize::{
        STRING_SINK, borrow_unchanged_sanitized_text, dompurify_effective_config, fragment,
        sanitize_more, sanitize_text_controlled, sanitize_xhtml_with_sink,
    };
    use merman_model::{MermaidConfig, OperationControl};
    use serde_json::{Value, json};

    fn config(html: bool, policy: Value) -> MermaidConfig {
        MermaidConfig::from_value(json!({
            "securityLevel": "strict",
            "htmlLabels": html,
            "dompurifyConfig": policy,
        }))
    }

    fn sanitize_paragraph(raw: &str, config: &MermaidConfig) -> String {
        let html = format!("<p>{raw}</p>");
        let sanitized = sanitize_xhtml_with_sink(&html, config, &STRING_SINK).unwrap();
        let prefiltered = sanitize_more(&html, config, &STRING_SINK, true).unwrap();
        let parsed = fragment::sanitize(
            &prefiltered,
            &dompurify_effective_config(config, true),
            &STRING_SINK,
            fragment::Output::Xhtml,
        )
        .unwrap();
        assert_eq!(sanitized, parsed, "{raw:?}");
        parsed
    }

    #[test]
    fn unchanged_semantic_text_follows_the_sanitizer_prepass() {
        let control = OperationControl::new();
        for level in [None, Some("strict"), Some("loose"), Some("custom")] {
            for html_labels in [true, false] {
                let config = MermaidConfig::from_value(json!({
                    "securityLevel": level,
                    "htmlLabels": html_labels,
                    "dompurifyConfig": { "FORBID_TAGS": ["p"] },
                }));
                for (text, unchanged) in [
                    ("", true),
                    ("🧪 &lt;br&gt;", true),
                    (
                        "A > B=C",
                        !html_labels || matches!(level, Some("strict" | "loose")),
                    ),
                    (
                        "A#br#B",
                        !html_labels || matches!(level, Some("strict" | "loose")),
                    ),
                    ("A<br>B", false),
                ] {
                    let result = borrow_unchanged_sanitized_text(text, &config);
                    assert_eq!(
                        result.is_some(),
                        unchanged,
                        "{level:?} {html_labels} {text}"
                    );
                    if let Some(result) = result {
                        assert!(std::ptr::eq(result, text));
                        assert_eq!(
                            sanitize_text_controlled(text, &config, &control).unwrap(),
                            result
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn effective_tag_policy_controls_only_the_paragraph_projection() {
        for (policy, expected, retained) in [
            (Value::Null, "<p>plain</p>", true),
            (json!({"FORBID_TAGS": ["P"]}), "plain", false),
            (json!({"ALLOWED_TAGS": ["b"]}), "plain", false),
            (json!({"ALLOWED_TAGS": ["P"]}), "<p>plain</p>", true),
            (
                json!({"ALLOWED_TAGS": [], "ADD_TAGS": ["P"]}),
                "<p>plain</p>",
                true,
            ),
            (
                json!({"ALLOWED_TAGS": [], "ADD_TAGS": ["p"], "FORBID_TAGS": ["P"]}),
                "plain",
                false,
            ),
            (
                json!({"FORBID_TAGS": ["p"], "KEEP_CONTENT": false}),
                "",
                false,
            ),
            (
                json!({"ALLOWED_TAGS": "p", "ADD_FORBID_CONTENTS": ["p"]}),
                "<p>plain</p>",
                true,
            ),
            (
                json!({"ALLOWED_TAGS": [null, 1], "FORBID_CONTENTS": ["p"]}),
                "",
                false,
            ),
        ] {
            let html = config(true, policy.clone());
            let svg = config(false, policy);
            assert_eq!(sanitize_paragraph("plain", &html), expected);
            assert_eq!(
                certify_plain_label("plain", "plain", &html, false),
                retained.then_some(HtmlParagraph("plain")),
            );
            assert_eq!(
                certify_plain_label("plain", "plain", &svg, false),
                Some(SvgText("plain")),
            );
        }
    }

    #[test]
    fn security_and_html_label_resolution_uses_the_same_prepass_as_sanitization() {
        for (value, expected) in [
            (
                json!({"securityLevel": "strict"}),
                Some(HtmlParagraph("plain")),
            ),
            (
                json!({"securityLevel": "loose"}),
                Some(HtmlParagraph("plain")),
            ),
            (
                json!({"securityLevel": "antiscript"}),
                Some(HtmlParagraph("plain")),
            ),
            (
                json!({"securityLevel": "sandbox"}),
                Some(HtmlParagraph("plain")),
            ),
            (json!({}), None),
            (json!({"securityLevel": "custom"}), None),
            (
                json!({"flowchart": {"htmlLabels": false}}),
                Some(SvgText("plain")),
            ),
            (
                json!({"htmlLabels": false, "flowchart": {"htmlLabels": true}}),
                Some(SvgText("plain")),
            ),
            (
                json!({"htmlLabels": true, "flowchart": {"htmlLabels": false}}),
                None,
            ),
        ] {
            let config = MermaidConfig::from_value(value);
            assert_eq!(
                certify_plain_label("plain", "plain", &config, false),
                expected
            );
            if !matches!(expected, Some(SvgText(_))) {
                assert_eq!(
                    sanitize_paragraph("plain", &config) == "<p>plain</p>",
                    expected.is_some()
                );
            }
        }
    }

    #[test]
    fn literal_breaks_are_distinct_from_decoded_angle_brackets() {
        for html in [true, false] {
            let config = config(html, Value::Null);
            for tag in ["<br>", "</BR >", "<Br \u{feff}/>"] {
                let raw = format!("A{tag}B");
                assert_eq!(certify_plain_label(&raw, &raw, &config, false), None);
            }
            let expected = if html {
                HtmlParagraph("A<br>B")
            } else {
                SvgText("A<br>B")
            };
            assert_eq!(
                certify_plain_label("A&lt;br&gt;B", "A<br>B", &config, false),
                Some(expected),
            );
            assert_eq!(
                certify_plain_label("A<br>B", "A<br>B", &config, false),
                None
            );
        }
        let html = config(true, Value::Null);
        assert_eq!(sanitize_paragraph("A<br>B", &html), "<p>A<br />B</p>");
        assert_eq!(
            sanitize_paragraph("A&lt;br&gt;B", &html),
            "<p>A&lt;br&gt;B</p>"
        );
    }

    #[test]
    fn paragraph_certification_matches_xhtml_text_and_escaping() {
        let html = config(true, Value::Null);
        for (raw, decoded, serialized) in [
            (
                "日本語 e\u{301} 🧪",
                "日本語 e\u{301} 🧪",
                "<p>日本語 e\u{301} 🧪</p>",
            ),
            ("A\t  B", "A\t  B", "<p>A\t  B</p>"),
            ("<", "<", "<p>&lt;</p>"),
            ("a > b & c", "a > b & c", "<p>a &gt; b &amp; c</p>"),
            (
                "&amp;lt; &#x1F9EA; &nbsp;",
                "&lt; 🧪 \u{a0}",
                "<p>&amp;lt; 🧪 \u{a0}</p>",
            ),
            (
                "&notit; &#128; &bogus;",
                "¬it; € &bogus;",
                "<p>¬it; € &amp;bogus;</p>",
            ),
            ("&quot;hello&#39;", "\"hello'", "<p>\"hello'</p>"),
            (
                "(A+B): _result_ **ready**!",
                "(A+B): _result_ **ready**!",
                "<p>(A+B): _result_ **ready**!</p>",
            ),
        ] {
            assert_eq!(sanitize_paragraph(raw, &html), serialized);
            let expected = (!raw.contains('<')).then_some(HtmlParagraph(decoded));
            assert_eq!(
                certify_plain_label(raw, decoded, &html, false),
                expected,
                "{raw:?}"
            );
        }
        for raw in [
            "",
            " plain",
            "plain\t",
            "line\nbreak",
            "line\rbreak",
            r"line\nbreak",
            "fa:fa-user",
            "$$x$$",
            "a\0b",
        ] {
            assert_eq!(certify_plain_label(raw, raw, &html, false), None, "{raw:?}");
        }
        assert_eq!(certify_plain_label("&#13;", "\r", &html, false), None);
        assert_eq!(certify_plain_label("&amp;", "&amp;", &html, false), None);
    }

    #[test]
    fn svg_certification_uses_post_tokenization_entity_rules() {
        let svg = config(false, Value::Null);
        for (raw, decoded) in [
            ("  a\t b\u{a0}🧪 ", "a b 🧪"),
            ("a &lt; b &amp; c", "a < b & c"),
            ("&amp;lt;&gt;", "&lt;>"),
            ("A&nbsp;B &quot; &#39;", "A&nbsp;B &quot; &#39;"),
            ("**x**", "**x**"),
        ] {
            assert_eq!(
                certify_plain_label(raw, decoded, &svg, false),
                Some(SvgText(decoded))
            );
        }
        for (raw, decoded) in [
            ("a\t  b", "a\t  b"),
            ("A&nbsp;B", "A\u{a0}B"),
            ("a > b", "a > b"),
            ("a\nb", "a b"),
            ("&#36;&#36;x&#36;&#36;", "$$x$$"),
        ] {
            assert_eq!(certify_plain_label(raw, decoded, &svg, false), None);
        }
    }

    #[test]
    fn svg_certification_declines_divergent_authored_entity_boundaries() {
        let svg = config(false, Value::Null);
        for (raw, text_content) in [
            ("&foo&amp;", "&foo&"),
            ("A&&lt;B", "A&<B"),
            ("&one&gt;&two&amp;", "&one>&two&"),
        ] {
            assert_eq!(certify_plain_label(raw, text_content, &svg, false), None);
            assert_eq!(certify_plain_label(raw, raw, &svg, false), None);
        }
        for (raw, decoded) in [
            ("&foo;&amp;", "&foo;&"),
            ("&foo &amp;", "&foo &"),
            ("&amp;&lt;", "&<"),
            ("&foo&bar", "&foo&bar"),
        ] {
            assert_eq!(
                certify_plain_label(raw, decoded, &svg, false),
                Some(SvgText(decoded))
            );
        }
    }

    #[test]
    fn markdown_certifies_only_plain_word_tokens_with_exact_spacing() {
        let html = config(true, Value::Null);
        let svg = config(false, Value::Null);
        assert_eq!(
            certify_plain_label("One  two", "One  two", &html, true),
            Some(HtmlParagraph("One  two"))
        );
        assert_eq!(
            certify_plain_label("One  two", "One two", &svg, true),
            Some(SvgText("One two"))
        );
        for raw in [
            "**x**",
            "_x_",
            "~~x~~",
            "`x`",
            "# heading",
            "1. list",
            "- list",
            "> quote",
            "[x](url)",
            "    code",
            "a  \nb",
            "&ast;&ast;x&ast;&ast;",
            "日本語",
        ] {
            for config in [&html, &svg] {
                assert_eq!(certify_plain_label(raw, raw, config, true), None, "{raw:?}");
            }
        }
        let mut no_auto_wrap = html;
        no_auto_wrap.set_value("markdownAutoWrap", json!(false));
        assert_eq!(
            certify_plain_label("One two", "One two", &no_auto_wrap, true),
            None
        );
    }
}
