use std::{ops::Range, sync::Arc};

use merman_model::OperationPhase;
use merman_render_core::{
    Result,
    entities::decode_svg_text_content_entities,
    resources::{OperationWorkMeter, PreparedTextRetainedReservation},
};

use super::invalid;

pub(super) struct RetainedRows {
    text: String,
    rows: Vec<Range<usize>>,
    _retained: PreparedTextRetainedReservation,
}

impl RetainedRows {
    pub(super) fn from_source_words(
        wrapped: &[Vec<String>],
        work: &Arc<OperationWorkMeter>,
    ) -> Result<Self> {
        let row_bytes = wrapped
            .iter()
            .flatten()
            .try_fold(0usize, |bytes, word| {
                bytes.checked_add(word.len().checked_add(1)?)
            })
            .ok_or_else(|| work.arithmetic_overflow())?;
        let mut text = String::new();
        text.try_reserve_exact(row_bytes)
            .map_err(|_| invalid("Flowchart compact label text capacity"))?;
        let mut rows = Vec::new();
        rows.try_reserve_exact(wrapped.len())
            .map_err(|_| invalid("Flowchart compact label rows capacity"))?;
        let retained = rows
            .capacity()
            .checked_mul(std::mem::size_of::<Range<usize>>())
            .and_then(|bytes| bytes.checked_add(text.capacity()))
            .ok_or_else(|| work.arithmetic_overflow())?;
        let retained = work.reserve_prepared_text_retained_bytes(retained)?;
        for (index, words) in wrapped.iter().enumerate() {
            if index.is_multiple_of(64) {
                work.checkpoint(OperationPhase::Emit)?;
            }
            let start = text.len();
            for (index, word) in words.iter().enumerate() {
                if index != 0 {
                    text.push(' ');
                }
                text.push_str(&decode_svg_text_content_entities(word));
            }
            rows.push(start..text.len());
        }
        Ok(Self {
            text,
            rows,
            _retained: retained,
        })
    }

    pub(super) fn len(&self) -> usize {
        self.rows.len()
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = &str> + '_ {
        self.rows.iter().map(|row| &self.text[row.clone()])
    }
}
