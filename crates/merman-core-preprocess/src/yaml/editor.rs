use granit_parser::{Event, ScalarStyle, Span};
use merman_model::{OperationControl, OperationControlResult, SourceSpan};

use crate::scan::controlled::ControlledScanCheckpoints;

pub(super) struct ConfigSlot {
    key_end: usize,
    value_end: Option<usize>,
    first_comment: Option<usize>,
    complete: bool,
    safe: bool,
}

impl ConfigSlot {
    pub(super) fn after_key(
        input: &str,
        span: Span,
        style: ScalarStyle,
        name: &str,
    ) -> Option<Self> {
        if span.start.col() != 0
            || span.start.line() != span.end.line()
            || !matches!(
                style,
                ScalarStyle::Plain | ScalarStyle::SingleQuoted | ScalarStyle::DoubleQuoted
            )
            || !super::yaml_key_span_is_rewrite_safe(input, span, style, name)
        {
            return None;
        }
        let key_end = span.end.byte_offset()?;
        Some(Self {
            key_end,
            value_end: None,
            first_comment: None,
            complete: false,
            safe: true,
        })
    }

    pub(super) fn observe(&mut self, event: &Event<'_>, span: Span, nested: bool) {
        if self.complete || !self.safe {
            return;
        }
        match event {
            Event::Comment(..) => {
                if let Some(offset) = span.start.byte_offset() {
                    self.first_comment =
                        Some(self.first_comment.map_or(offset, |first| first.min(offset)));
                } else {
                    self.safe = false;
                }
                return;
            }
            Event::Alias(_) => self.safe = false,
            Event::Scalar(_, style, anchor, tag) => {
                self.safe &= *anchor == 0
                    && tag.is_none()
                    && !matches!(style, ScalarStyle::Literal | ScalarStyle::Folded)
                    && !(nested && span.is_empty());
            }
            Event::SequenceStart(_, anchor, tag) | Event::MappingStart(_, anchor, tag) => {
                self.safe &= *anchor == 0 && tag.is_none();
            }
            Event::SequenceEnd | Event::MappingEnd => {}
            _ => return,
        }
        if !span.is_empty() {
            if let Some(end) = span.end.byte_offset() {
                self.value_end = Some(self.value_end.map_or(end, |previous| previous.max(end)));
            } else {
                self.safe = false;
            }
        }
    }

    pub(super) fn reject_open_slot(&mut self) {
        if !self.complete {
            self.safe = false;
        }
    }

    pub(super) fn finish(&mut self) {
        self.complete = true;
    }

    pub(super) fn span_controlled(
        &self,
        input: &str,
        control: &OperationControl,
    ) -> OperationControlResult<Option<SourceSpan>> {
        if !self.complete || !self.safe {
            return Ok(None);
        }
        let Some(after_key) = input.get(self.key_end..) else {
            return Ok(None);
        };
        let mut checkpoints = ControlledScanCheckpoints::new(control)?;
        let mut start = self.key_end;
        for byte in after_key.bytes() {
            checkpoints.scanned(1)?;
            match byte {
                b' ' | b'\t' => start += 1,
                b':' => break,
                _ => return Ok(None),
            }
        }
        if input.as_bytes().get(start) != Some(&b':') {
            return Ok(None);
        }
        start += 1;
        let mut end = self.value_end.unwrap_or(start);
        if start > end || self.first_comment.is_some_and(|offset| offset < end) {
            return Ok(None);
        }
        let Some(suffix) = input.get(end..) else {
            return Ok(None);
        };
        for byte in suffix.bytes() {
            checkpoints.scanned(1)?;
            match byte {
                b' ' | b'\t' => end += 1,
                b'\n' | b'\r' => break,
                _ => return Ok(None),
            }
        }
        checkpoints.finish()?;
        Ok(Some(SourceSpan::new(start, end)))
    }
}
