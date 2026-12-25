use std::fmt::Write as _;

use crate::svg_output::SvgOutput;

#[inline]
fn is_plain_attr_byte(byte: u8) -> bool {
    byte >= 0x20 && !matches!(byte, b'&' | b'<' | b'"' | b'\'' | 0xef)
}

#[inline]
fn write_escaped_attr<E>(
    text: &str,
    mut write: impl FnMut(&str) -> Result<(), E>,
) -> Result<(), E> {
    let bytes = text.as_bytes();
    let Some(first_special) = bytes.iter().position(|&byte| !is_plain_attr_byte(byte)) else {
        return if text.is_empty() { Ok(()) } else { write(text) };
    };

    let mut plain_start = 0usize;
    let mut offset = first_special;
    while offset < bytes.len() {
        let (replacement, consumed) = match bytes[offset] {
            b'\n' => (Some("&#10;"), 1),
            b'\r' => (Some("&#13;"), 1),
            b'\t' => (Some("&#9;"), 1),
            0..=31 => (Some(""), 1),
            b'&' => (Some("&amp;"), 1),
            b'<' => (Some("&lt;"), 1),
            b'"' => (Some("&quot;"), 1),
            b'\'' => (Some("&#39;"), 1),
            0xef if bytes[offset..].starts_with(&[0xef, 0xbf, 0xbe])
                || bytes[offset..].starts_with(&[0xef, 0xbf, 0xbf]) =>
            {
                (Some(""), 3)
            }
            _ => (None, 1),
        };
        if let Some(replacement) = replacement {
            if plain_start < offset {
                write(&text[plain_start..offset])?;
            }
            if !replacement.is_empty() {
                write(replacement)?;
            }
            plain_start = offset + consumed;
        }
        offset += consumed;
    }
    if plain_start < bytes.len() {
        write(&text[plain_start..])?;
    }
    Ok(())
}

pub fn escape_attr(text: &str) -> String {
    // Note: XML parsers normalize literal newlines/carriage-returns/tabs inside attribute values
    // into spaces. Mermaid's serialized SVGs typically encode those characters as numeric
    // character references (e.g. `&#10;`) to keep the attribute value stable across parsers.
    //
    // We mirror that behavior here to preserve parity for diagrams that embed newlines in IDs
    // (e.g. backtick-quoted multiline class names).
    let mut out = String::with_capacity(text.len());
    escape_attr_into(&mut out, text);
    out
}

pub fn escape_attr_into(out: &mut impl SvgOutput, text: &str) {
    let Ok(()) = write_escaped_attr::<std::convert::Infallible>(text, |chunk| {
        out.push_str(chunk);
        Ok(())
    });
}

pub fn escaped_attr_len(text: &str) -> usize {
    let bytes = text.as_bytes();
    let Some(first_special) = bytes.iter().position(|&byte| !is_plain_attr_byte(byte)) else {
        return bytes.len();
    };
    let mut len = first_special;
    let mut offset = first_special;
    while offset < bytes.len() {
        let (added, consumed) = match bytes[offset] {
            b'\n' | b'\r' => (5, 1),
            b'\t' => (4, 1),
            0..=31 => (0, 1),
            b'&' | b'\'' => (5, 1),
            b'<' => (4, 1),
            b'"' => (6, 1),
            0xef if bytes[offset..].starts_with(&[0xef, 0xbf, 0xbe])
                || bytes[offset..].starts_with(&[0xef, 0xbf, 0xbf]) =>
            {
                (0, 3)
            }
            _ => (1, 1),
        };
        len = len.saturating_add(added);
        offset += consumed;
    }
    len
}

pub fn escape_attr_display<T: std::fmt::Display>(value: T) -> EscapeAttrDisplay<T> {
    EscapeAttrDisplay(value)
}

pub struct EscapeAttrDisplay<T>(T);

impl<T: std::fmt::Display> std::fmt::Display for EscapeAttrDisplay<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        struct EscapedAttrWriter<'formatter, 'output> {
            formatter: &'formatter mut std::fmt::Formatter<'output>,
        }

        impl std::fmt::Write for EscapedAttrWriter<'_, '_> {
            #[inline]
            fn write_str(&mut self, text: &str) -> std::fmt::Result {
                write_escaped_attr(text, |chunk| self.formatter.write_str(chunk))
            }
        }

        write!(EscapedAttrWriter { formatter: f }, "{}", self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reference_escape(text: &str) -> String {
        let mut out = String::new();
        for ch in text.chars() {
            if !crate::xml::is_xml_1_0_char(ch) {
                continue;
            }
            match ch {
                '\n' => out.push_str("&#10;"),
                '\r' => out.push_str("&#13;"),
                '\t' => out.push_str("&#9;"),
                '&' => out.push_str("&amp;"),
                '<' => out.push_str("&lt;"),
                '"' => out.push_str("&quot;"),
                '\'' => out.push_str("&#39;"),
                _ => out.push(ch),
            }
        }
        out
    }

    #[test]
    fn byte_fast_path_matches_scalar_reference_for_all_unicode_scalars() {
        let mut all = String::new();
        for code in 0..=0x10_FFFF_u32 {
            if let Some(ch) = char::from_u32(code) {
                all.push(ch);
            }
        }
        let expected = reference_escape(&all);
        assert_eq!(escape_attr(&all), expected);
        assert_eq!(escaped_attr_len(&all), expected.len());
        assert_eq!(escape_attr_display(&all).to_string(), expected);

        for sample in [
            "",
            "plain-ascii_123.foo/bar:baz",
            "hello & <world> \"' \t\r\n\0\u{1f}\u{feff}\u{fffe}\u{ffff}中文😀",
        ] {
            let expected = reference_escape(sample);
            assert_eq!(escape_attr(sample), expected);
            assert_eq!(escaped_attr_len(sample), expected.len());
            assert_eq!(escape_attr_display(sample).to_string(), expected);
        }
    }
}
