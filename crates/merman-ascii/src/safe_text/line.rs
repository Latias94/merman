use super::document::try_write_fmt;
use super::encode::{encoded_text_len_with_resources, visit_html_escaped_text_with_checkpoint};
use super::framing::{QuotedTerminalTextEvent, visit_quoted_terminal_text_with};
use super::label::try_plan_normalized_label_lines;
use super::normalization::{
    NormalizedSegmentKind, visible_escape, visible_escape_len, visit_normalized_segments,
};
use super::width::grapheme_display_width;
use crate::Result;
use crate::color::AsciiColorMode;
use crate::error::AsciiError;
use crate::options::TerminalWidthProfile;
use crate::resource::{AsciiResourceLimitId, AsciiResourceLimitPhase, ResourceContext};
use merman_model::text::{
    DecodedHtmlFragment, visit_decoded_html_entity_fragments_with_checkpoints,
};
use std::fmt;
use unicode_segmentation::UnicodeSegmentation;

const LINE_CHECKPOINT_INTERVAL: usize = 64;

/// A bounded, single-line, terminal-safe string with cached display width.
///
/// Replaces the multi-pass `DeferredTextRegistry` / `ComposedTextPlan` machinery with a single
/// normalized UTF-8 `String` (~1B/ASCII char instead of ~104B/char) whose grapheme, output-byte,
/// layout-work, and allocation bounds are enforced incrementally during construction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SafeTextLine {
    text: String,
    width: usize,
}

impl SafeTextLine {
    pub(crate) const fn empty() -> Self {
        Self {
            text: String::new(),
            width: 0,
        }
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.text
    }

    pub(crate) const fn width(&self) -> usize {
        self.width
    }

    pub(crate) fn plain_bytes(&self) -> usize {
        self.text.len()
    }

    pub(crate) fn html_bytes(&self, resources: &ResourceContext) -> Result<usize> {
        encoded_text_len_with_resources(&self.text, AsciiColorMode::Html, resources)
    }

    /// Normalizes a single authored string into a bounded single-line `SafeTextLine`.
    pub(crate) fn try_from_raw(
        raw: &str,
        width_profile: TerminalWidthProfile,
        resources: &ResourceContext,
    ) -> Result<Self> {
        resources.transaction(|resources| {
            let mut builder = SafeLineBuilder::new(width_profile, resources);
            builder.push_normalized(raw)?;
            Ok(builder.finish())
        })
    }

    /// Decodes HTML entities and normalizes the resulting text into one bounded single-line
    /// `SafeTextLine`, returning `(line, projection_is_lossy)`.
    pub(crate) fn try_from_html_decoded(
        raw: &str,
        width_profile: TerminalWidthProfile,
        resources: &ResourceContext,
    ) -> Result<(Self, bool)> {
        resources.transaction(|resources| {
            if !raw.contains('&') {
                let line = Self::try_from_raw(raw, width_profile, resources)?;
                let lossy = line.text != raw;
                return Ok((line, lossy));
            }

            let mut decoded = String::new();
            let mut step = 0usize;
            resources.charge_layout_work(raw.len().max(1))?;
            visit_decoded_html_entity_fragments_with_checkpoints(
                raw,
                || resources.checkpoint(),
                |fragment| {
                    if step.is_multiple_of(LINE_CHECKPOINT_INTERVAL) {
                        resources.checkpoint()?;
                    }
                    step = step.wrapping_add(1);
                    let mut scalar_buf = [0u8; 4];
                    let text = match fragment {
                        DecodedHtmlFragment::Borrowed(slice) => slice,
                        DecodedHtmlFragment::Scalar(ch) => ch.encode_utf8(&mut scalar_buf),
                    };
                    if text.is_empty() {
                        return Ok::<(), AsciiError>(());
                    }
                    let next_len = decoded
                        .len()
                        .checked_add(text.len())
                        .ok_or_else(|| resources.overflow(AsciiResourceLimitId::MaxOutputBytes))?;
                    resources.check(AsciiResourceLimitId::MaxOutputBytes, next_len)?;
                    decoded
                        .try_reserve(text.len())
                        .map_err(|_| layout_allocation_failed())?;
                    decoded.push_str(text);
                    Ok(())
                },
            )?;
            let decoded_differs = decoded != raw;
            let line = Self::try_from_raw(&decoded, width_profile, resources)?;
            let lossy = decoded_differs || line.text != decoded;
            Ok((line, lossy))
        })
    }

    /// Concatenates borrowed raw fragments, then normalizes across fragment boundaries so a
    /// combining mark or joiner at a fragment edge cannot bypass grapheme limits or Zalgo caps.
    pub(crate) fn try_from_raw_fragments(
        width_profile: TerminalWidthProfile,
        resources: &ResourceContext,
        produce: impl FnOnce(&mut dyn FnMut(&str) -> Result<()>) -> Result<()>,
    ) -> Result<Self> {
        resources.transaction(|resources| {
            let mut raw = String::new();
            let mut step = 0usize;
            resources.charge_layout_work(1)?;
            produce(&mut |fragment| {
                if fragment.is_empty() {
                    return Ok(());
                }
                if step.is_multiple_of(LINE_CHECKPOINT_INTERVAL) {
                    resources.checkpoint()?;
                }
                step = step.wrapping_add(1);
                resources.charge_layout_work(fragment.len())?;
                let next_len = raw
                    .len()
                    .checked_add(fragment.len())
                    .ok_or_else(|| resources.overflow(AsciiResourceLimitId::MaxOutputBytes))?;
                resources.check(AsciiResourceLimitId::MaxOutputBytes, next_len)?;
                raw.try_reserve(fragment.len())
                    .map_err(|_| layout_allocation_failed())?;
                raw.push_str(fragment);
                Ok(())
            })?;
            Self::try_from_raw(&raw, width_profile, resources)
        })
    }

    /// Builds a structured `SafeTextLine` in a single streaming pass.
    pub(crate) fn try_build(
        width_profile: TerminalWidthProfile,
        resources: &ResourceContext,
        build: impl FnOnce(&mut SafeLineBuilder<'_>) -> Result<()>,
    ) -> Result<Self> {
        resources.transaction(|resources| {
            let mut builder = SafeLineBuilder::new(width_profile, resources);
            resources.charge_layout_work(1)?;
            build(&mut builder)?;
            Ok(builder.finish())
        })
    }

    /// Formats one length-framed authored disclosure line: `{prefix}{value.len()})="{escaped}"`.
    pub(crate) fn try_framed_value(
        prefix: &str,
        value: &str,
        width_profile: TerminalWidthProfile,
        resources: &ResourceContext,
    ) -> Result<Self> {
        Self::try_build(width_profile, resources, |builder| {
            builder.push_static(prefix)?;
            builder.push_decimal(value.len())?;
            builder.push_static(")=")?;
            builder.push_quoted_text(value)
        })
    }

    /// Concatenates already-normalized `SafeTextLine`s with checked allocation and bounds.
    pub(crate) fn try_concat(lines: &[&Self], resources: &ResourceContext) -> Result<Self> {
        resources.transaction(|resources| {
            let mut total_bytes = 0usize;
            let mut total_width = 0usize;
            for line in lines {
                total_bytes = total_bytes
                    .checked_add(line.text.len())
                    .ok_or_else(|| resources.overflow(AsciiResourceLimitId::MaxOutputBytes))?;
                total_width = resources.checked_grid_add(total_width, line.width)?;
            }
            resources.check(AsciiResourceLimitId::MaxOutputBytes, total_bytes)?;
            resources.charge_layout_work(total_bytes.max(1))?;
            let mut text = String::new();
            text.try_reserve_exact(total_bytes)
                .map_err(|_| layout_allocation_failed())?;
            for line in lines {
                text.push_str(&line.text);
            }
            Ok(Self {
                text,
                width: total_width,
            })
        })
    }

    /// Builds normalized label rows (optionally appending a framed authored disclosure row when
    /// normalization or trimming is lossy).
    pub(crate) fn try_label_lines_with_authored_disclosure(
        raw: &str,
        disclosure_prefix: Option<&str>,
        preserve_empty_authored: bool,
        width_profile: TerminalWidthProfile,
        resources: &ResourceContext,
    ) -> Result<Option<Vec<Self>>> {
        resources.transaction(|resources| {
            let Some(plan) =
                try_plan_normalized_label_lines(raw, width_profile, true, None, resources)?
            else {
                if let Some(prefix) = disclosure_prefix
                    && (preserve_empty_authored || !raw.is_empty())
                {
                    let mut lines = Vec::new();
                    lines
                        .try_reserve_exact(2)
                        .map_err(|_| layout_allocation_failed())?;
                    lines.push(Self::empty());
                    lines.push(Self::try_framed_value(
                        prefix,
                        raw,
                        width_profile,
                        resources,
                    )?);
                    return Ok(Some(lines));
                }
                return Ok(None);
            };
            let disclose = disclosure_prefix.filter(|_| plan.authored_projection_is_lossy());
            let materialized = plan.materialize(raw, resources)?;
            let (raw_lines, _max_width) = materialized.into_parts();
            let capacity = raw_lines
                .len()
                .checked_add(usize::from(disclose.is_some()))
                .ok_or_else(layout_allocation_failed)?;
            let mut lines = Vec::new();
            lines
                .try_reserve_exact(capacity)
                .map_err(|_| layout_allocation_failed())?;
            for row in raw_lines {
                let width = super::width::terminal_line_display_width(&row, width_profile);
                resources.check(AsciiResourceLimitId::MaxOutputBytes, row.len())?;
                lines.push(Self { text: row, width });
            }
            if let Some(prefix) = disclose {
                lines.push(Self::try_framed_value(
                    prefix,
                    raw,
                    width_profile,
                    resources,
                )?);
            }
            Ok(Some(lines))
        })
    }

    pub(crate) fn try_present_label_lines_with_authored_disclosure(
        raw: &str,
        disclosure_prefix: &str,
        width_profile: TerminalWidthProfile,
        resources: &ResourceContext,
    ) -> Result<Vec<Self>> {
        Self::try_label_lines_with_authored_disclosure(
            raw,
            Some(disclosure_prefix),
            true,
            width_profile,
            resources,
        )?
        .ok_or_else(layout_allocation_failed)
    }
}

/// Single-pass streaming builder for [`SafeTextLine`].
pub(crate) struct SafeLineBuilder<'a> {
    text: String,
    width: usize,
    width_profile: TerminalWidthProfile,
    resources: &'a ResourceContext,
    steps: usize,
}

impl<'a> SafeLineBuilder<'a> {
    fn new(width_profile: TerminalWidthProfile, resources: &'a ResourceContext) -> Self {
        Self {
            text: String::new(),
            width: 0,
            width_profile,
            resources,
            steps: 0,
        }
    }

    fn checkpoint_step(&mut self) -> Result<()> {
        if self.steps.is_multiple_of(LINE_CHECKPOINT_INTERVAL) {
            self.resources.checkpoint()?;
        }
        self.steps = self.steps.wrapping_add(1);
        Ok(())
    }

    fn append_checked(&mut self, fragment: &str, display_width: usize) -> Result<()> {
        if fragment.is_empty() {
            return Ok(());
        }
        let next_bytes = self.text.len().checked_add(fragment.len()).ok_or_else(|| {
            self.resources
                .overflow(AsciiResourceLimitId::MaxOutputBytes)
        })?;
        self.resources
            .check(AsciiResourceLimitId::MaxOutputBytes, next_bytes)?;
        self.width = self.resources.checked_grid_add(self.width, display_width)?;
        self.text
            .try_reserve(fragment.len())
            .map_err(|_| layout_allocation_failed())?;
        self.text.push_str(fragment);
        Ok(())
    }

    /// Appends an already terminal-safe renderer literal (must not contain raw control chars or `\n`).
    pub(crate) fn push_static(&mut self, value: &str) -> Result<()> {
        self.checkpoint_step()?;
        self.resources.charge_layout_work(value.len().max(1))?;
        let width = super::width::terminal_line_display_width(value, self.width_profile);
        self.append_checked(value, width)
    }

    /// Appends an unsigned decimal integer.
    pub(crate) fn push_decimal(&mut self, value: usize) -> Result<()> {
        let mut buffer = [0u8; usize::MAX.ilog10() as usize + 1];
        let mut remaining = value;
        let mut start = buffer.len();
        loop {
            start -= 1;
            buffer[start] = b'0' + (remaining % 10) as u8;
            remaining /= 10;
            if remaining == 0 {
                break;
            }
        }
        let digits =
            std::str::from_utf8(&buffer[start..]).map_err(|_| layout_allocation_failed())?;
        self.resources.charge_layout_work(digits.len())?;
        self.append_checked(digits, digits.len())
    }

    /// Appends arbitrary untrusted text normalized onto a single terminal line.
    pub(crate) fn push_normalized(&mut self, raw: &str) -> Result<()> {
        self.resources.charge_layout_work(1)?;
        visit_normalized_segments(raw, |segment| {
            self.checkpoint_step()?;
            if matches!(segment.kind, NormalizedSegmentKind::LineBreak) {
                self.resources
                    .check_grapheme_bytes(segment.source_grapheme_bytes)?;
                let len = visible_escape_len('\n');
                self.resources.charge_layout_work(len)?;
                let mut buffer = [0u8; 10];
                let escaped = visible_escape('\n', &mut buffer);
                return self.append_checked(escaped, len);
            }
            segment.check_grapheme_budget(self.resources)?;
            self.resources.charge_layout_work(segment.layout_work())?;
            let width = segment.display_width(self.width_profile);
            let mut buffer = [0u8; 10];
            let text = segment.text(&mut buffer);
            self.append_checked(text, width)
        })
    }

    /// Appends an injective, terminal-safe quoted representation of arbitrary authored text.
    pub(crate) fn push_quoted_text(&mut self, raw: &str) -> Result<()> {
        visit_quoted_terminal_text_with(raw, |event| match event {
            QuotedTerminalTextEvent::SourceGrapheme(grapheme) => {
                self.checkpoint_step()?;
                self.resources.charge_layout_work(1)?;
                self.resources.check_grapheme_bytes(grapheme.len())
            }
            QuotedTerminalTextEvent::OutputFragment(fragment) => {
                self.checkpoint_step()?;
                self.resources.charge_layout_work(fragment.len().max(1))?;
                let width = super::width::terminal_line_display_width(fragment, self.width_profile);
                self.append_checked(fragment, width)
            }
        })
    }

    /// Appends a quoted representation of an already-normalized [`SafeTextLine`], preserving the
    /// exact quoting semantics of `DeferredTextPart::QuotedLine`.
    pub(crate) fn push_quoted_line(&mut self, line: &SafeTextLine) -> Result<()> {
        self.push_static("\"")?;
        for grapheme in line.as_str().graphemes(true) {
            self.checkpoint_step()?;
            self.resources.charge_layout_work(grapheme.len().max(1))?;
            if !grapheme
                .chars()
                .any(|ch| ch == '\\' || ch == '"' || (ch != ' ' && ch.is_whitespace()))
            {
                let width = grapheme_display_width(grapheme, self.width_profile);
                self.append_checked(grapheme, width)?;
                continue;
            }
            for ch in grapheme.chars() {
                match ch {
                    '\\' => self.append_checked("\\\\", 2)?,
                    '"' => self.append_checked("\\\"", 2)?,
                    ' ' => self.append_checked(" ", 1)?,
                    '\t' => self.append_checked("\\t", 2)?,
                    '\n' => self.append_checked("\\n", 2)?,
                    '\r' => self.append_checked("\\r", 2)?,
                    ch if ch.is_whitespace() => {
                        let mut buffer = [0u8; 10];
                        let escaped = visible_escape(ch, &mut buffer);
                        self.append_checked(escaped, escaped.len())?;
                    }
                    ch => {
                        let mut buffer = [0u8; 4];
                        let s = ch.encode_utf8(&mut buffer);
                        let width = grapheme_display_width(s, self.width_profile);
                        self.append_checked(s, width)?;
                    }
                }
            }
        }
        self.push_static("\"")
    }

    #[allow(dead_code)]
    pub(crate) fn write_fmt(&mut self, arguments: fmt::Arguments<'_>) -> Result<()> {
        try_write_fmt(arguments, |fragment| self.push_normalized(fragment))
    }

    fn finish(self) -> SafeTextLine {
        SafeTextLine {
            text: self.text,
            width: self.width,
        }
    }
}

/// Computes HTML-escaped byte length for a string while checkpointing cancellation.
#[allow(dead_code)]
pub(super) fn checked_html_bytes(value: &str, resources: &ResourceContext) -> Result<usize> {
    let mut bytes = 0usize;
    let mut step = 0usize;
    visit_html_escaped_text_with_checkpoint(
        value,
        || {
            if step.is_multiple_of(LINE_CHECKPOINT_INTERVAL) {
                resources.checkpoint()?;
            }
            step = step.wrapping_add(1);
            Ok(())
        },
        |fragment| {
            bytes = bytes
                .checked_add(fragment.len())
                .ok_or_else(|| resources.overflow(AsciiResourceLimitId::MaxOutputBytes))?;
            Ok(())
        },
    )?;
    Ok(bytes)
}

fn layout_allocation_failed() -> AsciiError {
    AsciiError::allocation_failed(AsciiResourceLimitPhase::LayoutWork.as_str())
}
