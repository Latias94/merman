//! Deterministic text measurement and wrapping fallback.

use super::html_wrap::{HtmlWhiteSpace, NormalizedHtmlText, plan_html_lines};
#[cfg(all(feature = "layout-shoal", feature = "resources"))]
use super::is_monospace_font_family;
#[cfg(feature = "svg-output")]
use super::measurement::BuiltinSvgComputedLength;
use super::measurement::TRUSTED_MEASUREMENT;
use super::measurement::{BuiltinHtmlLineWidth, TrustedMeasurementQuery};
#[cfg(test)]
use super::wrap::GraphemeSplitStats as LongWordSplitStats;
use super::wrap::visit_grapheme_lines_to_width;
use super::{
    HeuristicTextWidth, TextMeasurer, TextMetrics, TextStyle, WrapMode,
    trim_end_html_collapsible_ascii_whitespace, trim_html_collapsible_ascii_whitespace,
};
use std::convert::Infallible;
use std::sync::Arc;

type TextWidthPxFn = Arc<dyn Fn(&str, &TextStyle) -> f64 + Send + Sync>;

#[derive(Clone)]
struct WidthCallbackTextMeasurer {
    width_px: TextWidthPxFn,
    line_height_factor: f64,
}

#[derive(Clone, Copy, Default)]
struct LineWidthAccumulator {
    heuristic_em: f64,
    char_count: usize,
}

#[derive(Clone, Copy)]
enum LineWidthSource<'a> {
    Heuristic(HeuristicTextWidth, f64),
    UniformAdvanceEm(f64),
    Callback(&'a TextWidthPxFn),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DeterministicMode {
    Compatibility,
    #[cfg(all(feature = "layout-shoal", feature = "resources"))]
    Calibrated,
}

impl DeterministicMode {
    pub(crate) fn width_model(self, style: &TextStyle) -> (HeuristicTextWidth, f64) {
        let size = style.font_size.max(0.0);
        match self {
            Self::Compatibility => (HeuristicTextWidth::Compatibility, size),
            #[cfg(all(feature = "layout-shoal", feature = "resources"))]
            Self::Calibrated => {
                if is_monospace_font_family(style.font_family.as_deref()) {
                    return (HeuristicTextWidth::Monospace, size);
                }
                let bold = style
                    .font_weight
                    .as_deref()
                    .and_then(|value| super::resolve_css_font_weight(value, 400))
                    .is_some_and(|weight| weight >= 600);
                (
                    HeuristicTextWidth::Calibrated,
                    if bold { size * 1.06 } else { size },
                )
            }
        }
    }
}

pub(super) fn begin_builtin_svg_wrap_width(
    measurer: &dyn TextMeasurer,
    text: &str,
    style: &TextStyle,
) -> Option<(BuiltinHtmlLineWidth, bool)> {
    #[cfg(feature = "resources")]
    if let Some(mode) = routed_measure_mode(measurer) {
        return Some((BuiltinHtmlLineWidth::with_mode(style, 0.0, mode), false));
    }

    let width = measurer.begin_html_line_width(TRUSTED_MEASUREMENT, style)?;
    #[cfg(feature = "resources")]
    if measurer
        .builtin_operation_carrier(
            TRUSTED_MEASUREMENT,
            super::measurement::TextMeasurementOperation::Wrapped,
        )
        .is_some()
    {
        return None;
    }
    if text.contains('\u{00ad}') {
        let unit_style = TextStyle {
            font_size: 1.0,
            ..TextStyle::default()
        };
        let factor = measurer.measure("\u{00ad}", &unit_style).width;
        if factor > 0.0 {
            return Some((BuiltinHtmlLineWidth::deterministic(style, factor), true));
        }
    }
    Some((width, false))
}

#[cfg(feature = "resources")]
fn routed_measure_mode(measurer: &dyn TextMeasurer) -> Option<DeterministicMode> {
    use super::measurement::{
        MeasurementReuseKey, TextMeasurementOperation, TextMeasurementPhase, TextMeasurementPolicy,
        TextMeasurementSession, measurement_reuse_key,
    };
    use crate::resources::{OperationWorkMeter, RenderResourcePolicy};
    use std::sync::OnceLock;

    type RouteKeys = [MeasurementReuseKey; TextMeasurementPhase::ALL.len()];
    static MODES: OnceLock<Vec<(DeterministicMode, RouteKeys)>> = OnceLock::new();
    let key = measurement_reuse_key(measurer, TextMeasurementOperation::Measure)?;
    MODES
        .get_or_init(|| {
            let meter =
                OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
            let session = TextMeasurementSession::new(TextMeasurementPolicy::deterministic());
            let keys = |session: &TextMeasurementSession| {
                TextMeasurementPhase::ALL.map(|phase| {
                    measurement_reuse_key(
                        &session.routed(&meter, phase, None),
                        TextMeasurementOperation::Measure,
                    )
                    .expect("built-in measurement profile")
                })
            };
            let compatibility = keys(&session);
            #[cfg(feature = "layout-shoal")]
            {
                let mut session = session;
                session.use_shoal_text_widths();
                vec![
                    (DeterministicMode::Compatibility, compatibility),
                    (DeterministicMode::Calibrated, keys(&session)),
                ]
            }
            #[cfg(not(feature = "layout-shoal"))]
            vec![(DeterministicMode::Compatibility, compatibility)]
        })
        .iter()
        .find_map(|(mode, keys)| keys.contains(&key).then_some(*mode))
}

struct LongWordSplitResult<'a> {
    tail: Option<(&'a str, LineWidthAccumulator)>,
    #[cfg(test)]
    stats: LongWordSplitStats,
}

#[derive(Clone, Copy)]
struct LineWidthModel<'a> {
    font_size: f64,
    source: LineWidthSource<'a>,
    style: &'a TextStyle,
    html_text: bool,
}

impl LineWidthModel<'_> {
    fn width_px(self, text: &str) -> f64 {
        if let LineWidthSource::Callback(width_px) = self.source {
            return width_px(text, self.style);
        }

        let mut width = LineWidthAccumulator::default();
        self.append_builtin(&mut width, text);
        self.finish_builtin(width)
    }

    fn single_plain_html_line_width(self, text: &str, max_width: Option<f64>) -> Option<f64> {
        if !self.html_text
            || !matches!(
                self.source,
                LineWidthSource::Heuristic(
                    HeuristicTextWidth::Calibrated | HeuristicTextWidth::Monospace,
                    _
                )
            )
            || text.is_empty()
            || !text.bytes().all(|byte| byte.is_ascii_alphanumeric())
        {
            return None;
        }

        // An alphanumeric run survives break replacement, whitespace trimming, and the
        // whole-line candidate unchanged. The planner measures that row with this width model.
        let width = self.width_px(text);
        let limit = wrap_width_limit(max_width);
        // A positive finite width also survives the planner's maximum with zero bit for bit.
        (width.is_finite() && width > 0.0 && limit.is_none_or(|limit| width <= limit))
            .then_some(width)
    }

    fn candidate_width_px(
        self,
        width: LineWidthAccumulator,
        candidate: &str,
        appended: &str,
    ) -> (LineWidthAccumulator, f64) {
        if let LineWidthSource::Callback(width_px) = self.source {
            return (width, width_px(candidate, self.style));
        }

        let mut width = width;
        self.append_builtin(&mut width, appended);
        (width, self.finish_builtin(width))
    }

    fn append_builtin(self, width: &mut LineWidthAccumulator, text: &str) {
        match self.source {
            LineWidthSource::Heuristic(model, _) => model.append(&mut width.heuristic_em, text),
            LineWidthSource::UniformAdvanceEm(_) => {
                width.char_count = width.char_count.saturating_add(
                    text.chars()
                        .filter(|ch| !self.html_text || *ch != '\u{00ad}')
                        .count(),
                );
            }
            LineWidthSource::Callback(_) => unreachable!("callback widths use complete strings"),
        }
    }

    fn finish_builtin(self, width: LineWidthAccumulator) -> f64 {
        match self.source {
            LineWidthSource::Heuristic(_, size) => width.heuristic_em * size,
            LineWidthSource::UniformAdvanceEm(advance_em) => {
                width.char_count as f64 * self.font_size * advance_em
            }
            LineWidthSource::Callback(_) => unreachable!("callback widths use complete strings"),
        }
    }
}

fn literal_svg_text_width_px(
    text: &str,
    style: &TextStyle,
    source: LineWidthSource<'_>,
    preserve_spaces: bool,
) -> f64 {
    let collapsed;
    let visible = if preserve_spaces {
        text
    } else {
        collapsed = DeterministicTextMeasurer::collapse_svg_text_whitespace(text);
        &collapsed
    };
    LineWidthModel {
        font_size: style.font_size.max(0.0),
        source,
        style,
        html_text: false,
    }
    .width_px(visible)
    .max(0.0)
}

trait LineWidthProvider {
    type Error;

    fn width_px(&mut self, text: &str) -> Result<f64, Self::Error>;

    fn begin_html_line_width(&self) -> Option<BuiltinHtmlLineWidth> {
        None
    }

    fn final_width_px(&mut self, text: &str) -> Result<f64, Self::Error> {
        self.width_px(text)
    }

    fn candidate_width_px(
        &mut self,
        width: LineWidthAccumulator,
        candidate: &str,
        appended: &str,
    ) -> Result<(LineWidthAccumulator, f64), Self::Error>;
}

impl LineWidthProvider for LineWidthModel<'_> {
    type Error = Infallible;

    fn begin_html_line_width(&self) -> Option<BuiltinHtmlLineWidth> {
        match self.source {
            LineWidthSource::Heuristic(model, size) => {
                Some(BuiltinHtmlLineWidth::heuristic(model, size))
            }
            LineWidthSource::UniformAdvanceEm(factor) => {
                Some(BuiltinHtmlLineWidth::deterministic(self.style, factor))
            }
            LineWidthSource::Callback(_) => None,
        }
    }

    fn width_px(&mut self, text: &str) -> Result<f64, Infallible> {
        Ok((*self).width_px(text))
    }

    fn candidate_width_px(
        &mut self,
        width: LineWidthAccumulator,
        candidate: &str,
        appended: &str,
    ) -> Result<(LineWidthAccumulator, f64), Infallible> {
        Ok((*self).candidate_width_px(width, candidate, appended))
    }
}

type FallibleWidthFn<'a, E> = dyn FnMut(&str, &TextStyle) -> Result<f64, E> + 'a;

struct FallibleLineWidth<'a, E> {
    width_px: &'a mut FallibleWidthFn<'a, E>,
    style: &'a TextStyle,
}

type MeasureLine<'a, E, M> = dyn FnMut(&str, &TextStyle) -> Result<(f64, M), E> + 'a;

struct MeasuredLineWidth<'a, E, M> {
    measure: &'a mut MeasureLine<'a, E, M>,
    style: &'a TextStyle,
    final_metrics: Vec<M>,
}

impl<E, M> LineWidthProvider for MeasuredLineWidth<'_, E, M> {
    type Error = E;

    fn width_px(&mut self, text: &str) -> Result<f64, E> {
        (self.measure)(text, self.style).map(|(width, _)| width)
    }

    fn final_width_px(&mut self, text: &str) -> Result<f64, E> {
        let (width, metrics) = (self.measure)(text, self.style)?;
        self.final_metrics.push(metrics);
        Ok(width)
    }

    fn candidate_width_px(
        &mut self,
        width: LineWidthAccumulator,
        candidate: &str,
        _appended: &str,
    ) -> Result<(LineWidthAccumulator, f64), E> {
        self.width_px(candidate).map(|width_px| (width, width_px))
    }
}

impl<E> LineWidthProvider for FallibleLineWidth<'_, E> {
    type Error = E;

    fn width_px(&mut self, text: &str) -> Result<f64, E> {
        (self.width_px)(text, self.style)
    }

    fn candidate_width_px(
        &mut self,
        width: LineWidthAccumulator,
        candidate: &str,
        _appended: &str,
    ) -> Result<(LineWidthAccumulator, f64), E> {
        self.width_px(candidate).map(|width_px| (width, width_px))
    }
}

/// Shared wrapping output with the exact lines used to calculate its metrics.
#[derive(Debug, Clone)]
pub struct WrappedTextLayout {
    pub metrics: TextMetrics,
    pub lines: Vec<String>,
    /// Natural pre-wrap width for HTML-like labels; absent for SVG-like labels.
    pub raw_width: Option<f64>,
}

/// Measures and wraps text using Merman's existing whitespace and line-break rules.
///
/// The callback receives complete candidate strings, preserving shaping and kerning. It must
/// return finite, non-negative CSS pixel widths. `line_height_px` is supplied by the active font
/// backend rather than estimated from font size and must be finite and non-negative.
/// Callback errors abort immediately, including
/// errors raised while measuring the natural width or final emitted lines.
pub fn try_measure_wrapped_text<E>(
    text: &str,
    style: &TextStyle,
    max_width: Option<f64>,
    wrap_mode: WrapMode,
    line_height_px: f64,
    mut width_px: impl FnMut(&str, &TextStyle) -> Result<f64, E>,
) -> Result<WrappedTextLayout, E> {
    measure_wrapped_text_dyn(
        text,
        style,
        max_width,
        wrap_mode,
        line_height_px,
        &mut width_px,
    )
}

#[inline(never)]
fn measure_wrapped_text_dyn<E>(
    text: &str,
    style: &TextStyle,
    max_width: Option<f64>,
    wrap_mode: WrapMode,
    line_height_px: f64,
    width_px: &mut FallibleWidthFn<'_, E>,
) -> Result<WrappedTextLayout, E> {
    let mut width_model = FallibleLineWidth { width_px, style };
    let mut layout = wrapped_text_layout(text, max_width, wrap_mode, &mut width_model)?;
    layout.metrics.height = layout.metrics.line_count as f64 * line_height_px;
    Ok(layout)
}

/// Wraps with the shared policy and returns each emitted row's measured payload in row order.
/// Candidate payloads are discarded; final payloads can supply height without another probe.
/// No text or measurement cache is introduced, and callback errors abort immediately.
/// Widths must be finite and non-negative. Height remains zero for the caller to derive from
/// the payloads. Temporary payload storage is linear in the number of emitted rows.
pub fn try_measure_wrapped_text_with_line_metrics<E, M>(
    text: &str,
    style: &TextStyle,
    max_width: Option<f64>,
    wrap_mode: WrapMode,
    mut measure: impl FnMut(&str, &TextStyle) -> Result<(f64, M), E>,
) -> Result<(WrappedTextLayout, Vec<M>), E> {
    measure_wrapped_lines(text, style, max_width, wrap_mode, &mut measure)
}

fn measure_wrapped_lines<E, M>(
    text: &str,
    style: &TextStyle,
    max_width: Option<f64>,
    wrap_mode: WrapMode,
    measure: &mut MeasureLine<'_, E, M>,
) -> Result<(WrappedTextLayout, Vec<M>), E> {
    let mut width_model = MeasuredLineWidth {
        measure,
        style,
        final_metrics: Vec::new(),
    };
    let layout = wrapped_text_layout(text, max_width, wrap_mode, &mut width_model)?;
    Ok((layout, width_model.final_metrics))
}

#[derive(Debug, Clone, Default)]
pub struct DeterministicTextMeasurer {
    pub char_width_factor: f64,
    pub line_height_factor: f64,
}

#[derive(Clone, Copy)]
struct DeterministicSettings {
    char_width_factor: f64,
    line_height_factor: f64,
    mode: DeterministicMode,
}

impl DeterministicSettings {
    fn width_source(self, style: &TextStyle) -> LineWidthSource<'static> {
        if self.char_width_factor != 0.0 {
            return LineWidthSource::UniformAdvanceEm(self.char_width_factor);
        }
        let (model, size) = self.mode.width_model(style);
        LineWidthSource::Heuristic(model, size)
    }
}

trait DeterministicProfile {
    fn settings(&self) -> DeterministicSettings;
}

impl DeterministicProfile for DeterministicTextMeasurer {
    fn settings(&self) -> DeterministicSettings {
        DeterministicSettings {
            char_width_factor: self.char_width_factor,
            line_height_factor: self.line_height_factor,
            mode: DeterministicMode::Compatibility,
        }
    }
}

#[cfg(all(feature = "layout-shoal", feature = "resources"))]
pub(crate) struct CalibratedTextMeasurer;

#[cfg(all(feature = "layout-shoal", feature = "resources"))]
impl DeterministicProfile for CalibratedTextMeasurer {
    fn settings(&self) -> DeterministicSettings {
        DeterministicSettings {
            char_width_factor: 0.0,
            line_height_factor: 0.0,
            mode: DeterministicMode::Calibrated,
        }
    }
}

impl DeterministicTextMeasurer {
    /// Uses caller-supplied widths with Merman's wrapping behavior.
    ///
    /// Uses `width_px` to measure complete candidate strings while Merman retains its wrapping and
    /// line-height behavior. Vertical metrics and baseline offsets remain deterministic
    /// approximations; the callback does not provide glyph bounds or font ascent/descent.
    /// HTML candidates retain unselected U+00AD controls for shaping. The callback must measure
    /// their zero glyph advance without deleting the input controls before shaping.
    ///
    /// The callback must return a finite, non-negative width in CSS pixels. Use
    /// [`super::measurement::HostTextMeasurer`] when measurement can fail or vary by operation.
    pub fn with_width_callback(
        self,
        width_px: impl Fn(&str, &TextStyle) -> f64 + Send + Sync + 'static,
    ) -> Arc<dyn TextMeasurer + Send + Sync> {
        Arc::new(WidthCallbackTextMeasurer {
            width_px: Arc::new(width_px),
            line_height_factor: self.line_height_factor,
        })
    }

    fn collapse_svg_text_whitespace(text: &str) -> String {
        let mut collapsed = String::with_capacity(text.len());
        let mut pending_space = false;

        for ch in text.chars() {
            if matches!(ch, ' ' | '\t' | '\r' | '\n') {
                pending_space = !collapsed.is_empty();
            } else {
                if pending_space {
                    collapsed.push(' ');
                    pending_space = false;
                }
                collapsed.push(ch);
            }
        }

        collapsed
    }

    fn replace_br_variants(text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut i = 0usize;
        while i < text.len() {
            let Some(rest) = text.get(i..) else {
                break;
            };

            // Mirror Mermaid's `lineBreakRegex = /<br\\s*\\/?>/gi` behavior:
            // - allow ASCII whitespace between `br` and the optional `/` or `>`
            // - do NOT accept extra characters (e.g. `<br \\t/>` should *not* count as a break)
            if rest.starts_with('<') {
                let bytes = text.as_bytes();
                if i + 3 < bytes.len()
                    && matches!(bytes[i + 1], b'b' | b'B')
                    && matches!(bytes[i + 2], b'r' | b'R')
                {
                    let mut j = i + 3;
                    while j < bytes.len() && matches!(bytes[j], b' ' | b'\t' | b'\r' | b'\n') {
                        j += 1;
                    }
                    if j < bytes.len() && bytes[j] == b'/' {
                        j += 1;
                    }
                    if j < bytes.len() && bytes[j] == b'>' {
                        out.push('\n');
                        i = j + 1;
                        continue;
                    }
                }
            }

            let Some(ch) = rest.chars().next() else {
                break;
            };
            out.push(ch);
            i += ch.len_utf8();
        }
        out
    }

    fn normalized_text_lines_with(
        text: &str,
        trailing_line_is_empty: impl Fn(&str) -> bool,
    ) -> Vec<String> {
        let t = Self::replace_br_variants(text);
        let mut out = t.split('\n').map(|s| s.to_string()).collect::<Vec<_>>();

        // Mermaid often produces labels with a trailing newline (e.g. YAML `|` block scalars from
        // FlowDB). The rendered label does not keep an extra blank line at the end, so we trim
        // trailing empty lines to keep height parity.
        while out.len() > 1 && out.last().is_some_and(|s| trailing_line_is_empty(s)) {
            out.pop();
        }

        if out.is_empty() {
            vec!["".to_string()]
        } else {
            out
        }
    }

    pub fn normalized_text_lines(text: &str) -> Vec<String> {
        Self::normalized_text_lines_with(text, |line| {
            trim_html_collapsible_ascii_whitespace(line).is_empty()
        })
    }

    #[doc(hidden)]
    pub fn split_line_to_words(text: &str) -> Vec<String> {
        // Mirrors Mermaid's `splitLineToWords` fallback behavior when `Intl.Segmenter` is absent:
        // split by spaces, then re-add the spaces as separate tokens (preserving multiple spaces).
        let parts = text.split(' ').collect::<Vec<_>>();
        let mut out: Vec<String> = Vec::new();
        for part in parts {
            if !part.is_empty() {
                out.push(part.to_string());
            }
            out.push(" ".to_string());
        }
        while out.last().is_some_and(|s| s == " ") {
            out.pop();
        }
        out
    }

    fn wrapped_line_has_visible_content(text: &str) -> bool {
        !trim_html_collapsible_ascii_whitespace(text).is_empty()
    }

    fn split_long_token_to_lines<'a, W: LineWidthProvider>(
        token: &'a str,
        max_width_px: f64,
        width_model: &mut W,
        out: &mut Vec<String>,
    ) -> Result<LongWordSplitResult<'a>, W::Error> {
        let mut width = LineWidthAccumulator::default();
        let visit = visit_grapheme_lines_to_width(
            token,
            max_width_px,
            |candidate, grapheme, new_line| -> Result<f64, W::Error> {
                if new_line {
                    width = LineWidthAccumulator::default();
                }
                let (candidate_width, candidate_width_px) =
                    width_model.candidate_width_px(width, candidate, grapheme)?;
                width = candidate_width;
                Ok(candidate_width_px)
            },
            |line| {
                out.push(line.to_string());
                true
            },
        )?;
        let tail = if visit.tail.is_empty() {
            None
        } else if width_model.width_px(visit.tail)? > max_width_px {
            // An over-wide grapheme advances the queue together with its zero-width scalars.
            out.push(visit.tail.to_string());
            None
        } else {
            Some((visit.tail, width))
        };
        Ok(LongWordSplitResult {
            tail,
            #[cfg(test)]
            stats: visit.stats,
        })
    }

    fn wrap_line<W: LineWidthProvider>(
        line: &str,
        max_width_px: f64,
        break_long_words: bool,
        width_model: &mut W,
    ) -> Result<Vec<String>, W::Error> {
        if !max_width_px.is_finite() || max_width_px <= 0.0 {
            return Ok(vec![line.to_string()]);
        }

        let tokens = Self::split_line_to_words(line);
        let mut tokens = std::collections::VecDeque::from(tokens);
        let mut out: Vec<String> = Vec::new();
        let mut cur = String::new();
        let mut cur_width = LineWidthAccumulator::default();

        while let Some(tok) = tokens.pop_front() {
            if cur.is_empty() && tok == " " {
                continue;
            }

            let previous_len = cur.len();
            cur.push_str(&tok);
            let (candidate_width, candidate_width_px) =
                width_model.candidate_width_px(cur_width, &cur, &tok)?;
            if candidate_width_px <= max_width_px {
                cur_width = candidate_width;
                continue;
            }
            cur.truncate(previous_len);

            if Self::wrapped_line_has_visible_content(&cur) {
                let line = trim_end_html_collapsible_ascii_whitespace(&cur).to_string();
                cur.clear();
                out.push(line);
                cur_width = LineWidthAccumulator::default();
                tokens.push_front(tok);
                continue;
            }

            // `tok` itself does not fit on an empty line.
            if tok == " " {
                continue;
            }
            if !break_long_words {
                out.push(tok);
            } else if let Some((tail, tail_width)) =
                Self::split_long_token_to_lines(&tok, max_width_px, width_model, &mut out)?.tail
            {
                cur.clear();
                cur.push_str(tail);
                cur_width = tail_width;
            }
        }

        if Self::wrapped_line_has_visible_content(&cur) {
            out.push(trim_end_html_collapsible_ascii_whitespace(&cur).to_string());
        }

        if out.is_empty() {
            Ok(vec!["".to_string()])
        } else {
            Ok(out)
        }
    }
}

impl<T: DeterministicProfile> TextMeasurer for T {
    fn measure_svg_preserved_raw_text_bbox_width_px(&self, text: &str, style: &TextStyle) -> f64 {
        self.measure_svg_preserved_tspan_text_bbox_width_px(text, style)
    }

    fn measure_svg_text_bbox_x(&self, text: &str, style: &TextStyle) -> (f64, f64) {
        let half = self.measure_svg_preserved_tspan_text_bbox_width_px(text, style) / 2.0;
        (half, half)
    }

    fn measure_svg_text_computed_length_px(&self, text: &str, style: &TextStyle) -> f64 {
        // Inline tspan fragments own their leading spaces; callers normalize whole SVG rows.
        self.measure_svg_preserved_tspan_text_bbox_width_px(text, style)
    }

    fn measure_canvas_text_width_px(&self, text: &str, style: &TextStyle) -> f64 {
        let canvas_text = text.replace(['\t', '\r', '\n', '\x0c'], " ");
        self.measure_html_line_width_px(&canvas_text, style)
    }

    fn measure_svg_simple_text_bbox_width_px(&self, text: &str, style: &TextStyle) -> f64 {
        // Retain the legacy drawSimpleText approximation, separate from direct SVG content.
        self.measure(text, style).width.max(0.0)
    }

    fn measure_svg_raw_text_bbox_width_px(&self, text: &str, style: &TextStyle) -> f64 {
        literal_svg_text_width_px(text, style, self.settings().width_source(style), false)
    }

    fn measure_svg_preserved_tspan_text_bbox_width_px(&self, text: &str, style: &TextStyle) -> f64 {
        literal_svg_text_width_px(text, style, self.settings().width_source(style), true)
    }

    fn measure_svg_raw_text_bbox_height_px(&self, text: &str, style: &TextStyle) -> f64 {
        // A direct SVG text node has one row, even when its content spells an HTML break.
        self.measure_svg_simple_text_bbox_height_px(text, style)
    }

    fn measure_html_line_height_px(&self, _text: &str, style: &TextStyle) -> f64 {
        let factor = self.settings().line_height_factor;
        let factor = if factor == 0.0 { 1.5 } else { factor };
        style.font_size.max(0.0) * factor
    }

    fn measure_html_line_width_px(&self, text: &str, style: &TextStyle) -> f64 {
        let source = self.settings().width_source(style);
        let model = LineWidthModel {
            font_size: style.font_size.max(0.0),
            source,
            style,
            html_text: true,
        };
        model.width_px(text).max(0.0)
    }

    #[allow(private_interfaces)]
    fn begin_html_line_width(
        &self,
        _: TrustedMeasurementQuery,
        style: &TextStyle,
    ) -> Option<BuiltinHtmlLineWidth> {
        let settings = self.settings();
        Some(BuiltinHtmlLineWidth::with_mode(
            style,
            settings.char_width_factor,
            settings.mode,
        ))
    }

    #[cfg(feature = "svg-output")]
    #[allow(private_interfaces)]
    fn begin_svg_text_computed_length(
        &self,
        _: TrustedMeasurementQuery,
        style: &TextStyle,
    ) -> Option<BuiltinSvgComputedLength> {
        let settings = self.settings();
        (settings.char_width_factor == 0.0)
            .then(|| BuiltinSvgComputedLength::with_mode(style, settings.mode))
    }

    fn measure(&self, text: &str, style: &TextStyle) -> TextMetrics {
        self.measure_wrapped(text, style, None, WrapMode::SvgLike)
    }

    fn measure_wrapped(
        &self,
        text: &str,
        style: &TextStyle,
        max_width: Option<f64>,
        wrap_mode: WrapMode,
    ) -> TextMetrics {
        self.settings()
            .measure_wrapped(text, style, max_width, wrap_mode)
            .0
    }

    fn measure_wrapped_with_raw_width(
        &self,
        text: &str,
        style: &TextStyle,
        max_width: Option<f64>,
        wrap_mode: WrapMode,
    ) -> (TextMetrics, Option<f64>) {
        self.settings()
            .measure_wrapped(text, style, max_width, wrap_mode)
    }

    fn measure_mermaid_calculate_text_dimensions(
        &self,
        text: &str,
        style: &TextStyle,
    ) -> TextMetrics {
        let collapsed = DeterministicTextMeasurer::collapse_svg_text_whitespace(text);
        TextMetrics {
            width: self.measure_svg_simple_text_bbox_width_for_wrap_px(&collapsed, style),
            height: self.measure_svg_simple_text_bbox_height_px(&collapsed, style),
            line_count: 1,
        }
    }

    fn measure_svg_simple_text_bbox_height_px(&self, text: &str, style: &TextStyle) -> f64 {
        let t = trim_end_html_collapsible_ascii_whitespace(text);
        if t.is_empty() {
            return 0.0;
        }
        style.font_size.max(0.0) * 1.1
    }

    fn measure_svg_tspan_text_bbox_height_px(&self, text: &str, style: &TextStyle) -> f64 {
        if trim_end_html_collapsible_ascii_whitespace(text).is_empty() {
            0.0
        } else {
            super::svg_wrapped_first_line_bbox_height_px(style)
        }
    }
}

impl TextMeasurer for WidthCallbackTextMeasurer {
    fn measure_svg_preserved_raw_text_bbox_width_px(&self, text: &str, style: &TextStyle) -> f64 {
        self.measure_svg_preserved_tspan_text_bbox_width_px(text, style)
    }

    fn measure_svg_text_bbox_x(&self, text: &str, style: &TextStyle) -> (f64, f64) {
        let half = self.measure_svg_preserved_tspan_text_bbox_width_px(text, style) / 2.0;
        (half, half)
    }

    fn measure_svg_text_computed_length_px(&self, text: &str, style: &TextStyle) -> f64 {
        // Inline tspan fragments own their leading spaces; callers normalize whole SVG rows.
        self.measure_svg_preserved_tspan_text_bbox_width_px(text, style)
    }

    fn measure_canvas_text_width_px(&self, text: &str, style: &TextStyle) -> f64 {
        let canvas_text = text.replace(['\t', '\r', '\n', '\x0c'], " ");
        self.measure_html_line_width_px(&canvas_text, style)
    }

    fn measure_svg_simple_text_bbox_width_px(&self, text: &str, style: &TextStyle) -> f64 {
        // Retain the legacy drawSimpleText approximation, separate from direct SVG content.
        self.measure(text, style).width.max(0.0)
    }

    fn measure_svg_raw_text_bbox_width_px(&self, text: &str, style: &TextStyle) -> f64 {
        literal_svg_text_width_px(
            text,
            style,
            LineWidthSource::Callback(&self.width_px),
            false,
        )
    }

    fn measure_svg_preserved_tspan_text_bbox_width_px(&self, text: &str, style: &TextStyle) -> f64 {
        literal_svg_text_width_px(text, style, LineWidthSource::Callback(&self.width_px), true)
    }

    fn measure_svg_raw_text_bbox_height_px(&self, text: &str, style: &TextStyle) -> f64 {
        // A direct SVG text node has one row, even when its content spells an HTML break.
        self.measure_svg_simple_text_bbox_height_px(text, style)
    }

    fn measure_html_line_height_px(&self, _text: &str, style: &TextStyle) -> f64 {
        let factor = if self.line_height_factor == 0.0 {
            1.5
        } else {
            self.line_height_factor
        };
        style.font_size.max(0.0) * factor
    }

    fn measure_html_line_width_px(&self, text: &str, style: &TextStyle) -> f64 {
        (self.width_px)(text, style)
    }

    fn measure(&self, text: &str, style: &TextStyle) -> TextMetrics {
        self.measure_wrapped(text, style, None, WrapMode::SvgLike)
    }

    fn measure_wrapped(
        &self,
        text: &str,
        style: &TextStyle,
        max_width: Option<f64>,
        wrap_mode: WrapMode,
    ) -> TextMetrics {
        DeterministicTextMeasurer::measure_wrapped_impl_with_width(
            text,
            style,
            max_width,
            wrap_mode,
            LineWidthSource::Callback(&self.width_px),
            self.line_height_factor,
        )
        .0
    }

    fn measure_wrapped_with_raw_width(
        &self,
        text: &str,
        style: &TextStyle,
        max_width: Option<f64>,
        wrap_mode: WrapMode,
    ) -> (TextMetrics, Option<f64>) {
        DeterministicTextMeasurer::measure_wrapped_impl_with_width(
            text,
            style,
            max_width,
            wrap_mode,
            LineWidthSource::Callback(&self.width_px),
            self.line_height_factor,
        )
    }

    fn measure_mermaid_calculate_text_dimensions(
        &self,
        text: &str,
        style: &TextStyle,
    ) -> TextMetrics {
        let collapsed = DeterministicTextMeasurer::collapse_svg_text_whitespace(text);
        TextMetrics {
            width: self.measure_svg_simple_text_bbox_width_for_wrap_px(&collapsed, style),
            height: self.measure_svg_simple_text_bbox_height_px(&collapsed, style),
            line_count: 1,
        }
    }

    fn measure_svg_simple_text_bbox_height_px(&self, text: &str, style: &TextStyle) -> f64 {
        let text = trim_end_html_collapsible_ascii_whitespace(text);
        if text.is_empty() {
            return 0.0;
        }
        style.font_size.max(0.0) * 1.1
    }

    fn measure_svg_tspan_text_bbox_height_px(&self, text: &str, style: &TextStyle) -> f64 {
        if trim_end_html_collapsible_ascii_whitespace(text).is_empty() {
            0.0
        } else {
            super::svg_wrapped_first_line_bbox_height_px(style)
        }
    }
}

impl DeterministicSettings {
    fn measure_wrapped(
        &self,
        text: &str,
        style: &TextStyle,
        max_width: Option<f64>,
        wrap_mode: WrapMode,
    ) -> (TextMetrics, Option<f64>) {
        DeterministicTextMeasurer::measure_wrapped_impl_with_width(
            text,
            style,
            max_width,
            wrap_mode,
            self.width_source(style),
            self.line_height_factor,
        )
    }
}

impl DeterministicTextMeasurer {
    fn measure_wrapped_impl_with_width(
        text: &str,
        style: &TextStyle,
        max_width: Option<f64>,
        wrap_mode: WrapMode,
        width_source: LineWidthSource<'_>,
        configured_line_height_factor: f64,
    ) -> (TextMetrics, Option<f64>) {
        let default_line_height_factor = match wrap_mode {
            WrapMode::SvgLike | WrapMode::SvgLikeSingleRun => 1.1,
            WrapMode::HtmlLike => 1.5,
        };
        let line_height_factor = if configured_line_height_factor == 0.0 {
            default_line_height_factor
        } else {
            configured_line_height_factor
        };

        let font_size = style.font_size.max(0.0);
        let mut width_model = LineWidthModel {
            font_size,
            source: width_source,
            style,
            html_text: wrap_mode == WrapMode::HtmlLike,
        };
        let single_line_width = width_model.single_plain_html_line_width(text, max_width);
        let (mut metrics, raw_width) = if let Some(width) = single_line_width {
            (
                TextMetrics {
                    width,
                    height: 0.0,
                    line_count: 1,
                },
                Some(width),
            )
        } else {
            let layout = match wrapped_text_layout(text, max_width, wrap_mode, &mut width_model) {
                Ok(layout) => layout,
                Err(error) => match error {},
            };
            (layout.metrics, layout.raw_width)
        };
        metrics.height = metrics.line_count as f64 * font_size * line_height_factor;
        (metrics, raw_width)
    }
}

fn wrap_width_limit(max_width: Option<f64>) -> Option<f64> {
    max_width.filter(|width| width.is_finite() && *width > 0.0)
}

fn wrapped_text_layout<W: LineWidthProvider>(
    text: &str,
    max_width: Option<f64>,
    wrap_mode: WrapMode,
    width_model: &mut W,
) -> Result<WrappedTextLayout, W::Error> {
    let max_width = wrap_width_limit(max_width);
    let break_long_words = matches!(wrap_mode, WrapMode::SvgLike | WrapMode::SvgLikeSingleRun);
    let raw_lines = DeterministicTextMeasurer::normalized_text_lines(text);
    let raw_width = if wrap_mode == WrapMode::HtmlLike || max_width.is_none() {
        let mut width = 0.0_f64;
        for line in &raw_lines {
            width = width.max(if max_width.is_none() {
                width_model.final_width_px(line)?
            } else {
                width_model.width_px(line)?
            });
        }
        Some(width)
    } else {
        None
    };
    let html_break_spaces_active = wrap_mode == WrapMode::HtmlLike
        && max_width.is_some_and(|width| raw_width.is_some_and(|raw| raw > width));
    let mut lines = Vec::new();
    for line in raw_lines {
        if wrap_mode == WrapMode::HtmlLike
            && let Some(width) = max_width
        {
            let line = if html_break_spaces_active {
                line.as_str()
            } else {
                trim_html_collapsible_ascii_whitespace(&line)
            };
            let normalized = NormalizedHtmlText::single_mode(line, HtmlWhiteSpace::BreakSpaces);
            let builtin = width_model.begin_html_line_width();
            let planned = plan_html_lines(
                &normalized,
                Some(width),
                builtin,
                &mut |text| width_model.width_px(text),
                &mut || Ok(()),
            )?;
            lines.extend(planned.into_iter().map(|line| line.text));
        } else if let Some(width) = max_width {
            lines.extend(DeterministicTextMeasurer::wrap_line(
                &line,
                width,
                break_long_words,
                width_model,
            )?);
        } else {
            lines.push(line);
        }
    }
    let mut width = if max_width.is_none() {
        raw_width.unwrap_or_default()
    } else {
        let mut width = 0.0_f64;
        for line in &lines {
            width = width.max(width_model.final_width_px(line)?);
        }
        width
    };
    if html_break_spaces_active && let Some(max_width) = max_width {
        // Overflowing HTML labels occupy the table width unless min-content is wider.
        width = width.max(max_width);
    }
    Ok(WrappedTextLayout {
        metrics: TextMetrics {
            width,
            height: 0.0,
            line_count: lines.len(),
        },
        lines,
        raw_width: if wrap_mode == WrapMode::HtmlLike {
            raw_width
        } else {
            None
        },
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn final_row_payloads_match_emitted_rows_without_additional_probes() {
        let style = super::TextStyle::default();
        for mode in [
            super::WrapMode::SvgLike,
            super::WrapMode::SvgLikeSingleRun,
            super::WrapMode::HtmlLike,
        ] {
            for limit in [None, Some(45.0), Some(0.0), Some(f64::NAN)] {
                for label in [
                    "alpha beta<br>last",
                    "",
                    " ",
                    "A<br><br>B",
                    "alpha beta ",
                    "\u{a0}A\u{a0}",
                    "👩‍🔬👨‍🔬",
                ] {
                    let mut expected_calls = Vec::new();
                    let expected = super::try_measure_wrapped_text(
                        label,
                        &style,
                        limit,
                        mode,
                        0.0,
                        |text, _| {
                            expected_calls.push(text.to_owned());
                            Ok::<_, ()>(text.len() as f64 * 10.0)
                        },
                    )
                    .unwrap();
                    let mut actual_calls = Vec::new();
                    let (actual, payloads) = super::try_measure_wrapped_text_with_line_metrics(
                        label,
                        &style,
                        limit,
                        mode,
                        |text, _| {
                            actual_calls.push(text.to_owned());
                            Ok::<_, ()>((text.len() as f64 * 10.0, text.to_owned()))
                        },
                    )
                    .unwrap();
                    assert_eq!(actual_calls, expected_calls);
                    assert_eq!(payloads, actual.lines);
                    assert_eq!(actual.lines, expected.lines);
                    assert_eq!(actual.metrics.width, expected.metrics.width);
                    assert_eq!(actual.raw_width, expected.raw_width);
                }
            }
        }
    }

    #[test]
    fn fallible_html_wrapping_preserves_unicode_and_discretionary_breaks() {
        let measurer = super::DeterministicTextMeasurer {
            char_width_factor: 1.0,
            ..super::DeterministicTextMeasurer::default()
        };
        let style = super::TextStyle {
            font_size: 10.0,
            ..super::TextStyle::default()
        };
        for label in [
            "负责人审批",
            "alpha beta",
            "half-rounded",
            "inter\u{00ad}face",
            " A  B\u{00a0} ",
            "a  b",
        ] {
            for limit in [Some(25.0), Some(50.0), Some(100.0), None] {
                let expected = super::TextMeasurer::measure_wrapped_with_raw_width(
                    &measurer,
                    label,
                    &style,
                    limit,
                    super::WrapMode::HtmlLike,
                );
                let actual = super::try_measure_wrapped_text(
                    label,
                    &style,
                    limit,
                    super::WrapMode::HtmlLike,
                    15.0,
                    |text, _| {
                        Ok::<_, ()>(
                            text.chars().filter(|ch| *ch != '\u{00ad}').count() as f64 * 10.0,
                        )
                    },
                )
                .unwrap();
                assert_eq!(
                    actual.metrics.width, expected.0.width,
                    "{label:?}, {limit:?}"
                );
                assert_eq!(
                    actual.metrics.height, expected.0.height,
                    "{label:?}, {limit:?}"
                );
                assert_eq!(
                    actual.metrics.line_count, expected.0.line_count,
                    "{label:?}, {limit:?}"
                );
                assert_eq!(actual.raw_width, expected.1, "{label:?}, {limit:?}");
            }
        }
    }

    #[test]
    fn final_row_payload_errors_stop_measurement_immediately() {
        let mut calls = 0;
        let result = super::try_measure_wrapped_text_with_line_metrics(
            "first<br>second",
            &super::TextStyle::default(),
            None,
            super::WrapMode::SvgLike,
            |text, _| {
                calls += 1;
                if text == "second" {
                    Err("canceled")
                } else {
                    Ok((1.0, ()))
                }
            },
        );
        assert_eq!(result.unwrap_err(), "canceled");
        assert_eq!(calls, 2);
    }

    use super::{
        DeterministicTextMeasurer, HeuristicTextWidth, LineWidthModel, LineWidthSource,
        try_measure_wrapped_text,
    };
    use crate::text::{TextMeasurer, TextStyle, WrapMode};
    use std::sync::{Arc, Mutex};
    use unicode_segmentation::UnicodeSegmentation;

    #[cfg(all(feature = "layout-shoal", feature = "resources"))]
    #[test]
    fn calibrated_plain_html_line_matches_full_layout_bits() {
        use super::{
            CalibratedTextMeasurer, DeterministicProfile, TextMetrics, wrapped_text_layout,
        };

        let measurer = CalibratedTextMeasurer;
        let settings = measurer.settings();
        let bits = |metrics: TextMetrics, raw_width: Option<f64>| {
            (
                metrics.width.to_bits(),
                metrics.height.to_bits(),
                metrics.line_count,
                raw_width.map(f64::to_bits),
            )
        };
        for (family, weight, font_style) in [
            ("Trebuchet MS", "400", "normal"),
            ("Arial", "600", "italic"),
            ("monospace", "700", "normal"),
        ] {
            for font_size in [
                -12.5,
                -0.0,
                f64::from_bits(1),
                16.0,
                16.0_f64.next_up(),
                37.25,
                f64::MAX / 128.0,
            ] {
                let style = TextStyle {
                    font_family: Some(family.to_owned()),
                    font_size,
                    font_weight: Some(weight.to_owned()),
                    font_style: Some(font_style.to_owned()),
                };
                let mut width_model = LineWidthModel {
                    font_size: font_size.max(0.0),
                    source: settings.width_source(&style),
                    style: &style,
                    html_text: true,
                };
                for text in ["N0", "N499", "AVWiffi12"] {
                    let width = width_model.width_px(text);
                    let below = width.next_down();
                    for (limit, fits) in [
                        (None, true),
                        (Some(120.0), width <= 120.0),
                        (Some(width), true),
                        (Some(width.next_up()), true),
                        (Some(below), below <= 0.0),
                        (Some(-0.0), true),
                        (Some(f64::NAN), true),
                        (Some(f64::INFINITY), true),
                    ] {
                        assert_eq!(
                            width_model
                                .single_plain_html_line_width(text, limit)
                                .is_some(),
                            width > 0.0 && fits,
                            "{style:?}, {text:?}, {limit:?}"
                        );
                        let mut full =
                            wrapped_text_layout(text, limit, WrapMode::HtmlLike, &mut width_model)
                                .unwrap();
                        full.metrics.height =
                            full.metrics.line_count as f64 * width_model.font_size * 1.5;
                        let (metrics, raw) = measurer.measure_wrapped_with_raw_width(
                            text,
                            &style,
                            limit,
                            WrapMode::HtmlLike,
                        );
                        assert_eq!(
                            bits(metrics, raw),
                            bits(full.metrics, full.raw_width),
                            "{style:?}, {text:?}, {limit:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn calibrated_plain_html_line_refuses_structured_text_and_overflowing_width() {
        let style = TextStyle::default();
        let model = LineWidthModel {
            font_size: style.font_size,
            source: LineWidthSource::Heuristic(HeuristicTextWidth::Calibrated, style.font_size),
            style: &style,
            html_text: true,
        };
        for text in [
            "",
            " N0",
            "N0 ",
            "A V",
            "A\tV",
            "A\r\nV",
            "A<br/>V",
            "<b>AV</b>",
            "A&amp;V",
            "A\u{00a0}V",
            "A\u{00ad}V",
            "A-V",
            "甲V",
        ] {
            assert!(
                model.single_plain_html_line_width(text, None).is_none(),
                "{text:?}"
            );
        }
        let overflowing = LineWidthModel {
            source: LineWidthSource::Heuristic(HeuristicTextWidth::Calibrated, f64::MAX),
            ..model
        };
        assert!(
            overflowing
                .single_plain_html_line_width("WW", None)
                .is_none()
        );
    }

    #[test]
    fn wrapping_uses_estimated_width_instead_of_character_count() {
        let measurer = DeterministicTextMeasurer::default();
        let metrics = measurer.measure_wrapped(
            "iiii WWWW",
            &TextStyle {
                font_size: 10.0,
                ..TextStyle::default()
            },
            Some(20.0),
            WrapMode::SvgLike,
        );

        assert_eq!(metrics.line_count, 3);
        assert!((metrics.width - 17.0).abs() < f64::EPSILON, "{metrics:?}");
    }

    #[test]
    fn long_word_splitting_keeps_zero_width_scalars_with_visible_text() {
        let mut completed = Vec::new();
        let result = DeterministicTextMeasurer::split_long_token_to_lines(
            "W\u{0301}W",
            8.0,
            &mut LineWidthModel {
                font_size: 10.0,
                source: LineWidthSource::Heuristic(HeuristicTextWidth::Compatibility, 10.0),
                style: &TextStyle::default(),
                html_text: false,
            },
            &mut completed,
        )
        .unwrap();
        let tail = result.tail;
        assert_eq!(completed, ["W\u{0301}", "W"]);
        assert!(tail.is_none(), "both visible graphemes exceed the line");

        let metrics = DeterministicTextMeasurer::default().measure_wrapped(
            "\u{0301}WW",
            &TextStyle {
                font_size: 10.0,
                ..TextStyle::default()
            },
            Some(8.5),
            WrapMode::SvgLike,
        );

        assert_eq!(metrics.line_count, 2);
        assert!((metrics.width - 8.5).abs() < f64::EPSILON, "{metrics:?}");
    }

    #[test]
    fn default_width_uses_sequence_aware_unicode_display_width() {
        let measurer = DeterministicTextMeasurer::default();
        let style = TextStyle {
            font_size: 16.0,
            ..TextStyle::default()
        };

        for sequence in ["👩‍🔬", "👨‍👩‍👧‍👦", "👍🏽", "🇨🇳", "1️⃣"]
        {
            let metrics = measurer.measure(sequence, &style);
            assert_eq!(metrics.width, 16.0, "sequence={sequence:?}");
        }
    }

    #[test]
    fn wrapping_splits_long_emoji_runs_only_at_grapheme_boundaries() {
        let measurer = DeterministicTextMeasurer::default();
        let style = TextStyle {
            font_size: 16.0,
            ..TextStyle::default()
        };
        let mut width_model = LineWidthModel {
            font_size: 16.0,
            source: LineWidthSource::Heuristic(HeuristicTextWidth::Compatibility, 16.0),
            style: &style,
            html_text: false,
        };

        for (text, first, second) in [
            ("👩‍🔬👨‍🔬", "👩‍🔬", "👨‍🔬"),
            ("👍🏽👍🏻", "👍🏽", "👍🏻"),
            ("🇨🇳🇺🇸", "🇨🇳", "🇺🇸"),
            ("1️⃣2️⃣", "1️⃣", "2️⃣"),
        ] {
            let mut completed = Vec::new();
            let result = DeterministicTextMeasurer::split_long_token_to_lines(
                text,
                16.0,
                &mut width_model,
                &mut completed,
            )
            .unwrap();
            let (tail, _) = result
                .tail
                .expect("the final emoji grapheme fits on the next line");
            assert_eq!(completed, [first], "text={text:?}");
            assert_eq!(tail, second, "text={text:?}");

            let metrics = measurer.measure_wrapped(text, &style, Some(16.0), WrapMode::SvgLike);
            assert_eq!(metrics.line_count, 2, "text={text:?}: {metrics:?}");
            assert_eq!(metrics.width, 16.0, "text={text:?}: {metrics:?}");
        }
    }

    #[test]
    fn long_word_split_work_is_linear_in_graphemes_and_output_bytes() {
        let mut width_model = LineWidthModel {
            font_size: 10.0,
            source: LineWidthSource::Heuristic(HeuristicTextWidth::Compatibility, 10.0),
            style: &TextStyle::default(),
            html_text: false,
        };

        for grapheme_count in [128, 256, 512] {
            let text = "W".repeat(grapheme_count);
            let mut lines = Vec::new();
            let result = DeterministicTextMeasurer::split_long_token_to_lines(
                &text,
                8.5,
                &mut width_model,
                &mut lines,
            )
            .unwrap();
            let (tail, _) = result.tail.expect("the final grapheme fits exactly");
            lines.push(tail.to_string());

            assert_eq!(lines.len(), grapheme_count);
            assert!(lines.iter().all(|line| line == "W"));
            assert_eq!(lines.concat(), text);
            assert_eq!(result.stats.grapheme_visits, grapheme_count);
            assert_eq!(result.stats.partitioned_bytes, text.len());
        }
    }

    #[test]
    fn long_word_split_work_accounts_for_bytes_inside_one_grapheme() {
        let mut width_model = LineWidthModel {
            font_size: 10.0,
            source: LineWidthSource::Heuristic(HeuristicTextWidth::Compatibility, 10.0),
            style: &TextStyle::default(),
            html_text: false,
        };

        for combining_scalars in [128, 256, 512] {
            let text = format!("W{}", "\u{0301}".repeat(combining_scalars));
            let mut lines = Vec::new();
            let result = DeterministicTextMeasurer::split_long_token_to_lines(
                &text,
                8.0,
                &mut width_model,
                &mut lines,
            )
            .unwrap();

            assert!(
                result.tail.is_none(),
                "the over-wide grapheme is emitted directly"
            );
            assert_eq!(lines, [text.as_str()]);
            assert_eq!(result.stats.grapheme_visits, 1);
            assert_eq!(result.stats.partitioned_bytes, text.len());
        }
    }

    #[test]
    fn long_word_final_tail_can_share_its_line_with_following_tokens() {
        let measurer = DeterministicTextMeasurer::default();
        let style = TextStyle {
            font_size: 10.0,
            ..TextStyle::default()
        };
        let mut width_model = LineWidthModel {
            font_size: 10.0,
            source: LineWidthSource::Heuristic(HeuristicTextWidth::Compatibility, 10.0),
            style: &TextStyle::default(),
            html_text: false,
        };
        let lines =
            DeterministicTextMeasurer::wrap_line("WWW i", 15.0, true, &mut width_model).unwrap();

        assert_eq!(lines, ["W", "W", "W i"]);
        let metrics = measurer.measure_wrapped("WWW i", &style, Some(15.0), WrapMode::SvgLike);
        assert_eq!(metrics.line_count, lines.len());
        assert_eq!(metrics.width.to_bits(), 14.6_f64.to_bits());
    }

    #[test]
    fn long_word_final_tail_discards_collapsible_invisible_prefix() {
        for invisible_prefix in ["\t ", "\r "] {
            for mut width_model in [
                LineWidthModel {
                    font_size: 10.0,
                    source: LineWidthSource::Heuristic(HeuristicTextWidth::Compatibility, 10.0),
                    style: &TextStyle::default(),
                    html_text: false,
                },
                LineWidthModel {
                    font_size: 10.0,
                    source: LineWidthSource::UniformAdvanceEm(0.6),
                    style: &TextStyle::default(),
                    html_text: false,
                },
            ] {
                let text = format!("{invisible_prefix}WWW");
                let lines =
                    DeterministicTextMeasurer::wrap_line(&text, 10.0, true, &mut width_model)
                        .unwrap();

                assert_eq!(lines, ["W", "W", "W"], "text={text:?}");
                assert!(
                    lines.iter().all(|line| width_model.width_px(line) <= 10.0),
                    "text={text:?}, lines={lines:?}"
                );
            }
        }
    }

    #[test]
    fn html_long_words_preserve_their_min_content_width() {
        let measurer = DeterministicTextMeasurer::default();
        let style = TextStyle {
            font_size: 10.0,
            ..TextStyle::default()
        };

        let metrics = measurer.measure_wrapped(
            "Supercalifragilisticexpialidocious",
            &style,
            Some(20.0),
            WrapMode::HtmlLike,
        );

        assert_eq!(metrics.line_count, 1);
        assert!(metrics.width > 20.0, "{metrics:?}");
    }

    #[test]
    fn html_wrapping_uses_unicode_soft_breaks_and_fixed_container_width() {
        let measurer = DeterministicTextMeasurer::default();
        let style = TextStyle {
            font_size: 10.0,
            ..TextStyle::default()
        };

        let cjk = measurer.measure_wrapped("负责人审批", &style, Some(25.0), WrapMode::HtmlLike);
        assert_eq!(cjk.line_count, 3);
        assert_eq!(cjk.width.to_bits(), 25.0_f64.to_bits());

        let breakable =
            measurer.measure_wrapped("alpha beta", &style, Some(40.0), WrapMode::HtmlLike);
        assert_eq!(breakable.line_count, 2);
        assert_eq!(breakable.width.to_bits(), 40.0_f64.to_bits());

        let hyphenated =
            measurer.measure_wrapped("half-rounded", &style, Some(21.5), WrapMode::HtmlLike);
        assert_eq!(hyphenated.line_count, 2);
        assert!(
            hyphenated.width > 21.5,
            "unbreakable segment keeps min-content width: {hyphenated:?}"
        );

        let preserved_spaces =
            measurer.measure_wrapped("a  b", &style, Some(7.0), WrapMode::HtmlLike);
        assert_eq!(preserved_spaces.line_count, 3);
        assert!(preserved_spaces.width > 7.0, "{preserved_spaces:?}");
    }

    #[test]
    fn html_soft_hyphen_is_hidden_until_selected_and_contributes_its_visible_width() {
        let measurer = DeterministicTextMeasurer {
            char_width_factor: 1.0,
            ..DeterministicTextMeasurer::default()
        };
        let style = TextStyle {
            font_size: 10.0,
            ..TextStyle::default()
        };
        let text = "alpha\u{00ad}beta";

        let natural = measurer.measure_wrapped(text, &style, None, WrapMode::HtmlLike);
        assert_eq!(natural.width, 90.0);
        assert_eq!(natural.line_count, 1);
        let fitted = measurer.measure_wrapped(text, &style, Some(90.0), WrapMode::HtmlLike);
        assert_eq!(fitted.width, 90.0);
        assert_eq!(fitted.line_count, 1);

        let wrapped = measurer.measure_wrapped(text, &style, Some(60.0), WrapMode::HtmlLike);
        assert_eq!(wrapped.line_count, 2);
        assert_eq!(wrapped.width, 60.0);
        let (wrapped, raw_width) =
            measurer.measure_wrapped_with_raw_width(text, &style, Some(50.0), WrapMode::HtmlLike);
        assert_eq!(wrapped.line_count, 2);
        assert_eq!(
            wrapped.width, 60.0,
            "the selected hyphen contributes min-content width"
        );
        assert_eq!(raw_width, Some(90.0));
    }

    #[test]
    fn html_inactive_break_spaces_trims_only_collapsible_edges_and_keeps_raw_width() {
        let measurer = DeterministicTextMeasurer {
            char_width_factor: 1.0,
            ..DeterministicTextMeasurer::default()
        };
        let style = TextStyle {
            font_size: 10.0,
            ..TextStyle::default()
        };
        let text = " A  B\u{00a0} ";
        let natural = measurer.measure_wrapped(text, &style, None, WrapMode::HtmlLike);
        assert_eq!(natural.width, 70.0);
        let (fitted, raw) =
            measurer.measure_wrapped_with_raw_width(text, &style, Some(70.0), WrapMode::HtmlLike);
        assert_eq!(fitted.width, 50.0);
        assert_eq!(fitted.line_count, 1);
        assert_eq!(raw, Some(70.0));

        let (active, raw) =
            measurer.measure_wrapped_with_raw_width(text, &style, Some(60.0), WrapMode::HtmlLike);
        assert_eq!(active.line_count, 2);
        assert_eq!(active.width, 60.0);
        assert_eq!(raw, Some(70.0));
    }

    #[test]
    fn html_soft_hyphen_callback_preserves_shaping_controls_in_complete_candidates() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&calls);
        let measurer = DeterministicTextMeasurer::default().with_width_callback(move |text, _| {
            recorded.lock().unwrap().push(text.to_string());
            match text {
                "f\u{00ad}fi" => 18.0,
                "f-" => 16.0,
                "fi" => 11.0,
                _ => text.chars().filter(|ch| *ch != '\u{00ad}').count() as f64 * 10.0,
            }
        });
        let style = TextStyle::default();
        let text = "f\u{00ad}fi";

        let natural = measurer.measure_wrapped(text, &style, None, WrapMode::HtmlLike);
        assert_eq!(natural.width, 18.0);
        assert_eq!(&*calls.lock().unwrap(), &["f\u{00ad}fi"]);
        calls.lock().unwrap().clear();

        let wrapped = measurer.measure_wrapped(text, &style, Some(16.0), WrapMode::HtmlLike);
        assert_eq!(wrapped.line_count, 2);
        assert_eq!(wrapped.width, 16.0);
        let calls = calls.lock().unwrap();
        assert!(calls.iter().any(|candidate| candidate == "f\u{00ad}fi"));
        assert!(calls.iter().any(|candidate| candidate == "f-"));
        assert!(calls.iter().any(|candidate| candidate == "fi"));
    }

    #[test]
    fn decoded_html_line_width_keeps_literal_markup_and_matches_streamed_candidates() {
        let style = TextStyle {
            font_size: 10.0,
            ..TextStyle::default()
        };
        for char_width_factor in [0.0, 1.0] {
            let measurer = DeterministicTextMeasurer {
                char_width_factor,
                ..DeterministicTextMeasurer::default()
            };
            let text = "left<br>👩‍🔬A\u{301}right";
            let expected = measurer.measure_html_line_width_px(text, &style);
            let mut streamed = measurer
                .begin_html_line_width(crate::text::measurement::TRUSTED_MEASUREMENT, &style)
                .expect("built-in line width");
            for part in ["left<", "br>", "👩", "\u{200d}", "🔬A", "\u{301}right"] {
                streamed.push_text(part);
            }
            assert_eq!(streamed.width_px().to_bits(), expected.to_bits());
            assert!(
                expected
                    > measurer
                        .measure_wrapped(text, &style, None, WrapMode::HtmlLike)
                        .width
            );
            assert_eq!(
                measurer
                    .measure_html_line_width_px("a\u{00ad}b", &style)
                    .to_bits(),
                measurer.measure_html_line_width_px("ab", &style).to_bits()
            );
        }

        let calls = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&calls);
        let callback = DeterministicTextMeasurer::default().with_width_callback(move |text, _| {
            recorded.lock().unwrap().push(text.to_string());
            23.5
        });
        assert_eq!(callback.measure_html_line_width_px("a<br>b", &style), 23.5);
        assert_eq!(&*calls.lock().unwrap(), &["a<br>b"]);
    }

    #[test]
    fn svg_computed_length_preserves_inline_fragment_spaces() {
        let style = TextStyle {
            font_size: 10.0,
            ..Default::default()
        };
        let measurer = DeterministicTextMeasurer {
            char_width_factor: 1.0,
            ..Default::default()
        };
        assert_eq!(
            measurer.measure_svg_text_computed_length_px("A", &style)
                + measurer.measure_svg_text_computed_length_px(" B", &style),
            30.0
        );
        assert_eq!(
            measurer.measure_svg_text_computed_length_px("A<br/>B", &style),
            70.0
        );
        let callback = measurer.with_width_callback(|text, _| text.chars().count() as f64 * 10.0);
        assert_eq!(
            callback.measure_svg_text_computed_length_px(" B", &style),
            20.0
        );
    }

    #[test]
    fn raw_svg_probes_preserve_literal_markup_and_collapse_only_svg_whitespace() {
        let measurer = DeterministicTextMeasurer {
            char_width_factor: 1.0,
            ..Default::default()
        };
        let style = TextStyle {
            font_size: 10.0,
            ..Default::default()
        };
        let text = "  A<br/>\n B  ";
        let visible = "A<br/> B";
        assert_eq!(
            measurer.measure_svg_raw_text_bbox_width_px(text, &style),
            visible.len() as f64 * 10.0
        );
        assert_eq!(
            measurer.measure_svg_raw_text_bbox_height_px(text, &style),
            11.0
        );
        assert_eq!(
            measurer.measure_svg_text_bbox_x(" A<br/> B ", &style),
            (50.0, 50.0)
        );
        assert_eq!(
            measurer.measure_svg_text_computed_length_px(" A<br/> B ", &style),
            100.0
        );
        assert_eq!(
            measurer.measure_canvas_text_width_px("  A<br/>\n B  ", &style),
            130.0
        );
        assert_eq!(
            measurer.measure_canvas_text_width_px("a\u{00ad}b", &style),
            20.0
        );
        assert_eq!(
            measurer.measure_svg_preserved_tspan_text_bbox_width_px("A  B", &style),
            40.0
        );
        let seen = Arc::new(Mutex::new(Vec::new()));
        let calls = Arc::clone(&seen);
        let callback = measurer.with_width_callback(move |text, _| {
            calls.lock().unwrap().push(text.to_owned());
            text.len() as f64 * 10.0
        });
        assert_eq!(
            callback.measure_svg_raw_text_bbox_width_px(text, &style),
            visible.len() as f64 * 10.0
        );
        assert_eq!(&*seen.lock().unwrap(), &[visible]);
    }

    #[test]
    fn repeated_measurement_is_bitwise_deterministic() {
        let measurer = DeterministicTextMeasurer::default();
        let style = TextStyle {
            font_size: 16.0,
            ..TextStyle::default()
        };
        let first = measurer.measure_wrapped(
            "Latin / 中文 / 🙂 / e\u{0301}",
            &style,
            Some(80.0),
            WrapMode::SvgLike,
        );
        let second = measurer.measure_wrapped(
            "Latin / 中文 / 🙂 / e\u{0301}",
            &style,
            Some(80.0),
            WrapMode::SvgLike,
        );

        assert_eq!(first.width.to_bits(), second.width.to_bits());
        assert_eq!(first.height.to_bits(), second.height.to_bits());
        assert_eq!(first.line_count, second.line_count);
    }

    #[test]
    fn exact_natural_width_does_not_trigger_a_spurious_wrap() {
        let measurer = DeterministicTextMeasurer::default();
        let style = TextStyle {
            font_size: 16.0,
            ..TextStyle::default()
        };
        let text = "FtQHasK pGRJ";

        for mode in [WrapMode::SvgLike, WrapMode::HtmlLike] {
            let natural = measurer.measure_wrapped(text, &style, None, mode);
            let fitted = measurer.measure_wrapped(text, &style, Some(natural.width), mode);
            assert_eq!(fitted.line_count, 1, "{mode:?}: {natural:?} -> {fitted:?}");
            assert_eq!(fitted.width.to_bits(), natural.width.to_bits());
        }
    }

    #[test]
    fn non_additive_callback_fits_at_exact_natural_width() {
        let measurer = DeterministicTextMeasurer::default().with_width_callback(|text, _| {
            let count = text.chars().count();
            count as f64 * 10.0 - count.saturating_sub(1) as f64
        });
        let style = TextStyle::default();
        let text = "A V";

        for mode in [WrapMode::SvgLike, WrapMode::HtmlLike] {
            let natural = measurer.measure_wrapped(text, &style, None, mode);
            assert_eq!(natural.width, 28.0);
            let fitted = measurer.measure_wrapped(text, &style, Some(natural.width), mode);
            assert_eq!(fitted.line_count, 1, "{mode:?}: {natural:?} -> {fitted:?}");
            assert_eq!(fitted.width.to_bits(), natural.width.to_bits());
        }
    }

    #[test]
    fn callback_preserves_html_fixed_width_and_long_word_overflow() {
        let measurer = DeterministicTextMeasurer::default()
            .with_width_callback(|text, _| text.graphemes(true).count() as f64 * 10.0);
        let style = TextStyle::default();

        let breakable =
            measurer.measure_wrapped("alpha beta", &style, Some(60.0), WrapMode::HtmlLike);
        assert_eq!(breakable.line_count, 2);
        assert_eq!(breakable.width, 60.0);

        let long_word =
            measurer.measure_wrapped("abcdefgh", &style, Some(30.0), WrapMode::HtmlLike);
        assert_eq!(long_word.line_count, 1);
        assert_eq!(long_word.width, 80.0);
    }

    #[test]
    fn callback_svg_wrapping_splits_only_at_grapheme_boundaries() {
        let measurer = DeterministicTextMeasurer::default()
            .with_width_callback(|text, _| text.graphemes(true).count() as f64 * 10.0);

        let metrics =
            measurer.measure_wrapped("👩‍🔬👨‍🔬", &TextStyle::default(), Some(10.0), WrapMode::SvgLike);

        assert_eq!(metrics.line_count, 2);
        assert_eq!(metrics.width, 10.0);
    }

    #[test]
    fn callback_receives_complete_text_and_returns_pixel_width() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&calls);
        let measurer =
            DeterministicTextMeasurer::default().with_width_callback(move |text, style| {
                let mut calls = recorded.lock().unwrap();
                calls.push((text.to_string(), style.font_size));
                36.0 + calls.len() as f64
            });
        let style = TextStyle {
            font_size: 99.0,
            ..TextStyle::default()
        };

        assert_eq!(measurer.measure("ffi", &style).width, 37.0);
        assert_eq!(&*calls.lock().unwrap(), &[("ffi".to_string(), 99.0)]);
        calls.lock().unwrap().clear();

        let (metrics, raw) =
            measurer.measure_wrapped_with_raw_width("ffi", &style, Some(120.0), WrapMode::HtmlLike);
        assert_eq!(raw, Some(37.0));
        assert_eq!(metrics.width, 40.0);
        assert_eq!(metrics.line_count, 1);
        let calls = calls.lock().unwrap();
        assert_eq!(calls.len(), 4);
        assert!(
            calls
                .iter()
                .all(|(text, size)| text == "ffi" && *size == 99.0)
        );
    }

    #[test]
    fn shared_wrapping_matches_existing_modes_and_preserves_native_line_height() {
        let width = |text: &str| {
            let count = text.graphemes(true).count();
            count as f64 * 10.0 - count.saturating_sub(1) as f64
        };
        let measurer =
            DeterministicTextMeasurer::default().with_width_callback(move |text, _| width(text));
        let style = TextStyle::default();

        for mode in [
            WrapMode::SvgLike,
            WrapMode::SvgLikeSingleRun,
            WrapMode::HtmlLike,
        ] {
            for text in [
                "",
                "a  b",
                "alpha beta",
                "abcdefgh",
                "甲乙丙",
                "👩‍🔬👨‍🔬",
                "a<BR/>b\n",
            ] {
                for limit in [None, Some(20.0), Some(60.0), Some(f64::NAN)] {
                    let expected =
                        measurer.measure_wrapped_with_raw_width(text, &style, limit, mode);
                    let actual =
                        try_measure_wrapped_text(text, &style, limit, mode, 23.75, |text, _| {
                            Ok::<_, ()>(width(text))
                        })
                        .unwrap();
                    assert_eq!(actual.metrics.width.to_bits(), expected.0.width.to_bits());
                    assert_eq!(actual.metrics.line_count, expected.0.line_count);
                    assert_eq!(actual.raw_width, expected.1);
                    assert_eq!(actual.lines.len(), actual.metrics.line_count);
                    assert_eq!(actual.metrics.height, actual.lines.len() as f64 * 23.75);
                }
            }
        }
    }

    #[test]
    fn shared_wrapping_returns_emitted_grapheme_lines_and_html_raw_width() {
        let style = TextStyle::default();
        let svg = try_measure_wrapped_text(
            "👩‍🔬👨‍🔬",
            &style,
            Some(10.0),
            WrapMode::SvgLike,
            17.0,
            |text, _| Ok::<_, ()>(text.graphemes(true).count() as f64 * 10.0),
        )
        .unwrap();
        assert_eq!(svg.lines, ["👩‍🔬", "👨‍🔬"]);
        assert_eq!(svg.metrics.height, 34.0);
        assert_eq!(svg.raw_width, None);

        let html = try_measure_wrapped_text(
            "alpha beta",
            &style,
            Some(60.0),
            WrapMode::HtmlLike,
            19.0,
            |text, _| Ok::<_, ()>(text.len() as f64 * 10.0),
        )
        .unwrap();
        assert_eq!(html.lines, ["alpha ", "beta"]);
        assert_eq!(html.metrics.width, 60.0);
        assert_eq!(html.metrics.height, 38.0);
        assert_eq!(html.raw_width, Some(100.0));
    }

    #[test]
    fn shared_wrapping_propagates_errors_without_further_probes() {
        let style = TextStyle::default();
        for mode in [WrapMode::SvgLike, WrapMode::HtmlLike] {
            let mut probes = Vec::new();
            let result = try_measure_wrapped_text(
                "alpha beta",
                &style,
                Some(40.0),
                mode,
                19.0,
                |text, _| {
                    probes.push(text.to_string());
                    Err::<f64, _>("canceled")
                },
            );
            assert_eq!(result.unwrap_err(), "canceled");
            assert_eq!(probes.len(), 1);
        }
    }
}
