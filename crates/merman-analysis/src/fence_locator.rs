//! Lightweight line-oriented fence location for Markdown and MDX editor buffers.
//!
//! Both hosts follow CommonMark §4.5 for top-level backtick and tilde fence boundaries.
//! The case-insensitive `mermaid` language must end at a space, tab, or the end of the line.
//! Other languages and bare fences hide nested examples. Closers need the same marker, at
//! least the opening length and only trailing spaces or tabs. Unfinished fences extend to EOF.
//!
//! Outside fences, only a line beginning with `<!--` (after optional indentation) starts
//! an HTML comment block. The full line containing `-->` ends it (CommonMark §4.6).
//! Locations retain the original UTF-8 bytes, indentation and line endings for source mapping.
//! This locator does not parse Markdown containers or JavaScript/JSX.

use crate::{AnalysisCancellationToken, AnalysisCancelled};
use std::ops::{ControlFlow, Range};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FenceMarker {
    Backtick,
    Tilde,
    /// Legacy marker retained for existing delimiter consumers. The locator no longer emits it.
    Colon,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FenceDelimiter {
    marker: FenceMarker,
    len: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FenceDelimiterSpans {
    pub opening: Range<usize>,
    pub closing: Option<Range<usize>>,
}

impl FenceDelimiter {
    pub const fn new(marker: FenceMarker, len: usize) -> Self {
        Self { marker, len }
    }

    pub const fn marker(self) -> FenceMarker {
        self.marker
    }

    pub const fn marker_len(self) -> usize {
        self.len
    }

    const fn marker_byte(self) -> u8 {
        match self.marker {
            FenceMarker::Backtick => b'`',
            FenceMarker::Tilde => b'~',
            FenceMarker::Colon => b':',
        }
    }
}

/// Original byte ranges for one active Mermaid fence, including unfinished and empty bodies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorHostFence {
    pub fence: Range<usize>,
    pub body: Range<usize>,
    pub delimiter: FenceDelimiter,
    pub delimiter_spans: FenceDelimiterSpans,
}

/// Locates active Mermaid fences without parsing their bodies or constructing semantic facts.
pub fn locate_editor_host_fences_cancellable(
    text: &str,
    cancellation: &AnalysisCancellationToken,
) -> Result<Vec<EditorHostFence>, AnalysisCancelled> {
    let mut fences = Vec::new();
    match visit_editor_host_fences(
        text,
        cancellation,
        |_| ControlFlow::<std::convert::Infallible>::Continue(()),
        |fence| fences.push(fence),
    )? {
        ControlFlow::Continue(()) => Ok(fences),
        ControlFlow::Break(never) => match never {},
    }
}

struct ActiveFence {
    start: usize,
    body_start: usize,
    opening_marker: Range<usize>,
    opening: FenceOpening,
}

pub(crate) fn visit_editor_host_fences<B>(
    text: &str,
    cancellation: &AnalysisCancellationToken,
    mut visit_opening: impl FnMut(Range<usize>) -> ControlFlow<B>,
    mut visit: impl FnMut(EditorHostFence),
) -> Result<ControlFlow<B>, AnalysisCancelled> {
    let mut cursor = 0;
    let mut in_comment = false;
    let mut active: Option<ActiveFence> = None;
    while cursor < text.len() {
        cancellation.checkpoint()?;
        let line_end = next_line_end_cancellable(text, cursor, cancellation)?;
        let line = trim_line_ending(&text[cursor..line_end]);
        if let Some(fence) = &active {
            if let Some(closing) =
                matching_closing_fence_marker(line, fence.opening.delimiter, cancellation)?
            {
                if fence.opening.is_mermaid {
                    visit(EditorHostFence {
                        fence: fence.start..line_end,
                        body: fence.body_start..cursor,
                        delimiter: fence.opening.delimiter,
                        delimiter_spans: FenceDelimiterSpans {
                            opening: fence.opening_marker.clone(),
                            closing: Some(cursor + closing.start..cursor + closing.end),
                        },
                    });
                }
                active = None;
            }
        } else if in_comment || trim_fence_indent(line).is_some_and(|line| line.starts_with("<!--"))
        {
            in_comment = !contains_marker_cancellable(line, b"-->", cancellation)?;
        } else if let Some(opening) = fence_opening(line, cancellation)? {
            let marker_start = cursor + opening.marker_offset;
            let opening_marker = marker_start..marker_start + opening.delimiter.marker_len();
            if opening.is_mermaid
                && let ControlFlow::Break(value) = visit_opening(opening_marker.clone())
            {
                return Ok(ControlFlow::Break(value));
            }
            active = Some(ActiveFence {
                start: cursor,
                body_start: line_end,
                opening_marker,
                opening,
            });
        }
        cursor = line_end;
    }
    if let Some(fence) = active.filter(|fence| fence.opening.is_mermaid) {
        cancellation.checkpoint()?;
        visit(EditorHostFence {
            fence: fence.start..text.len(),
            body: fence.body_start..text.len(),
            delimiter: fence.opening.delimiter,
            delimiter_spans: FenceDelimiterSpans {
                opening: fence.opening_marker,
                closing: None,
            },
        });
    }
    cancellation.checkpoint()?;
    Ok(ControlFlow::Continue(()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FenceOpening {
    delimiter: FenceDelimiter,
    is_mermaid: bool,
    marker_offset: usize,
}

const FENCE_SCAN_CHECKPOINT_BYTES: usize = 4 * 1024;

fn contains_marker_cancellable(
    line: &str,
    marker: &[u8],
    cancellation: &AnalysisCancellationToken,
) -> Result<bool, AnalysisCancelled> {
    for (offset, window) in line.as_bytes().windows(marker.len()).enumerate() {
        if offset.is_multiple_of(FENCE_SCAN_CHECKPOINT_BYTES) {
            cancellation.checkpoint()?;
        }
        if window == marker {
            return Ok(true);
        }
    }
    cancellation.checkpoint()?;
    Ok(false)
}

fn fence_opening(
    line: &str,
    cancellation: &AnalysisCancellationToken,
) -> Result<Option<FenceOpening>, AnalysisCancelled> {
    cancellation.checkpoint()?;
    let Some(trimmed) = trim_fence_indent(line) else {
        return Ok(None);
    };
    let marker_offset = line.len() - trimmed.len();
    let Some(first) = trimmed.as_bytes().first().copied() else {
        return Ok(None);
    };
    let marker = match first {
        b'`' => FenceMarker::Backtick,
        b'~' => FenceMarker::Tilde,
        _ => return Ok(None),
    };
    let len = repeated_marker_len_cancellable(trimmed.as_bytes(), first, cancellation)?;
    if len < 3 {
        return Ok(None);
    }
    let info = &trimmed[len..];
    if marker == FenceMarker::Backtick && contains_marker_cancellable(info, b"`", cancellation)? {
        return Ok(None);
    }
    let rest = trim_start_whitespace_cancellable(info, cancellation)?;
    let language = "mermaid";
    let is_mermaid = rest
        .as_bytes()
        .get(..language.len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(language.as_bytes()))
        && rest
            .as_bytes()
            .get(language.len())
            .is_none_or(is_fence_space);
    cancellation.checkpoint()?;
    Ok(Some(FenceOpening {
        delimiter: FenceDelimiter::new(marker, len),
        is_mermaid,
        marker_offset,
    }))
}

fn matching_closing_fence_marker(
    line: &str,
    delimiter: FenceDelimiter,
    cancellation: &AnalysisCancellationToken,
) -> Result<Option<Range<usize>>, AnalysisCancelled> {
    cancellation.checkpoint()?;
    let Some(trimmed) = trim_fence_indent(line) else {
        return Ok(None);
    };
    let marker_offset = line.len() - trimmed.len();
    let len =
        repeated_marker_len_cancellable(trimmed.as_bytes(), delimiter.marker_byte(), cancellation)?;
    if len < delimiter.marker_len() {
        return Ok(None);
    }
    Ok(
        trim_start_whitespace_cancellable(&trimmed[len..], cancellation)?
            .is_empty()
            .then_some(marker_offset..marker_offset + len),
    )
}

fn trim_fence_indent(line: &str) -> Option<&str> {
    let mut spaces = 0;
    for (index, byte) in line.bytes().enumerate() {
        match byte {
            b' ' if spaces < 3 => spaces += 1,
            b' ' | b'\t' => return None,
            _ => return Some(&line[index..]),
        }
    }
    Some("")
}

fn repeated_marker_len_cancellable(
    bytes: &[u8],
    marker: u8,
    cancellation: &AnalysisCancellationToken,
) -> Result<usize, AnalysisCancelled> {
    let mut index = 0usize;
    let mut next_checkpoint = 0usize;
    while bytes.get(index) == Some(&marker) {
        if index >= next_checkpoint {
            cancellation.checkpoint()?;
            next_checkpoint = index.saturating_add(FENCE_SCAN_CHECKPOINT_BYTES);
        }
        index += 1;
    }
    cancellation.checkpoint()?;
    Ok(index)
}

fn trim_start_whitespace_cancellable<'a>(
    text: &'a str,
    cancellation: &AnalysisCancellationToken,
) -> Result<&'a str, AnalysisCancelled> {
    for (offset, byte) in text.as_bytes().iter().enumerate() {
        if offset.is_multiple_of(FENCE_SCAN_CHECKPOINT_BYTES) {
            cancellation.checkpoint()?;
        }
        if !is_fence_space(byte) {
            return Ok(&text[offset..]);
        }
    }
    cancellation.checkpoint()?;
    Ok("")
}

fn is_fence_space(byte: &u8) -> bool {
    matches!(byte, b' ' | b'\t')
}

fn trim_line_ending(line: &str) -> &str {
    line.strip_suffix("\r\n")
        .or_else(|| line.strip_suffix('\n'))
        .or_else(|| line.strip_suffix('\r'))
        .unwrap_or(line)
}

fn next_line_end_cancellable(
    source: &str,
    start: usize,
    cancellation: &AnalysisCancellationToken,
) -> Result<usize, AnalysisCancelled> {
    let bytes = source.as_bytes();
    let mut index = start;
    let mut next_checkpoint = start;
    while index < bytes.len() {
        if index >= next_checkpoint {
            cancellation.checkpoint()?;
            next_checkpoint = index.saturating_add(FENCE_SCAN_CHECKPOINT_BYTES);
        }
        match bytes[index] {
            b'\n' => return Ok(index + 1),
            b'\r' if bytes.get(index + 1) == Some(&b'\n') => return Ok(index + 2),
            b'\r' => return Ok(index + 1),
            _ => index += 1,
        }
    }
    Ok(source.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_fence_opening_marker_scan_observes_scheduled_cancellation() {
        let line = format!("{}mermaid", "`".repeat(32 * 1024));
        let cancellation = AnalysisCancellationToken::new();
        cancellation.cancel_after_checkpoints(2);
        assert!(matches!(
            fence_opening(&line, &cancellation),
            Err(AnalysisCancelled)
        ));
        assert!(cancellation.is_cancelled());
    }

    #[test]
    fn markdown_fence_opening_info_indent_scan_observes_scheduled_cancellation() {
        let line = format!("~~~{}mermaid", " ".repeat(32 * 1024));
        let cancellation = AnalysisCancellationToken::new();
        cancellation.cancel_after_checkpoints(4);
        assert!(matches!(
            fence_opening(&line, &cancellation),
            Err(AnalysisCancelled)
        ));
        assert!(cancellation.is_cancelled());
    }

    #[test]
    fn markdown_fence_closing_tail_scan_observes_scheduled_cancellation() {
        let line = format!("```{}", " ".repeat(32 * 1024));
        let cancellation = AnalysisCancellationToken::new();
        cancellation.cancel_after_checkpoints(4);
        assert!(matches!(
            matching_closing_fence_marker(
                &line,
                FenceDelimiter::new(FenceMarker::Backtick, 3),
                &cancellation,
            ),
            Err(AnalysisCancelled)
        ));
        assert!(cancellation.is_cancelled());
    }

    #[test]
    fn backtick_info_validation_observes_scheduled_cancellation() {
        let line = format!("```mermaid {}`", " ".repeat(32 * 1024));
        let cancellation = AnalysisCancellationToken::new();
        cancellation.cancel_after_checkpoints(4);
        assert_eq!(fence_opening(&line, &cancellation), Err(AnalysisCancelled));
    }

    #[test]
    fn host_comment_scan_observes_scheduled_cancellation() {
        let line = format!("<!--{}-->", "😀".repeat(32 * 1024));
        let cancellation = AnalysisCancellationToken::new();
        cancellation.cancel_after_checkpoints(2);
        assert_eq!(
            contains_marker_cancellable(&line, b"-->", &cancellation),
            Err(AnalysisCancelled)
        );
    }
}
