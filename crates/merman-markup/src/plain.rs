//! Literal label admission and escaping without an HTML parser.

use merman_model::source::SourceCapability;
use merman_model::{MermaidConfig, OperationControl, OperationControlResult};

/// Checks authored label text before entity decoding. Literal angle brackets and the
/// Mermaid line-break syntax are supported. Other tag openers require rich HTML.
#[doc(hidden)]
pub fn validate_label_controlled(
    text: &str,
    control: &OperationControl,
) -> OperationControlResult<Result<(), SourceCapability>> {
    control.checkpoint()?;
    let mut next_checkpoint = 4096;
    for (offset, byte) in text.bytes().enumerate() {
        if offset >= next_checkpoint {
            control.checkpoint()?;
            next_checkpoint = offset.saturating_add(4096);
        }
        if byte != b'<' {
            continue;
        }
        let tail = &text[offset + 1..];
        if line_break_end(tail).is_some() {
            continue;
        }
        let tail = tail.strip_prefix('/').unwrap_or(tail);
        if tail
            .as_bytes()
            .first()
            .is_some_and(|byte| byte.is_ascii_alphabetic() || matches!(byte, b'!' | b'?'))
        {
            return Ok(Err(SourceCapability::RichHtml));
        }
    }
    control.checkpoint()?;
    Ok(Ok(()))
}

fn line_break_end(tail: &str) -> Option<usize> {
    let name = tail.strip_prefix('/').unwrap_or(tail);
    if !name.get(..2)?.eq_ignore_ascii_case("br") {
        return None;
    }
    let rest = name[2..].trim_start_matches(merman_model::text::is_ecmascript_whitespace);
    let rest = rest.strip_prefix('/').unwrap_or(rest);
    let after = rest.strip_prefix('>')?;
    Some(tail.len() - after.len())
}

/// Escapes text for the serialized-label representation, preserving authored line breaks.
#[doc(hidden)]
pub fn sanitize_text_controlled(
    text: &str,
    _config: &MermaidConfig,
    control: &OperationControl,
) -> OperationControlResult<String> {
    control.checkpoint()?;
    let mut output = String::with_capacity(text.len());
    let mut offset = 0;
    let mut next_checkpoint = 4096;
    while offset < text.len() {
        if offset >= next_checkpoint {
            control.checkpoint()?;
            next_checkpoint = offset.saturating_add(4096);
        }
        let rest = &text[offset..];
        if let Some(end) = rest.strip_prefix('<').and_then(line_break_end) {
            output.push_str("<br/>");
            offset += end + 1;
            continue;
        }
        let Some(ch) = rest.chars().next() else { break };
        match ch {
            '&' => output.push_str("&amp;"),
            '<' => output.push_str("&lt;"),
            '>' => output.push_str("&gt;"),
            ch if !merman_model::text::is_xml_1_0_char(ch) => output.push('\u{fffd}'),
            _ => output.push(ch),
        }
        offset += ch.len_utf8();
    }
    control.checkpoint()?;
    Ok(output)
}

#[doc(hidden)]
pub fn sanitize_text(text: &str, config: &MermaidConfig) -> String {
    sanitize_text_controlled(text, config, &OperationControl::new())
        .expect("a private sanitization control cannot be cancelled")
}

#[doc(hidden)]
pub fn borrow_unchanged_sanitized_text<'a>(
    text: &'a str,
    _config: &MermaidConfig,
) -> Option<&'a str> {
    (!text.contains(['&', '<', '>']) && text.chars().all(merman_model::text::is_xml_1_0_char))
        .then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literal_text_is_safe_and_authored_breaks_are_preserved() {
        let text = "A & B < 2 > 1<BR/>Second";
        validate_label_controlled(text, &OperationControl::new())
            .unwrap()
            .unwrap();
        assert_eq!(
            sanitize_text(text, &MermaidConfig::empty_object()),
            "A &amp; B &lt; 2 &gt; 1<br/>Second"
        );
    }

    #[test]
    fn rich_markup_requires_explicit_admission() {
        for text in [
            "<b>Rich</b>",
            "<br class='styled'>",
            "a<!-- comment -->",
            "<i",
        ] {
            assert_eq!(
                validate_label_controlled(text, &OperationControl::new()).unwrap(),
                Err(SourceCapability::RichHtml),
                "{text:?}"
            );
        }
    }
}
