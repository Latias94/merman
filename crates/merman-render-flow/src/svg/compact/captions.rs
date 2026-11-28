use std::{ops::Range, sync::Arc};

use kurbo::Rect;
use merman_model::OperationPhase;
use merman_render_core::{
    LayoutLabel, Result,
    entities::decode_svg_text_content_entities,
    math::contains_delimited_math,
    paint_scene::{
        SceneColor, SceneItem, ScenePaint, SceneRect, SceneStroke, SceneTextAnchor,
        SceneTextBaseline, SceneTextRun, SceneTextRuns, SceneTextStyle,
    },
    resources::{OperationWorkMeter, PreparedTextRetainedReservation},
    text::{
        literal_label::FlowchartSvgWidthMode, svg_label::SVG_SOURCE_WORD_LINE_HEIGHT_EM,
        trim_html_collapsible_ascii_whitespace,
    },
};

use crate::{
    edge_labels::{
        adaptive_edge_label_ink,
        svg::{FLOWCHART_EDGE_LABEL_WRAP_WIDTH, flowchart_svg_edge_label_box},
    },
    graph::FlowchartHierarchyPlan,
    projection::FlowchartRenderEdgeRef,
    svg::render::edge_label::prepare_native_label_paint,
    svg_label::{FlowchartSvgLabelOwner, FlowchartSvgLabelRenderPlan},
};

use super::{
    FlowchartRenderCtx, admit_token, invalid, reserve, resolved_color, scene_box, solid_color,
    unsupported,
};

struct Caption {
    text: String,
    rows: Vec<Range<usize>>,
    position: [f64; 2],
    size: f64,
    ink: SceneColor,
    plate: Option<SceneRect>,
    _retained: PreparedTextRetainedReservation,
}

#[derive(Default)]
pub(super) struct Captions {
    captions: Vec<Caption>,
    row_count: usize,
    plate_count: usize,
    bounds: Option<Rect>,
}

impl Captions {
    pub(super) fn push(
        &mut self,
        ctx: &FlowchartRenderCtx<'_>,
        hierarchy: &FlowchartHierarchyPlan<'_>,
        edge: FlowchartRenderEdgeRef<'_>,
        label: Option<LayoutLabel>,
        work: &Arc<OperationWorkMeter>,
        elements: &mut usize,
    ) -> Result<Option<Rect>> {
        let Some(raw) = ctx
            .model
            .edge_label_for_occurrence(edge.key, edge.edge)
            .filter(|text| !trim_html_collapsible_ascii_whitespace(text).is_empty())
        else {
            return Ok(None);
        };
        admit_token(raw, work)?;
        if edge.edge.label_type.as_deref() == Some("markdown") || contains_delimited_math(raw) {
            return Err(unsupported(work, "flowchart-edge-label-text"));
        }
        let label = label.ok_or_else(|| unsupported(work, "flowchart-edge-label-placement"))?;
        if ![label.x, label.y, label.width, label.height]
            .into_iter()
            .all(f64::is_finite)
            || label.width <= 0.0
            || label.height <= 0.0
        {
            return Err(unsupported(work, "flowchart-edge-label-placement"));
        }
        let text_style = ctx.edge_style_plan.terminal_label_text_style(edge.key)?;
        let text = FlowchartSvgLabelRenderPlan::new_with_metrics_style(
            ctx.svg_label_sidecar,
            Some(FlowchartSvgLabelOwner::Edge(edge.key.semantic_index())),
            raw,
            ctx.measurer,
            ctx.text_style,
            text_style,
            Some(FLOWCHART_EDGE_LABEL_WRAP_WIDTH),
            true,
            FlowchartSvgWidthMode::Bbox,
        );
        if trim_html_collapsible_ascii_whitespace(text.plain_text()).is_empty() {
            return Ok(None);
        }
        let size = text_style.font_size;
        let text_bounds = flowchart_svg_edge_label_box(
            label.width,
            label.height,
            ctx.measurer
                .measure_svg_create_text_bbox_y_offset_px(text.plain_text(), text_style),
        );
        work.checkpoint(OperationPhase::Emit)?;
        let wrapped = text.wrapped_lines();
        work.checkpoint(OperationPhase::Emit)?;
        if wrapped.is_empty()
            || !size.is_finite()
            || size <= 0.0
            || !text_bounds.translate_y.is_finite()
        {
            return Err(unsupported(work, "flowchart-edge-label-metrics"));
        }

        let gap = Rect::from_center_size((label.x, label.y), (label.width, label.height));
        let native = prepare_native_label_paint(ctx, hierarchy, edge.key, &label, (0.0, 0.0))?;
        let default_ink = &ctx.compatibility.text_color;
        let edge_style = ctx.edge_style_plan.edge_for(edge.key)?;
        let (ink, plate) = if let Some(native) = native {
            let ink = adaptive_edge_label_ink(edge_style, Some(native.backdrop), default_ink)
                .unwrap_or(default_ink);
            let plate = native.backplate.map(|plate| SceneRect {
                bounds: scene_box(plate.bounds),
                radius: plate.radius,
                paint: ScenePaint {
                    fill: Some(solid_color(plate.fill)),
                    stroke: plate.stroke.map(|(color, width)| SceneStroke {
                        color: solid_color(color),
                        width,
                        dash: None,
                    }),
                },
            });
            (ink, plate)
        } else {
            let raw_fill = ctx.compatibility.edge_label_background.trim();
            let plate = if raw_fill.eq_ignore_ascii_case("none") {
                None
            } else {
                let mut fill = resolved_color(raw_fill, work)?;
                fill.alpha *= 0.5;
                (fill.alpha > 0.0).then_some(SceneRect {
                    bounds: scene_box(gap),
                    radius: 0.0,
                    paint: ScenePaint {
                        fill: Some(fill),
                        stroke: None,
                    },
                })
            };
            (default_ink.as_str(), plate)
        };
        let ink = resolved_color(ink, work)?;

        let extra = wrapped
            .len()
            .checked_add(1 + usize::from(plate.is_some()) + usize::from(self.captions.is_empty()))
            .ok_or_else(|| work.arithmetic_overflow())?;
        *elements = elements
            .checked_add(extra)
            .ok_or_else(|| work.arithmetic_overflow())?;
        work.preflight_svg_element_count(*elements, OperationPhase::Emit)?;
        work.charge_emit_work(extra)?;

        let row_bytes = wrapped
            .iter()
            .flatten()
            .try_fold(0usize, |bytes, word| {
                bytes.checked_add(word.len().checked_add(1)?)
            })
            .ok_or_else(|| work.arithmetic_overflow())?;
        let mut visible = String::new();
        visible
            .try_reserve_exact(row_bytes)
            .map_err(|_| invalid("Flowchart compact caption text capacity"))?;
        let mut rows = Vec::new();
        rows.try_reserve_exact(wrapped.len())
            .map_err(|_| invalid("Flowchart compact caption rows capacity"))?;
        let retained = rows
            .capacity()
            .checked_mul(std::mem::size_of::<Range<usize>>())
            .and_then(|bytes| bytes.checked_add(visible.capacity()))
            .ok_or_else(|| work.arithmetic_overflow())?;
        let retained = work.reserve_prepared_text_retained_bytes(retained)?;
        for (index, words) in wrapped.iter().enumerate() {
            if index.is_multiple_of(64) {
                work.checkpoint(OperationPhase::Emit)?;
            }
            let start = visible.len();
            for (index, word) in words.iter().enumerate() {
                if index != 0 {
                    visible.push(' ');
                }
                visible.push_str(&decode_svg_text_content_entities(word));
            }
            rows.push(start..visible.len());
        }
        self.row_count = self
            .row_count
            .checked_add(rows.len())
            .ok_or_else(|| work.arithmetic_overflow())?;
        self.plate_count += usize::from(plate.is_some());
        let bounds = plate.map_or(gap, |plate| {
            let bounds = plate.bounds;
            let outset = plate.paint.stroke.map_or(0.0, |stroke| stroke.width / 2.0);
            Rect::from_origin_size((bounds.x, bounds.y), (bounds.width, bounds.height))
                .inflate(outset, outset)
                .union(gap)
        });
        self.bounds = Some(self.bounds.map_or(bounds, |prior| prior.union(bounds)));
        reserve(&mut self.captions, 1)?;
        self.captions.push(Caption {
            text: visible,
            rows,
            position: [label.x, label.y + text_bounds.translate_y],
            size,
            ink,
            plate,
            _retained: retained,
        });
        Ok(Some(gap))
    }

    pub(super) fn bounds(&self) -> Option<Rect> {
        self.bounds
    }

    pub(super) fn runs(&self, work: &OperationWorkMeter) -> Result<Vec<SceneTextRun<'_>>> {
        if self.captions.is_empty() {
            return Ok(Vec::new());
        }
        work.charge_emit_work(self.row_count)?;
        let mut runs = Vec::new();
        reserve(&mut runs, self.row_count)?;
        for caption in &self.captions {
            for (index, row) in caption.rows.iter().enumerate() {
                if runs.len().is_multiple_of(64) {
                    work.checkpoint(OperationPhase::Emit)?;
                }
                let [left, top] = caption.position;
                runs.push(SceneTextRun {
                    text: &caption.text[row.clone()],
                    position: [
                        left,
                        top + index as f64 * SVG_SOURCE_WORD_LINE_HEIGHT_EM * caption.size,
                    ],
                    dy: caption.size,
                });
            }
        }
        Ok(runs)
    }

    pub(super) fn items<'a>(
        &self,
        runs: &'a [SceneTextRun<'a>],
        font: SceneTextStyle<'a>,
        work: &OperationWorkMeter,
    ) -> Result<Vec<SceneItem<'a>>> {
        if self.captions.is_empty() {
            return Ok(Vec::new());
        }
        let count = self
            .captions
            .len()
            .checked_add(self.plate_count)
            .ok_or_else(|| work.arithmetic_overflow())?;
        work.charge_emit_work(count)?;
        let mut items = Vec::new();
        reserve(&mut items, count)?;
        let mut start = 0;
        for (index, caption) in self.captions.iter().enumerate() {
            if index.is_multiple_of(64) {
                work.checkpoint(OperationPhase::Emit)?;
            }
            if let Some(plate) = caption.plate {
                items.push(SceneItem::Rect(plate));
            }
            let end = start + caption.rows.len();
            items.push(SceneItem::TextRuns(SceneTextRuns {
                runs: &runs[start..end],
                anchor: SceneTextAnchor::Middle,
                baseline: SceneTextBaseline::Alphabetic,
                style: SceneTextStyle {
                    size: caption.size,
                    fill: caption.ink,
                    ..font
                },
            }));
            start = end;
        }
        Ok(items)
    }
}
