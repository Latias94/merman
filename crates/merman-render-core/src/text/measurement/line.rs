//! Ergonomic single-line host text-measurement adapter over the 23-operation host protocol.

use std::borrow::Cow;
use std::sync::Arc;

use merman_model::OperationControl;

use super::super::{
    DeterministicTextMeasurer, TextMetrics, TextStyle, WrapMode, split_mermaid_common_br_lines,
    trim_end_html_collapsible_ascii_whitespace, trim_html_collapsible_ascii_whitespace,
    try_measure_wrapped_text_with_line_metrics,
};
use super::{
    HostMeasurementResult, HostTextMeasurement, HostTextMeasurementError,
    HostTextMeasurementRequest, HostTextMeasurer, TextMeasurementOperation,
};

/// Single-line font-shaped metrics supplied by a host text shaper (for example HarfBuzz,
/// CoreText, DirectWrite, or a custom CJK layout engine).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LineTextMetrics {
    /// Horizontal advance width in CSS pixels.
    pub width: f64,
    /// Optional tight visual ink width in CSS pixels. Defaults to [`Self::width`].
    pub ink_width: Option<f64>,
    /// Optional ascender distance above the alphabetic baseline in CSS pixels (non-negative).
    /// Defaults to `style.font_size * 0.8`.
    pub ascent: Option<f64>,
    /// Optional descender distance below the alphabetic baseline in CSS pixels (non-negative).
    /// Defaults to `style.font_size * 0.2`.
    pub descent: Option<f64>,
    /// Optional explicit HTML line-box height in CSS pixels. Defaults to `style.font_size * 1.5`.
    pub line_height: Option<f64>,
}

impl LineTextMetrics {
    /// Constructs line metrics from a shaped horizontal advance width in CSS pixels, deriving
    /// vertical extents proportionally from [`TextStyle::font_size`].
    pub const fn from_width(width: f64) -> Self {
        Self {
            width,
            ink_width: None,
            ascent: None,
            descent: None,
            line_height: None,
        }
    }

    /// Constructs line metrics from explicit advance width, ascent, and descent in CSS pixels.
    pub const fn new(width: f64, ascent: f64, descent: f64) -> Self {
        Self {
            width,
            ink_width: None,
            ascent: Some(ascent),
            descent: Some(descent),
            line_height: None,
        }
    }

    /// Sets a tight visual ink width distinct from the horizontal advance [`Self::width`].
    pub const fn with_ink_width(mut self, ink_width: f64) -> Self {
        self.ink_width = Some(ink_width);
        self
    }

    /// Sets an explicit HTML line-box height in CSS pixels.
    pub const fn with_line_height(mut self, line_height: f64) -> Self {
        self.line_height = Some(line_height);
        self
    }

    fn resolve(self, style: &TextStyle) -> Result<ResolvedLineMetrics, HostTextMeasurementError> {
        if !(self.width.is_finite() && self.width >= 0.0) {
            return Err(HostTextMeasurementError::invalid_value(
                "line text measurer returned a non-finite or negative width",
            ));
        }
        let font_size = style.font_size;
        if !(font_size.is_finite() && font_size >= 0.0) {
            return Err(HostTextMeasurementError::invalid_value(
                "cannot resolve line metrics for a non-finite or negative font_size",
            ));
        }
        let ink_width = match self.ink_width {
            Some(value) if value.is_finite() && value >= 0.0 => value,
            Some(_) => {
                return Err(HostTextMeasurementError::invalid_value(
                    "line text measurer returned a non-finite or negative ink_width",
                ));
            }
            None => self.width,
        };
        let ascent = match self.ascent {
            Some(value) if value.is_finite() && value >= 0.0 => value,
            Some(_) => {
                return Err(HostTextMeasurementError::invalid_value(
                    "line text measurer returned a non-finite or negative ascent",
                ));
            }
            None => font_size * 0.8,
        };
        let descent = match self.descent {
            Some(value) if value.is_finite() && value >= 0.0 => value,
            Some(_) => {
                return Err(HostTextMeasurementError::invalid_value(
                    "line text measurer returned a non-finite or negative descent",
                ));
            }
            None => font_size * 0.2,
        };
        let box_height = ascent + descent;
        if !(ascent.is_finite() && descent.is_finite() && box_height.is_finite()) {
            return Err(HostTextMeasurementError::invalid_value(
                "line text measurer produced a non-finite vertical box height",
            ));
        }
        let html_line_height = match self.line_height {
            Some(value) if value.is_finite() && value >= 0.0 => value,
            Some(_) => {
                return Err(HostTextMeasurementError::invalid_value(
                    "line text measurer returned a non-finite or negative line_height",
                ));
            }
            None => font_size * 1.5,
        };
        if !html_line_height.is_finite() {
            return Err(HostTextMeasurementError::invalid_value(
                "line text measurer produced a non-finite HTML line height",
            ));
        }
        Ok(ResolvedLineMetrics {
            width: self.width,
            ink_width,
            ascent,
            descent,
            box_height,
            html_line_height,
        })
    }
}

#[derive(Debug, Clone, Copy)]
struct ResolvedLineMetrics {
    width: f64,
    ink_width: f64,
    ascent: f64,
    descent: f64,
    box_height: f64,
    html_line_height: f64,
}

/// Simplified single-line host text measurer adapted automatically across the
/// [`TextMeasurementOperation`] protocol (wrapping, SVG bboxes, HTML line boxes, horizontal
/// extents, and computed lengths).
///
/// Operations whose SVG DOM baseline semantics cannot be reconstructed accurately from single-line
/// horizontal and ascender/descender metrics alone (`CreateTextBBoxYOffset`,
/// `CreateTextMiddleBBoxYOffset`, `RawBBoxYOffset`, `RawMiddleBBoxYOffset`,
/// `RawHangingBBoxYOffset`) are left unhandled (`Ok(None)`) so Merman's calibrated fallback profile
/// supplies them.
///
/// Returning `None` declines measurement for that string and falls back cleanly to the configured
/// fallback profile (by default [`crate::text::DeterministicTextMeasurer`]). Returning invalid
/// non-finite or negative values is reported as [`super::HostFallbackReason::Invalid`].
pub trait LineTextMeasurer: Send + Sync {
    fn measure_line(&self, text: &str, style: &TextStyle) -> Option<LineTextMetrics>;
}

impl<M: LineTextMeasurer + ?Sized> LineTextMeasurer for Arc<M> {
    fn measure_line(&self, text: &str, style: &TextStyle) -> Option<LineTextMetrics> {
        (**self).measure_line(text, style)
    }
}

impl<M: LineTextMeasurer + ?Sized> LineTextMeasurer for Box<M> {
    fn measure_line(&self, text: &str, style: &TextStyle) -> Option<LineTextMetrics> {
        (**self).measure_line(text, style)
    }
}

/// Wraps a `Fn(&str, &TextStyle) -> Option<f64>` width callback as a [`LineTextMeasurer`].
pub struct LineWidthFn<F>(pub F);

impl<F> LineTextMeasurer for LineWidthFn<F>
where
    F: Fn(&str, &TextStyle) -> Option<f64> + Send + Sync,
{
    fn measure_line(&self, text: &str, style: &TextStyle) -> Option<LineTextMetrics> {
        (self.0)(text, style).map(LineTextMetrics::from_width)
    }
}

/// Adapts a [`LineTextMeasurer`] onto the full [`HostTextMeasurer`] 23-operation protocol.
pub struct LineTextMeasurerAdapter<M> {
    inner: M,
}

impl<M: LineTextMeasurer> LineTextMeasurerAdapter<M> {
    pub fn new(inner: M) -> Self {
        Self { inner }
    }

    pub fn inner(&self) -> &M {
        &self.inner
    }

    fn resolve_line(
        &self,
        text: &str,
        style: &TextStyle,
        control: &OperationControl,
    ) -> Result<Option<ResolvedLineMetrics>, HostTextMeasurementError> {
        control
            .checkpoint()
            .map_err(|err| HostTextMeasurementError::new(err.to_string()))?;
        match self.inner.measure_line(text, style) {
            Some(metrics) => metrics.resolve(style).map(Some),
            None => Ok(None),
        }
    }
}

enum LineEvalError {
    Declined,
    Failed(HostTextMeasurementError),
}

fn normalize_non_wrapping_text<'a>(
    operation: TextMeasurementOperation,
    text: &'a str,
    wrap_mode: WrapMode,
) -> Cow<'a, str> {
    use TextMeasurementOperation as Op;

    match operation {
        Op::SimpleBBoxWidth | Op::SimpleBBoxHeight => {
            let lines = split_mermaid_common_br_lines(text);
            if lines.len() == 1 {
                Cow::Owned(DeterministicTextMeasurer::collapse_svg_text_whitespace(
                    lines[0],
                ))
            } else {
                Cow::Owned(DeterministicTextMeasurer::collapse_svg_text_whitespace(
                    &lines.join(" "),
                ))
            }
        }
        Op::MermaidCalculateTextDimensions => {
            let lines = split_mermaid_common_br_lines(text);
            if lines.len() == 1 {
                Cow::Owned(DeterministicTextMeasurer::collapse_svg_text_whitespace(
                    lines[0],
                ))
            } else {
                Cow::Owned(DeterministicTextMeasurer::collapse_svg_text_whitespace(
                    &lines.join(" "),
                ))
            }
        }
        Op::RawBBoxWidth
        | Op::TspanBBoxWidth
        | Op::WrapProbeBBoxWidth
        | Op::BoundingClientRectWidth => match wrap_mode {
            WrapMode::HtmlLike => Cow::Borrowed(text),
            WrapMode::SvgLike | WrapMode::SvgLikeSingleRun => Cow::Owned(
                DeterministicTextMeasurer::collapse_svg_text_whitespace(text),
            ),
        },
        Op::CanvasMeasureTextWidth => {
            if text.contains(['\t', '\r', '\n', '\x0c']) {
                Cow::Owned(text.replace(['\t', '\r', '\n', '\x0c'], " "))
            } else {
                Cow::Borrowed(text)
            }
        }
        _ => Cow::Borrowed(text),
    }
}

impl<M: LineTextMeasurer> HostTextMeasurer for LineTextMeasurerAdapter<M> {
    fn measure(&self, request: HostTextMeasurementRequest<'_>) -> HostMeasurementResult {
        self.measure_with_control(request, &OperationControl::new())
    }

    fn measure_with_control(
        &self,
        request: HostTextMeasurementRequest<'_>,
        control: &OperationControl,
    ) -> HostMeasurementResult {
        use TextMeasurementOperation as Op;

        control
            .checkpoint()
            .map_err(|err| HostTextMeasurementError::new(err.to_string()))?;
        let style = request.style;
        if !(style.font_size.is_finite() && style.font_size >= 0.0) {
            return Ok(None);
        }

        match request.operation {
            // SVG baseline offsets depend on Mermaid's formatted-text DOM offsets, font x-height,
            // and font baseline tables that cannot be reconstructed accurately from single-line
            // advance/ascent/descent alone; leave unhandled for Merman's calibrated fallback.
            Op::CreateTextBBoxYOffset
            | Op::CreateTextMiddleBBoxYOffset
            | Op::RawBBoxYOffset
            | Op::RawMiddleBBoxYOffset
            | Op::RawHangingBBoxYOffset => Ok(None),

            Op::Measure | Op::Wrapped | Op::WrappedWithRawWidth => {
                let outcome = try_measure_wrapped_text_with_line_metrics(
                    request.text,
                    style,
                    request.max_width,
                    request.wrap_mode,
                    |line, style| {
                        let resolved = self
                            .resolve_line(line, style, control)
                            .map_err(LineEvalError::Failed)?
                            .ok_or(LineEvalError::Declined)?;
                        Ok::<_, LineEvalError>((resolved.width, resolved))
                    },
                );
                let (mut layout, line_metrics) = match outcome {
                    Ok(pair) => pair,
                    Err(LineEvalError::Declined) => return Ok(None),
                    Err(LineEvalError::Failed(error)) => return Err(error),
                };
                layout.metrics.height = match request.wrap_mode {
                    WrapMode::HtmlLike => {
                        if line_metrics.is_empty() {
                            layout.metrics.line_count as f64 * style.font_size * 1.5
                        } else {
                            line_metrics.iter().map(|m| m.html_line_height).sum()
                        }
                    }
                    WrapMode::SvgLike | WrapMode::SvgLikeSingleRun => {
                        let mut top = f64::INFINITY;
                        let mut bottom = f64::NEG_INFINITY;
                        for (index, metrics) in line_metrics.iter().enumerate() {
                            if metrics.box_height > 0.0 {
                                let baseline = index as f64 * style.font_size * 1.1;
                                top = top.min(baseline - metrics.ascent);
                                bottom = bottom.max(baseline + metrics.descent);
                            }
                        }
                        if top.is_finite() {
                            (bottom - top).max(0.0)
                        } else {
                            0.0
                        }
                    }
                };
                if !(layout.metrics.height.is_finite() && layout.metrics.height >= 0.0) {
                    return Err(HostTextMeasurementError::invalid_value(
                        "line text measurer produced a non-finite wrapped height",
                    ));
                }
                let measurement = if request.operation == Op::WrappedWithRawWidth {
                    HostTextMeasurement::WrappedWithRawWidth {
                        metrics: layout.metrics,
                        raw_width: layout.raw_width,
                    }
                } else {
                    HostTextMeasurement::Metrics(layout.metrics)
                };
                Ok(Some(measurement))
            }
            operation => {
                let text = normalize_non_wrapping_text(operation, request.text, request.wrap_mode);
                if operation == Op::HtmlLineHeight
                    && trim_html_collapsible_ascii_whitespace(&text).is_empty()
                {
                    return Ok(Some(HostTextMeasurement::Length(0.0)));
                }
                let Some(metrics) = self.resolve_line(&text, style, control)? else {
                    return Ok(None);
                };
                let measurement = match operation {
                    Op::ComputedLength | Op::CanvasMeasureTextWidth => {
                        HostTextMeasurement::Length(metrics.width)
                    }
                    Op::BBoxX | Op::BBoxXWithAsciiOverhang | Op::TitleBBoxX => {
                        let half = (metrics.ink_width / 2.0).max(0.0);
                        HostTextMeasurement::HorizontalExtents {
                            left: half,
                            right: half,
                        }
                    }
                    Op::SimpleBBoxWidth
                    | Op::RawBBoxWidth
                    | Op::TspanBBoxWidth
                    | Op::WrapProbeBBoxWidth
                    | Op::BoundingClientRectWidth => HostTextMeasurement::Length(metrics.ink_width),
                    Op::HtmlLineHeight => HostTextMeasurement::Length(metrics.html_line_height),
                    Op::SimpleBBoxHeight | Op::RawBBoxHeight | Op::TspanBBoxHeight => {
                        let height = if trim_end_html_collapsible_ascii_whitespace(&text).is_empty()
                        {
                            0.0
                        } else {
                            metrics.box_height
                        };
                        HostTextMeasurement::Length(height)
                    }
                    Op::MermaidCalculateTextDimensions => {
                        HostTextMeasurement::Metrics(TextMetrics {
                            width: metrics.ink_width,
                            height: if trim_end_html_collapsible_ascii_whitespace(&text).is_empty()
                            {
                                0.0
                            } else {
                                metrics.box_height
                            },
                            line_count: 1,
                        })
                    }
                    Op::CreateTextBBoxYOffset
                    | Op::CreateTextMiddleBBoxYOffset
                    | Op::RawBBoxYOffset
                    | Op::RawMiddleBBoxYOffset
                    | Op::RawHangingBBoxYOffset
                    | Op::Measure
                    | Op::Wrapped
                    | Op::WrappedWithRawWidth => unreachable!(),
                };
                Ok(Some(measurement))
            }
        }
    }
}
