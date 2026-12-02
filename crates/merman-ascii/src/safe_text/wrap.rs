use super::document::{document_allocation_error, try_write_fmt};
use super::encode::encoded_text_len_with_resources;
use super::framing::QuotedTerminalTextEvent;
use super::normalization::{
    NormalizedSegment, NormalizedSegmentKind, visible_escape, visit_normalized_segments,
};
use super::width::{grapheme_display_width, measured_graphemes};
use crate::Result;
use crate::color::AsciiColorMode;
use crate::options::TerminalWidthProfile;
use crate::resource::{AsciiResourceLimitId, AsciiResourcePolicy, ResourceContext};
use std::fmt;
use unicode_segmentation::UnicodeSegmentation;

const WRAPPED_CHECKPOINT_INTERVAL: usize = 64;

/// Core row-wrapping state machine shared across all ASCII wrapping paths:
/// - `BudgetedWrappedText` (prefixed streaming structured text)
/// - `NormalizedLabelPlan` (measured & materialized wrapped labels)
/// - `wrap_safe_lines` (direct convenience wrapper)
pub(super) struct SafeLineWrapper<S> {
    max_width: usize,
    policy: AsciiResourcePolicy,
    sink: S,
    preserve_empty_paragraphs: bool,
    ensure_nonempty_output: bool,
    paragraph_has_text: bool,
    in_word: bool,
    word_is_long: bool,
    word_width: usize,
    chunk_width: usize,
    line_width: usize,
    emitted_lines: usize,
    paragraph_start_line: usize,
}

pub(super) trait WrapRowSink {
    type Output;

    fn push_word_unit(&mut self, text: &str, width: usize) -> Result<()>;
    fn emit_word_chunk(&mut self, width: usize) -> Result<()>;
    fn append_word_to_line(&mut self, separator: bool) -> Result<()>;
    fn emit_line(&mut self, width: usize) -> Result<()>;
    fn emit_empty_line(&mut self) -> Result<()>;
    fn finish(self) -> Result<Self::Output>;
}

impl<S: WrapRowSink> SafeLineWrapper<S> {
    pub(super) fn new(
        max_width: usize,
        policy: AsciiResourcePolicy,
        preserve_empty_paragraphs: bool,
        ensure_nonempty_output: bool,
        sink: S,
    ) -> Self {
        Self {
            max_width: max_width.max(1),
            policy,
            sink,
            preserve_empty_paragraphs,
            ensure_nonempty_output,
            paragraph_has_text: false,
            in_word: false,
            word_is_long: false,
            word_width: 0,
            chunk_width: 0,
            line_width: 0,
            emitted_lines: 0,
            paragraph_start_line: 0,
        }
    }

    pub(super) fn sink_mut(&mut self) -> &mut S {
        &mut self.sink
    }

    pub(super) fn push_segment(
        &mut self,
        segment: NormalizedSegment<'_>,
        width_profile: TerminalWidthProfile,
    ) -> Result<()> {
        let mut buffer = [0u8; 10];
        let text = segment.text(&mut buffer);
        self.paragraph_has_text |= !text.is_empty();
        if matches!(segment.kind, NormalizedSegmentKind::Grapheme(grapheme) if grapheme.chars().all(char::is_whitespace))
        {
            return self.finish_word();
        }
        self.push_word_unit(text, segment.display_width(width_profile))
    }

    pub(super) fn push_word_unit(&mut self, text: &str, width: usize) -> Result<()> {
        self.paragraph_has_text |= !text.is_empty();
        self.in_word = true;
        let next_chunk_width = self
            .chunk_width
            .checked_add(width)
            .ok_or_else(|| self.policy.overflow(AsciiResourceLimitId::MaxDocumentCells))?;
        if next_chunk_width > self.max_width && self.chunk_width > 0 {
            if !self.word_is_long {
                self.flush_line()?;
                self.word_is_long = true;
            }
            self.emit_word_chunk()?;
        }
        self.sink.push_word_unit(text, width)?;
        self.chunk_width = self
            .chunk_width
            .checked_add(width)
            .ok_or_else(|| self.policy.overflow(AsciiResourceLimitId::MaxDocumentCells))?;
        self.word_width = self
            .word_width
            .checked_add(width)
            .ok_or_else(|| self.policy.overflow(AsciiResourceLimitId::MaxDocumentCells))?;
        Ok(())
    }

    pub(super) fn finish_word(&mut self) -> Result<()> {
        if !self.in_word {
            return Ok(());
        }
        if self.word_is_long || self.word_width > self.max_width {
            if !self.word_is_long {
                self.flush_line()?;
            }
            if self.chunk_width > 0 {
                self.emit_word_chunk()?;
            }
            self.line_width = 0;
        } else {
            let separator = self.line_width > 0;
            let needed = self
                .line_width
                .checked_add(usize::from(separator))
                .and_then(|w| w.checked_add(self.word_width))
                .ok_or_else(|| self.policy.overflow(AsciiResourceLimitId::MaxDocumentCells))?;
            if needed > self.max_width && self.line_width > 0 {
                self.flush_line()?;
            }
            let separator = self.line_width > 0;
            self.sink.append_word_to_line(separator)?;
            self.line_width = self
                .line_width
                .checked_add(usize::from(separator))
                .and_then(|w| w.checked_add(self.word_width))
                .ok_or_else(|| self.policy.overflow(AsciiResourceLimitId::MaxDocumentCells))?;
        }
        self.in_word = false;
        self.word_is_long = false;
        self.word_width = 0;
        self.chunk_width = 0;
        Ok(())
    }

    pub(super) fn finish_paragraph(&mut self, authored_break: bool) -> Result<()> {
        self.finish_word()?;
        self.flush_line()?;
        if self.emitted_lines == self.paragraph_start_line
            && (authored_break || self.preserve_empty_paragraphs && !self.paragraph_has_text)
        {
            self.emit_empty_line()?;
        }
        self.paragraph_has_text = false;
        self.paragraph_start_line = self.emitted_lines;
        Ok(())
    }

    pub(super) fn finish(mut self, trailing_authored_break: bool) -> Result<S::Output> {
        self.finish_paragraph(trailing_authored_break)?;
        if self.emitted_lines == 0 && self.ensure_nonempty_output {
            self.emit_empty_line()?;
        }
        self.sink.finish()
    }

    fn flush_line(&mut self) -> Result<()> {
        if self.line_width > 0 {
            let width = self.line_width;
            self.line_width = 0;
            self.record_emitted_line()?;
            self.sink.emit_line(width)?;
        }
        Ok(())
    }

    fn emit_word_chunk(&mut self) -> Result<()> {
        let width = self.chunk_width;
        self.chunk_width = 0;
        self.record_emitted_line()?;
        self.sink.emit_word_chunk(width)
    }

    fn emit_empty_line(&mut self) -> Result<()> {
        self.record_emitted_line()?;
        self.sink.emit_empty_line()
    }

    fn record_emitted_line(&mut self) -> Result<()> {
        self.emitted_lines = self
            .emitted_lines
            .checked_add(1)
            .ok_or_else(|| self.policy.overflow(AsciiResourceLimitId::MaxDocumentCells))?;
        Ok(())
    }
}

/// Wraps terminal-safe text into lines of at most `max_width` display columns in a single pass.
#[cfg(test)]
pub(crate) fn wrap_safe_lines(
    text: &str,
    max_width: usize,
    width_profile: TerminalWidthProfile,
    preserve_empty_paragraphs: bool,
) -> Vec<String> {
    struct VecSink {
        word: String,
        current: String,
        rows: Vec<String>,
    }

    impl WrapRowSink for VecSink {
        type Output = Vec<String>;

        fn push_word_unit(&mut self, text: &str, _width: usize) -> Result<()> {
            self.word.push_str(text);
            Ok(())
        }

        fn emit_word_chunk(&mut self, _width: usize) -> Result<()> {
            self.rows.push(std::mem::take(&mut self.word));
            Ok(())
        }

        fn append_word_to_line(&mut self, separator: bool) -> Result<()> {
            if separator {
                self.current.push(' ');
            }
            self.current.push_str(&self.word);
            self.word.clear();
            Ok(())
        }

        fn emit_line(&mut self, _width: usize) -> Result<()> {
            self.rows.push(std::mem::take(&mut self.current));
            Ok(())
        }

        fn emit_empty_line(&mut self) -> Result<()> {
            self.rows.push(String::new());
            Ok(())
        }

        fn finish(self) -> Result<Vec<String>> {
            Ok(self.rows)
        }
    }

    let policy = AsciiResourcePolicy::unbounded();
    let mut wrapper = SafeLineWrapper::new(
        max_width,
        policy,
        preserve_empty_paragraphs,
        false,
        VecSink {
            word: String::new(),
            current: String::new(),
            rows: Vec::new(),
        },
    );
    let _ = visit_normalized_segments(text, |segment| {
        match segment.kind {
            NormalizedSegmentKind::LineBreak => wrapper.finish_paragraph(false)?,
            _ => wrapper.push_segment(segment, width_profile)?,
        }
        Ok::<(), crate::AsciiError>(())
    });
    wrapper.finish(false).unwrap_or_default()
}

/// Single-pass streaming writer for one wrapped prefixed row inside [`super::BudgetedTextDocument`].
///
/// Materializes directly into local bounded rows inside a `ResourceContext::transaction`,
/// enforcing `MaxGraphemeBytes`, `MaxDocumentCells`, `MaxOutputBytes`, `MaxLayoutWorkUnits`,
/// `try_reserve`, and cancellation checkpoints incrementally. Any failure discards the local rows
/// and rolls back the transaction cleanly — zero dual-pass replay or FNV-1a fingerprinting.
pub(crate) struct BudgetedWrappedText<'prefix> {
    width_profile: TerminalWidthProfile,
    wrapper: SafeLineWrapper<BudgetedWrappedSink<'prefix>>,
}

struct BudgetedWrappedSink<'prefix> {
    resources: ResourceContext,
    width_profile: TerminalWidthProfile,
    color_mode: AsciiColorMode,
    first_prefix: &'prefix str,
    continuation_prefix: &'prefix str,
    encoded_bytes: usize,
    word: String,
    current: String,
    rows: Vec<(String, usize)>,
    first_prefix_width: usize,
    continuation_prefix_width: usize,
    steps: usize,
}

impl BudgetedWrappedSink<'_> {
    fn checkpoint_step(&mut self) -> Result<()> {
        if self.steps.is_multiple_of(WRAPPED_CHECKPOINT_INTERVAL) {
            self.resources.checkpoint()?;
        }
        self.steps = self.steps.wrapping_add(1);
        Ok(())
    }

    fn charge_output_bytes(&mut self, delta: usize) -> Result<()> {
        self.encoded_bytes = self.encoded_bytes.checked_add(delta).ok_or_else(|| {
            self.resources
                .overflow(AsciiResourceLimitId::MaxOutputBytes)
        })?;
        self.resources
            .check(AsciiResourceLimitId::MaxOutputBytes, self.encoded_bytes)
    }

    fn charge_output_text(&mut self, value: &str) -> Result<()> {
        let bytes = encoded_text_len_with_resources(value, self.color_mode, &self.resources)?;
        self.charge_output_bytes(bytes)
    }

    fn admit_prefix(&mut self, prefix: &str, separator: usize) -> Result<usize> {
        self.resources.checkpoint()?;
        self.resources.charge_layout_work(1)?;
        let mut width = 0usize;
        for grapheme in prefix.graphemes(true) {
            self.checkpoint_step()?;
            self.resources.charge_layout_work(1)?;
            self.resources.check_grapheme_bytes(grapheme.len())?;
            let gw = grapheme_display_width(grapheme, self.width_profile);
            self.resources.charge_document_cells(gw)?;
            width = self.resources.checked_grid_add(width, gw)?;
        }
        let prefix_bytes =
            encoded_text_len_with_resources(prefix, self.color_mode, &self.resources)?;
        let total = separator.checked_add(prefix_bytes).ok_or_else(|| {
            self.resources
                .overflow(AsciiResourceLimitId::MaxOutputBytes)
        })?;
        self.charge_output_bytes(total)?;
        Ok(width)
    }

    fn emit_prefixed_row(&mut self, mut content: String, content_width: usize) -> Result<()> {
        self.resources.checkpoint()?;
        let is_continuation = !self.rows.is_empty();
        let (prefix, prefix_width) = if is_continuation {
            let w = self.admit_prefix(self.continuation_prefix, 1)?;
            self.continuation_prefix_width = w;
            (self.continuation_prefix, w)
        } else {
            (self.first_prefix, self.first_prefix_width)
        };
        content
            .try_reserve(prefix.len())
            .map_err(|_| document_allocation_error())?;
        content.insert_str(0, prefix);
        let row_width = self
            .resources
            .checked_grid_add(prefix_width, content_width)?;
        self.rows
            .try_reserve(1)
            .map_err(|_| document_allocation_error())?;
        self.rows.push((content, row_width));
        Ok(())
    }
}

impl WrapRowSink for BudgetedWrappedSink<'_> {
    type Output = (Vec<(String, usize)>, usize);

    fn push_word_unit(&mut self, text: &str, width: usize) -> Result<()> {
        self.checkpoint_step()?;
        self.resources.charge_document_cells(width)?;
        self.charge_output_text(text)?;
        try_push_document_str(&mut self.word, text)
    }

    fn emit_word_chunk(&mut self, width: usize) -> Result<()> {
        let content = std::mem::take(&mut self.word);
        self.emit_prefixed_row(content, width)
    }

    fn append_word_to_line(&mut self, separator: bool) -> Result<()> {
        self.resources.checkpoint()?;
        if separator {
            self.resources.charge_document_cells(1)?;
            self.charge_output_text(" ")?;
            try_push_document_str(&mut self.current, " ")?;
        }
        try_push_document_str(&mut self.current, &self.word)?;
        self.word.clear();
        Ok(())
    }

    fn emit_line(&mut self, width: usize) -> Result<()> {
        let content = std::mem::take(&mut self.current);
        self.emit_prefixed_row(content, width)
    }

    fn emit_empty_line(&mut self) -> Result<()> {
        self.emit_prefixed_row(String::new(), 0)
    }

    fn finish(self) -> Result<Self::Output> {
        Ok((self.rows, self.encoded_bytes))
    }
}

impl<'prefix> BudgetedWrappedText<'prefix> {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn try_new(
        resources: ResourceContext,
        width_profile: TerminalWidthProfile,
        color_mode: AsciiColorMode,
        first_prefix: &'prefix str,
        continuation_prefix: &'prefix str,
        max_width: usize,
        base_output_bytes: usize,
        first_separator: usize,
    ) -> Result<Self> {
        let prefix_width = measure_wrapped_prefix_widths(
            first_prefix,
            continuation_prefix,
            width_profile,
            &resources,
        )?;
        let available = if prefix_width < max_width {
            max_width - prefix_width
        } else {
            max_width.max(1)
        };
        let policy = resources.policy();
        let mut sink = BudgetedWrappedSink {
            resources,
            width_profile,
            color_mode,
            first_prefix,
            continuation_prefix,
            encoded_bytes: base_output_bytes,
            word: String::new(),
            current: String::new(),
            rows: Vec::new(),
            first_prefix_width: 0,
            continuation_prefix_width: 0,
            steps: 0,
        };
        sink.resources.charge_layout_work(1)?;
        sink.first_prefix_width = sink.admit_prefix(first_prefix, first_separator)?;
        let wrapper = SafeLineWrapper::new(available, policy, false, true, sink);
        Ok(Self {
            width_profile,
            wrapper,
        })
    }

    pub(crate) fn push_str(&mut self, value: &str) -> Result<()> {
        visit_normalized_segments(value, |segment| {
            let sink = self.wrapper.sink_mut();
            sink.checkpoint_step()?;
            segment.check_grapheme_budget(&sink.resources)?;
            sink.resources.charge_layout_work(segment.layout_work())?;
            match segment.kind {
                NormalizedSegmentKind::LineBreak => self.wrapper.finish_paragraph(false),
                NormalizedSegmentKind::Grapheme(grapheme) => {
                    if grapheme.chars().all(char::is_whitespace) {
                        self.wrapper.finish_word()
                    } else {
                        self.wrapper.push_word_unit(
                            grapheme,
                            grapheme_display_width(grapheme, self.width_profile),
                        )
                    }
                }
                NormalizedSegmentKind::VisibleEscape(ch) => {
                    let mut buffer = [0u8; 10];
                    let escape = visible_escape(ch, &mut buffer);
                    self.wrapper.push_word_unit(escape, escape.len())
                }
            }
        })
    }

    pub(crate) fn write_fmt(&mut self, arguments: fmt::Arguments<'_>) -> Result<()> {
        try_write_fmt(arguments, |value| self.push_str(value))
    }

    pub(crate) fn push_quoted_text(&mut self, value: &str) -> Result<()> {
        super::framing::visit_quoted_terminal_text_with(value, |event| match event {
            QuotedTerminalTextEvent::SourceGrapheme(grapheme) => {
                let sink = self.wrapper.sink_mut();
                sink.checkpoint_step()?;
                sink.resources.charge_layout_work(1)?;
                sink.resources.check_grapheme_bytes(grapheme.len())
            }
            QuotedTerminalTextEvent::OutputFragment(fragment) => {
                self.push_atomic_normalized_fragment(fragment)
            }
        })
    }

    fn push_atomic_normalized_fragment(&mut self, value: &str) -> Result<()> {
        let mut normalized = String::new();
        let mut width = 0usize;
        visit_normalized_segments(value, |segment| {
            let sink = self.wrapper.sink_mut();
            sink.checkpoint_step()?;
            segment.check_grapheme_budget(&sink.resources)?;
            sink.resources.charge_layout_work(segment.layout_work())?;
            let mut buffer = [0u8; 10];
            let (text, seg_width) = match segment.kind {
                NormalizedSegmentKind::LineBreak => ("\\n", 2),
                _ => (
                    segment.text(&mut buffer),
                    segment.display_width(self.width_profile),
                ),
            };
            width = width.checked_add(seg_width).ok_or_else(|| {
                sink.resources
                    .overflow(AsciiResourceLimitId::MaxDocumentCells)
            })?;
            try_push_document_str(&mut normalized, text)
        })?;
        self.wrapper.push_word_unit(&normalized, width)
    }

    pub(super) fn finish(self) -> Result<(Vec<(String, usize)>, usize)> {
        self.wrapper.finish(false)
    }
}

fn measure_wrapped_prefix_widths(
    first_prefix: &str,
    continuation_prefix: &str,
    width_profile: TerminalWidthProfile,
    resources: &ResourceContext,
) -> Result<usize> {
    resources.checkpoint()?;
    let mut width = 0usize;
    let mut step = 0usize;
    for prefix in [first_prefix, continuation_prefix] {
        let mut prefix_width = 0usize;
        for grapheme in measured_graphemes(prefix, width_profile) {
            if step.is_multiple_of(WRAPPED_CHECKPOINT_INTERVAL) {
                resources.checkpoint()?;
            }
            step = step.wrapping_add(1);
            resources.charge_layout_work(1)?;
            prefix_width = prefix_width
                .checked_add(grapheme.width())
                .ok_or_else(|| resources.overflow(AsciiResourceLimitId::MaxDocumentCells))?;
        }
        width = width.max(prefix_width);
    }
    Ok(width)
}

fn try_push_document_str(output: &mut String, value: &str) -> Result<()> {
    output
        .try_reserve(value.len())
        .map_err(|_| document_allocation_error())?;
    output.push_str(value);
    Ok(())
}
