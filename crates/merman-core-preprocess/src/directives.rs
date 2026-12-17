//! Mermaid directive boundaries, quote normalization, and bounded argument decoding.

#[cfg(feature = "directive-config")]
mod config;
#[cfg(feature = "directive-config")]
pub use config::{
    DecodedDirective, DirectiveCapture, decode_directive_controlled,
    remove_directive_blocks_controlled,
};
#[cfg(all(feature = "directive-config", feature = "yaml-editor"))]
pub use config::{
    Json5ConfigKeyEvidence, decode_directive_with_evidence_controlled,
    read_ordered_init_directive_controlled,
};

pub const MAX_DIRECTIVE_CONFIG_PARSE_BYTES: usize = 1024 * 1024;

use crate::scan::controlled::{
    ControlledScanCheckpoints, find_ascii_pattern_controlled, find_line_break_controlled,
    push_str_controlled, trim_start_whitespace_controlled, trim_whitespace_bounds_controlled,
};
use merman_model::{OperationControl, OperationControlResult};
use std::borrow::Cow;
use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirectiveRecoveryMode {
    /// An unmatched opener consumes to the end of the input.
    Strict,
    /// Stop an incomplete directive at the next line break or opener, whichever comes first.
    RecoverLine,
}

/// One directive's lexical bounds in the exact UTF-8 input passed to the scanner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectiveBlock {
    /// The trimmed body, excluding both delimiters.
    pub raw: Range<usize>,
    pub complete: bool,
    /// The full directive, including its opening delimiter and any matched closing delimiter.
    pub range: Range<usize>,
}

/// Finds directive blocks without inspecting their keywords, quotes, or arguments.
pub fn directive_blocks_controlled(
    input: &str,
    directive_recovery: DirectiveRecoveryMode,
    control: &OperationControl,
) -> OperationControlResult<Vec<DirectiveBlock>> {
    let mut checkpoints = ControlledScanCheckpoints::new(control)?;
    let mut blocks = Vec::new();
    let eof = input.len();
    let mut next_open =
        find_ascii_pattern_controlled(input, 0, b"%%{", &mut checkpoints)?.unwrap_or(eof);
    let mut close = 0;
    let mut line_end = 0;
    while next_open < eof {
        let start = next_open;
        let content_start = start + 3;
        if close < content_start {
            close = find_ascii_pattern_controlled(input, content_start, b"}%%", &mut checkpoints)?
                .unwrap_or(eof);
        }
        let recover_line = directive_recovery == DirectiveRecoveryMode::RecoverLine;
        if recover_line {
            next_open =
                find_ascii_pattern_controlled(input, content_start, b"%%{", &mut checkpoints)?
                    .unwrap_or(eof);
        }

        let complete = close < eof && (!recover_line || close < next_open);
        let (content_end, end) = if complete {
            (close, close + 3)
        } else if recover_line {
            if line_end < content_start {
                line_end = find_line_break_controlled(input, content_start, &mut checkpoints)?
                    .unwrap_or(eof);
            }
            let end = line_end.min(next_open);
            (end, end)
        } else {
            (eof, eof)
        };
        let raw = &input[content_start..content_end];
        let (trimmed_start, trimmed_end) =
            trim_whitespace_bounds_controlled(raw, &mut checkpoints)?;
        blocks.push(DirectiveBlock {
            raw: content_start + trimmed_start..content_start + trimmed_end,
            complete,
            range: start..end,
        });
        if next_open < end {
            next_open =
                find_ascii_pattern_controlled(input, end, b"%%{", &mut checkpoints)?.unwrap_or(eof);
        }
    }

    checkpoints.finish()?;
    Ok(blocks)
}

/// Replaces each ASCII apostrophe with a double quote without changing any byte offsets.
///
/// This is Mermaid's lexical normalization, not a quote-aware parse or validation.
pub fn normalize_directive_quotes_controlled<'a>(
    raw: &'a str,
    control: &OperationControl,
) -> OperationControlResult<Cow<'a, str>> {
    let mut checkpoints = ControlledScanCheckpoints::new(control)?;
    let mut first_quote = None;
    for (index, byte) in raw.as_bytes().iter().copied().enumerate() {
        checkpoints.scanned(1)?;
        if byte == b'\'' {
            first_quote = Some(index);
            break;
        }
    }
    let Some(first_quote) = first_quote else {
        checkpoints.finish()?;
        return Ok(Cow::Borrowed(raw));
    };

    let mut normalized = String::with_capacity(raw.len());
    let mut cursor = 0usize;
    for (relative, byte) in raw.as_bytes()[first_quote..].iter().copied().enumerate() {
        checkpoints.scanned(1)?;
        if byte != b'\'' {
            continue;
        }
        let quote = first_quote + relative;
        push_str_controlled(&mut normalized, &raw[cursor..quote], &mut checkpoints)?;
        normalized.push('"');
        cursor = quote + 1;
    }
    push_str_controlled(&mut normalized, &raw[cursor..], &mut checkpoints)?;
    checkpoints.finish()?;
    Ok(Cow::Owned(normalized))
}

/// A directive argument after whitespace trimming and quote normalization.
pub enum DirectiveArgument<'a> {
    Literal(String),
    Structured { source: &'a str, offset: usize },
}

/// The keyword and argument in a normalized directive body.
pub struct ScannedDirective<'a> {
    pub keyword: String,
    pub keyword_span: Range<usize>,
    pub argument: Option<DirectiveArgument<'a>>,
}

/// Distinguishes a structured argument that failed to decode from an absent argument.
#[cfg(feature = "directive-config")]
pub fn has_structured_directive_argument_controlled(
    raw: &str,
    control: &OperationControl,
) -> OperationControlResult<bool> {
    let mut checkpoints = ControlledScanCheckpoints::new(control)?;
    let has_argument = scan_directive_body(raw, true, &mut checkpoints)?
        .is_some_and(|body| matches!(body.argument, Some(DirectiveArgument::Structured { .. })));
    checkpoints.finish()?;
    Ok(has_argument)
}

/// Reads a normalized directive body on the caller's scan checkpoints.
///
/// In recovery mode only the keyword is observed. When an argument begins with a
/// collection delimiter, the caller applies its config limits before decoding it.
pub fn scan_directive_body<'a>(
    raw: &'a str,
    read_argument: bool,
    checkpoints: &mut ControlledScanCheckpoints<'_>,
) -> OperationControlResult<Option<ScannedDirective<'a>>> {
    let (raw_start, raw_end) = trim_whitespace_bounds_controlled(raw, checkpoints)?;
    let raw = &raw[raw_start..raw_end];
    if raw.is_empty() {
        return Ok(None);
    }

    let mut type_end = 0usize;
    for (index, ch) in raw.char_indices() {
        checkpoints.scanned(ch.len_utf8())?;
        if !ch.is_ascii_alphanumeric() && ch != '_' {
            break;
        }
        type_end = index + ch.len_utf8();
    }
    if type_end == 0 {
        return Ok(None);
    }
    let mut keyword = String::with_capacity(type_end);
    push_str_controlled(&mut keyword, &raw[..type_end], checkpoints)?;
    let keyword_span = raw_start..raw_start + type_end;
    let argument = if read_argument {
        scan_directive_argument(raw, raw_start, type_end, checkpoints)?
    } else {
        None
    };
    Ok(Some(ScannedDirective {
        keyword,
        keyword_span,
        argument,
    }))
}

fn scan_directive_argument<'a>(
    raw: &'a str,
    raw_start: usize,
    type_end: usize,
    checkpoints: &mut ControlledScanCheckpoints<'_>,
) -> OperationControlResult<Option<DirectiveArgument<'a>>> {
    let whitespace = trim_start_whitespace_controlled(&raw[type_end..], checkpoints)?;
    let mut position = type_end + whitespace;
    if raw.as_bytes().get(position) != Some(&b':') {
        return Ok(None);
    }
    checkpoints.scanned(1)?;
    position += 1;
    let whitespace = trim_start_whitespace_controlled(&raw[position..], checkpoints)?;
    position += whitespace;
    let rest = &raw[position..];
    let (rest_start, rest_end) = trim_whitespace_bounds_controlled(rest, checkpoints)?;
    let rest = &rest[rest_start..rest_end];
    if rest.is_empty() {
        return Ok(None);
    }
    if rest.starts_with('{') || rest.starts_with('[') {
        return Ok(Some(DirectiveArgument::Structured {
            source: rest,
            offset: raw_start
                .saturating_add(position)
                .saturating_add(rest_start),
        }));
    }
    let mut value = String::with_capacity(rest.len());
    push_str_controlled(&mut value, rest, checkpoints)?;
    Ok(Some(DirectiveArgument::Literal(value)))
}

/// Finds the exact ranges to remove from ordinary Mermaid input.
pub fn directive_removal_ranges_controlled(
    text: &str,
    control: &OperationControl,
) -> OperationControlResult<Vec<Range<usize>>> {
    Ok(
        directive_blocks_controlled(text, DirectiveRecoveryMode::Strict, control)?
            .into_iter()
            .map(|block| block.range)
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::controlled::CONTROLLED_SCAN_CHECKPOINT_BYTES;

    #[test]
    fn directive_blocks_preserve_trimmed_utf8_ranges() {
        let input = "前 %%{ \u{2003}init: {'clé': '🦀'}\r\n }%% %%{\t\u{2003}\n}%%";
        let blocks = directive_blocks_controlled(
            input,
            DirectiveRecoveryMode::Strict,
            &OperationControl::new(),
        )
        .unwrap();
        let [init, blank] = blocks.as_slice() else {
            panic!("expected two complete directives");
        };
        assert!(init.complete && blank.complete);
        assert_eq!(init.raw.start, input.find("init").unwrap());
        assert_eq!(&input[init.raw.clone()], "init: {'clé': '🦀'}");
        assert_eq!(
            &input[init.range.clone()],
            "%%{ \u{2003}init: {'clé': '🦀'}\r\n }%%"
        );
        assert_eq!(blank.raw, blank.range.end - 3..blank.range.end - 3);
        assert_eq!(&input[blank.range.clone()], "%%{\t\u{2003}\n}%%");
    }

    #[test]
    fn directive_blocks_keep_strict_and_line_recovery_boundaries() {
        let control = OperationControl::new();
        for line_break in ["\r", "\n", "\r\n"] {
            let input = format!("%%{{ init: 'é'{line_break}%%{{wrap}}%%{line_break}%%{{tail");
            let strict =
                directive_blocks_controlled(&input, DirectiveRecoveryMode::Strict, &control)
                    .unwrap();
            assert_eq!(strict.len(), 2);
            assert!(strict[0].complete);
            assert_eq!(
                &input[strict[0].raw.clone()],
                format!("init: 'é'{line_break}%%{{wrap")
            );
            assert!(!strict[1].complete);
            assert_eq!(strict[1].range.end, input.len());

            let recovery =
                directive_blocks_controlled(&input, DirectiveRecoveryMode::RecoverLine, &control)
                    .unwrap();
            assert_eq!(recovery.len(), 3);
            assert!(!recovery[0].complete);
            assert_eq!(&input[recovery[0].range.clone()], "%%{ init: 'é'");
            assert!(recovery[1].complete);
            assert_eq!(&input[recovery[1].raw.clone()], "wrap");
            assert!(!recovery[2].complete);
            assert_eq!(&input[recovery[2].raw.clone()], "tail");
        }

        let input = "%%{%%{wrap}%%";
        let blocks =
            directive_blocks_controlled(input, DirectiveRecoveryMode::RecoverLine, &control)
                .unwrap();
        assert_eq!(blocks.len(), 2);
        assert!(!blocks[0].complete);
        assert_eq!(blocks[0].raw, 3..3);
        assert_eq!(blocks[0].range.end, blocks[1].range.start);
        assert!(blocks[1].complete);
    }

    #[test]
    fn line_recovery_reuses_late_and_missing_closers_without_losing_multiline_blocks() {
        let broken = "%%{ broken: é\r\n";
        let complete = "%%{\r\n  init: { 'theme': 'base' }\n}%%";
        let count = 2_048;
        let input = format!(
            "{}{complete}\n{}",
            broken.repeat(count),
            broken.repeat(count)
        );
        let control = OperationControl::new();
        control.cancel_after_checkpoints(4 * input.len() / CONTROLLED_SCAN_CHECKPOINT_BYTES + 3);
        let blocks =
            directive_blocks_controlled(&input, DirectiveRecoveryMode::RecoverLine, &control)
                .unwrap();

        assert_eq!(blocks.len(), count * 2 + 1);
        let valid = &blocks[count];
        assert!(valid.complete);
        assert_eq!(valid.range.start, count * broken.len());
        assert_eq!(&input[valid.range.clone()], complete);
        assert_eq!(&input[valid.raw.clone()], "init: { 'theme': 'base' }");
        for (index, block) in blocks.iter().filter(|block| !block.complete).enumerate() {
            let start = index * broken.len() + if index < count { 0 } else { complete.len() + 1 };
            assert_eq!(block.range, start..start + broken.len() - 2);
            assert_eq!(&input[block.raw.clone()], "broken: é");
        }
    }

    #[test]
    fn directive_byte_scans_preserve_checkpoint_counts() {
        let body = "é".repeat(CONTROLLED_SCAN_CHECKPOINT_BYTES / 2);
        let input = format!("%%{{{body}}}%%");
        for (mode, count) in [
            (DirectiveRecoveryMode::Strict, 3),
            (DirectiveRecoveryMode::RecoverLine, 4),
        ] {
            assert_checkpoints(count, |control| {
                directive_blocks_controlled(&input, mode, control)
            });
        }
        assert_checkpoints(3, |control| {
            let normalized = normalize_directive_quotes_controlled(&body, control)?;
            assert!(matches!(normalized, Cow::Borrowed(_)));
            Ok(normalized)
        });
        let quoted = format!("{body}'");
        assert_checkpoints(4, |control| {
            let normalized = normalize_directive_quotes_controlled(&quoted, control)?;
            assert!(matches!(normalized, Cow::Owned(_)));
            assert_eq!(normalized.strip_suffix('"'), Some(body.as_str()));
            Ok(normalized)
        });
    }

    fn assert_checkpoints<T>(
        count: usize,
        scan: impl Fn(&OperationControl) -> OperationControlResult<T>,
    ) {
        for successful in 0..count {
            let control = OperationControl::new();
            control.cancel_after_checkpoints(successful);
            assert!(
                scan(&control).is_err(),
                "must cancel after {successful} checkpoints"
            );
        }
        let control = OperationControl::new();
        control.cancel_after_checkpoints(count);
        assert!(scan(&control).is_ok());
        assert!(control.checkpoint().is_err());
    }
}
