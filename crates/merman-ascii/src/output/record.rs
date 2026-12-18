//! Test fixtures for bounded serialization and exact resource accounting.

use crate::AsciiExtent;
use crate::AsciiSourceContext;
use crate::error::{AsciiError, Result};
use crate::operation::AsciiExecution;
use crate::options::TerminalWidthProfile;
use crate::resource::{AsciiResourceLimitId, ResourceContext};
use crate::text::display_width_with_profile;
use merman_ascii_core::output::{MeasuredOutput, OutputMetrics};
use merman_model::OperationPhase;
use serde::Serialize;
#[cfg(any(
    feature = "diagram-state",
    feature = "diagram-agentflow",
    feature = "diagram-gantt"
))]
use std::collections::HashMap;
use std::fmt::{self, Write as FmtWrite};
use std::io::{self, Write as IoWrite};
use unicode_segmentation::UnicodeSegmentation;

#[cfg_attr(
    not(feature = "all-diagrams"),
    allow(
        dead_code,
        reason = "Some diagram features use dynamic record writers instead of static RecordPart slices"
    )
)]
pub(super) enum RecordPart<'a> {
    Plain(&'a str),
    Quoted(&'a str),
}

pub(super) struct SemanticRecordWriter<'a> {
    output: String,
    pub(super) semantic_resources: ResourceContext,
    pub(super) emit_resources: ResourceContext,
    pub(super) candidate_resources: ResourceContext,
    pub(super) execution: AsciiExecution<'a>,
    pub(super) max_width: usize,
    pub(super) profile: TerminalWidthProfile,
    output_bytes: usize,
    document_cells: usize,
    max_line_width: usize,
    max_grapheme_bytes: usize,
    work: usize,
    line_count: usize,
}

impl<'a> SemanticRecordWriter<'a> {
    pub(super) fn new(
        execution: AsciiExecution<'a>,
        max_width: usize,
        profile: TerminalWidthProfile,
    ) -> Self {
        Self {
            output: String::new(),
            semantic_resources: execution.new_resource_context(OperationPhase::Semantic),
            emit_resources: execution.new_resource_context(OperationPhase::Emit),
            candidate_resources: execution.detached_resource_context(OperationPhase::Emit),
            execution,
            max_width,
            profile,
            output_bytes: 0,
            document_cells: 0,
            max_line_width: 0,
            max_grapheme_bytes: 0,
            work: 0,
            line_count: 0,
        }
    }

    pub(super) fn push(&mut self, line: impl AsRef<str>) -> Result<()> {
        let (mut width, mut has_content) = self.begin_line()?;
        let mut emit_resources = self.emit_resources.clone();
        crate::safe_text::visit_safe_line_fragments(
            &mut emit_resources,
            line.as_ref(),
            self.profile,
            |fragment, fragment_width, fragment_grapheme_bytes| {
                self.push_wrapped_fragment(
                    fragment,
                    fragment_width,
                    fragment_grapheme_bytes,
                    &mut width,
                    &mut has_content,
                )
            },
        )?;
        self.finish_line()
    }

    pub(super) fn push_path_parts(&mut self, parts: &[&str]) -> Result<()> {
        let (mut width, mut has_content) = self.begin_line()?;
        let mut emit_resources = self.emit_resources.clone();
        for part in parts {
            crate::safe_text::visit_safe_line_fragments(
                &mut emit_resources,
                part,
                self.profile,
                |fragment, fragment_width, fragment_grapheme_bytes| {
                    self.push_wrapped_fragment(
                        fragment,
                        fragment_width,
                        fragment_grapheme_bytes,
                        &mut width,
                        &mut has_content,
                    )
                },
            )?;
        }
        self.finish_line()
    }

    pub(super) fn push_quoted(&mut self, path: &str, value: &str) -> Result<()> {
        let (mut width, mut has_content) = self.begin_line()?;
        let mut prefix_resources = self.emit_resources.clone();
        for part in [path, ": "] {
            crate::safe_text::visit_safe_line_fragments(
                &mut prefix_resources,
                part,
                self.profile,
                |fragment, fragment_width, fragment_grapheme_bytes| {
                    self.push_wrapped_fragment(
                        fragment,
                        fragment_width,
                        fragment_grapheme_bytes,
                        &mut width,
                        &mut has_content,
                    )
                },
            )?;
        }

        let quoted_resources = self.emit_resources.clone();
        crate::safe_text::visit_quoted_terminal_text(value, &quoted_resources, |fragment| {
            let mut grapheme_count = 0usize;
            let mut fragment_grapheme_bytes = 0usize;
            for grapheme in fragment.graphemes(true) {
                grapheme_count = grapheme_count.saturating_add(1);
                fragment_grapheme_bytes = fragment_grapheme_bytes.max(grapheme.len());
            }
            quoted_resources.charge_layout_work(grapheme_count)?;
            self.push_wrapped_fragment(
                fragment,
                display_width_with_profile(fragment, self.profile),
                fragment_grapheme_bytes,
                &mut width,
                &mut has_content,
            )
        })?;
        self.finish_line()
    }

    /// Streams one already-safe plain text row through grapheme-level reflow without re-escaping.
    pub(super) fn push_reflowed_line(&mut self, line: &str) -> Result<()> {
        self.execution.checkpoint(OperationPhase::Emit)?;
        if self.line_count > 0 {
            self.push_fragment("\n", 1)?;
        }
        let mut width = 0usize;
        let mut has_content = false;
        for grapheme in line.graphemes(true) {
            self.emit_resources.charge_layout_work(1)?;
            let grapheme_width = display_width_with_profile(grapheme, self.profile);
            self.push_wrapped_fragment(
                grapheme,
                grapheme_width,
                grapheme.len(),
                &mut width,
                &mut has_content,
            )?;
        }
        self.finish_line()
    }

    pub(super) fn begin_line(&mut self) -> Result<(usize, bool)> {
        self.execution.checkpoint(OperationPhase::Semantic)?;
        if self.line_count > 0 {
            self.push_fragment("\n", 1)?;
        }
        Ok((0, false))
    }

    pub(super) fn push_wrapped_fragment(
        &mut self,
        fragment: &str,
        fragment_width: usize,
        fragment_grapheme_bytes: usize,
        width: &mut usize,
        has_content: &mut bool,
    ) -> Result<()> {
        self.execution
            .checkpoint_loop(OperationPhase::Emit, self.work)?;
        self.work = self.work.saturating_add(1);
        if *has_content
            && self
                .candidate_resources
                .checked_grid_add(*width, fragment_width)?
                > self.max_width
        {
            self.push_fragment("\n", 1)?;
            *width = 0;
        }
        let next_width = self
            .candidate_resources
            .checked_grid_add(*width, fragment_width)?;
        let next_document_cells = self
            .candidate_resources
            .checked_grid_add(self.document_cells, fragment_width)?;
        self.candidate_resources
            .check(AsciiResourceLimitId::MaxDocumentCells, next_document_cells)?;
        self.push_fragment(fragment, fragment_grapheme_bytes)?;
        *width = next_width;
        self.max_line_width = self.max_line_width.max(*width);
        self.max_grapheme_bytes = self.max_grapheme_bytes.max(fragment_grapheme_bytes);
        self.document_cells = next_document_cells;
        *has_content = true;
        Ok(())
    }

    pub(super) fn finish_line(&mut self) -> Result<()> {
        self.line_count = self
            .candidate_resources
            .checked_grid_add(self.line_count, 1)?;
        Ok(())
    }

    pub(super) fn admit_node(&self, depth: usize) -> Result<()> {
        self.semantic_resources.charge_layout_work(1)?;
        self.semantic_resources.check_nesting_depth(depth)
    }

    pub(super) fn push_fragment(&mut self, fragment: &str, grapheme_bytes: usize) -> Result<()> {
        self.candidate_resources
            .check(AsciiResourceLimitId::MaxGraphemeBytes, grapheme_bytes)?;
        let output_bytes = self
            .output_bytes
            .checked_add(fragment.len())
            .ok_or_else(|| {
                self.candidate_resources
                    .overflow(AsciiResourceLimitId::MaxOutputBytes)
            })?;
        self.candidate_resources
            .check(AsciiResourceLimitId::MaxOutputBytes, output_bytes)?;
        self.output
            .try_reserve(fragment.len())
            .map_err(|_| AsciiError::allocation_failed("ascii_semantic_fallback"))?;
        self.output.push_str(fragment);
        self.output_bytes = output_bytes;
        Ok(())
    }

    #[cfg_attr(
        not(feature = "all-diagrams"),
        allow(dead_code, reason = "Used by diagram-specific typed record emitters")
    )]
    pub(super) fn details(
        &mut self,
        scope: &str,
        build: impl FnOnce(&mut DetailRecord<'_, 'a>) -> Result<()>,
    ) -> Result<()> {
        let mut detail = DetailRecord {
            lines: self,
            scope,
            width: 0,
            has_content: false,
            opened: false,
        };
        build(&mut detail)?;
        detail.finish()
    }

    pub(super) fn finish(self) -> MeasuredOutput {
        let height = if self.output.is_empty() {
            0
        } else {
            self.output.bytes().filter(|byte| *byte == b'\n').count() + 1
        };
        MeasuredOutput::from_plain_metrics(
            self.output,
            OutputMetrics {
                extent: AsciiExtent::new(self.max_line_width, height),
                document_cells: self.document_cells,
                grapheme_bytes: self.max_grapheme_bytes,
                encoded_bytes: self.output_bytes,
            },
        )
    }
}

#[cfg_attr(
    not(feature = "all-diagrams"),
    allow(dead_code, reason = "Used by diagram-specific typed record emitters")
)]
pub(super) fn write_record(
    parts: &[RecordPart<'_>],
    lines: &mut SemanticRecordWriter<'_>,
) -> Result<()> {
    let mut record = RecordWriter::new(lines)?;
    for part in parts {
        let (text, quoted) = match part {
            RecordPart::Plain(text) => (*text, false),
            RecordPart::Quoted(text) => (*text, true),
        };
        record.text(text, quoted)?;
    }
    record.finish()
}

#[cfg_attr(
    not(feature = "all-diagrams"),
    allow(dead_code, reason = "Used by diagram-specific typed record emitters")
)]
pub(super) fn write_plain_record(text: &str, lines: &mut SemanticRecordWriter<'_>) -> Result<()> {
    write_record(&[RecordPart::Plain(text)], lines)
}

#[cfg_attr(
    not(feature = "all-diagrams"),
    allow(dead_code, reason = "Used by diagram-specific typed record emitters")
)]
pub(super) struct RecordWriter<'a, 'operation> {
    lines: &'a mut SemanticRecordWriter<'operation>,
    width: usize,
    has_content: bool,
}

#[cfg_attr(
    not(feature = "all-diagrams"),
    allow(dead_code, reason = "Used by diagram-specific typed record emitters")
)]
impl<'a, 'operation> RecordWriter<'a, 'operation> {
    pub(super) fn new(lines: &'a mut SemanticRecordWriter<'operation>) -> Result<Self> {
        let (width, has_content) = lines.begin_line()?;
        Ok(Self {
            lines,
            width,
            has_content,
        })
    }

    pub(super) fn finish(self) -> Result<()> {
        self.lines.finish_line()
    }

    pub(super) fn plain(&mut self, text: &str) -> Result<()> {
        self.text(text, false)
    }

    pub(super) fn quoted(&mut self, text: &str) -> Result<()> {
        self.text(text, true)
    }

    pub(super) fn opt_quoted(&mut self, value: Option<&str>) -> Result<()> {
        match value {
            Some(text) => self.text(text, true),
            None => self.text("null", false),
        }
    }

    pub(super) fn opt_bool(&mut self, value: Option<bool>) -> Result<()> {
        self.text(
            match value {
                Some(true) => "true",
                Some(false) => "false",
                None => "null",
            },
            false,
        )
    }

    pub(super) fn json_value<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        let mut sink = StreamingJsonSink::new(self);
        let result = serde_json::to_writer(&mut sink, value);
        if let Some(error) = sink.error.take() {
            return Err(error);
        }
        result.map_err(|_| AsciiError::UnsupportedFeature {
            diagram_type: "ascii",
            feature: "invalid serialized semantic value",
        })?;
        sink.finish()
    }

    pub(super) fn json_str(&mut self, value: &str) -> Result<()> {
        let mut sink = StreamingJsonSink::new(self);
        write_json_escaped_str(&mut sink, value)?;
        sink.finish()
    }

    pub(super) fn json_str_slice(&mut self, values: &[String]) -> Result<()> {
        let mut sink = StreamingJsonSink::new(self);
        sink.push_str("[")?;
        for (index, item) in values.iter().enumerate() {
            if index > 0 {
                sink.push_str(",")?;
            }
            write_json_escaped_str(&mut sink, item)?;
        }
        sink.push_str("]")?;
        sink.finish()
    }

    pub(super) fn json_usize_slice(&mut self, values: &[usize]) -> Result<()> {
        let mut sink = StreamingJsonSink::new(self);
        sink.push_str("[")?;
        let mut stack = StackStr::<24>::new();
        for (index, &item) in values.iter().enumerate() {
            if index > 0 {
                sink.push_str(",")?;
            }
            stack.clear();
            let _ = write!(&mut stack, "{item}");
            sink.push_str(stack.as_str())?;
        }
        sink.push_str("]")?;
        sink.finish()
    }

    pub(super) fn text(&mut self, text: &str, quoted: bool) -> Result<()> {
        let resources = self.lines.emit_resources.clone();
        let mut start = 0;
        let mut trailing_space = false;
        for (index, grapheme) in text.grapheme_indices(true) {
            resources.charge_layout_work(1)?;
            let end = index + grapheme.len();
            trailing_space = grapheme == " ";
            if trailing_space && end < text.len() {
                self.word(&text[start..end], quoted, start == 0, false, true)?;
                start = end;
            }
        }
        self.word(&text[start..], quoted, start == 0, true, trailing_space)
    }

    fn push_fragments_raw(&mut self, text: &str) -> Result<()> {
        let mut resources = self.lines.emit_resources.clone();
        crate::safe_text::visit_safe_line_fragments(
            &mut resources,
            text,
            self.lines.profile,
            |fragment, width, bytes| self.fragment(fragment, width, bytes),
        )
    }

    fn word(
        &mut self,
        text: &str,
        quoted: bool,
        first: bool,
        last: bool,
        trailing_space: bool,
    ) -> Result<()> {
        let mut resources = self.lines.emit_resources.clone();
        let mut word_width = usize::from(quoted && first) + usize::from(quoted && last);
        visit_record_text(
            &text[..text.len() - usize::from(trailing_space)],
            quoted,
            &mut resources,
            self.lines.profile,
            |_, width, _| {
                word_width = self
                    .lines
                    .candidate_resources
                    .checked_grid_add(word_width, width)?;
                Ok(())
            },
        )?;
        if self.has_content
            && word_width <= self.lines.max_width
            && self
                .lines
                .candidate_resources
                .checked_grid_add(self.width, word_width)?
                > self.lines.max_width
        {
            self.continue_line(word_width)?;
        }
        if quoted && first {
            self.fragment("\"", 1, 1)?;
        }
        visit_record_text(
            text,
            quoted,
            &mut resources,
            self.lines.profile,
            |fragment, width, bytes| self.fragment(fragment, width, bytes),
        )?;
        if quoted && last {
            self.fragment("\"", 1, 1)?;
        }
        Ok(())
    }

    fn continue_line(&mut self, next_width: usize) -> Result<()> {
        self.lines.push_fragment("\n", 1)?;
        self.width = 0;
        self.has_content = false;
        // Indentation is presentation only. Authored spaces are emitted independently.
        if next_width <= self.lines.max_width.saturating_sub(2) && self.lines.max_width > 2 {
            self.lines
                .push_wrapped_fragment("  ", 2, 1, &mut self.width, &mut self.has_content)?;
        }
        Ok(())
    }

    fn fragment(&mut self, fragment: &str, width: usize, bytes: usize) -> Result<()> {
        if self.has_content
            && self
                .lines
                .candidate_resources
                .checked_grid_add(self.width, width)?
                > self.lines.max_width
        {
            self.continue_line(width)?;
        }
        self.lines.push_wrapped_fragment(
            fragment,
            width,
            bytes,
            &mut self.width,
            &mut self.has_content,
        )
    }
}

/// Lazily opens `<scope> details: {...}` on the first emitted field and streams typed values
/// directly in compact JSON form without materializing an intermediate model JSON buffer.
#[cfg_attr(
    not(feature = "all-diagrams"),
    allow(dead_code, reason = "Used by diagram-specific typed record emitters")
)]
pub(super) struct DetailRecord<'a, 'operation> {
    lines: &'a mut SemanticRecordWriter<'operation>,
    scope: &'a str,
    width: usize,
    has_content: bool,
    opened: bool,
}

#[cfg_attr(
    not(feature = "all-diagrams"),
    allow(dead_code, reason = "Used by diagram-specific typed record emitters")
)]
impl<'a, 'operation> DetailRecord<'a, 'operation> {
    fn with_record(
        &mut self,
        f: impl FnOnce(&mut RecordWriter<'_, 'operation>) -> Result<()>,
    ) -> Result<()> {
        let (result, width, has_content) = {
            let mut record = RecordWriter {
                lines: self.lines,
                width: self.width,
                has_content: self.has_content,
            };
            let result = f(&mut record);
            (result, record.width, record.has_content)
        };
        self.width = width;
        self.has_content = has_content;
        result
    }

    fn open_field(&mut self, key: &str) -> Result<()> {
        if !self.opened {
            let (width, has_content) = self.lines.begin_line()?;
            self.width = width;
            self.has_content = has_content;
            self.opened = true;
            let scope = self.scope;
            self.with_record(|record| {
                record.text(scope, false)?;
                record.text(" details: {", false)
            })?;
        } else {
            self.with_record(|record| record.text(",", false))?;
        }
        self.with_record(|record| {
            record.text(key, false)?;
            record.text(":", false)
        })
    }

    pub(super) fn field_raw(&mut self, key: &str, raw: &str) -> Result<()> {
        self.open_field(key)?;
        self.with_record(|record| record.text(raw, false))
    }

    pub(super) fn field_bool(&mut self, key: &str, value: bool) -> Result<()> {
        self.field_raw(key, if value { "true" } else { "false" })
    }

    pub(super) fn field_opt_bool(&mut self, key: &str, value: Option<bool>) -> Result<()> {
        self.field_raw(
            key,
            match value {
                Some(true) => "true",
                Some(false) => "false",
                None => "null",
            },
        )
    }

    pub(super) fn field_opt_bool_some(&mut self, key: &str, value: Option<bool>) -> Result<()> {
        if let Some(value) = value {
            self.field_bool(key, value)?;
        }
        Ok(())
    }

    pub(super) fn field_int(&mut self, key: &str, value: impl fmt::Display) -> Result<()> {
        let mut buf = StackStr::<32>::new();
        let _ = write!(&mut buf, "{value}");
        self.field_raw(key, buf.as_str())
    }

    pub(super) fn field_opt_int(
        &mut self,
        key: &str,
        value: Option<impl fmt::Display>,
    ) -> Result<()> {
        match value {
            Some(value) => self.field_int(key, value),
            None => self.field_raw(key, "null"),
        }
    }

    pub(super) fn field_opt_int_some(
        &mut self,
        key: &str,
        value: Option<impl fmt::Display>,
    ) -> Result<()> {
        if let Some(value) = value {
            self.field_int(key, value)?;
        }
        Ok(())
    }

    pub(super) fn field_str(&mut self, key: &str, value: &str) -> Result<()> {
        self.open_field(key)?;
        self.with_record(|record| record.json_str(value))
    }

    pub(super) fn field_opt_str(&mut self, key: &str, value: Option<&str>) -> Result<()> {
        match value {
            Some(value) => self.field_str(key, value),
            None => self.field_raw(key, "null"),
        }
    }

    pub(super) fn field_opt_str_some(&mut self, key: &str, value: Option<&str>) -> Result<()> {
        if let Some(value) = value {
            self.field_str(key, value)?;
        }
        Ok(())
    }

    pub(super) fn field_str_slice(&mut self, key: &str, values: &[String]) -> Result<()> {
        self.open_field(key)?;
        self.with_record(|record| record.json_str_slice(values))
    }

    pub(super) fn field_usize_slice(&mut self, key: &str, values: &[usize]) -> Result<()> {
        self.open_field(key)?;
        self.with_record(|record| record.json_usize_slice(values))
    }

    pub(super) fn field_json<T: Serialize + ?Sized>(&mut self, key: &str, value: &T) -> Result<()> {
        self.open_field(key)?;
        self.with_record(|record| record.json_value(value))
    }

    pub(super) fn field_json_some<T: Serialize + ?Sized>(
        &mut self,
        key: &str,
        value: Option<&T>,
    ) -> Result<()> {
        if let Some(value) = value {
            self.field_json(key, value)?;
        }
        Ok(())
    }

    pub(super) fn field_source_config(
        &mut self,
        source: AsciiSourceContext<'_>,
        omit_empty_object: bool,
    ) -> Result<()> {
        let value = source.config.as_value();
        if omit_empty_object && value.as_object().is_some_and(|map| map.is_empty()) {
            return Ok(());
        }
        self.field_json("sourceConfig", value)
    }

    pub(super) fn field_source_title(
        &mut self,
        source: AsciiSourceContext<'_>,
        omit_null: bool,
    ) -> Result<()> {
        if omit_null && source.title.is_none() {
            return Ok(());
        }
        self.field_opt_str("sourceTitle", source.title)
    }

    fn finish(mut self) -> Result<()> {
        if !self.opened {
            return Ok(());
        }
        self.with_record(|record| record.text("}", false))?;
        self.lines.finish_line()
    }
}

#[cfg(any(
    feature = "diagram-state",
    feature = "diagram-agentflow",
    feature = "diagram-gantt"
))]
pub(super) fn sorted_map_entries<'a, V>(
    map: &'a HashMap<String, V>,
    resources: &ResourceContext,
) -> Result<Vec<(&'a str, &'a V)>> {
    resources.charge_layout_work(map.len())?;
    let mut entries = Vec::new();
    entries
        .try_reserve(map.len())
        .map_err(|_| AsciiError::allocation_failed("ascii_semantic_fallback"))?;
    for (key, value) in map {
        entries.push((key.as_str(), value));
    }
    entries.sort_unstable_by_key(|(lhs, _)| *lhs);
    Ok(entries)
}

#[cfg_attr(
    not(feature = "all-diagrams"),
    allow(dead_code, reason = "Used by diagram-specific typed record emitters")
)]
struct StreamingJsonSink<'a, 'b, 'operation> {
    record: &'a mut RecordWriter<'b, 'operation>,
    pending: String,
    pending_width: usize,
    in_oversized_word: bool,
    error: Option<AsciiError>,
}

#[cfg_attr(
    not(feature = "all-diagrams"),
    allow(dead_code, reason = "Used by diagram-specific typed record emitters")
)]
impl<'a, 'b, 'operation> StreamingJsonSink<'a, 'b, 'operation> {
    fn new(record: &'a mut RecordWriter<'b, 'operation>) -> Self {
        Self {
            record,
            pending: String::new(),
            pending_width: 0,
            in_oversized_word: false,
            error: None,
        }
    }

    fn push_str(&mut self, text: &str) -> Result<()> {
        self.record
            .lines
            .execution
            .checkpoint(OperationPhase::Semantic)?;
        self.record
            .lines
            .semantic_resources
            .charge_layout_work(text.len())?;
        if self.record.lines.max_width == usize::MAX {
            return self.record.text(text, false);
        }
        let max_width = self.record.lines.max_width;
        let mut rest = text;
        while !rest.is_empty() {
            if let Some(space_index) = rest.find(' ') {
                let word_with_space = &rest[..=space_index];
                let word_body = &rest[..space_index];
                if self.in_oversized_word {
                    if !word_body.is_empty() {
                        self.record.push_fragments_raw(word_body)?;
                    }
                    self.record.push_fragments_raw(" ")?;
                    self.in_oversized_word = false;
                } else {
                    self.append_pending(word_with_space)?;
                    self.flush_pending_as_word()?;
                }
                rest = &rest[space_index + 1..];
            } else {
                if self.in_oversized_word {
                    self.record.push_fragments_raw(rest)?;
                } else {
                    self.append_pending(rest)?;
                    if self.pending_width > max_width {
                        self.flush_pending_oversized()?;
                    }
                }
                break;
            }
        }
        Ok(())
    }

    fn append_pending(&mut self, chunk: &str) -> Result<()> {
        let projected = self
            .record
            .lines
            .output_bytes
            .checked_add(self.pending.len())
            .and_then(|bytes| bytes.checked_add(chunk.len()))
            .ok_or_else(|| {
                self.record
                    .lines
                    .candidate_resources
                    .overflow(AsciiResourceLimitId::MaxOutputBytes)
            })?;
        self.record
            .lines
            .candidate_resources
            .check(AsciiResourceLimitId::MaxOutputBytes, projected)?;
        self.pending
            .try_reserve(chunk.len())
            .map_err(|_| AsciiError::allocation_failed("ascii_semantic_fallback"))?;
        self.pending.push_str(chunk);
        self.pending_width = self
            .pending_width
            .saturating_add(display_width_with_profile(chunk, self.record.lines.profile));
        Ok(())
    }

    fn flush_pending_as_word(&mut self) -> Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let result = self.record.text(&self.pending, false);
        self.pending.clear();
        self.pending_width = 0;
        result
    }

    fn flush_pending_oversized(&mut self) -> Result<()> {
        if self.pending.is_empty() {
            self.in_oversized_word = true;
            return Ok(());
        }
        let result = self.record.push_fragments_raw(&self.pending);
        self.pending.clear();
        self.pending_width = 0;
        self.in_oversized_word = true;
        result
    }

    fn finish(mut self) -> Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        if self.in_oversized_word {
            self.flush_pending_oversized()
        } else {
            self.flush_pending_as_word()
        }
    }
}

impl IoWrite for StreamingJsonSink<'_, '_, '_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let Ok(text) = std::str::from_utf8(bytes) else {
            self.error = Some(AsciiError::UnsupportedFeature {
                diagram_type: "ascii",
                feature: "invalid serialized UTF-8 semantic value",
            });
            return Err(io::Error::other("non-UTF-8 serialized semantic chunk"));
        };
        if let Err(error) = self.push_str(text) {
            self.error = Some(error);
            return Err(io::Error::other("bounded ASCII semantic value rejected"));
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg_attr(
    not(feature = "all-diagrams"),
    allow(dead_code, reason = "Used by diagram-specific typed record emitters")
)]
fn write_json_escaped_str(sink: &mut StreamingJsonSink<'_, '_, '_>, value: &str) -> Result<()> {
    sink.push_str("\"")?;
    let mut chunk_start = 0usize;
    for (index, byte) in value.bytes().enumerate() {
        let escape = match byte {
            b'"' => "\\\"",
            b'\\' => "\\\\",
            0x08 => "\\b",
            0x0c => "\\f",
            b'\n' => "\\n",
            b'\r' => "\\r",
            b'\t' => "\\t",
            0x00..=0x1f => {
                if chunk_start < index {
                    sink.push_str(&value[chunk_start..index])?;
                }
                let mut buf = [0u8; 6];
                let hex = b"0123456789abcdef";
                buf[0] = b'\\';
                buf[1] = b'u';
                buf[2] = b'0';
                buf[3] = b'0';
                buf[4] = hex[(byte >> 4) as usize];
                buf[5] = hex[(byte & 0x0f) as usize];
                sink.push_str(std::str::from_utf8(&buf).expect("ASCII escape"))?;
                chunk_start = index + 1;
                continue;
            }
            _ => continue,
        };
        if chunk_start < index {
            sink.push_str(&value[chunk_start..index])?;
        }
        sink.push_str(escape)?;
        chunk_start = index + 1;
    }
    if chunk_start < value.len() {
        sink.push_str(&value[chunk_start..])?;
    }
    sink.push_str("\"")
}

#[cfg_attr(
    not(feature = "all-diagrams"),
    allow(dead_code, reason = "Used by diagram-specific typed record emitters")
)]
struct StackStr<const N: usize> {
    buf: [u8; N],
    len: usize,
}

#[cfg_attr(
    not(feature = "all-diagrams"),
    allow(dead_code, reason = "Used by diagram-specific typed record emitters")
)]
impl<const N: usize> StackStr<N> {
    const fn new() -> Self {
        Self {
            buf: [0; N],
            len: 0,
        }
    }

    fn clear(&mut self) {
        self.len = 0;
    }

    fn as_str(&self) -> &str {
        std::str::from_utf8(&self.buf[..self.len]).expect("ASCII formatted scalar")
    }
}

impl<const N: usize> FmtWrite for StackStr<N> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let bytes = s.as_bytes();
        let next = self.len.checked_add(bytes.len()).ok_or(fmt::Error)?;
        if next > N {
            return Err(fmt::Error);
        }
        self.buf[self.len..next].copy_from_slice(bytes);
        self.len = next;
        Ok(())
    }
}

fn visit_record_text(
    text: &str,
    quoted: bool,
    resources: &mut ResourceContext,
    profile: TerminalWidthProfile,
    mut visit: impl FnMut(&str, usize, usize) -> Result<()>,
) -> Result<()> {
    if !quoted {
        return crate::safe_text::visit_safe_line_fragments(resources, text, profile, visit);
    }
    crate::safe_text::visit_quoted_terminal_text(text, resources, |fragment| {
        if fragment == "\"" {
            return Ok(());
        }
        let mut grapheme_count = 0usize;
        let mut grapheme_bytes = 0usize;
        for grapheme in fragment.graphemes(true) {
            grapheme_count = grapheme_count.saturating_add(1);
            grapheme_bytes = grapheme_bytes.max(grapheme.len());
        }
        resources.charge_layout_work(grapheme_count)?;
        visit(
            fragment,
            display_width_with_profile(fragment, profile),
            grapheme_bytes,
        )
    })
}
