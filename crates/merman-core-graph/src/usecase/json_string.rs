//! Source token scanning for validated Usecase JSON.

pub(super) use merman_model::families::usecase::json_string::canonical;
use merman_model::{OperationControl, OperationControlResult};

pub(super) struct StringToken {
    pub end: usize,
    pub utf8_len: Option<usize>,
    utf16_len: usize,
}

impl StringToken {
    pub fn canonical_len(&self) -> Option<usize> {
        self.utf16_len.checked_mul(6)?.checked_add(2)
    }
}

fn unicode_escape(source: &str, start: usize) -> Option<u16> {
    let escape = source.get(start..start.checked_add(6)?)?;
    u16::from_str_radix(escape.strip_prefix("\\u")?, 16).ok()
}

/// Measures a string token after serde_json has validated the complete JSON syntax.
pub(super) fn scan(
    source: &str,
    start: usize,
    control: &OperationControl,
) -> OperationControlResult<StringToken> {
    let bytes = source.as_bytes();
    let mut offset = start + 1;
    let mut next_checkpoint = offset;
    let mut removed_bytes = 0;
    let mut utf16_len = 0;
    let mut unpaired = false;
    loop {
        if offset >= next_checkpoint {
            control.checkpoint()?;
            next_checkpoint = offset + 4096;
        }
        let (raw, utf8, utf16) = match bytes[offset] {
            b'"' => {
                return Ok(StringToken {
                    end: offset + 1,
                    utf8_len: (!unpaired)
                        .then(|| (offset - start - 1).checked_sub(removed_bytes))
                        .flatten(),
                    utf16_len,
                });
            }
            b'\\' if bytes[offset + 1] == b'u' => {
                match unicode_escape(source, offset).expect("validated JSON Unicode escape") {
                    0xd800..=0xdbff
                        if matches!(unicode_escape(source, offset + 6), Some(0xdc00..=0xdfff)) =>
                    {
                        (12, 4, 2)
                    }
                    0xd800..=0xdfff => {
                        unpaired = true;
                        (6, 0, 1)
                    }
                    0..=0x7f => (6, 1, 1),
                    0x80..=0x7ff => (6, 2, 1),
                    _ => (6, 3, 1),
                }
            }
            b'\\' => (2, 1, 1),
            0..=0x7f => (1, 1, 1),
            0xc0..=0xdf => (2, 2, 1),
            0xe0..=0xef => (3, 3, 1),
            _ => (4, 4, 2),
        };
        offset += raw;
        removed_bytes += raw - utf8;
        utf16_len += utf16;
    }
}

/// Called only after serde_json has validated the complete JSON syntax.
pub(super) fn contains_unpaired(
    source: &str,
    control: &OperationControl,
) -> OperationControlResult<bool> {
    let bytes = source.as_bytes();
    let mut offset = 0;
    let mut next_checkpoint = 0;
    while offset < bytes.len() {
        if offset >= next_checkpoint {
            control.checkpoint()?;
            next_checkpoint = offset + 4096;
        }
        if bytes[offset] == b'"' {
            let token = scan(source, offset, control)?;
            if token.utf8_len.is_none() {
                return Ok(true);
            }
            offset = token.end;
        } else {
            offset += 1;
        }
    }
    Ok(false)
}
