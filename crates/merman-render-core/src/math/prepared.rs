//! Operation-scoped math preparation for browser and native SVG projections.
//!
//! Family layout owns occurrence identity and terminal style resolution. This module performs one
//! backend preparation for that resolved request. The retained XHTML payload always feeds the
//! browser/Parity writer; native geometry stays in a separate private payload transported by the
//! evidence lease to the ResvgSafe pipeline.

#[cfg(any(feature = "math", feature = "paint-scene"))]
use std::borrow::Cow;
#[cfg(any(test, feature = "math", feature = "test-support"))]
use std::cell::Cell;
use std::fmt;
#[cfg(feature = "math")]
use std::fmt::Write as _;
use std::sync::Arc;

#[cfg(any(test, feature = "math", feature = "test-support"))]
use merman_markup::sanitize::{SanitizeFailure, SanitizeOutputSink};
#[cfg(any(
    test,
    feature = "math",
    feature = "test-support",
    feature = "paint-scene"
))]
use merman_model::OperationPhase;
use merman_model::presentation::PresentationConfig;

use super::MathRenderer;
#[cfg(feature = "math")]
use super::{LegacyRatexBudget, RatexMathLineMetrics, ratex_source_work};
#[cfg(any(test, feature = "math", feature = "test-support"))]
use crate::html::{HtmlOutputError, HtmlSanitizeSink};
use crate::resources::{
    OperationWorkError, OperationWorkMeter, RenderResourcePolicy, RenderResourceProfile,
};
#[cfg(feature = "math")]
use crate::text::trim_html_collapsible_ascii_whitespace;
use crate::text::{TextMeasurer, TextMetrics, TextStyle, WrapMode};

#[cfg(all(feature = "math", feature = "styled-html-labels"))]
mod mixed_projection;

pub const BROWSER_ONLY_MATH_NATIVE_UNAVAILABLE_ATTRIBUTE: &str =
    r#"data-merman-math-native="unavailable""#;
pub const PREPARED_MATH_OCCURRENCE_ATTRIBUTE: &str = "data-merman-prepared-math-occurrence";
pub const PREPARED_MATH_TERMINAL_SWITCH_ATTRIBUTE: &str =
    r#"data-merman-prepared-math-switch="v1""#;

#[cfg(any(test, feature = "math", feature = "test-support"))]
#[derive(Debug)]
struct RawPreparedMathLabel {
    html: String,
    metrics: TextMetrics,
    max_line_height_px: f64,
    max_math_height_px: Option<f64>,
    native_projection: Option<Arc<PreparedMathNativeProjection>>,
    compact_parts: Vec<CompactMathPart>,
}

#[cfg(any(test, feature = "math", feature = "test-support"))]
impl RawPreparedMathLabel {
    #[cfg(any(test, feature = "test-support"))]
    fn new(html: impl Into<String>, metrics: TextMetrics) -> Self {
        let max_line_height_px = metrics.height / metrics.line_count.max(1) as f64;
        Self::with_max_line_height(html, metrics, max_line_height_px, None)
    }

    fn with_max_line_height(
        html: impl Into<String>,
        metrics: TextMetrics,
        max_line_height_px: f64,
        max_math_height_px: Option<f64>,
    ) -> Self {
        Self {
            html: html.into(),
            metrics,
            max_line_height_px,
            max_math_height_px,
            native_projection: None,
            compact_parts: Vec::new(),
        }
    }

    #[cfg(feature = "math")]
    fn with_native_projection(
        html: impl Into<String>,
        metrics: TextMetrics,
        max_line_height_px: f64,
        max_math_height_px: f64,
        native_projection: PreparedMathNativeProjection,
    ) -> Self {
        Self {
            html: html.into(),
            metrics,
            max_line_height_px,
            max_math_height_px: Some(max_math_height_px),
            native_projection: Some(Arc::new(native_projection)),
            compact_parts: Vec::new(),
        }
    }
}

/// Native geometry owned by preparation, never recovered from browser XHTML.
///
/// The fragment retains the producer's nested SVG viewports, clipping and paint. Dimensions use
/// the same serialized precision as the fragment so placement does not reinterpret its markup.
#[derive(Debug)]
pub struct PreparedMathNativeProjection {
    svg: String,
    width_px: f64,
    height_px: f64,
    fingerprint: super::PreparedMathProjectionFingerprint,
    vector: Option<Box<super::PreparedMathVectorProjection>>,
    parts: Vec<CompactMathPart>,
}

impl PreparedMathNativeProjection {
    #[cfg(any(test, feature = "test-support", feature = "math"))]
    pub fn new(svg: String, width_px: f64, height_px: f64) -> Self {
        Self {
            vector: None,
            parts: Vec::new(),
            fingerprint: super::PreparedMathProjectionFingerprint::from_projection(&svg),
            svg,
            width_px: format_number(width_px)
                .parse()
                .expect("formatted math width"),
            height_px: format_number(height_px)
                .parse()
                .expect("formatted math height"),
        }
    }

    pub fn svg(&self) -> &str {
        &self.svg
    }

    pub const fn width_px(&self) -> f64 {
        self.width_px
    }

    pub const fn height_px(&self) -> f64 {
        self.height_px
    }

    pub const fn fingerprint(&self) -> super::PreparedMathProjectionFingerprint {
        self.fingerprint
    }

    pub fn vector(&self) -> Option<&super::PreparedMathVectorProjection> {
        self.vector.as_deref().or(match self.parts.as_slice() {
            [CompactMathPart::Formula { vector, .. }] => vector.as_deref(),
            _ => None,
        })
    }

    pub fn with_vector(mut self, vector: super::PreparedMathVectorProjection) -> Self {
        self.vector = Some(Box::new(vector));
        self
    }

    pub(crate) fn retained_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            .saturating_add(self.svg.len())
            .saturating_add(
                self.vector
                    .as_deref()
                    .map_or(0, super::PreparedMathVectorProjection::retained_bytes),
            )
            .saturating_add(compact_parts_bytes(&self.parts))
    }
}

#[derive(Debug)]
#[cfg_attr(not(all(feature = "math", feature = "paint-scene")), allow(dead_code))]
enum CompactMathPart {
    Formula {
        origin: [f64; 2],
        px_per_em: f64,
        height: f64,
        source: Option<String>,
        vector: Option<Box<super::PreparedMathVectorProjection>>,
    },
    Prose {
        position: [f64; 2],
        text: String,
        size: f64,
        weight: Option<u16>,
        italic: bool,
        fill: Option<super::PreparedMathColor>,
    },
}

fn compact_parts_bytes(parts: &Vec<CompactMathPart>) -> usize {
    parts.iter().fold(
        parts
            .capacity()
            .saturating_mul(size_of::<CompactMathPart>()),
        |bytes, part| {
            bytes.saturating_add(match part {
                CompactMathPart::Formula { source, vector, .. } => {
                    source.as_ref().map_or(0, String::capacity).saturating_add(
                        vector
                            .as_deref()
                            .map_or(0, super::PreparedMathVectorProjection::retained_bytes),
                    )
                }
                CompactMathPart::Prose { text, .. } => text.capacity(),
            })
        },
    )
}

#[cfg(feature = "paint-scene")]
pub(super) type CompactMathSceneItem<'a> =
    (crate::paint_scene::SceneItem<'a>, std::ops::Range<usize>);

#[cfg(feature = "paint-scene")]
impl super::NativeMathFallbackPolicy {
    pub fn unavailable_source<'a>(
        self,
        source: &'a str,
        work: &OperationWorkMeter,
    ) -> crate::Result<Cow<'a, str>> {
        match self {
            Self::Strict => {
                work.checkpoint(OperationPhase::Emit)?;
                Err(crate::Error::UnsupportedSvgOutputProfile {
                    profile: crate::svg_output::SvgOutputProfile::NativeCompact,
                    reason: "math-label",
                })
            }
            Self::FallbackToSourceText => Ok(Cow::Borrowed(source)),
            Self::Drop => {
                work.charge_emit_work(1 + source.len().div_ceil(32))?;
                let mut prose = String::new();
                for (index, mut line) in crate::text::split_mermaid_common_br_lines(source)
                    .into_iter()
                    .enumerate()
                {
                    work.checkpoint(OperationPhase::Emit)?;
                    if index != 0 {
                        prose.push_str("<br>");
                    }
                    while let Some(formula) = super::take_delimited_math_fragment(&mut line) {
                        work.checkpoint(OperationPhase::Emit)?;
                        prose.push_str(formula.leading_text);
                    }
                    prose.push_str(line);
                }
                Ok(Cow::Owned(prose))
            }
        }
    }
}

#[cfg(feature = "math")]
impl CompactMathPart {
    fn translate(&mut self, [dx, dy]: [f64; 2]) {
        let point = match self {
            Self::Formula { origin, .. } => origin,
            Self::Prose { position, .. } => position,
        };
        point[0] += dx;
        point[1] += dy;
    }

    fn prose(text: String, position: [f64; 2], size: f64) -> Self {
        Self::Prose {
            position,
            text,
            size,
            weight: None,
            italic: false,
            fill: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MathLabelShell {
    Flowchart,
    Sequence,
}

#[derive(Clone, Copy)]
#[cfg_attr(
    not(any(test, feature = "math", feature = "test-support")),
    allow(dead_code)
)]
pub struct PrepareMathLabelRequest<'a> {
    text: &'a str,
    config: &'a PresentationConfig,
    style: &'a TextStyle,
    foreground: &'a str,
    text_measurer: Option<&'a dyn TextMeasurer>,
    max_width_px: Option<f64>,
    #[cfg(any(test, feature = "test-support"))]
    wrap_mode: WrapMode,
    shell: MathLabelShell,
    occurrence_id: Option<&'a super::PreparedMathOccurrenceId>,
    shared_source: Option<&'a Arc<str>>,
    owner_retained_bytes: usize,
}

impl<'a> PrepareMathLabelRequest<'a> {
    pub const fn flowchart(
        text: &'a str,
        config: &'a PresentationConfig,
        style: &'a TextStyle,
        foreground: &'a str,
        max_width_px: Option<f64>,
        _wrap_mode: WrapMode,
    ) -> Self {
        Self {
            text,
            config,
            style,
            foreground,
            text_measurer: None,
            max_width_px,
            #[cfg(any(test, feature = "test-support"))]
            wrap_mode: _wrap_mode,
            shell: MathLabelShell::Flowchart,
            occurrence_id: None,
            shared_source: None,
            owner_retained_bytes: 0,
        }
    }

    pub const fn with_text_measurer(mut self, text_measurer: &'a dyn TextMeasurer) -> Self {
        self.text_measurer = Some(text_measurer);
        self
    }

    pub const fn with_owner_retained_bytes(mut self, retained_bytes: usize) -> Self {
        self.owner_retained_bytes = retained_bytes;
        self
    }

    pub const fn with_occurrence_id(
        mut self,
        occurrence_id: &'a super::PreparedMathOccurrenceId,
    ) -> Self {
        self.occurrence_id = Some(occurrence_id);
        self
    }

    /// Reuses an owner-allocated source string so unavailable labels avoid duplicating and
    /// double-charging retained source bytes on the `Strict` path.
    pub const fn with_shared_source(mut self, source: &'a Arc<str>) -> Self {
        self.shared_source = Some(source);
        self
    }

    pub const fn sequence(
        text: &'a str,
        config: &'a PresentationConfig,
        style: &'a TextStyle,
        foreground: &'a str,
    ) -> Self {
        Self {
            text,
            config,
            style,
            foreground,
            text_measurer: None,
            max_width_px: None,
            #[cfg(any(test, feature = "test-support"))]
            wrap_mode: WrapMode::HtmlLike,
            shell: MathLabelShell::Sequence,
            occurrence_id: None,
            shared_source: None,
            owner_retained_bytes: 0,
        }
    }
}

#[derive(Debug)]
pub struct PreparedMathLabel {
    metrics: TextMetrics,
    max_line_height_px: f64,
    max_math_height_px: Option<f64>,
    browser_xhtml: Arc<str>,
    occurrence_id: Option<super::PreparedMathOccurrenceId>,
    native_projection: Option<Arc<PreparedMathNativeProjection>>,
    compact_parts: Vec<CompactMathPart>,
    fallback_source: Option<Arc<str>>,
    owns_fallback_source: bool,
}

impl PreparedMathLabel {
    #[cfg(feature = "paint-scene")]
    pub fn has_compact_parts(&self) -> bool {
        !self.compact_parts().is_empty()
    }

    #[cfg(feature = "paint-scene")]
    fn compact_parts(&self) -> &[CompactMathPart] {
        self.native_projection
            .as_ref()
            .map_or(self.compact_parts.as_slice(), |native| {
                native.parts.as_slice()
            })
    }

    #[cfg(feature = "paint-scene")]
    pub fn compact_scene<'a>(
        &'a self,
        origin: [f64; 2],
        (style, reserved_bounds): (
            crate::paint_scene::SceneTextStyle<'a>,
            crate::paint_scene::SceneBox,
        ),
        policy: super::NativeMathFallbackPolicy,
        commands: &mut Vec<crate::paint_scene::ScenePathCommand>,
        meter: &OperationWorkMeter,
    ) -> crate::Result<Vec<CompactMathSceneItem<'a>>> {
        use crate::paint_scene::{
            SceneItem, SceneText, SceneTextAnchor, SceneTextBaseline, SceneTextStyle,
        };

        let point = |local: [f64; 2]| [origin[0] + local[0], origin[1] + local[1]];
        let text_item = |text, position, style| {
            SceneItem::Text(SceneText {
                text,
                position,
                dy: 0.0,
                anchor: SceneTextAnchor::Start,
                baseline: SceneTextBaseline::Alphabetic,
                reserved_bounds: Some(reserved_bounds),
                style,
            })
        };
        let mut items = Vec::new();
        for part in self.compact_parts() {
            meter.charge_emit_work(1)?;
            match part {
                CompactMathPart::Formula {
                    origin,
                    px_per_em,
                    height,
                    source,
                    vector,
                } => {
                    if let Some(vector) = vector {
                        vector.append_scene(
                            point(*origin),
                            *px_per_em,
                            style.fill,
                            commands,
                            &mut items,
                            meter,
                        )?;
                    } else if let Some(source) = source {
                        if policy == super::NativeMathFallbackPolicy::Drop {
                            continue;
                        }
                        policy.unavailable_source(source, meter)?;
                        meter.charge_emit_work(source.len().div_ceil(32))?;
                        items.push((
                            text_item(source, point([origin[0], origin[1] + height]), style),
                            0..0,
                        ));
                    }
                }
                CompactMathPart::Prose {
                    position,
                    text,
                    size,
                    weight,
                    italic,
                    fill,
                } => {
                    meter.charge_emit_work(text.len().div_ceil(32))?;
                    items.push((
                        text_item(
                            text,
                            point(*position),
                            SceneTextStyle {
                                size: *size,
                                weight: weight.or(style.weight),
                                style: if *italic {
                                    crate::text::FontStyle::Italic
                                } else {
                                    style.style
                                },
                                fill: fill.map_or(style.fill, |fill| fill.scene_color(style.fill)),
                                ..style
                            },
                        ),
                        0..0,
                    ));
                }
            }
        }
        Ok(items)
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn for_test(metrics: TextMetrics) -> Self {
        Self {
            metrics,
            max_line_height_px: metrics.height,
            max_math_height_px: None,
            browser_xhtml: Arc::from("<span/>"),
            occurrence_id: None,
            native_projection: None,
            compact_parts: Vec::new(),
            fallback_source: None,
            owns_fallback_source: false,
        }
    }

    pub const fn metrics(&self) -> TextMetrics {
        self.metrics
    }

    pub const fn max_line_height_px(&self) -> f64 {
        self.max_line_height_px
    }

    pub const fn max_math_height_px(&self) -> Option<f64> {
        self.max_math_height_px
    }

    pub fn browser_xhtml(&self) -> &str {
        &self.browser_xhtml
    }

    pub fn native_projection(&self) -> Option<&Arc<PreparedMathNativeProjection>> {
        self.native_projection.as_ref()
    }

    pub fn expectation(&self, expected_emissions: usize) -> Option<super::PreparedMathExpectation> {
        let occurrence_id = self.occurrence_id.clone()?;
        Some(match &self.native_projection {
            Some(projection) => super::PreparedMathExpectation::available(
                occurrence_id,
                projection.fingerprint(),
                expected_emissions,
            ),
            None => {
                let expectation =
                    super::PreparedMathExpectation::unavailable(occurrence_id, expected_emissions);
                match &self.fallback_source {
                    Some(source) => expectation.with_fallback_source(Arc::clone(source)),
                    None => expectation,
                }
            }
        })
    }

    /// Exact bytes owned by this artifact under the prepared-math accounting contract.
    pub fn retained_bytes(&self) -> usize {
        let fallback_source_bytes = if self.owns_fallback_source {
            self.fallback_source.as_deref().map_or(0, str::len)
        } else {
            0
        };
        std::mem::size_of::<Self>()
            .checked_add(self.browser_xhtml.len())
            .and_then(|bytes| bytes.checked_add(compact_parts_bytes(&self.compact_parts)))
            .and_then(|bytes| bytes.checked_add(fallback_source_bytes))
            .and_then(|bytes| {
                bytes.checked_add(
                    self.native_projection
                        .as_ref()
                        .map_or(0, |projection| projection.retained_bytes()),
                )
            })
            .and_then(|bytes| {
                bytes.checked_add(
                    self.occurrence_id
                        .as_ref()
                        .map_or(0, |occurrence_id| occurrence_id.as_str().len()),
                )
            })
            .unwrap_or(usize::MAX)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MathPreparationUnavailable {
    BackendUnavailable,
    BackendDeclined,
    MixedContent,
    NotMath,
    UnsupportedPaint,
}

#[derive(Debug, Clone)]
pub enum MathPreparationOutcome {
    Prepared(Arc<PreparedMathLabel>),
    Unavailable(MathPreparationUnavailable),
}

impl MathPreparationOutcome {
    pub fn prepared(&self) -> Option<&PreparedMathLabel> {
        match self {
            Self::Prepared(prepared) => Some(prepared),
            Self::Unavailable(_) => None,
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub const fn unavailable_reason(&self) -> Option<MathPreparationUnavailable> {
        match self {
            Self::Prepared(_) => None,
            Self::Unavailable(reason) => Some(*reason),
        }
    }
}

#[derive(Clone)]
pub enum ConfiguredMathBackend {
    #[cfg(feature = "math")]
    CompiledRatex,
    #[cfg(any(test, feature = "test-support"))]
    External(Arc<dyn MathRenderer + Send + Sync>),
}

impl ConfiguredMathBackend {
    pub const fn is_compiled_ratex(&self) -> bool {
        match *self {
            #[cfg(feature = "math")]
            Self::CompiledRatex => true,
            #[cfg(any(test, feature = "test-support"))]
            Self::External(_) => false,
        }
    }

    #[cfg(feature = "math")]
    pub const fn compiled_ratex() -> Self {
        Self::CompiledRatex
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn external(renderer: Arc<dyn MathRenderer + Send + Sync>) -> Self {
        Self::External(renderer)
    }

    /// Reports whether this monolithic backend is admissible under the operation resource profile.
    ///
    /// Every currently supported backend returns a complete allocated `String`. That contract is
    /// compatible with the cooperative and trusted profiles, but it cannot enforce Merman's
    /// in-process memory ceiling for hostile input. The constrained profile therefore rejects math
    /// during capability planning, before a backend or child process is invoked. A future bounded
    /// sink backend can make this decision backend-specific without weakening that boundary.
    pub const fn supports_resource_policy(&self, policy: RenderResourcePolicy) -> bool {
        !matches!(policy.profile(), RenderResourceProfile::Constrained)
    }

    /// Compatibility view used only by legacy, non-prepared projection paths.
    pub fn renderer(&self) -> &(dyn MathRenderer + Send + Sync) {
        match *self {
            #[cfg(feature = "math")]
            Self::CompiledRatex => &super::RatexMathRenderer,
            #[cfg(any(test, feature = "test-support"))]
            Self::External(ref renderer) => renderer.as_ref(),
        }
    }

    pub fn prepare(
        &self,
        request: PrepareMathLabelRequest<'_>,
        work_meter: &Arc<OperationWorkMeter>,
    ) -> Result<MathPreparationOutcome, OperationWorkError> {
        work_meter.preflight_prepared_text_retained_bytes(request.owner_retained_bytes)?;
        match *self {
            #[cfg(feature = "math")]
            Self::CompiledRatex => {
                if !super::ratex_label_source_fits(request.text.len()) {
                    work_meter.charge(ratex_source_work(request.text))?;
                    let reason = if super::contains_delimited_math(request.text) {
                        MathPreparationUnavailable::BackendDeclined
                    } else {
                        MathPreparationUnavailable::NotMath
                    };
                    work_meter.checkpoint(OperationPhase::Layout)?;
                    return Ok(MathPreparationOutcome::Unavailable(reason));
                }
                let classification = classify_math_label(request.text, Some(work_meter.as_ref()))?;
                if matches!(classification, MathLabelClassification::NotMath) {
                    return Ok(MathPreparationOutcome::Unavailable(
                        MathPreparationUnavailable::NotMath,
                    ));
                }
                let Some(color) = merman_model::css_color::parse(request.foreground.trim()) else {
                    return Ok(MathPreparationOutcome::Unavailable(
                        MathPreparationUnavailable::UnsupportedPaint,
                    ));
                };
                let color = color.rgba;
                let color = ratex_types::Color::new(
                    (color.red / 255.0) as f32,
                    (color.green / 255.0) as f32,
                    (color.blue / 255.0) as f32,
                    color.alpha as f32,
                );
                prepare_compiled_ratex(request, classification, color, work_meter)
            }
            #[cfg(any(test, feature = "test-support"))]
            Self::External(ref renderer) => {
                if !charge_external_math_source(request.text, work_meter.as_ref())? {
                    return Ok(MathPreparationOutcome::Unavailable(
                        MathPreparationUnavailable::NotMath,
                    ));
                }
                if !crate::mermaid_style::is_safe_browser_css_color_value(request.foreground) {
                    return Ok(MathPreparationOutcome::Unavailable(
                        MathPreparationUnavailable::UnsupportedPaint,
                    ));
                }
                prepare_external(renderer.as_ref(), request, work_meter)
            }
        }
    }
}

impl fmt::Debug for ConfiguredMathBackend {
    fn fmt(&self, _formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            #[cfg(feature = "math")]
            Self::CompiledRatex => _formatter.write_str("ConfiguredMathBackend::CompiledRatex"),
            #[cfg(any(test, feature = "test-support"))]
            Self::External(ref renderer) => _formatter
                .debug_tuple("ConfiguredMathBackend::External")
                .field(renderer)
                .finish(),
        }
    }
}

#[cfg(feature = "math")]
enum MathLabelClassification {
    NotMath,
    Pure(Vec<Vec<String>>),
    Mixed(Vec<ClassifiedMathLine>),
}

#[cfg(feature = "math")]
struct ClassifiedMathLine {
    segments: Vec<ClassifiedMathSegment>,
}

#[cfg(feature = "math")]
enum ClassifiedMathSegment {
    Text(String),
    Formula(String),
}

#[cfg(feature = "math")]
fn classify_math_label(
    text: &str,
    work_meter: Option<&OperationWorkMeter>,
) -> Result<MathLabelClassification, OperationWorkError> {
    if let Some(work_meter) = work_meter {
        work_meter.checkpoint(OperationPhase::Layout)?;
        work_meter.charge(1)?;
    }
    let normalized = super::normalized_math_text(text);
    let mut mixed_lines = Vec::new();
    let mut saw_math = false;
    let mut all_lines_are_pure = true;

    for raw_line in crate::text::split_mermaid_common_br_lines(&normalized) {
        if let Some(work_meter) = work_meter {
            work_meter.checkpoint(OperationPhase::Layout)?;
            work_meter.charge(ratex_source_work(raw_line))?;
        }
        if let Some(parsed) = super::parse_delimited_math_line(raw_line) {
            saw_math = true;
            all_lines_are_pure &=
                super::ratex_formula_row_has_only_formulas(parsed.fragments.iter().copied())
                    && trim_html_collapsible_ascii_whitespace(parsed.trailing_text).is_empty();
            let mut segments =
                Vec::with_capacity(parsed.fragments.len().saturating_mul(2).saturating_add(1));
            for fragment in parsed.fragments {
                if !fragment.leading_text.is_empty() {
                    segments.push(ClassifiedMathSegment::Text(
                        fragment.leading_text.to_owned(),
                    ));
                }
                segments.push(ClassifiedMathSegment::Formula(fragment.formula.to_owned()));
            }
            if !parsed.trailing_text.is_empty() {
                segments.push(ClassifiedMathSegment::Text(parsed.trailing_text.to_owned()));
            }
            mixed_lines.push(ClassifiedMathLine { segments });
        } else {
            all_lines_are_pure &= trim_html_collapsible_ascii_whitespace(raw_line).is_empty();
            mixed_lines.push(ClassifiedMathLine {
                segments: (!raw_line.is_empty())
                    .then(|| ClassifiedMathSegment::Text(raw_line.to_owned()))
                    .into_iter()
                    .collect(),
            });
        }
    }

    Ok(if !saw_math {
        MathLabelClassification::NotMath
    } else if all_lines_are_pure {
        let lines = mixed_lines
            .into_iter()
            .map(|line| {
                line.segments
                    .into_iter()
                    .filter_map(|segment| match segment {
                        ClassifiedMathSegment::Formula(formula) => Some(formula),
                        ClassifiedMathSegment::Text(_) => None,
                    })
                    .collect()
            })
            .collect();
        MathLabelClassification::Pure(lines)
    } else {
        MathLabelClassification::Mixed(mixed_lines)
    })
}

#[cfg(any(test, feature = "test-support"))]
fn charge_external_math_source(
    text: &str,
    work_meter: &OperationWorkMeter,
) -> Result<bool, OperationWorkError> {
    work_meter.checkpoint(OperationPhase::Layout)?;
    work_meter.charge(1)?;
    let mut saw_math = false;
    for line in crate::text::split_mermaid_common_br_lines(text) {
        work_meter.checkpoint(OperationPhase::Layout)?;
        work_meter.charge(1usize.saturating_add(line.len() / 64))?;
        saw_math |= super::parse_delimited_math_line(line).is_some();
    }
    Ok(saw_math)
}

#[cfg(any(test, feature = "test-support"))]
fn prepare_external(
    renderer: &(dyn MathRenderer + Send + Sync),
    request: PrepareMathLabelRequest<'_>,
    work_meter: &Arc<OperationWorkMeter>,
) -> Result<MathPreparationOutcome, OperationWorkError> {
    // The compatibility backend returns an allocated String, so its first output allocation is
    // necessarily outside host admission. Family sidecars reserve the exact retained bytes before
    // keeping the result; final bounded SVG emission remains authoritative for serialized bytes.
    let metrics = match request.shell {
        MathLabelShell::Flowchart => renderer
            .measure_html_label(
                request.text,
                request.config,
                request.style,
                request.max_width_px,
                request.wrap_mode,
            )
            .or_else(|| {
                request.text_measurer.map(|measurer| {
                    measurer.measure_wrapped(
                        request.text,
                        request.style,
                        request.max_width_px,
                        request.wrap_mode,
                    )
                })
            }),
        MathLabelShell::Sequence => renderer
            .measure_sequence_html_label_with_style(request.text, request.config, request.style)
            .or_else(|| {
                request.text_measurer.map(|measurer| {
                    measurer.measure_wrapped(
                        request.text,
                        request.style,
                        None,
                        WrapMode::SvgLikeSingleRun,
                    )
                })
            }),
    };
    let html = match request.shell {
        MathLabelShell::Flowchart => renderer.render_html_label(request.text, request.config),
        MathLabelShell::Sequence => {
            renderer.render_sequence_html_label(request.text, request.config)
        }
    };
    let prepared = metrics
        .zip(html)
        .map(|(metrics, html)| RawPreparedMathLabel::new(html, metrics));
    Ok(match prepared {
        Some(prepared) => match finish_external_preparation(prepared, request, work_meter)? {
            Some(prepared) => MathPreparationOutcome::Prepared(Arc::new(prepared)),
            None => {
                MathPreparationOutcome::Unavailable(MathPreparationUnavailable::BackendDeclined)
            }
        },
        None => MathPreparationOutcome::Unavailable(MathPreparationUnavailable::BackendDeclined),
    })
}

#[cfg(any(test, feature = "math", feature = "test-support"))]
fn finish_external_preparation(
    prepared: RawPreparedMathLabel,
    request: PrepareMathLabelRequest<'_>,
    work_meter: &Arc<OperationWorkMeter>,
) -> Result<Option<PreparedMathLabel>, OperationWorkError> {
    let RawPreparedMathLabel {
        html,
        metrics,
        max_line_height_px,
        max_math_height_px,
        native_projection,
        compact_parts,
    } = prepared;
    if !valid_metrics(&metrics)
        || !max_line_height_px.is_finite()
        || max_line_height_px < 0.0
        || max_line_height_px > metrics.height
        || max_math_height_px
            .is_some_and(|height| !height.is_finite() || height < 0.0 || height > metrics.height)
    {
        return Ok(None);
    }
    let Some(browser_xhtml) =
        browser_payload(&html, native_projection.as_deref(), request, work_meter)?
    else {
        return Ok(None);
    };
    let (fallback_source, owns_fallback_source) =
        if native_projection.is_none() && request.occurrence_id.is_some() {
            match request.shared_source {
                Some(source) => (Some(Arc::clone(source)), false),
                None => (Some(Arc::from(request.text)), true),
            }
        } else {
            (None, false)
        };
    let artifact = PreparedMathLabel {
        metrics,
        max_line_height_px,
        max_math_height_px,
        browser_xhtml: Arc::from(browser_xhtml),
        occurrence_id: request.occurrence_id.cloned(),
        native_projection,
        compact_parts,
        fallback_source,
        owns_fallback_source,
    };
    work_meter.preflight_prepared_text_retained_bytes(
        request
            .owner_retained_bytes
            .saturating_add(artifact.retained_bytes()),
    )?;
    Ok(Some(artifact))
}

#[cfg(any(test, feature = "math", feature = "test-support"))]
fn valid_metrics(metrics: &TextMetrics) -> bool {
    metrics.width.is_finite()
        && metrics.height.is_finite()
        && metrics.width >= 0.0
        && metrics.height >= 0.0
        && metrics.line_count > 0
}

#[cfg(any(test, feature = "math", feature = "test-support"))]
fn push_bounded(
    output: &mut String,
    value: &str,
    sink: HtmlSanitizeSink<'_>,
) -> Result<(), HtmlOutputError> {
    sink.checked_len(output.len(), value.len())?;
    output
        .try_reserve(value.len())
        .map_err(|_| HtmlOutputError::Allocation)?;
    output.push_str(value);
    Ok(())
}

#[cfg(any(test, feature = "math", feature = "test-support"))]
fn resolve_output_error(
    error: HtmlOutputError,
    retained_prefix: usize,
    work_meter: &OperationWorkMeter,
) -> Result<Option<String>, OperationWorkError> {
    match error {
        HtmlOutputError::Limit { attempted } => {
            let additional = retained_prefix.saturating_add(attempted);
            match work_meter.preflight_prepared_text_retained_bytes(additional) {
                Err(error) => Err(error),
                Ok(()) => Ok(None),
            }
        }
        HtmlOutputError::Allocation => Ok(None),
        HtmlOutputError::Operation(error) => Err(error),
    }
}

#[cfg(any(test, feature = "math", feature = "test-support"))]
fn browser_payload(
    rendered: &str,
    native_projection: Option<&PreparedMathNativeProjection>,
    request: PrepareMathLabelRequest<'_>,
    work_meter: &OperationWorkMeter,
) -> Result<Option<String>, OperationWorkError> {
    const PREFIX_AVAILABLE: &str =
        r#"<span class="merman-prepared-math" data-merman-prepared-math-native="v1" style=""#;
    const PREFIX_UNAVAILABLE: &str = r#"<span class="merman-prepared-math" data-merman-prepared-math-native="unavailable" style=""#;
    const BODY: &str = "\">";
    const SUFFIX: &str = "</span>";
    const OCCURRENCE_PREFIX: &str = r#"" data-merman-prepared-math-occurrence=""#;

    let prefix = if native_projection.is_some() {
        PREFIX_AVAILABLE
    } else {
        PREFIX_UNAVAILABLE
    };

    let retained_prefix =
        prepared_math_retained_prefix(request).saturating_add(native_projection.map_or_else(
            || {
                if request.occurrence_id.is_some() && request.shared_source.is_none() {
                    request.text.len()
                } else {
                    0
                }
            },
            PreparedMathNativeProjection::retained_bytes,
        ));
    work_meter
        .preflight_prepared_text_retained_bytes(retained_prefix.saturating_add(rendered.len()))?;
    let max_browser_bytes = work_meter
        .remaining_prepared_text_retained_bytes()
        .map_or(usize::MAX, |remaining| {
            remaining.saturating_sub(retained_prefix)
        });
    let parse_work = Cell::new(0);
    let sink = HtmlSanitizeSink::new(
        max_browser_bytes,
        work_meter,
        &parse_work,
        OperationPhase::Layout,
    );

    let style = match resolved_wrapper_style(request.style, request.foreground, sink) {
        Ok(style) => style,
        Err(error) => return resolve_output_error(error, retained_prefix, work_meter),
    };
    let escaped_style = match escape_xml_attribute(&style, sink) {
        Ok(style) => style,
        Err(error) => return resolve_output_error(error, retained_prefix, work_meter),
    };
    let fixed_bytes = prefix
        .len()
        .checked_add(escaped_style.len())
        .and_then(|bytes| bytes.checked_add(BODY.len()))
        .and_then(|bytes| {
            request.occurrence_id.map_or(Some(bytes), |occurrence_id| {
                bytes
                    .checked_add(OCCURRENCE_PREFIX.len())
                    .and_then(|bytes| bytes.checked_add(occurrence_id.as_str().len()))
            })
        })
        .and_then(|bytes| bytes.checked_add(SUFFIX.len()))
        .unwrap_or(usize::MAX);
    if fixed_bytes > max_browser_bytes {
        return resolve_output_error(
            HtmlOutputError::Limit {
                attempted: fixed_bytes,
            },
            retained_prefix,
            work_meter,
        );
    }

    let body_sink = HtmlSanitizeSink::new(
        max_browser_bytes - fixed_bytes,
        work_meter,
        &parse_work,
        OperationPhase::Layout,
    );
    let rendered = match merman_markup::sanitize::sanitize_xhtml_with_sink(
        rendered,
        request.config.as_config(),
        &body_sink,
    ) {
        Ok(sanitized) => sanitized,
        Err(SanitizeFailure::Output(error)) => {
            let error = match error {
                HtmlOutputError::Limit { attempted } => HtmlOutputError::Limit {
                    attempted: fixed_bytes.saturating_add(attempted),
                },
                HtmlOutputError::Allocation => HtmlOutputError::Allocation,
                HtmlOutputError::Operation(error) => HtmlOutputError::Operation(error),
            };
            return resolve_output_error(error, retained_prefix, work_meter);
        }
        Err(SanitizeFailure::RejectedInput | SanitizeFailure::InvalidUtf8Output) | Err(_) => {
            return Ok(None);
        }
    };
    let final_len = fixed_bytes.saturating_add(rendered.len());
    let mut payload = match sink.string_with_capacity(final_len) {
        Ok(payload) => payload,
        Err(error) => return resolve_output_error(error, retained_prefix, work_meter),
    };
    payload.push_str(prefix);
    payload.push_str(&escaped_style);
    if let Some(occurrence_id) = request.occurrence_id {
        payload.push_str(OCCURRENCE_PREFIX);
        payload.push_str(occurrence_id.as_str());
    }
    payload.push_str(BODY);
    payload.push_str(&rendered);
    payload.push_str(SUFFIX);
    debug_assert_eq!(payload.len(), final_len);
    Ok(Some(payload))
}

#[cfg(any(test, feature = "math", feature = "test-support"))]
fn prepared_math_retained_prefix(request: PrepareMathLabelRequest<'_>) -> usize {
    request
        .owner_retained_bytes
        .checked_add(std::mem::size_of::<PreparedMathLabel>())
        .and_then(|bytes| {
            bytes.checked_add(
                request
                    .occurrence_id
                    .map_or(0, |occurrence_id| occurrence_id.as_str().len()),
            )
        })
        .unwrap_or(usize::MAX)
}

#[cfg(feature = "math")]
fn preflight_raw_math_output(
    request: PrepareMathLabelRequest<'_>,
    work_meter: &OperationWorkMeter,
    raw_output_bytes: usize,
) -> Result<(), OperationWorkError> {
    work_meter.preflight_prepared_text_retained_bytes(
        prepared_math_retained_prefix(request).saturating_add(raw_output_bytes),
    )
}

#[cfg(any(test, feature = "math", feature = "test-support"))]
fn resolved_wrapper_style(
    style: &TextStyle,
    foreground: &str,
    sink: HtmlSanitizeSink<'_>,
) -> Result<String, HtmlOutputError> {
    let mut declarations = sink.string_with_capacity(0)?;
    push_bounded(&mut declarations, "font-size:", sink)?;
    push_bounded(
        &mut declarations,
        &format_number(effective_font_size(style.font_size)),
        sink,
    )?;
    push_bounded(&mut declarations, "px;color:", sink)?;
    push_bounded(&mut declarations, foreground.trim(), sink)?;
    push_bounded(&mut declarations, ";", sink)?;
    if let Some(font_family) = style
        .font_family
        .as_deref()
        .filter(|value| crate::mermaid_style::is_safe_css_font_family_value(value))
    {
        push_bounded(&mut declarations, "font-family:", sink)?;
        push_bounded(&mut declarations, font_family, sink)?;
        push_bounded(&mut declarations, ";", sink)?;
    }
    if let Some(font_weight) = style
        .font_weight
        .as_deref()
        .filter(|value| crate::mermaid_style::is_supported_css_font_weight_value(value))
    {
        push_bounded(&mut declarations, "font-weight:", sink)?;
        push_bounded(&mut declarations, font_weight.trim(), sink)?;
        push_bounded(&mut declarations, ";", sink)?;
    }
    if let Some(font_style) = style
        .font_style
        .as_deref()
        .filter(|value| crate::mermaid_style::is_supported_css_font_style_value(value))
    {
        push_bounded(&mut declarations, "font-style:", sink)?;
        push_bounded(&mut declarations, font_style.trim(), sink)?;
        push_bounded(&mut declarations, ";", sink)?;
    }
    Ok(declarations)
}

#[cfg(any(test, feature = "math", feature = "test-support"))]
fn escape_xml_attribute(
    value: &str,
    sink: HtmlSanitizeSink<'_>,
) -> Result<String, HtmlOutputError> {
    let mut escaped = sink.string_with_capacity(0)?;
    for character in value.chars() {
        let mut encoded = [0; 4];
        let value = match character {
            '&' => "&amp;",
            '"' => "&quot;",
            '<' => "&lt;",
            '>' => "&gt;",
            _ => character.encode_utf8(&mut encoded),
        };
        push_bounded(&mut escaped, value, sink)?;
    }
    Ok(escaped)
}

#[cfg(any(test, feature = "math", feature = "test-support"))]
fn effective_font_size(requested: f64) -> f64 {
    if requested.is_finite() {
        requested.max(1.0)
    } else {
        1.0
    }
}

#[cfg(feature = "math")]
#[derive(Debug, Clone)]
pub(super) struct CompiledRatexFormula {
    pub(super) svg: String,
    pub(super) width_em: f64,
    pub(super) height_em: f64,
    #[cfg(feature = "styled-html-labels")]
    baseline_em: f64,
    view_box: [f64; 4],
    vector: Option<super::PreparedMathVectorProjection>,
}

#[cfg(feature = "math")]
impl CompiledRatexFormula {
    fn into_compact(self, formula: String, origin: [f64; 2], px_per_em: f64) -> CompactMathPart {
        CompactMathPart::Formula {
            origin,
            px_per_em,
            height: self.height_em * px_per_em,
            source: self.vector.is_none().then(|| format!("$${formula}$$")),
            vector: self.vector.map(Box::new),
        }
    }
}

// RaTeX 0.1.15 admits up to 65,536 AST/layout work units after parsing. Apply
// that count to source bytes as an independent, pre-parser limit.
#[cfg(feature = "math")]
const MAX_RATEX_FORMULA_BYTES: usize = 64 * 1024;

#[cfg(feature = "math")]
fn ratex_formula_source_fits(bytes: usize) -> bool {
    bytes <= MAX_RATEX_FORMULA_BYTES
}

#[cfg(feature = "math")]
fn run_ratex_stage<T>(compile: impl FnOnce() -> Option<T> + std::panic::UnwindSafe) -> Option<T> {
    #[cfg(panic = "unwind")]
    {
        std::panic::catch_unwind(compile).ok().flatten()
    }
    #[cfg(panic = "abort")]
    {
        compile()
    }
}

#[cfg(feature = "math")]
pub(super) fn render_compiled_ratex_formula(
    latex: &str,
    foreground: Option<ratex_types::Color>,
    mut legacy_budget: Option<&mut LegacyRatexBudget>,
) -> Option<CompiledRatexFormula> {
    if !ratex_formula_source_fits(latex.len()) {
        return None;
    }
    if let Some(budget) = legacy_budget.as_mut() {
        budget.charge_work(ratex_source_work(latex))?;
    }
    let display = CompiledRatexDisplay::compile(latex, foreground)?;
    if let Some(budget) = legacy_budget {
        budget.charge_work(display.cost.work)?;
    }
    display.render(None, &mut None)
}

#[cfg(feature = "math")]
struct CompiledRatexDisplay {
    display_list: ratex_types::DisplayList,
    root_width: f64,
    inherit_foreground: bool,
    cost: RatexDisplayCost,
}

#[cfg(feature = "math")]
impl CompiledRatexDisplay {
    fn compile(latex: &str, foreground: Option<ratex_types::Color>) -> Option<Self> {
        let (root_width, display_list) = run_ratex_stage(|| {
            let ast = ratex_parser::parse(latex).ok()?;
            let layout_options = ratex_layout::LayoutOptions::default()
                .with_style(ratex_types::MathStyle::Display)
                .with_color(foreground.unwrap_or(super::glyph_svg::INHERITED_FOREGROUND));
            let layout_box = ratex_layout::layout(&ast, &layout_options);
            Some((layout_box.width, validated_ratex_display_list(&layout_box)?))
        })?;
        let cost = ratex_display_cost(&display_list)?;
        Some(Self {
            display_list,
            root_width,
            inherit_foreground: foreground.is_none(),
            cost,
        })
    }

    fn render(
        self,
        foreground_override: Option<ratex_types::Color>,
        vector_source: &mut Option<String>,
    ) -> Option<CompiledRatexFormula> {
        let (rendered, raw) = run_ratex_stage(|| {
            let mut raw = None;
            let rendered = super::glyph_svg::render(
                &self.display_list,
                self.root_width,
                self.inherit_foreground,
                foreground_override,
                &mut raw,
            )?;
            Some((rendered, raw))
        })?;
        *vector_source = raw;
        if !ratex_coordinates_fit([rendered.width_em, rendered.height_em]) {
            return None;
        }
        Some(CompiledRatexFormula {
            svg: rendered.svg,
            width_em: rendered.width_em,
            height_em: rendered.height_em,
            #[cfg(feature = "styled-html-labels")]
            baseline_em: self.display_list.height - rendered.view_box[1],
            view_box: rendered.view_box,
            vector: None,
        })
    }
}

#[cfg(feature = "math")]
fn ratex_coordinates_fit<const N: usize>(values: [f64; N]) -> bool {
    // Standalone glyph emission converts em coordinates to f32. Apply the SVG
    // backend's exact-unit magnitude limit while accepting signed TeX metrics.
    values
        .into_iter()
        .all(|value| value.abs() <= crate::resources::MAX_SVG_BACKEND_COORDINATE_MAGNITUDE as f64)
}

#[cfg(feature = "math")]
fn validated_ratex_display_list(
    layout_box: &ratex_layout::LayoutBox,
) -> Option<ratex_types::DisplayList> {
    if !ratex_coordinates_fit([
        layout_box.width,
        layout_box.height,
        layout_box.depth,
        layout_box.height + layout_box.depth,
    ]) {
        return None;
    }
    // RaTeX's display conversion relies on the caller to check output work first.
    ratex_layout::validate_layout(layout_box).ok()?;
    Some(ratex_layout::to_display_list(layout_box))
}

#[cfg(feature = "math")]
struct RatexDisplayCost {
    work: usize,
    minimum_svg_bytes: usize,
}

#[cfg(feature = "math")]
fn ratex_display_cost(display: &ratex_types::DisplayList) -> Option<RatexDisplayCost> {
    use ratex_types::{DisplayItem, PathCommand};

    if !ratex_coordinates_fit([
        display.width,
        display.height,
        display.depth,
        display.total_height(),
    ]) {
        return None;
    }
    let mut primitives = display.items.len();
    let mut path_commands = 0usize;
    for item in &display.items {
        let geometry_fits = match item {
            DisplayItem::GlyphPath { x, y, scale, .. } => ratex_coordinates_fit([*x, *y, *scale]),
            DisplayItem::Line {
                x,
                y,
                width,
                thickness,
                ..
            } => ratex_coordinates_fit([*x, *y, *width, *thickness, x + width]),
            DisplayItem::Rect {
                x,
                y,
                width,
                height,
                ..
            } => ratex_coordinates_fit([*x, *y, *width, *height, x + width, y + height]),
            DisplayItem::Path { x, y, commands, .. } => {
                path_commands = path_commands.checked_add(commands.len())?;
                // RaTeX skips empty paths. Filled paths can emit more than one primitive.
                primitives -= usize::from(commands.is_empty());
                ratex_coordinates_fit([*x, *y])
                    && commands.iter().all(|command| match *command {
                        PathCommand::MoveTo { x: px, y: py }
                        | PathCommand::LineTo { x: px, y: py } => {
                            ratex_coordinates_fit([x + px, y + py])
                        }
                        PathCommand::QuadTo {
                            x1,
                            y1,
                            x: px,
                            y: py,
                        } => ratex_coordinates_fit([x + x1, y + y1, x + px, y + py]),
                        PathCommand::CubicTo {
                            x1,
                            y1,
                            x2,
                            y2,
                            x: px,
                            y: py,
                        } => {
                            ratex_coordinates_fit([x + x1, y + y1, x + x2, y + y2, x + px, y + py])
                        }
                        PathCommand::Close => true,
                    })
            }
        };
        if !geometry_fits {
            return None;
        }
    }
    Some(RatexDisplayCost {
        work: display.items.len().checked_add(path_commands)?,
        minimum_svg_bytes: super::glyph_svg::minimum_serialized_bytes(primitives, path_commands),
    })
}

#[cfg(feature = "math")]
fn prepare_compiled_ratex_formula(
    formula: &str,
    color: ratex_types::Color,
    request: PrepareMathLabelRequest<'_>,
    work_meter: &OperationWorkMeter,
    raw_browser_bytes: usize,
    retained_vector_bytes: &mut usize,
) -> Result<Option<CompiledRatexFormula>, OperationWorkError> {
    work_meter.checkpoint(OperationPhase::Layout)?;
    work_meter.charge(ratex_source_work(formula))?;
    if !ratex_formula_source_fits(formula.len()) {
        return Ok(None);
    }
    let Some(display) = CompiledRatexDisplay::compile(formula, None) else {
        return Ok(None);
    };
    work_meter.charge(display.cost.work)?;
    preflight_raw_math_output(
        request,
        work_meter,
        raw_browser_bytes.saturating_add(display.cost.minimum_svg_bytes),
    )?;
    let mut vector_source = None;
    let Some(mut rendered) = display.render(Some(color), &mut vector_source) else {
        return Ok(None);
    };
    let svg_bytes = raw_browser_bytes.saturating_add(rendered.svg.len());
    preflight_raw_math_output(
        request,
        work_meter,
        svg_bytes.saturating_add(*retained_vector_bytes),
    )?;
    if let Some(raw) = vector_source {
        rendered.vector =
            super::glyph_svg::decode_vector(&raw, rendered.view_box, work_meter, |bytes| {
                preflight_raw_math_output(
                    request,
                    work_meter,
                    svg_bytes
                        .saturating_add(*retained_vector_bytes)
                        .saturating_add(bytes),
                )
            })?;
        *retained_vector_bytes = retained_vector_bytes.saturating_add(
            rendered
                .vector
                .as_ref()
                .map_or(0, super::PreparedMathVectorProjection::retained_bytes),
        );
    }
    Ok(Some(rendered))
}

#[cfg(feature = "math")]
fn prepare_compiled_ratex(
    request: PrepareMathLabelRequest<'_>,
    classification: MathLabelClassification,
    color: ratex_types::Color,
    work_meter: &Arc<OperationWorkMeter>,
) -> Result<MathPreparationOutcome, OperationWorkError> {
    let prepared = match classification {
        MathLabelClassification::Pure(formulas) => {
            prepare_compiled_ratex_pure_html_label(formulas, request, color, work_meter.as_ref())?
        }
        MathLabelClassification::Mixed(lines) => {
            let Some(text_measurer) = request.text_measurer else {
                return Ok(MathPreparationOutcome::Unavailable(
                    MathPreparationUnavailable::MixedContent,
                ));
            };
            prepare_compiled_ratex_mixed_html_label(
                lines,
                request,
                color,
                text_measurer,
                work_meter.as_ref(),
            )?
        }
        MathLabelClassification::NotMath => unreachable!("handled before compiled preparation"),
    };
    let Some(prepared) = prepared else {
        work_meter.checkpoint(OperationPhase::Layout)?;
        return Ok(MathPreparationOutcome::Unavailable(
            MathPreparationUnavailable::BackendDeclined,
        ));
    };
    let Some(prepared) = finish_external_preparation(prepared, request, work_meter)? else {
        return Ok(MathPreparationOutcome::Unavailable(
            MathPreparationUnavailable::BackendDeclined,
        ));
    };
    Ok(MathPreparationOutcome::Prepared(Arc::new(prepared)))
}

#[cfg(feature = "math")]
const FORMULA_ROW_OPEN: &str =
    r#"<div style="display:flex;align-items:center;justify-content:center;white-space:nowrap;">"#;

#[cfg(feature = "math")]
fn blank_math_row_height_px(shell: MathLabelShell, font_size_px: f64) -> f64 {
    match shell {
        MathLabelShell::Flowchart => crate::text::flowchart_html_line_height_px(font_size_px),
        MathLabelShell::Sequence => crate::text::sequence_text_line_step_px(font_size_px),
    }
}

#[cfg(feature = "math")]
fn append_blank_math_row(
    browser_html: &mut String,
    line_height_px: f64,
    request: PrepareMathLabelRequest<'_>,
    work_meter: &OperationWorkMeter,
) -> Result<(), OperationWorkError> {
    const OPEN: &str = r#"<div style="display:flex;align-items:center;justify-content:center;white-space:nowrap;height:"#;
    const CLOSE: &str = r#"px;"></div>"#;
    let line_height = format_number(line_height_px);
    preflight_raw_math_output(
        request,
        work_meter,
        browser_html
            .len()
            .saturating_add(OPEN.len() + CLOSE.len())
            .saturating_add(line_height.len()),
    )?;
    let _ = write!(browser_html, "{OPEN}{line_height}{CLOSE}");
    Ok(())
}

#[cfg(feature = "math")]
fn prepare_compiled_ratex_pure_html_label(
    lines: Vec<Vec<String>>,
    request: PrepareMathLabelRequest<'_>,
    color: ratex_types::Color,
    work_meter: &OperationWorkMeter,
) -> Result<Option<RawPreparedMathLabel>, OperationWorkError> {
    let font_size_px = effective_font_size(request.style.font_size);
    let mut browser_html = String::new();
    let mut width_px = 0.0_f64;
    let mut height_px = 0.0_f64;
    let mut max_line_height_px = 0.0_f64;
    let mut max_math_height_px = 0.0_f64;
    let line_count = lines.len();
    let mut native_lines = Vec::with_capacity(line_count);
    let mut retained_vector_bytes = 0;

    for formulas in lines {
        if formulas.is_empty() {
            let line_height_px = blank_math_row_height_px(request.shell, font_size_px);
            height_px += line_height_px;
            if !height_px.is_finite() {
                return Ok(None);
            }
            append_blank_math_row(&mut browser_html, line_height_px, request, work_meter)?;
            max_line_height_px = max_line_height_px.max(line_height_px);
            continue;
        }

        let mut row = RatexMathLineMetrics::default();
        let mut positioned = Vec::with_capacity(formulas.len());
        let mut row_browser_bytes = FORMULA_ROW_OPEN.len() + "</div>".len();
        for formula in formulas {
            let Some(rendered) = prepare_compiled_ratex_formula(
                &formula,
                color,
                request,
                work_meter,
                browser_html.len().saturating_add(row_browser_bytes),
                &mut retained_vector_bytes,
            )?
            else {
                return Ok(None);
            };
            let formula_width = rendered.width_em * font_size_px;
            let formula_height = rendered.height_em * font_size_px;
            let x = row.append(formula_width, formula_height);
            row_browser_bytes = row_browser_bytes.saturating_add(rendered.svg.len());
            preflight_raw_math_output(
                request,
                work_meter,
                browser_html.len().saturating_add(row_browser_bytes),
            )?;
            positioned.push((rendered, formula, x, formula_width, formula_height));
        }

        if !row.width.is_finite() || !(height_px + row.height).is_finite() {
            return Ok(None);
        }
        browser_html.push_str(FORMULA_ROW_OPEN);
        let mut native_line = String::new();
        let mut parts = Vec::with_capacity(positioned.len());
        for (rendered, formula, x, formula_width, formula_height) in positioned {
            let y = height_px + (row.height - formula_height) / 2.0;
            if write_positioned_ratex_svg(
                &mut native_line,
                &rendered,
                x,
                y,
                formula_width,
                formula_height,
            )
            .is_none()
            {
                return Ok(None);
            }
            browser_html.push_str(&rendered.svg);
            parts.push(rendered.into_compact(formula, [x, y], font_size_px));
        }
        browser_html.push_str("</div>");
        native_lines.push((row.width, native_line, parts));
        width_px = width_px.max(row.width);
        height_px += row.height;
        max_line_height_px = max_line_height_px.max(row.height);
        max_math_height_px = max_math_height_px.max(row.height);
    }

    let metrics = TextMetrics {
        width: width_px,
        height: height_px,
        line_count: line_count.max(1),
    };
    let native_projection = native_math_projection(width_px, height_px, native_lines);
    preflight_raw_math_output(
        request,
        work_meter,
        browser_html
            .len()
            .saturating_add(native_projection.retained_bytes()),
    )?;
    Ok(Some(RawPreparedMathLabel::with_native_projection(
        browser_html,
        metrics,
        max_line_height_px,
        max_math_height_px,
        native_projection,
    )))
}

#[cfg(feature = "math")]
fn write_positioned_ratex_svg(
    out: &mut String,
    rendered: &CompiledRatexFormula,
    x_px: f64,
    y_px: f64,
    width_px: f64,
    height_px: f64,
) -> Option<()> {
    if ![x_px, y_px, width_px, height_px]
        .into_iter()
        .all(f64::is_finite)
    {
        return None;
    }
    let open_end = rendered.svg.find('>')?;
    let body = rendered.svg.get(open_end + 1..)?.strip_suffix("</svg>")?;
    let document = roxmltree::Document::parse(&rendered.svg).ok()?;
    let view_box = document.root_element().attribute("viewBox")?;
    write!(
        out,
        r#"<svg xmlns="http://www.w3.org/2000/svg" x="{}" y="{}" width="{}" height="{}" viewBox="{view_box}">{body}</svg>"#,
        format_number(x_px),
        format_number(y_px),
        format_number(width_px),
        format_number(height_px),
    )
    .ok()
}

#[cfg(feature = "math")]
fn native_math_projection(
    width_px: f64,
    height_px: f64,
    native_lines: Vec<(f64, String, Vec<CompactMathPart>)>,
) -> PreparedMathNativeProjection {
    let mut projection = format!(
        r#"<g data-merman-prepared-math-width="{}" data-merman-prepared-math-height="{}">"#,
        format_number(width_px),
        format_number(height_px),
    );
    let mut parts = Vec::new();
    for (line_width_px, line_svg, line_parts) in native_lines {
        let x = ((width_px - line_width_px) / 2.0).max(0.0);
        parts.extend(line_parts.into_iter().map(|mut part| {
            part.translate([x, 0.0]);
            part
        }));
        let _ = write!(
            projection,
            r#"<g transform="translate({} 0)">{line_svg}</g>"#,
            format_number(x),
        );
    }
    projection.push_str("</g>");
    let mut native = PreparedMathNativeProjection::new(projection, width_px, height_px);
    native.parts = parts;
    native
}

#[cfg(feature = "math")]
fn measure_compiled_mixed_prose(
    request: PrepareMathLabelRequest<'_>,
    text_measurer: &dyn TextMeasurer,
    text: &str,
    flowchart_max_width_px: Option<f64>,
    work_meter: &OperationWorkMeter,
    #[cfg(feature = "styled-html-labels")] native_lines: &mut Option<Vec<mixed_projection::Line>>,
    #[cfg(feature = "styled-html-labels")] native_prose_bytes: &mut usize,
) -> Result<Option<TextMetrics>, OperationWorkError> {
    let (max_width_px, wrap_mode) = match request.shell {
        MathLabelShell::Flowchart => (flowchart_max_width_px, WrapMode::HtmlLike),
        MathLabelShell::Sequence => (None, WrapMode::SvgLikeSingleRun),
    };
    let is_html = super::contains_html_prose(text);
    let xhtml = if is_html {
        let parse_work = Cell::new(0);
        let retained_prefix = prepared_math_retained_prefix(request);
        let max_bytes = work_meter
            .remaining_prepared_text_retained_bytes()
            .map_or(usize::MAX, |remaining| {
                remaining.saturating_sub(retained_prefix)
            });
        let sink =
            HtmlSanitizeSink::new(max_bytes, work_meter, &parse_work, OperationPhase::Layout);
        let Some(xhtml) = (match merman_markup::sanitize::sanitize_xhtml_with_sink(
            text,
            request.config.as_config(),
            &sink,
        ) {
            Ok(xhtml) => Some(xhtml),
            Err(SanitizeFailure::Output(error)) => {
                resolve_output_error(error, retained_prefix, work_meter)?
            }
            Err(_) => None,
        }) else {
            return Ok(None);
        };
        Cow::Owned(xhtml)
    } else {
        Cow::Borrowed(text)
    };
    #[cfg(feature = "styled-html-labels")]
    if native_lines.is_some() {
        *native_lines = mixed_projection::plan_prose(
            &xhtml,
            request,
            text_measurer,
            max_width_px,
            work_meter,
            native_prose_bytes,
        )?;
        if let Some(lines) = native_lines {
            return Ok(Some(TextMetrics {
                width: lines.iter().map(|line| line.width()).fold(0.0, f64::max),
                height: lines.iter().map(|line| line.height()).sum(),
                line_count: lines.len().max(1),
            }));
        }
    }
    Ok(Some(if is_html {
        super::measure_sanitized_math_prose(
            text_measurer,
            &xhtml,
            request.style,
            max_width_px,
            wrap_mode,
        )
    } else {
        text_measurer.measure_wrapped(text, request.style, max_width_px, wrap_mode)
    }))
}

#[cfg(feature = "math")]
fn prepare_compiled_ratex_mixed_html_label(
    lines: Vec<ClassifiedMathLine>,
    request: PrepareMathLabelRequest<'_>,
    color: ratex_types::Color,
    text_measurer: &dyn TextMeasurer,
    work_meter: &OperationWorkMeter,
) -> Result<Option<RawPreparedMathLabel>, OperationWorkError> {
    let font_size_px = effective_font_size(request.style.font_size);
    let mut browser_html = String::new();
    let mut width_px = 0.0_f64;
    let mut height_px = 0.0_f64;
    let mut max_line_height_px = 0.0_f64;
    let mut max_math_height_px = 0.0_f64;
    let mut line_count = 0usize;
    let mut retained_vector_bytes = 0;
    let mut sequence_lines = Vec::new();
    // Sequence's prose uses its established SVG single-run measurement profile.
    #[cfg(feature = "styled-html-labels")]
    let mut native_lines = (request.shell == MathLabelShell::Flowchart
        && mixed_projection::supports_source(&lines, work_meter)?)
    .then(Vec::new);
    #[cfg(feature = "styled-html-labels")]
    let mut native_prose_bytes = 0;

    for line in lines {
        let has_formula = line
            .segments
            .iter()
            .any(|segment| matches!(segment, ClassifiedMathSegment::Formula(_)));
        if !has_formula {
            let text = line
                .segments
                .into_iter()
                .filter_map(|segment| match segment {
                    ClassifiedMathSegment::Text(text) => Some(text),
                    ClassifiedMathSegment::Formula(_) => None,
                })
                .collect::<String>();
            if trim_html_collapsible_ascii_whitespace(&text).is_empty() {
                let line_height_px = blank_math_row_height_px(request.shell, font_size_px);
                height_px += line_height_px;
                if !height_px.is_finite() {
                    return Ok(None);
                }
                append_blank_math_row(&mut browser_html, line_height_px, request, work_meter)?;
                max_line_height_px = max_line_height_px.max(line_height_px);
                line_count = line_count.saturating_add(1);
                continue;
            }
            #[cfg(feature = "styled-html-labels")]
            let mut native_prose = native_lines.as_ref().map(|_| Vec::new());
            let Some(metrics) = measure_compiled_mixed_prose(
                request,
                text_measurer,
                &text,
                request.max_width_px,
                work_meter,
                #[cfg(feature = "styled-html-labels")]
                &mut native_prose,
                #[cfg(feature = "styled-html-labels")]
                &mut native_prose_bytes,
            )?
            else {
                return Ok(None);
            };
            if !valid_metrics(&metrics) {
                return Ok(None);
            }
            let prose_row_height = metrics.height / metrics.line_count.max(1) as f64;
            if request.shell == MathLabelShell::Sequence {
                sequence_lines.push((
                    metrics.width,
                    vec![CompactMathPart::prose(
                        crate::entities::decode_svg_text_content_entities(&text).into_owned(),
                        [0.0, height_px + metrics.height / 2.0 + font_size_px * 0.3],
                        font_size_px,
                    )],
                ));
            }
            #[cfg(feature = "styled-html-labels")]
            let prose_row_height = match (native_lines.as_mut(), native_prose) {
                (Some(lines), Some(prose)) => {
                    let mut top = height_px;
                    let mut tallest = 0.0_f64;
                    for row in prose {
                        let height = row.height();
                        tallest = tallest.max(height);
                        lines.push((top, row));
                        top += height;
                    }
                    tallest
                }
                _ => {
                    native_lines = None;
                    prose_row_height
                }
            };
            width_px = width_px.max(metrics.width);
            height_px += metrics.height;
            max_line_height_px = max_line_height_px.max(prose_row_height);
            line_count = line_count.saturating_add(metrics.line_count.max(1));
            preflight_raw_math_output(
                request,
                work_meter,
                browser_html
                    .len()
                    .saturating_add("<div></div>".len())
                    .saturating_add(text.len()),
            )?;
            let _ = write!(&mut browser_html, "<div>{text}</div>");
            continue;
        }

        let mut line_width_px = 0.0_f64;
        let mut line_height_px = 0.0_f64;
        let mut sequence_parts = Vec::new();
        #[cfg(feature = "styled-html-labels")]
        let mut native_row = native_lines
            .as_ref()
            .map(|_| mixed_projection::Line::default());
        preflight_raw_math_output(
            request,
            work_meter,
            browser_html.len().saturating_add(FORMULA_ROW_OPEN.len()),
        )?;
        browser_html.push_str(FORMULA_ROW_OPEN);
        for segment in line.segments {
            match segment {
                ClassifiedMathSegment::Text(text) => {
                    if !text.is_empty() {
                        #[cfg(feature = "styled-html-labels")]
                        let mut native_prose = native_row.as_ref().map(|_| Vec::new());
                        let Some(metrics) = measure_compiled_mixed_prose(
                            request,
                            text_measurer,
                            &text,
                            None,
                            work_meter,
                            #[cfg(feature = "styled-html-labels")]
                            &mut native_prose,
                            #[cfg(feature = "styled-html-labels")]
                            &mut native_prose_bytes,
                        )?
                        else {
                            return Ok(None);
                        };
                        if !valid_metrics(&metrics) {
                            return Ok(None);
                        }
                        if request.shell == MathLabelShell::Sequence {
                            sequence_parts.push((
                                CompactMathPart::prose(
                                    crate::entities::decode_svg_text_content_entities(&text)
                                        .into_owned(),
                                    [line_width_px, 0.0],
                                    font_size_px,
                                ),
                                metrics.height,
                            ));
                        }
                        line_width_px += metrics.width;
                        line_height_px = line_height_px.max(metrics.height);
                        #[cfg(feature = "styled-html-labels")]
                        match (native_row.as_mut(), native_prose) {
                            (Some(row), Some(prose)) if prose.len() <= 1 => {
                                if let Some(prose) = prose.into_iter().next() {
                                    row.append_prose(prose);
                                }
                            }
                            _ => native_row = None,
                        }
                    }
                    preflight_raw_math_output(
                        request,
                        work_meter,
                        browser_html.len().saturating_add(text.len()),
                    )?;
                    browser_html.push_str(&text);
                }
                ClassifiedMathSegment::Formula(formula) => {
                    let Some(rendered) = prepare_compiled_ratex_formula(
                        &formula,
                        color,
                        request,
                        work_meter,
                        browser_html.len(),
                        &mut retained_vector_bytes,
                    )?
                    else {
                        return Ok(None);
                    };
                    let math_width_px = rendered.width_em * font_size_px;
                    line_width_px += math_width_px;
                    let math_height_px = rendered.height_em * font_size_px;
                    line_height_px = line_height_px.max(math_height_px);
                    max_math_height_px = max_math_height_px.max(math_height_px);
                    preflight_raw_math_output(
                        request,
                        work_meter,
                        browser_html.len().saturating_add(rendered.svg.len()),
                    )?;
                    browser_html.push_str(&rendered.svg);
                    if request.shell == MathLabelShell::Sequence {
                        sequence_parts.push((
                            rendered.into_compact(
                                formula,
                                [line_width_px - math_width_px, 0.0],
                                font_size_px,
                            ),
                            math_height_px,
                        ));
                        continue;
                    }
                    #[cfg(feature = "styled-html-labels")]
                    if let Some(row) = &mut native_row {
                        if !math_height_px.is_finite()
                            || math_height_px < 0.0
                            || !(rendered.baseline_em * font_size_px).is_finite()
                        {
                            return Ok(None);
                        }
                        row.append_formula(
                            rendered,
                            formula,
                            math_width_px,
                            math_height_px,
                            font_size_px,
                        );
                    }
                }
            }
        }
        preflight_raw_math_output(request, work_meter, browser_html.len().saturating_add(6))?;
        browser_html.push_str("</div>");
        if request.shell == MathLabelShell::Sequence {
            let parts = sequence_parts
                .into_iter()
                .map(|(mut part, height)| {
                    let y = match part {
                        CompactMathPart::Formula { .. } => (line_height_px - height) / 2.0,
                        CompactMathPart::Prose { .. } => line_height_px / 2.0 + font_size_px * 0.3,
                    };
                    part.translate([0.0, height_px + y]);
                    part
                })
                .collect();
            sequence_lines.push((line_width_px, parts));
        }
        #[cfg(feature = "styled-html-labels")]
        match (native_lines.as_mut(), native_row) {
            (Some(lines), Some(row)) => {
                line_width_px = row.width();
                line_height_px = row.height();
                lines.push((height_px, row));
            }
            _ => native_lines = None,
        }
        width_px = width_px.max(line_width_px);
        height_px += line_height_px;
        max_line_height_px = max_line_height_px.max(line_height_px);
        line_count = line_count.saturating_add(1);
    }

    let metrics = TextMetrics {
        width: width_px,
        height: height_px,
        line_count: line_count.max(1),
    };
    if !valid_metrics(&metrics) || max_line_height_px > metrics.height {
        return Ok(None);
    }
    #[cfg(feature = "styled-html-labels")]
    if let Some(lines) = native_lines {
        let mut positioned = Vec::with_capacity(lines.len());
        let mut raw_output_bytes = browser_html.len();
        for (top, row) in lines {
            work_meter.checkpoint(OperationPhase::Layout)?;
            let Some((width, svg, parts)) = row.paint(top) else {
                return Ok(None);
            };
            raw_output_bytes = raw_output_bytes.saturating_add(svg.len());
            preflight_raw_math_output(request, work_meter, raw_output_bytes)?;
            positioned.push((width, svg, parts));
        }
        let native = native_math_projection(width_px, height_px, positioned);
        preflight_raw_math_output(
            request,
            work_meter,
            browser_html.len().saturating_add(native.retained_bytes()),
        )?;
        return Ok(Some(RawPreparedMathLabel::with_native_projection(
            browser_html,
            metrics,
            max_line_height_px,
            max_math_height_px,
            native,
        )));
    }
    let mut prepared = RawPreparedMathLabel::with_max_line_height(
        browser_html,
        metrics,
        max_line_height_px,
        Some(max_math_height_px),
    );
    prepared.compact_parts = sequence_lines
        .into_iter()
        .flat_map(|(width, parts)| {
            parts.into_iter().map(move |mut part| {
                part.translate([((width_px - width) / 2.0).max(0.0), 0.0]);
                part
            })
        })
        .collect();
    preflight_raw_math_output(
        request,
        work_meter,
        prepared
            .html
            .len()
            .saturating_add(compact_parts_bytes(&prepared.compact_parts)),
    )?;
    Ok(Some(prepared))
}

#[cfg(all(feature = "math", test))]
pub(super) fn fmt_num(n: f64) -> String {
    format_number(n)
}

#[cfg(any(test, feature = "math", feature = "test-support"))]
fn format_number(n: f64) -> String {
    let value = format!("{n:.6}");
    let value = value.trim_end_matches('0').trim_end_matches('.');
    if value.is_empty() || value == "-" {
        "0".to_string()
    } else {
        value.to_string()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use crate::resources::{RenderResourcePolicy, ResourceLimitId};

    use super::*;
    use crate::math::test_presentation_config;

    fn meter() -> Arc<OperationWorkMeter> {
        Arc::new(OperationWorkMeter::new(
            RenderResourcePolicy::unbounded_for_trusted_input(),
        ))
    }

    #[test]
    fn browser_payload_reports_parse_work_limits_without_retaining_artifact() {
        let policy = RenderResourcePolicy::unbounded_for_trusted_input()
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 1)
            .unwrap();
        let meter = OperationWorkMeter::new(policy);
        let config = test_presentation_config(serde_json::json!({ "securityLevel": "loose" }));
        let style = TextStyle::default();
        let request = PrepareMathLabelRequest::flowchart(
            "$$x$$",
            &config,
            &style,
            "#334155",
            None,
            WrapMode::HtmlLike,
        );

        let error = browser_payload("<b>math", None, request, &meter)
            .expect_err("tree construction must obey the operation work budget");
        let OperationWorkError::ResourceLimitExceeded(error) = error else {
            panic!("expected parser work resource limit")
        };
        assert_eq!(error.limit, "max_layout_work_units");
        assert_eq!(meter.prepared_text_retained_bytes(), 0);
    }

    #[test]
    fn browser_payload_preserves_cancellation_during_html_recovery() {
        let control = merman_model::OperationControl::new();
        control.cancel_after_checkpoints(12);
        let meter = OperationWorkMeter::new_with_control(
            RenderResourcePolicy::unbounded_for_trusted_input(),
            control,
        );
        let config = test_presentation_config(serde_json::json!({ "securityLevel": "loose" }));
        let style = TextStyle::default();
        let request = PrepareMathLabelRequest::flowchart(
            "$$x$$",
            &config,
            &style,
            "#334155",
            None,
            WrapMode::HtmlLike,
        );

        let error = browser_payload(&"<span>math</span>".repeat(64), None, request, &meter)
            .expect_err("cancellation during recovery must escape backend-unavailable fallback");
        let OperationWorkError::Cancelled(cancelled) = error else {
            panic!("expected parser cancellation")
        };
        assert_eq!(cancelled.phase, OperationPhase::Layout);
        assert!(
            meter.used() > 0,
            "cancellation follows admitted parser work"
        );
        assert_eq!(meter.prepared_text_retained_bytes(), 0);
        assert_eq!(
            meter.checkpoint(OperationPhase::Layout),
            Err(OperationWorkError::Cancelled(cancelled))
        );
    }

    #[test]
    fn browser_payload_reserves_room_for_the_separate_native_payload_before_sanitizing() {
        let config = PresentationConfig::default();
        let style = TextStyle::default();
        let request = PrepareMathLabelRequest::sequence("$$x$$", &config, &style, "#334155");
        let native = PreparedMathNativeProjection::new(
            format!("<g>{}</g>", "<path d=\"M0 0h1\"/>".repeat(64)),
            1.0,
            1.0,
        );
        let rendered = "<b>x</b>";
        let attempted =
            prepared_math_retained_prefix(request) + native.retained_bytes() + rendered.len();
        let policy = RenderResourcePolicy::unbounded_for_trusted_input()
            .with_limit(ResourceLimitId::MaxPreparedTextRetainedBytes, attempted - 1)
            .unwrap();
        let meter = OperationWorkMeter::new(policy);

        let error = browser_payload(rendered, Some(&native), request, &meter)
            .expect_err("native retention must leave less room for browser sanitization");
        let OperationWorkError::ResourceLimitExceeded(error) = error else {
            panic!("expected prepared-math retention limit");
        };
        assert_eq!(error.limit, "max_prepared_text_retained_bytes");
        assert_eq!(error.actual, attempted);
        assert_eq!(meter.used(), 0, "reject before HTML recovery starts");
        assert_eq!(meter.prepared_text_retained_bytes(), 0);
    }

    #[cfg(feature = "math")]
    #[test]
    fn compiled_ratex_rejects_invalid_layout_before_display() {
        use ratex_layout::layout_box::BoxContent;

        let ast = ratex_parser::parse(r"\begin{array}{:c}x\end{array}").unwrap();
        let mut layout = ratex_layout::layout(&ast, &ratex_layout::LayoutOptions::default());
        let BoxContent::HBox(children) = &mut layout.content else {
            panic!("expected an expression box");
        };
        let array = &mut children[0];
        assert!(matches!(&array.content, BoxContent::Array { .. }));
        // A negative extent fails validation and would generate zero dashes without the guard.
        array.height = -1.0;
        array.depth = 0.0;
        assert!(validated_ratex_display_list(&layout).is_none());
    }

    #[cfg(feature = "math")]
    #[test]
    fn compiled_ratex_checks_source_bytes_and_finite_geometry() {
        assert!(ratex_formula_source_fits(MAX_RATEX_FORMULA_BYTES));
        assert!(!ratex_formula_source_fits(MAX_RATEX_FORMULA_BYTES + 1));
        assert!(render_compiled_ratex_formula(r"\frac{1}{", None, None).is_none());

        let mut layout = ratex_layout::LayoutBox::new_empty();
        let maximum = crate::resources::MAX_SVG_BACKEND_COORDINATE_MAGNITUDE as f64;
        layout.width = -maximum;
        assert!(validated_ratex_display_list(&layout).is_some());
        layout.width = maximum + 1.0;
        assert!(validated_ratex_display_list(&layout).is_none());
        layout.width = f64::NAN;
        assert!(validated_ratex_display_list(&layout).is_none());
        layout.width = 1.0;
        layout.height = maximum;
        layout.depth = 1.0;
        assert!(validated_ratex_display_list(&layout).is_none());

        let mut display = ratex_types::DisplayList::new();
        display.items.push(ratex_types::DisplayItem::Path {
            x: 0.0,
            y: 0.0,
            commands: Vec::new(),
            fill: true,
            color: ratex_types::Color::BLACK,
        });
        let cost = ratex_display_cost(&display).unwrap();
        assert_eq!(cost.work, 1);
        assert_eq!(
            cost.minimum_svg_bytes,
            crate::math::glyph_svg::render(&display, 0.0, false, None, &mut None)
                .unwrap()
                .svg
                .len(),
            "an empty path is charged as work and emits no primitive"
        );
        display.items.push(ratex_types::DisplayItem::Path {
            x: 1.0,
            y: 0.0,
            commands: vec![ratex_types::PathCommand::MoveTo { x: -1.0, y: 0.0 }],
            fill: false,
            color: ratex_types::Color::BLACK,
        });
        assert_eq!(ratex_display_cost(&display).unwrap().work, 3);
        let ratex_types::DisplayItem::Path { commands, .. } = &mut display.items[1] else {
            unreachable!();
        };
        commands[0] = ratex_types::PathCommand::MoveTo {
            x: f64::INFINITY,
            y: 0.0,
        };
        assert!(ratex_display_cost(&display).is_none());
    }

    #[cfg(all(feature = "math", panic = "unwind"))]
    #[test]
    fn compiled_ratex_stage_declines_a_synthetic_internal_unwind() {
        assert!(run_ratex_stage::<()>(|| panic!("synthetic compiler panic")).is_none());
        assert!(render_compiled_ratex_formula("x", None, None).is_some());
    }

    #[cfg(feature = "math")]
    #[test]
    fn compiled_ratex_charges_display_work_in_pure_and_mixed_labels() {
        let backend = ConfiguredMathBackend::compiled_ratex();
        let config = PresentationConfig::default();
        let style = TextStyle::default();
        let measurer = crate::text::DeterministicTextMeasurer::default();
        let pure = PrepareMathLabelRequest::flowchart(
            r"$$\frac{1}{2}$$",
            &config,
            &style,
            "#334155",
            None,
            WrapMode::HtmlLike,
        );
        let mixed = PrepareMathLabelRequest::sequence(
            r"$$\frac{1}{2}$$ is a half",
            &config,
            &style,
            "#334155",
        )
        .with_text_measurer(&measurer);
        // Classification uses two units and the formula source uses one. Drawing a fraction
        // requires two glyphs and a bar. The mixed row has one extra preflight for its opening.
        for (request, checkpoints_before_display) in [(pure, 7), (mixed, 8)] {
            let policy = RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 5)
                .unwrap();
            let work = Arc::new(OperationWorkMeter::new(policy));
            let error = backend.prepare(request, &work).unwrap_err();
            let OperationWorkError::ResourceLimitExceeded(limit) = &error else {
                panic!("expected the display debit to exceed the work limit");
            };
            assert_eq!(limit.limit, "max_layout_work_units");
            assert_eq!(limit.actual, 6);
            assert_eq!(work.used(), 3);
            assert_eq!(work.prepared_text_retained_bytes(), 0);
            assert_eq!(work.checkpoint(OperationPhase::Emit), Err(error));

            let control = merman_model::OperationControl::new();
            control.cancel_after_checkpoints(checkpoints_before_display);
            let work = Arc::new(OperationWorkMeter::new_with_control(policy, control));
            let error = backend.prepare(request, &work).unwrap_err();
            let OperationWorkError::Cancelled(cancelled) = &error else {
                panic!("expected cancellation before charging the display list");
            };
            assert_eq!(cancelled.phase, OperationPhase::Layout);
            assert_eq!(work.used(), 3);
            assert_eq!(work.prepared_text_retained_bytes(), 0);
            assert_eq!(work.checkpoint(OperationPhase::Emit), Err(error));
        }
    }

    #[cfg(feature = "math")]
    #[test]
    fn compiled_ratex_preflights_retained_bytes_before_svg_serialization() {
        let config = PresentationConfig::default();
        let style = TextStyle::default();
        let measurer = crate::text::DeterministicTextMeasurer::default();
        let pure = PrepareMathLabelRequest::sequence("$$x^2$$", &config, &style, "#334155");
        let mixed = PrepareMathLabelRequest::sequence("Value: $$x^2$$", &config, &style, "#334155")
            .with_text_measurer(&measurer);
        let display =
            CompiledRatexDisplay::compile("x^2", Some(ratex_types::Color::BLACK)).unwrap();
        let minimum_svg_bytes = display.cost.minimum_svg_bytes;
        assert!(display.render(None, &mut None).unwrap().svg.len() > minimum_svg_bytes);

        for (request, row_bytes) in [(pure, "</div>".len()), (mixed, "Value: ".len())] {
            let minimum_retained_bytes = prepared_math_retained_prefix(request)
                + FORMULA_ROW_OPEN.len()
                + row_bytes
                + minimum_svg_bytes;
            let policy = RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(
                    ResourceLimitId::MaxPreparedTextRetainedBytes,
                    minimum_retained_bytes - 1,
                )
                .unwrap();
            let work = Arc::new(OperationWorkMeter::new(policy));

            let error = ConfiguredMathBackend::compiled_ratex()
                .prepare(request, &work)
                .unwrap_err();
            let OperationWorkError::ResourceLimitExceeded(error) = error else {
                panic!("expected a prepared-math retention limit");
            };
            assert_eq!(error.limit, "max_prepared_text_retained_bytes");
            assert_eq!(error.max, minimum_retained_bytes - 1);
            assert_eq!(error.actual, minimum_retained_bytes);
            assert_eq!(work.used(), 5, "classification, source and two glyphs");
            assert_eq!(work.prepared_text_retained_bytes(), 0);
        }
    }

    #[cfg(feature = "math")]
    #[test]
    fn compiled_artifact_carries_browser_and_native_projections_with_terminal_style() {
        let backend = ConfiguredMathBackend::compiled_ratex();
        let config = test_presentation_config(serde_json::json!({ "securityLevel": "loose" }));
        let style = TextStyle {
            font_size: 24.0,
            ..TextStyle::default()
        };

        let outcome = backend
            .prepare(
                PrepareMathLabelRequest::flowchart(
                    "$$x^2$$",
                    &config,
                    &style,
                    "#e5e7eb",
                    Some(200.0),
                    WrapMode::HtmlLike,
                ),
                &meter(),
            )
            .unwrap();
        let artifact = outcome.prepared().expect("prepared pure formula");

        assert!(artifact.browser_xhtml().contains("font-size:24px"));
        assert!(artifact.browser_xhtml().contains("color:#e5e7eb"));
        assert!(artifact.browser_xhtml().contains("#e5e7eb"));
        assert!(
            artifact
                .browser_xhtml()
                .contains(r#"data-merman-prepared-math-native="v1""#)
        );
        assert!(!artifact.browser_xhtml().contains("<template"));
        let native = artifact
            .native_projection()
            .expect("private native payload");
        assert!(native.svg().contains("<path"));
        assert_eq!(
            native.width_px(),
            format_number(artifact.metrics().width)
                .parse::<f64>()
                .unwrap()
        );
        assert_eq!(
            native.height_px(),
            format_number(artifact.metrics().height)
                .parse::<f64>()
                .unwrap()
        );
        assert!(artifact.browser_xhtml().contains("<path"));
        assert!(!artifact.browser_xhtml().contains("$$"));
        assert_eq!(
            artifact.retained_bytes(),
            std::mem::size_of::<PreparedMathLabel>()
                + artifact.browser_xhtml().len()
                + native.retained_bytes()
        );
    }

    #[cfg(all(feature = "math", feature = "prepared-math-svg"))]
    #[test]
    fn compiled_adjacent_formulas_project_as_one_colored_label() {
        use crate::math::{
            PREPARED_MATH_NATIVE_CLASS, PreparedMathEvidenceLease, PreparedMathOccurrenceId,
            PreparedMathTerminalReceipt, project_prepared_math_with_checkpoints,
        };
        use merman_model::family::DiagramFamilyId;

        let config = test_presentation_config(serde_json::json!({ "securityLevel": "loose" }));
        let style = TextStyle::default();
        let family = DiagramFamilyId::FLOWCHART;
        let occurrence_id = PreparedMathOccurrenceId::indexed(family, "node-label", 0);
        let request = PrepareMathLabelRequest::flowchart(
            r"$$\frac{1}{2}$$$$\textcolor{#ffd700}{\sum_{k=1}^{n}k}$$",
            &config,
            &style,
            "#ddeeff",
            None,
            WrapMode::HtmlLike,
        )
        .with_occurrence_id(&occurrence_id);
        let backend = ConfiguredMathBackend::compiled_ratex();
        let outcome = backend.prepare(request, &meter()).unwrap();
        let prepared = outcome.prepared().expect("prepare two pure formulas");
        assert_eq!(prepared.metrics().line_count, 1);
        assert!(
            prepared
                .browser_xhtml()
                .contains(r#"data-merman-prepared-math-native="v1""#)
        );
        assert_eq!(prepared.browser_xhtml().matches("<svg ").count(), 2);

        let projection = prepared.native_projection().unwrap();
        let evidence = PreparedMathEvidenceLease::with_native_projections(
            vec![(prepared.expectation(1).unwrap(), Some(projection.clone()))],
            Vec::new(),
        );
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg"><switch {PREPARED_MATH_TERMINAL_SWITCH_ATTRIBUTE}><foreignObject width="{}" height="{}"><div xmlns="http://www.w3.org/1999/xhtml">{}</div></foreignObject><text>fallback</text></switch></svg>"#,
            projection.width_px(),
            projection.height_px(),
            prepared.browser_xhtml()
        );
        let projected = project_prepared_math_with_checkpoints(
            &svg,
            Some(family),
            Some(&evidence),
            &mut || Ok(()),
        )
        .unwrap();
        let output = roxmltree::Document::parse(&projected).unwrap();
        let formulas = output
            .descendants()
            .filter(|node| node.has_tag_name("svg") && node.parent_element().is_some())
            .collect::<Vec<_>>();
        assert_eq!(formulas.len(), 2);
        for (formula, expected_fill) in formulas
            .iter()
            .zip(["rgba(221,238,255,1)", "rgba(255,215,0,1)"])
        {
            assert!(
                formula
                    .descendants()
                    .any(|node| node.attribute("fill") == Some(expected_fill))
            );
        }
        let position = |node: roxmltree::Node<'_, '_>, attribute| {
            node.attribute(attribute).unwrap().parse::<f64>().unwrap()
        };
        let first_width = position(formulas[0], "width");
        let first_height = position(formulas[0], "height");
        let second_height = position(formulas[1], "height");
        assert_eq!(position(formulas[0], "x"), 0.0);
        assert_eq!(position(formulas[1], "x"), first_width);
        assert!(
            (projection.width_px() - first_width - position(formulas[1], "width")).abs() < 1e-5
        );
        assert_eq!(projection.height_px(), first_height.max(second_height));
        assert!(
            (position(formulas[0], "y") - (projection.height_px() - first_height) / 2.0).abs()
                < 1e-5
        );
        assert!(
            (position(formulas[1], "y") - (projection.height_px() - second_height) / 2.0).abs()
                < 1e-5
        );
        assert!(!projected.contains("<foreignObject") && !projected.contains("<switch"));
        assert_eq!(
            output
                .descendants()
                .filter(|node| node.attribute("class") == Some(PREPARED_MATH_NATIVE_CLASS))
                .count(),
            1
        );
        assert_eq!(
            PreparedMathTerminalReceipt::from_terminal_svg(&projected, &evidence)
                .unwrap()
                .unwrap()
                .occurrence_count(),
            1
        );

        let policy = RenderResourcePolicy::unbounded_for_trusted_input()
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 6)
            .unwrap();
        let limited = Arc::new(OperationWorkMeter::new(policy));
        let error = backend.prepare(request, &limited).unwrap_err();
        let OperationWorkError::ResourceLimitExceeded(error) = error else {
            panic!("expected vector decoding to exceed the layout work limit");
        };
        assert!(error.actual > 6);
        assert_eq!(limited.used(), 6);
    }

    #[cfg(feature = "math")]
    #[test]
    fn compiled_formula_rows_with_whitespace_share_browser_and_native_metrics() {
        let config = test_presentation_config(serde_json::json!({ "securityLevel": "loose" }));
        let style = TextStyle {
            font_size: 20.0,
            ..TextStyle::default()
        };
        let source = " $$x$$ \t $$y^2$$ <br> \t</BR > $$z$$  ";
        let backend = ConfiguredMathBackend::compiled_ratex();
        let prepare = |text| {
            backend
                .prepare(
                    PrepareMathLabelRequest::sequence(text, &config, &style, "#334155"),
                    &meter(),
                )
                .unwrap()
        };
        let outcome = prepare(source);
        let prepared = outcome
            .prepared()
            .expect("prepare whitespace-separated formula rows");
        let single_metrics = |text| prepare(text).prepared().unwrap().metrics();
        let x = single_metrics("$$x$$");
        let y = single_metrics("$$y^2$$");
        let z = single_metrics("$$z$$");
        let first_row_height = x.height.max(y.height);
        let empty_row_height = crate::text::sequence_text_line_step_px(style.font_size);
        let metrics = prepared.metrics();
        assert_eq!(metrics.line_count, 3);
        assert_eq!(metrics.width, (x.width + y.width).max(z.width));
        assert_eq!(
            metrics.height,
            first_row_height + empty_row_height + z.height
        );
        assert_eq!(
            prepared.max_math_height_px(),
            Some(first_row_height.max(z.height))
        );
        assert_eq!(
            prepared.max_line_height_px(),
            first_row_height.max(empty_row_height).max(z.height)
        );

        let browser = roxmltree::Document::parse(prepared.browser_xhtml()).unwrap();
        let formula_counts = browser
            .root_element()
            .children()
            .filter(|node| node.has_tag_name("div"))
            .map(|row| {
                row.children()
                    .filter(|node| node.has_tag_name("svg"))
                    .count()
            })
            .collect::<Vec<_>>();
        assert_eq!(formula_counts, [2, 0, 1]);
        let native = prepared.native_projection().unwrap();
        let native = roxmltree::Document::parse(native.svg()).unwrap();
        let formulas = native
            .descendants()
            .filter(|node| node.has_tag_name("svg"))
            .collect::<Vec<_>>();
        assert_eq!(formulas.len(), 3);
        let last_row_y = formulas[2].attribute("y").unwrap().parse::<f64>().unwrap();
        assert!((last_row_y - first_row_height - empty_row_height).abs() < 1e-6);

        let legacy = crate::math::RatexMathRenderer;
        let legacy_sequence = legacy
            .measure_sequence_html_label_with_style(source, &config, &style)
            .expect("legacy RaTeX measures each formula row");
        let legacy_flowchart = legacy
            .measure_html_label(source, &config, &style, None, WrapMode::HtmlLike)
            .expect("legacy RaTeX uses the Flowchart empty row height");
        for legacy_metrics in [legacy_sequence, legacy_flowchart] {
            assert_eq!(legacy_metrics.line_count, metrics.line_count);
            assert!((legacy_metrics.width - metrics.width).abs() < 1e-6);
        }
        assert!((legacy_sequence.height - metrics.height).abs() < 1e-6);
        let flowchart_empty_row = crate::text::flowchart_html_line_height_px(style.font_size);
        assert!(
            (legacy_flowchart.height - first_row_height - flowchart_empty_row - z.height).abs()
                < 1e-6
        );
        let legacy_browser = legacy.render_html_label(source, &config).unwrap();
        assert_eq!(legacy_browser.matches("<svg").count(), 3);
        assert!(legacy_browser.contains("</svg> \t <svg"));
    }

    #[cfg(feature = "math")]
    #[test]
    fn compiled_css_foregrounds_color_pure_and_mixed_glyphs_without_string_roundtrips() {
        let backend = ConfiguredMathBackend::compiled_ratex();
        let config = test_presentation_config(serde_json::json!({
            "securityLevel": "strict",
            "htmlLabels": true,
        }));
        let style = TextStyle::default();
        let measurer = crate::text::DeterministicTextMeasurer::default();
        for (foreground, expected) in [
            ("#ff0000", [255.0, 0.0, 0.0, 1.0]),
            ("#ff000080", [255.0, 0.0, 0.0, 128.0 / 255.0]),
            ("rgb(12,34,56)", [12.0, 34.0, 56.0, 1.0]),
            ("hsl(120,100%,50%)", [0.0, 255.0, 0.0, 1.0]),
            ("rebeccapurple", [102.0, 51.0, 153.0, 1.0]),
            ("transparent", [0.0, 0.0, 0.0, 0.0]),
        ] {
            for text in [r"$$\frac{\sqrt{x}}{2}$$", r"value: $$\frac{\sqrt{x}}{2}$$"] {
                for shell in [MathLabelShell::Flowchart, MathLabelShell::Sequence] {
                    let request = match shell {
                        MathLabelShell::Flowchart => PrepareMathLabelRequest::flowchart(
                            text,
                            &config,
                            &style,
                            foreground,
                            None,
                            WrapMode::HtmlLike,
                        ),
                        MathLabelShell::Sequence => {
                            PrepareMathLabelRequest::sequence(text, &config, &style, foreground)
                        }
                    }
                    .with_text_measurer(&measurer);
                    let outcome = backend.prepare(request, &meter()).unwrap();
                    let artifact = outcome
                        .prepared()
                        .unwrap_or_else(|| panic!("prepare {foreground} {text} {shell:?}"));
                    let document = roxmltree::Document::parse(artifact.browser_xhtml()).unwrap();
                    let wrapper = document.root_element();
                    assert!(
                        wrapper
                            .attribute("style")
                            .unwrap()
                            .split(';')
                            .any(|declaration| declaration == format!("color:{foreground}"))
                    );
                    let painted_glyphs = |svg: &str| {
                        let document = roxmltree::Document::parse(svg).unwrap();
                        let mut painted = 0;
                        for glyph in document.descendants().filter(|node| {
                            matches!(node.tag_name().name(), "path" | "line" | "rect" | "text")
                        }) {
                            for paint in ["fill", "stroke"] {
                                let Some(value) =
                                    glyph.attribute(paint).filter(|value| *value != "none")
                                else {
                                    continue;
                                };
                                let actual = merman_markup::theme_color::ThemeColor::parse(value)
                                    .unwrap()
                                    .rgba_channels();
                                for (actual, expected) in
                                    [actual.red, actual.green, actual.blue, actual.alpha]
                                        .into_iter()
                                        .zip(expected)
                                {
                                    assert!(
                                        (actual - expected).abs() < 0.00001,
                                        "{foreground} {text} {shell:?} glyph {paint}: {value}"
                                    );
                                }
                                painted += 1;
                            }
                        }
                        painted
                    };
                    assert!(painted_glyphs(artifact.browser_xhtml()) > 0);
                    assert!(!artifact.browser_xhtml().contains("<template"));
                    assert_eq!(
                        artifact.native_projection().is_some(),
                        text.starts_with("$$")
                            || (cfg!(feature = "styled-html-labels")
                                && shell == MathLabelShell::Flowchart),
                    );
                    if let Some(native) = artifact.native_projection() {
                        assert!(painted_glyphs(native.svg()) > 0);
                    }
                }
            }
        }
    }

    #[cfg(feature = "math")]
    #[test]
    fn compiled_mixed_flowchart_artifact_prepares_prose_formulas_and_metrics() {
        let backend = ConfiguredMathBackend::compiled_ratex();
        let config = test_presentation_config(serde_json::json!({ "securityLevel": "loose" }));
        let text_measurer = crate::text::DeterministicTextMeasurer::default();
        let style = TextStyle {
            font_size: 20.0,
            ..TextStyle::default()
        };

        let outcome = backend
            .prepare(
                PrepareMathLabelRequest::flowchart(
                    r"value: $$x^2$$<br>Solve: $$\textcolor{red}{y}$$",
                    &config,
                    &style,
                    "#334155",
                    Some(240.0),
                    WrapMode::HtmlLike,
                )
                .with_text_measurer(&text_measurer),
                &meter(),
            )
            .unwrap();
        let artifact = outcome
            .prepared()
            .expect("compiled mixed Flowchart browser artifact");

        assert_eq!(artifact.metrics().line_count, 2);
        assert!(artifact.metrics().width > 0.0);
        assert!(artifact.metrics().height >= artifact.max_line_height_px());
        assert!(artifact.browser_xhtml().contains("value: "));
        assert!(artifact.browser_xhtml().contains("Solve: "));
        assert!(artifact.browser_xhtml().contains("<path"));
        assert!(!artifact.browser_xhtml().contains("$$"));
        assert!(artifact.browser_xhtml().contains("color:#334155"));
        assert!(artifact.browser_xhtml().contains("rgba(255,0,0,1)"));
    }

    #[cfg(feature = "math")]
    #[test]
    fn compiled_mixed_math_preserves_explicit_blank_rows() {
        let backend = ConfiguredMathBackend::compiled_ratex();
        let config = test_presentation_config(serde_json::json!({ "securityLevel": "strict" }));
        let style = TextStyle {
            font_size: 20.0,
            ..TextStyle::default()
        };
        let measurer = crate::text::DeterministicTextMeasurer::default();

        for (shell, gap_height) in [
            (MathLabelShell::Flowchart, 30.0),
            (MathLabelShell::Sequence, 23.75),
        ] {
            let prepare = |text| {
                let request = match shell {
                    MathLabelShell::Flowchart => PrepareMathLabelRequest::flowchart(
                        text,
                        &config,
                        &style,
                        "#334155",
                        None,
                        WrapMode::HtmlLike,
                    ),
                    MathLabelShell::Sequence => {
                        PrepareMathLabelRequest::sequence(text, &config, &style, "#334155")
                    }
                };
                backend
                    .prepare(request.with_text_measurer(&measurer), &meter())
                    .unwrap()
            };
            let tight = prepare("Title<br/>$$x$$");
            let tight = tight.prepared().unwrap();
            for source in ["Title<br/><br/>$$x$$", "Title<br/> \t <br/>$$x$$"] {
                let outcome = prepare(source);
                let spaced = outcome.prepared().unwrap();
                assert_eq!(spaced.metrics().line_count, 3);
                assert_eq!(spaced.metrics().width, tight.metrics().width);
                assert!(
                    (spaced.metrics().height - tight.metrics().height - gap_height).abs() < 1e-8,
                    "{shell:?} {source:?}: blank row must contribute {gap_height}px"
                );
                let document = roxmltree::Document::parse(spaced.browser_xhtml()).unwrap();
                let gap_row = document
                    .root_element()
                    .children()
                    .filter(roxmltree::Node::is_element)
                    .nth(1)
                    .unwrap();
                assert!(
                    gap_row
                        .attribute("style")
                        .unwrap()
                        .contains(&format!("height:{gap_height}px"))
                );
                if cfg!(feature = "styled-html-labels") && shell == MathLabelShell::Flowchart {
                    let formula_top = |label: &PreparedMathLabel| {
                        let native = label.native_projection().unwrap();
                        let doc = roxmltree::Document::parse(native.svg()).unwrap();
                        doc.descendants()
                            .find(|node| node.has_tag_name("svg"))
                            .unwrap()
                            .attribute("y")
                            .unwrap()
                            .parse::<f64>()
                            .unwrap()
                    };
                    assert!((formula_top(spaced) - formula_top(tight) - gap_height).abs() < 1e-5);
                }
            }
        }
    }

    #[cfg(all(feature = "math", feature = "styled-html-labels"))]
    #[test]
    fn compiled_flowchart_math_collapses_ascii_but_keeps_nonbreaking_spaces() {
        let backend = ConfiguredMathBackend::compiled_ratex();
        let config = test_presentation_config(serde_json::json!({ "securityLevel": "strict" }));
        let style = TextStyle::default();
        let measurer = crate::text::DeterministicTextMeasurer::default();
        let prepare = |text| {
            backend
                .prepare(
                    PrepareMathLabelRequest::flowchart(
                        text,
                        &config,
                        &style,
                        "#334155",
                        None,
                        WrapMode::HtmlLike,
                    )
                    .with_text_measurer(&measurer),
                    &meter(),
                )
                .unwrap()
        };
        for (tight, ascii, literal, entity_source) in [
            ("$$x$$", " \t$$x$$", "\u{a0}$$x$$", "&nbsp;$$x$$"),
            ("$$x$$", "$$x$$ \t", "$$x$$\u{a0}", "$$x$$&nbsp;"),
            (
                "$$x$$$$y$$",
                "$$x$$ \t $$y$$",
                "$$x$$\u{a0}$$y$$",
                "$$x$$&nbsp;$$y$$",
            ),
            (
                "$$x$$and$$y$$",
                "$$x$$ and $$y$$",
                "$$x$$\u{a0}and\u{a0}$$y$$",
                "$$x$$&nbsp;and&nbsp;$$y$$",
            ),
            (
                "Value:$$x$$",
                "Value: $$x$$",
                "Value:\u{a0}$$x$$",
                "Value:&nbsp;$$x$$",
            ),
        ] {
            let tight = prepare(tight);
            let tight_width = tight.prepared().unwrap().metrics().width;
            let ascii = prepare(ascii);
            assert_eq!(ascii.prepared().unwrap().metrics().width, tight_width);
            let literal = prepare(literal);
            let literal = literal.prepared().unwrap();
            let entity = prepare(entity_source);
            let entity = entity.prepared().unwrap();
            assert!(
                literal.metrics().width > tight_width,
                "nonbreaking space lost its advance for {entity_source:?}",
            );
            assert_eq!(literal.metrics().width, entity.metrics().width);
            assert!(
                literal
                    .native_projection()
                    .unwrap()
                    .svg()
                    .contains('\u{a0}')
            );
        }
    }

    #[cfg(feature = "math")]
    #[test]
    fn compiled_mixed_labels_measure_visible_html_prose() {
        let backend = ConfiguredMathBackend::compiled_ratex();
        let config = test_presentation_config(serde_json::json!({ "securityLevel": "strict" }));
        let style = TextStyle::default();
        let measurer = crate::text::DeterministicTextMeasurer::default();
        for shell in [MathLabelShell::Flowchart, MathLabelShell::Sequence] {
            let prepare = |text| {
                let request = match shell {
                    MathLabelShell::Flowchart => PrepareMathLabelRequest::flowchart(
                        text,
                        &config,
                        &style,
                        "#334155",
                        None,
                        WrapMode::HtmlLike,
                    ),
                    MathLabelShell::Sequence => {
                        PrepareMathLabelRequest::sequence(text, &config, &style, "#334155")
                    }
                };
                backend
                    .prepare(request.with_text_measurer(&measurer), &meter())
                    .unwrap()
            };
            for (reference, html, emitted) in [
                (
                    "A < B $$x$$ $$y$$",
                    "<span>A &lt; B</span> $$x$$ $$y$$",
                    "<span>A &lt; B</span>",
                ),
                (
                    "<b>A &lt; B</b> $$x$$",
                    r#"<span style="font-weight:bold">A &lt; B</span> $$x$$"#,
                    r#"<span style="font-weight:bold">A &lt; B</span>"#,
                ),
                (
                    "$$x$$<br>Next & finish",
                    "$$x$$<br><span>Next &amp; finish</span>",
                    "<span>Next &amp; finish</span>",
                ),
            ] {
                let reference = prepare(reference);
                let html = prepare(html);
                let reference = reference.prepared().unwrap();
                let html = html.prepared().unwrap();
                assert!(html.browser_xhtml().contains(emitted));
                let native =
                    cfg!(feature = "styled-html-labels") && shell == MathLabelShell::Flowchart;
                assert_eq!(html.native_projection().is_some(), native);
                assert!(html.browser_xhtml().contains(if native {
                    r#"data-merman-prepared-math-native="v1""#
                } else {
                    r#"data-merman-prepared-math-native="unavailable""#
                }));
                assert_eq!(html.metrics().line_count, reference.metrics().line_count);
                assert_eq!(
                    html.metrics().width,
                    reference.metrics().width,
                    "{shell:?} {emitted}"
                );
                assert_eq!(
                    html.metrics().height,
                    reference.metrics().height,
                    "{shell:?} {emitted}"
                );
            }
        }
    }

    #[cfg(all(
        feature = "math",
        feature = "styled-html-labels",
        feature = "prepared-math-svg"
    ))]
    #[test]
    fn compiled_mixed_rich_text_and_formulas_project_with_one_baseline_and_budget() {
        use crate::math::{
            PreparedMathEvidenceLease, PreparedMathOccurrenceId, PreparedMathTerminalReceipt,
            project_prepared_math_with_checkpoints,
        };
        use merman_model::family::DiagramFamilyId;

        let config = test_presentation_config(serde_json::json!({ "securityLevel": "strict" }));
        let style = TextStyle::default();
        let measurer = crate::text::DeterministicTextMeasurer::default();
        let family = DiagramFamilyId::FLOWCHART;
        let occurrence_id = PreparedMathOccurrenceId::indexed(family, "node-label", 0);
        let formulas = [r"\frac{1}{2}", r"\textcolor{#ffd700}{y}"];
        let source = format!(
            r"<b>A &amp; B</b> $${}$$ <em>C &lt; D</em> $${}$$",
            formulas[0], formulas[1]
        );
        let request = PrepareMathLabelRequest::flowchart(
            &source,
            &config,
            &style,
            "#334155",
            None,
            WrapMode::HtmlLike,
        )
        .with_text_measurer(&measurer)
        .with_occurrence_id(&occurrence_id)
        .with_owner_retained_bytes(12);
        let backend = ConfiguredMathBackend::compiled_ratex();
        let work = meter();
        let outcome = backend.prepare(request, &work).unwrap();
        let artifact = outcome.prepared().unwrap();
        assert!(artifact.browser_xhtml().contains("<b>A &amp; B</b>"));
        assert!(artifact.browser_xhtml().contains("<em>C &lt; D</em>"));
        let projection = artifact.native_projection().unwrap();
        let evidence = PreparedMathEvidenceLease::with_native_projections(
            vec![(artifact.expectation(1).unwrap(), Some(projection.clone()))],
            Vec::new(),
        );
        let browser = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg"><switch {PREPARED_MATH_TERMINAL_SWITCH_ATTRIBUTE}><foreignObject width="{}" height="{}"><div xmlns="http://www.w3.org/1999/xhtml">{}</div></foreignObject><text>fallback</text></switch></svg>"#,
            projection.width_px(),
            projection.height_px(),
            artifact.browser_xhtml(),
        );
        let project = |evidence| {
            project_prepared_math_with_checkpoints(&browser, Some(family), evidence, &mut || Ok(()))
        };
        assert!(project(None).is_err());
        let projected = project(Some(&evidence)).unwrap();
        assert!(!projected.contains("<foreignObject") && !projected.contains("<switch"));
        assert_eq!(
            PreparedMathTerminalReceipt::from_terminal_svg(&projected, &evidence)
                .unwrap()
                .unwrap()
                .occurrence_count(),
            1
        );
        let document = roxmltree::Document::parse(&projected).unwrap();
        let row = document
            .descendants()
            .find(|node| node.attribute("data-merman-prepared-math-width").is_some())
            .unwrap()
            .first_element_child()
            .unwrap();
        let parts = row
            .children()
            .filter(roxmltree::Node::is_element)
            .collect::<Vec<_>>();
        assert_eq!(
            parts
                .iter()
                .map(|part| part.tag_name().name())
                .collect::<Vec<_>>(),
            ["text", "svg", "text", "svg"]
        );
        let coordinate = |node: roxmltree::Node<'_, '_>, name| {
            node.attribute(name).unwrap().parse::<f64>().unwrap()
        };
        let baseline = coordinate(parts[0], "y");
        assert_eq!(baseline, coordinate(parts[2], "y"));
        assert!(
            parts
                .windows(2)
                .all(|pair| coordinate(pair[0], "x") < coordinate(pair[1], "x"))
        );
        for (part, (text, style)) in [parts[0], parts[2]].into_iter().zip([
            ("A & B", "font-weight:700!important"),
            ("C < D", "font-style:italic!important"),
        ]) {
            let run = part.first_element_child().unwrap();
            assert_eq!(run.text(), Some(text));
            let declarations = run.attribute("style").unwrap();
            assert!(declarations.contains(style), "{declarations}");
            assert!(declarations.contains("fill:#334155!important"));
        }
        for (part, (latex, fill)) in [parts[1], parts[3]].into_iter().zip(
            formulas
                .into_iter()
                .zip(["rgba(51,65,85,1)", "rgba(255,215,0,1)"]),
        ) {
            let prepared = render_compiled_ratex_formula(latex, None, None).unwrap();
            let math_baseline = prepared.baseline_em * style.font_size;
            assert!((coordinate(part, "y") + math_baseline - baseline).abs() < 1e-5);
            assert!(coordinate(part, "y") >= 0.0);
            assert!(
                coordinate(part, "y") + coordinate(part, "height") <= projection.height_px() + 1e-5
            );
            assert!(
                part.descendants()
                    .any(|node| node.attribute("fill") == Some(fill))
            );
        }

        for (limit, ceiling) in [
            (ResourceLimitId::MaxLayoutWorkUnits, work.used() - 1),
            (
                ResourceLimitId::MaxPreparedTextRetainedBytes,
                artifact.retained_bytes() + 11,
            ),
        ] {
            let policy = RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(limit, ceiling)
                .unwrap();
            let limited = Arc::new(OperationWorkMeter::new(policy));
            let OperationWorkError::ResourceLimitExceeded(error) =
                backend.prepare(request, &limited).unwrap_err()
            else {
                panic!("expected preparation budget failure for {limit:?}");
            };
            assert_eq!(error.max, ceiling);
            assert!(error.actual > ceiling);
            assert_eq!(limited.prepared_text_retained_bytes(), 0);
            let policy = RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(limit, ceiling + 1)
                .unwrap();
            let admitted = backend
                .prepare(request, &Arc::new(OperationWorkMeter::new(policy)))
                .unwrap();
            assert_eq!(
                admitted.prepared().unwrap().retained_bytes(),
                artifact.retained_bytes()
            );
        }
    }

    #[cfg(feature = "math")]
    #[test]
    fn compiled_math_reports_the_tallest_row_of_wrapped_html_prose() {
        let backend = ConfiguredMathBackend::compiled_ratex();
        let config = test_presentation_config(serde_json::json!({ "securityLevel": "strict" }));
        let style = TextStyle::default();
        let measurer = crate::text::DeterministicTextMeasurer::default();
        let prepare = |source, max_width| {
            backend
                .prepare(
                    PrepareMathLabelRequest::flowchart(
                        source,
                        &config,
                        &style,
                        "#334155",
                        max_width,
                        WrapMode::HtmlLike,
                    )
                    .with_text_measurer(&measurer),
                    &meter(),
                )
                .unwrap()
        };
        for (short, long, projectable) in [
            ("alpha<br>$$x$$", "alpha beta gamma<br>$$x$$", true),
            (
                "alpha<br><b>$$x$$</b>",
                "alpha beta gamma<br><b>$$x$$</b>",
                false,
            ),
        ] {
            let single = prepare(short, None);
            let single = single.prepared().unwrap();
            let wrapped = prepare(long, Some(45.0));
            let wrapped = wrapped.prepared().unwrap();
            assert_eq!(
                wrapped.native_projection().is_some(),
                cfg!(feature = "styled-html-labels") && projectable
            );
            assert_eq!(single.metrics().line_count, 2);
            assert_eq!(wrapped.metrics().line_count, 4);
            assert!(wrapped.metrics().height > single.metrics().height);
            assert_eq!(wrapped.max_line_height_px(), single.max_line_height_px());
        }
    }

    #[cfg(all(feature = "math", feature = "styled-html-labels"))]
    #[test]
    fn compiled_mixed_labels_do_not_claim_unprojectable_inline_content() {
        let backend = ConfiguredMathBackend::compiled_ratex();
        let config = test_presentation_config(serde_json::json!({ "securityLevel": "loose" }));
        let style = TextStyle::default();
        let measurer = crate::text::DeterministicTextMeasurer::default();
        for source in [
            "<b>inline $$x$$</b>",
            r#"<img src="example.png" alt="image"> $$x$$"#,
            r#"<span style="display:none">Hidden</span> $$x$$"#,
        ] {
            let request = PrepareMathLabelRequest::flowchart(
                source,
                &config,
                &style,
                "#334155",
                None,
                WrapMode::HtmlLike,
            )
            .with_text_measurer(&measurer);
            let outcome = backend.prepare(request, &meter()).unwrap();
            let artifact = outcome.prepared().unwrap();
            assert!(artifact.native_projection().is_none(), "{source}");
            assert!(
                artifact
                    .browser_xhtml()
                    .contains(r#"data-merman-prepared-math-native="unavailable""#)
            );
        }
    }

    #[cfg(feature = "math")]
    #[test]
    fn compiled_mixed_sequence_artifact_prepares_prose_formulas_and_metrics() {
        let backend = ConfiguredMathBackend::compiled_ratex();
        let config = test_presentation_config(serde_json::json!({ "securityLevel": "loose" }));
        let text_measurer = crate::text::DeterministicTextMeasurer::default();
        let style = TextStyle {
            font_size: 18.0,
            ..TextStyle::default()
        };

        let outcome = backend
            .prepare(
                PrepareMathLabelRequest::sequence(
                    r"Solve: $$\sqrt{2+2}$$<br>Answer: $$\textcolor{red}{2}$$",
                    &config,
                    &style,
                    "#475569",
                )
                .with_text_measurer(&text_measurer),
                &meter(),
            )
            .unwrap();
        let artifact = outcome
            .prepared()
            .expect("compiled mixed Sequence browser artifact");

        assert_eq!(artifact.metrics().line_count, 2);
        assert!(artifact.metrics().width > 0.0);
        assert!(artifact.metrics().height >= artifact.max_line_height_px());
        assert!(artifact.browser_xhtml().contains("Solve: "));
        assert!(artifact.browser_xhtml().contains("Answer: "));
        assert!(artifact.browser_xhtml().contains("<path"));
        assert!(!artifact.browser_xhtml().contains("$$"));
        assert!(artifact.browser_xhtml().contains("color:#475569"));
        assert!(artifact.browser_xhtml().contains("rgba(255,0,0,1)"));
    }

    #[cfg(feature = "math")]
    #[test]
    fn compiled_mixed_sequence_prose_keeps_svg_single_run_measurement_semantics() {
        #[derive(Default)]
        struct RecordingTextMeasurer {
            modes: std::sync::Mutex<Vec<WrapMode>>,
        }

        impl TextMeasurer for RecordingTextMeasurer {
            fn measure(&self, _text: &str, _style: &TextStyle) -> TextMetrics {
                TextMetrics {
                    width: 13.0,
                    height: 17.0,
                    line_count: 1,
                }
            }

            fn measure_wrapped(
                &self,
                _text: &str,
                _style: &TextStyle,
                _max_width: Option<f64>,
                wrap_mode: WrapMode,
            ) -> TextMetrics {
                self.modes.lock().unwrap().push(wrap_mode);
                self.measure("", &TextStyle::default())
            }
        }

        let backend = ConfiguredMathBackend::compiled_ratex();
        let config = PresentationConfig::default();
        let style = TextStyle::default();
        let text_measurer = RecordingTextMeasurer::default();

        let outcome = backend
            .prepare(
                PrepareMathLabelRequest::sequence("Solve: $$x$$", &config, &style, "#475569")
                    .with_text_measurer(&text_measurer),
                &meter(),
            )
            .unwrap();

        assert!(outcome.prepared().is_some());
        assert_eq!(
            *text_measurer.modes.lock().unwrap(),
            vec![WrapMode::SvgLikeSingleRun]
        );
    }

    #[derive(Debug, Default)]
    struct CountingExternalRenderer {
        render_calls: AtomicUsize,
        measure_calls: AtomicUsize,
    }

    impl MathRenderer for CountingExternalRenderer {
        fn render_html_label(&self, text: &str, _config: &PresentationConfig) -> Option<String> {
            self.render_calls.fetch_add(1, Ordering::SeqCst);
            Some(format!("<span>{text}</span>"))
        }

        fn measure_html_label(
            &self,
            _text: &str,
            _config: &PresentationConfig,
            _style: &TextStyle,
            _max_width_px: Option<f64>,
            _wrap_mode: WrapMode,
        ) -> Option<TextMetrics> {
            self.measure_calls.fetch_add(1, Ordering::SeqCst);
            Some(TextMetrics {
                width: 31.0,
                height: 17.0,
                line_count: 1,
            })
        }
    }

    #[test]
    fn compatibility_prepare_is_measure_first_and_writer_consumption_is_inert() {
        let renderer = Arc::new(CountingExternalRenderer::default());
        let backend = ConfiguredMathBackend::external(renderer.clone());
        let config = PresentationConfig::default();
        let style = TextStyle::default();

        let outcome = backend
            .prepare(
                PrepareMathLabelRequest::flowchart(
                    "$$x$$",
                    &config,
                    &style,
                    "#334155",
                    Some(200.0),
                    WrapMode::HtmlLike,
                ),
                &meter(),
            )
            .unwrap();
        let artifact = outcome.prepared().expect("external browser artifact");

        assert_eq!(renderer.measure_calls.load(Ordering::SeqCst), 1);
        assert_eq!(renderer.render_calls.load(Ordering::SeqCst), 1);
        let _ = artifact.metrics();
        let _ = artifact.browser_xhtml();
        assert_eq!(renderer.measure_calls.load(Ordering::SeqCst), 1);
        assert_eq!(renderer.render_calls.load(Ordering::SeqCst), 1);
    }

    #[derive(Debug)]
    struct OversizedExternalRenderer {
        render_calls: AtomicUsize,
        output_bytes: usize,
    }

    impl MathRenderer for OversizedExternalRenderer {
        fn render_html_label(&self, _text: &str, _config: &PresentationConfig) -> Option<String> {
            self.render_calls.fetch_add(1, Ordering::SeqCst);
            Some("<".repeat(self.output_bytes))
        }

        fn measure_html_label(
            &self,
            _text: &str,
            _config: &PresentationConfig,
            _style: &TextStyle,
            _max_width_px: Option<f64>,
            _wrap_mode: WrapMode,
        ) -> Option<TextMetrics> {
            Some(TextMetrics {
                width: 10.0,
                height: 10.0,
                line_count: 1,
            })
        }
    }

    #[test]
    fn opaque_output_is_rejected_before_sanitizer_or_wrapper_amplification() {
        let renderer = Arc::new(OversizedExternalRenderer {
            render_calls: AtomicUsize::new(0),
            output_bytes: 4_096,
        });
        let backend = ConfiguredMathBackend::external(renderer.clone());
        let policy = RenderResourcePolicy::unbounded_for_trusted_input()
            .with_limit(ResourceLimitId::MaxPreparedTextRetainedBytes, 256)
            .unwrap();
        let meter = Arc::new(OperationWorkMeter::new(policy));

        let error = backend
            .prepare(
                PrepareMathLabelRequest::flowchart(
                    "$$x$$",
                    &PresentationConfig::default(),
                    &TextStyle::default(),
                    "#334155",
                    None,
                    WrapMode::HtmlLike,
                ),
                &meter,
            )
            .unwrap_err();
        let OperationWorkError::ResourceLimitExceeded(error) = error else {
            panic!("expected prepared-math resource limit")
        };
        assert_eq!(error.limit, "max_prepared_text_retained_bytes");
        assert_eq!(error.max, 256);
        assert!(error.actual > error.max);
        assert_eq!(renderer.render_calls.load(Ordering::SeqCst), 1);
        assert_eq!(meter.prepared_text_retained_bytes(), 0);
    }

    #[test]
    fn external_browser_backend_accepts_a_safe_css_foreground() {
        let renderer = Arc::new(CountingExternalRenderer::default());
        let backend = ConfiguredMathBackend::external(renderer);
        let outcome = backend
            .prepare(
                PrepareMathLabelRequest::flowchart(
                    "$$x$$",
                    &PresentationConfig::default(),
                    &TextStyle::default(),
                    "var(--message-color, currentColor)",
                    Some(200.0),
                    WrapMode::HtmlLike,
                ),
                &meter(),
            )
            .unwrap();

        let prepared = outcome.prepared().expect("safe browser CSS foreground");
        assert!(
            prepared
                .browser_xhtml()
                .contains("color:var(--message-color, currentColor)")
        );
    }

    #[derive(Debug, Default)]
    struct DecliningMeasurementRenderer {
        render_calls: AtomicUsize,
        measure_calls: AtomicUsize,
    }

    impl MathRenderer for DecliningMeasurementRenderer {
        fn render_html_label(&self, _text: &str, _config: &PresentationConfig) -> Option<String> {
            self.render_calls.fetch_add(1, Ordering::SeqCst);
            Some("unexpected".to_string())
        }

        fn measure_html_label(
            &self,
            _text: &str,
            _config: &PresentationConfig,
            _style: &TextStyle,
            _max_width_px: Option<f64>,
            _wrap_mode: WrapMode,
        ) -> Option<TextMetrics> {
            self.measure_calls.fetch_add(1, Ordering::SeqCst);
            None
        }
    }

    #[test]
    fn render_only_external_backend_keeps_browser_math_with_fallback_metrics() {
        let renderer = Arc::new(DecliningMeasurementRenderer::default());
        let backend = ConfiguredMathBackend::external(renderer.clone());
        let measurer = crate::text::DeterministicTextMeasurer::default();
        let outcome = backend
            .prepare(
                PrepareMathLabelRequest::flowchart(
                    "$$x$$",
                    &PresentationConfig::default(),
                    &TextStyle::default(),
                    "#334155",
                    Some(200.0),
                    WrapMode::HtmlLike,
                )
                .with_text_measurer(&measurer),
                &meter(),
            )
            .unwrap();

        let prepared = outcome.prepared().expect("render-only browser artifact");
        assert!(prepared.metrics().width > 0.0);
        assert!(prepared.browser_xhtml().contains("unexpected"));
        assert_eq!(renderer.measure_calls.load(Ordering::SeqCst), 1);
        assert_eq!(renderer.render_calls.load(Ordering::SeqCst), 1);
    }

    #[cfg(feature = "math")]
    #[test]
    fn classification_distinguishes_pure_mixed_and_unmatched_delimiters_once() {
        for br in ["<br>", "</BR >", "<br\u{feff}/>"] {
            assert!(
                matches!(
                    classify_math_label(&format!("$$x$${br}{br}$$y$$"), None).unwrap(),
                    MathLabelClassification::Pure(lines)
                        if lines == [vec!["x".to_string()], vec![], vec!["y".to_string()]]
                ),
                "pure formulas and their empty row must survive common breaks: {br:?}"
            );
            assert!(
                matches!(
                    classify_math_label(&format!("value: $$x$${br}$$y$$"), None).unwrap(),
                    MathLabelClassification::Mixed(lines) if lines.len() == 2
                ),
                "mixed prose and math must retain both rows: {br:?}"
            );
            assert!(
                matches!(
                    classify_math_label(&format!("literal $${br}literal $$"), None).unwrap(),
                    MathLabelClassification::NotMath
                ),
                "delimiters must not pair across common break rows: {br:?}"
            );
        }
        for text in [
            "value: $$x$$",
            "$$x$$ <b>and</b> $$y$$",
            "$$x$$\u{a0}$$y$$",
            "$$x$$&nbsp;$$y$$",
            "$$x$$ $$",
        ] {
            assert!(matches!(
                classify_math_label(text, None).unwrap(),
                MathLabelClassification::Mixed(_)
            ));
        }
        assert!(matches!(
            classify_math_label("literal $$", None).unwrap(),
            MathLabelClassification::NotMath
        ));
    }

    #[cfg(feature = "math")]
    #[test]
    fn compiled_pure_math_preserves_empty_br_lines_in_terminal_geometry() {
        let backend = ConfiguredMathBackend::compiled_ratex();
        let style = TextStyle::default();
        let outcome = backend
            .prepare(
                PrepareMathLabelRequest::sequence(
                    "$$x$$<br></br>$$y$$",
                    &PresentationConfig::default(),
                    &style,
                    "#334155",
                ),
                &meter(),
            )
            .unwrap();
        let prepared = outcome.prepared().expect("compiled pure math artifact");
        let compact = backend
            .prepare(
                PrepareMathLabelRequest::sequence(
                    "$$x$$<br>$$y$$",
                    &PresentationConfig::default(),
                    &style,
                    "#334155",
                ),
                &meter(),
            )
            .unwrap();
        let compact = compact.prepared().expect("compact pure math artifact");

        assert_eq!(prepared.metrics().line_count, 3);
        assert!(prepared.metrics().height > compact.metrics().height);
        assert_eq!(
            prepared
                .browser_xhtml()
                .matches("display:flex;align-items:center")
                .count(),
            3
        );
    }
}
