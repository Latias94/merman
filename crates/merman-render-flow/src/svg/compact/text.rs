use std::{ops::Range, sync::Arc};

use merman_model::OperationPhase;
use merman_render_core::{
    Result,
    entities::decode_svg_text_content_entities,
    resources::{OperationWorkMeter, PreparedTextRetainedReservation},
};

use super::invalid;

use merman_render_core::{
    math::NativeMathFallbackPolicy,
    paint_scene::{
        SceneBox, SceneItem, ScenePath, ScenePathCommand, SceneText, SceneTextAnchor,
        SceneTextBaseline, SceneTextStyle,
    },
    text::{line_break::split_mermaid_common_br_lines, svg_label::SVG_SOURCE_WORD_LINE_HEIGHT_EM},
};

use crate::svg_label::FlowchartSvgLabelOwner;

pub(super) struct MathLabel<'a> {
    items: Vec<(SceneItem<'a>, Range<usize>)>,
    commands: Vec<ScenePathCommand>,
    fallback: Vec<(String, SceneText<'a>)>,
    _retained: Option<PreparedTextRetainedReservation>,
}

impl<'a> MathLabel<'a> {
    pub(super) fn prepare(
        ctx: &super::FlowchartRenderCtx<'a>,
        owner: Option<FlowchartSvgLabelOwner>,
        source: &str,
        bounds: SceneBox,
        anchor: SceneTextAnchor,
        style: SceneTextStyle<'a>,
        (policy, work): (NativeMathFallbackPolicy, &Arc<OperationWorkMeter>),
    ) -> Result<Self> {
        let mut label = Self {
            items: Vec::new(),
            commands: Vec::new(),
            fallback: Vec::new(),
            _retained: None,
        };
        if let Some(prepared) = ctx
            .svg_label_sidecar
            .zip(owner)
            .and_then(|(sidecar, owner)| sidecar.compact_math(owner, source))
            .filter(|prepared| prepared.has_compact_parts())
        {
            let metrics = prepared.metrics();
            let x = if matches!(anchor, SceneTextAnchor::Middle) {
                bounds.x + (bounds.width - metrics.width) / 2.0
            } else {
                bounds.x
            };
            let y = bounds.y + (bounds.height - metrics.height) / 2.0;
            label.items = prepared.compact_scene(
                [x, y],
                (style, bounds),
                policy,
                &mut label.commands,
                work,
            )?;
        } else {
            let source = policy.unavailable_source(source, work)?;
            for (index, line) in split_mermaid_common_br_lines(&source)
                .into_iter()
                .enumerate()
            {
                work.charge_emit_work(1 + line.len().div_ceil(32))?;
                if line.trim().is_empty() {
                    continue;
                }
                let x = if matches!(anchor, SceneTextAnchor::Middle) {
                    bounds.x + bounds.width / 2.0
                } else {
                    bounds.x
                };
                label.fallback.push((
                    decode_svg_text_content_entities(line).into_owned(),
                    SceneText {
                        text: "",
                        position: [
                            x,
                            bounds.y + index as f64 * style.size * SVG_SOURCE_WORD_LINE_HEIGHT_EM,
                        ],
                        dy: style.size,
                        anchor,
                        baseline: SceneTextBaseline::Alphabetic,
                        style,
                        reserved_bounds: Some(bounds),
                    },
                ));
            }
            let bytes = label.fallback.iter().fold(
                label
                    .fallback
                    .capacity()
                    .saturating_mul(size_of::<(String, SceneText<'_>)>()),
                |bytes, (text, _)| bytes.saturating_add(text.capacity()),
            );
            if bytes != 0 {
                label._retained = Some(work.reserve_prepared_text_retained_bytes(bytes)?);
            }
        }
        Ok(label)
    }

    pub(super) fn len(&self) -> usize {
        self.items.len() + self.fallback.len()
    }

    pub(super) fn item(&self, index: usize) -> SceneItem<'_> {
        if let Some((item, range)) = self.items.get(index) {
            match item {
                SceneItem::Path(path) => SceneItem::Path(ScenePath {
                    commands: &self.commands[range.clone()],
                    ..*path
                }),
                item => *item,
            }
        } else {
            let (text, item) = &self.fallback[index - self.items.len()];
            SceneItem::Text(SceneText { text, ..*item })
        }
    }

    pub(super) fn items(&self) -> impl Iterator<Item = SceneItem<'_>> {
        (0..self.len()).map(|index| self.item(index))
    }
}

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
