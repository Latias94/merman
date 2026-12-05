use std::{mem::size_of, sync::Arc};

use kurbo::Size;
use merman_model::OperationPhase;
use merman_render_core::{
    Result,
    entities::decode_svg_text_content_entities,
    paint_scene::{SceneColor, SceneFontFamily, SceneTextStyle},
    resources::{OperationWorkMeter, PreparedTextRetainedReservation},
    text::{
        FontStyle, ParsedCssFontStack, TextMeasurer, TextMetrics, TextStyle,
        html_wrap::{HtmlWhiteSpace, NormalizedHtmlText, plan_html_lines_with_measurer},
        line_break::mermaid_html_breaks_to_newlines,
        parse_css_font_stack, resolve_css_font_weight, trim_html_collapsible_ascii_whitespace,
    },
};

use super::{invalid, reserve_geometry, unsupported};

pub(super) struct Label {
    pub metrics: TextMetrics,
    pub lines: Vec<Line>,
    _retained: Option<PreparedTextRetainedReservation>,
}

impl Label {
    pub fn size(&self) -> Option<Size> {
        (!self.lines.is_empty()).then_some(Size::new(self.metrics.width, self.metrics.height))
    }
}

pub(super) struct Line {
    pub text: String,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

pub(super) struct LabelMeasure<'a> {
    measurer: &'a dyn TextMeasurer,
    style: TextStyle,
    families: ParsedCssFontStack,
    weight: Option<u16>,
    pub meter: &'a Arc<OperationWorkMeter>,
}

impl<'a> LabelMeasure<'a> {
    pub fn new(
        measurer: &'a dyn TextMeasurer,
        style: TextStyle,
        meter: &'a Arc<OperationWorkMeter>,
    ) -> Result<Self> {
        let family = style.font_family.as_deref().unwrap_or("sans-serif");
        meter.charge(1 + family.len())?;
        let families =
            parse_css_font_stack(family).ok_or_else(|| unsupported("flowchart-font-family"))?;
        let weight = style
            .font_weight
            .as_deref()
            .map(|weight| {
                resolve_css_font_weight(weight, 400)
                    .ok_or_else(|| unsupported("flowchart-font-weight"))
            })
            .transpose()?;
        Ok(Self {
            measurer,
            style,
            families,
            weight,
            meter,
        })
    }

    pub fn families(&self) -> impl ExactSizeIterator<Item = SceneFontFamily<'_>> {
        self.families.resolved_families().map(|(name, generic)| {
            generic.map_or(SceneFontFamily::Named(name), SceneFontFamily::Generic)
        })
    }

    pub fn scene_style<'b>(
        &self,
        families: &'b [SceneFontFamily<'b>],
        fill: SceneColor,
    ) -> SceneTextStyle<'b> {
        SceneTextStyle {
            families,
            size: self.style.font_size,
            style: FontStyle::Normal,
            weight: self.weight,
            fill,
        }
    }

    pub fn label(&self, source: &str, max_width: Option<f64>) -> Result<Label> {
        let meter = self.meter;
        meter.charge(1 + source.len())?;
        if merman_markup::plain::validate_label_controlled(source, meter.control())?.is_err() {
            return Err(unsupported("flowchart-rich-html"));
        }
        if source.contains(":fa-")
            && merman_render_core::text::replace_fontawesome_icons(source) != source
        {
            return Err(unsupported("flowchart-assets"));
        }
        if source
            .split_once("$$")
            .is_some_and(|(_, rest)| rest.contains("$$"))
        {
            return Err(unsupported("flowchart-math-labels"));
        }

        // Interpret only source-authored breaks. A decoded entity can spell a tag literally.
        let source = mermaid_html_breaks_to_newlines(source);
        let source = if source.contains("\\n") {
            std::borrow::Cow::Owned(source.replace("\\n", "\n"))
        } else {
            source
        };
        let visible = decode_svg_text_content_entities(&source);
        let mut lines = Vec::new();
        let mut y = 0.0;
        let mut width = 0.0_f64;
        let mut top = 0.0_f64;
        let mut bottom = 0.0_f64;
        let line_step = self.style.font_size * 1.1;
        if !trim_html_collapsible_ascii_whitespace(&visible).is_empty() {
            let normalized = NormalizedHtmlText::single_mode(&visible, HtmlWhiteSpace::PreLine);
            let wrapped = plan_html_lines_with_measurer(
                &normalized,
                max_width,
                None,
                &mut |candidate, _, _| {
                    meter.charge(1 + candidate.len())?;
                    let width = self
                        .measurer
                        .measure_svg_text_computed_length_px(candidate, &self.style);
                    meter.checkpoint(OperationPhase::Layout)?;
                    checked_metric(width)
                },
                &mut || meter.checkpoint(OperationPhase::Layout).map_err(Into::into),
            )?;
            reserve_geometry(&mut lines, wrapped.len())?;
            for row in wrapped {
                meter.charge(1 + row.text.len())?;
                if !row.text.is_empty() {
                    // PaintScene emits a plain text object for each measured row.
                    let row_width = self
                        .measurer
                        .measure_svg_raw_text_bbox_width_px(&row.text, &self.style);
                    let height = self
                        .measurer
                        .measure_svg_raw_text_bbox_height_px(&row.text, &self.style);
                    meter.checkpoint(OperationPhase::Layout)?;
                    let (row_width, height) = (checked_metric(row_width)?, checked_metric(height)?);
                    width = width.max(row_width);
                    top = top.min(y - height / 2.0);
                    bottom = bottom.max(y + height / 2.0);
                    lines.push(Line {
                        text: row.text,
                        y,
                        width: row_width,
                        height,
                    });
                }
                y += line_step;
            }
        }
        let midpoint = top.midpoint(bottom);
        for line in &mut lines {
            line.y -= midpoint;
        }
        let bytes = lines
            .iter()
            .try_fold(
                lines.capacity().saturating_mul(size_of::<Line>()),
                |bytes, row| bytes.checked_add(row.text.capacity()),
            )
            .ok_or_else(|| meter.arithmetic_overflow())?;
        let retained = if bytes == 0 {
            None
        } else {
            Some(meter.reserve_prepared_text_retained_bytes(bytes)?)
        };
        Ok(Label {
            metrics: TextMetrics {
                width,
                height: checked_metric(bottom - top)?,
                line_count: lines.len(),
            },
            lines,
            _retained: retained,
        })
    }
}

fn checked_metric(value: f64) -> Result<f64> {
    if value.is_finite() && value >= 0.0 {
        Ok(value)
    } else {
        Err(invalid("invalid lean Flowchart text metrics"))
    }
}
