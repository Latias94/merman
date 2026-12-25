//! Optional math rendering hooks.
//!
//! Upstream Mermaid renders `$$...$$` fragments via KaTeX and measures the resulting HTML in a
//! browser DOM. Merman models math rendering as an operation-scoped backend. An operation without
//! one rejects typed diagrams that contain delimited math instead of emitting the source as plain
//! text. The `math` feature installs the pure-Rust RaTeX backend by default; alternate adapters
//! remain renderer-internal until their resource and evidence contracts are complete.

mod evidence;
#[cfg(feature = "prepared-math-svg")]
mod fallback;
#[cfg(feature = "math")]
mod glyph_svg;
#[cfg(feature = "math")]
mod katex_svg;
#[cfg(feature = "svg-validation")]
mod legacy_fallback;
mod prepared;
#[cfg(feature = "prepared-math-svg")]
mod preservation;
#[cfg(feature = "prepared-math-svg")]
mod projection;
#[cfg(all(feature = "svg-validation", not(feature = "prepared-math-svg")))]
#[path = "math/projection_disabled.rs"]
mod projection;
mod terminal;
mod vector;

pub use vector::{
    PreparedMathColor, PreparedMathPathCommand, PreparedMathStroke, PreparedMathVectorPrimitive,
    PreparedMathVectorProjection,
};

#[cfg(feature = "svg-validation")]
const NATIVE_ATTRIBUTE: &str = "data-merman-prepared-math-native";
#[cfg(feature = "svg-validation")]
const LEGACY_NATIVE_ATTRIBUTE: &str = "data-merman-math-native";
pub const PREPARED_MATH_FALLBACK_ATTRIBUTE: &str = "data-merman-prepared-math-fallback";
pub const PREPARED_MATH_FALLBACK_SOURCE_TEXT_VALUE: &str = "source-text";

#[cfg(feature = "svg-validation")]
fn projection_error(message: impl Into<String>) -> crate::Error {
    crate::Error::svg_postprocess("prepared-math-projection", message)
}

pub use evidence::{
    PREPARED_MATH_NATIVE_CLASS, PreparedMathEvidenceLease, PreparedMathExpectation,
    PreparedMathOccurrenceId, PreparedMathProjectionFingerprint,
};
#[cfg(feature = "prepared-math-svg")]
#[doc(hidden)]
pub use fallback::fallback_unavailable_math;
pub use prepared::{
    BROWSER_ONLY_MATH_NATIVE_UNAVAILABLE_ATTRIBUTE, ConfiguredMathBackend, MathPreparationOutcome,
    MathPreparationUnavailable, PREPARED_MATH_OCCURRENCE_ATTRIBUTE,
    PREPARED_MATH_TERMINAL_SWITCH_ATTRIBUTE, PrepareMathLabelRequest, PreparedMathLabel,
    PreparedMathNativeProjection,
};
#[cfg(feature = "prepared-math-svg")]
#[doc(hidden)]
pub use preservation::PreparedMathCarrierSnapshot;
#[cfg(all(feature = "svg-validation", not(feature = "prepared-math-svg")))]
#[doc(hidden)]
pub use projection::fallback_unavailable_math;
#[cfg(feature = "svg-validation")]
pub use projection::project_prepared_math_with_checkpoints;
pub use terminal::PreparedMathTerminalReceipt;

#[cfg(all(test, feature = "svg-validation"))]
fn check_legacy_math_fallback_renderable_text() {
    use crate::resources::{OperationWorkMeter, RenderResourcePolicy};

    let work = OperationWorkMeter::new(RenderResourcePolicy::interactive());
    let marked_branch = concat!(
        r#"<svg xmlns="http://www.w3.org/2000/svg"><switch>"#,
        r#"<foreignObject data-merman-math-native="unavailable" width="40" height="20">"#,
        r#"<svg><path d="M0 0h10"/></svg></foreignObject>"#,
        "<text><tspan>x^2</tspan></text></switch></svg>",
    );
    let (output, residual) = fallback_unavailable_math(
        Cow::Borrowed(marked_branch),
        None,
        &work,
        NativeMathFallbackPolicy::FallbackToSourceText,
    )
    .unwrap();
    assert_eq!(residual, 1);
    assert!(!output.contains(LEGACY_NATIVE_ATTRIBUTE));
    assert!(output.contains("<text><tspan>x^2</tspan></text>"));

    for markup in [
        r#"<desc data-merman-math-native="unavailable">non-rendered</desc>"#,
        r#"<defs><text data-merman-math-native="unavailable">non-rendered</text></defs>"#,
        r#"<g data-merman-math-native="unavailable">stray</g>"#,
        r#"<switch><foreignObject><metadata data-merman-math-native="unavailable"/></foreignObject><text>x^2</text></switch>"#,
    ] {
        let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg">{markup}</svg>"#);
        let error = fallback_unavailable_math(
            Cow::Borrowed(&svg),
            None,
            &work,
            NativeMathFallbackPolicy::FallbackToSourceText,
        )
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("no readable source-text fallback"),
            "{markup}: {error}"
        );
    }
}

#[cfg(all(test, feature = "svg-validation"))]
#[test]
fn drop_legacy_math_counts_formulas_and_preserves_prose_in_both_builds() {
    use crate::resources::{OperationWorkMeter, RenderResourcePolicy};

    let work = OperationWorkMeter::new(RenderResourcePolicy::interactive());
    let svg = concat!(
        r#"<svg xmlns="http://www.w3.org/2000/svg"><text>Outside</text>"#,
        r#"<switch><foreignObject data-merman-math-native="unavailable"><path/></foreignObject>"#,
        r#"<text>Formula branch</text></switch>"#,
        r#"<switch><foreignObject><div xmlns="http://www.w3.org/1999/xhtml">Area: "#,
        r#"<span data-merman-math-native="unavailable"><svg><path/></svg></span>"#,
        r#"</div></foreignObject><text>Duplicate formula branch</text></switch>"#,
        r#"</svg>"#,
    );
    let (output, count) = fallback_unavailable_math(
        Cow::Borrowed(svg),
        None,
        &work,
        NativeMathFallbackPolicy::Drop,
    )
    .unwrap();
    assert_eq!(count, 2);
    assert!(
        output.contains("Outside") && output.contains("Area: "),
        "{output}"
    );
    assert!(
        !output.contains("Formula branch") && !output.contains("formula branch"),
        "{output}"
    );
    assert!(
        !output.contains(LEGACY_NATIVE_ATTRIBUTE) && !output.contains("<path"),
        "{output}"
    );

    for malformed in [
        r#"<svg><g data-merman-math-native="unavailable"/></svg><svg/>"#,
        r#"<svg><g id="math"/><g xml:id="math" data-merman-math-native="unavailable"/></svg>"#,
        r#"<svg data-merman-math-native="unavailable"/>"#,
    ] {
        assert!(
            fallback_unavailable_math(
                Cow::Borrowed(malformed),
                None,
                &work,
                NativeMathFallbackPolicy::Drop,
            )
            .is_err(),
            "{malformed}"
        );
    }
}

/// Controls how native SVG output handles math without a renderer-owned native projection.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum NativeMathFallbackPolicy {
    /// Reject math that cannot be projected natively.
    #[default]
    Strict,
    /// Render the original label text when native math is unavailable.
    FallbackToSourceText,
    /// Remove unavailable formulas while retaining surrounding prose.
    Drop,
}

impl NativeMathFallbackPolicy {
    /// Stable option spelling used by CLI and language bindings.
    pub const fn id(self) -> &'static str {
        match self {
            Self::Strict => "strict",
            Self::FallbackToSourceText => "source-text",
            Self::Drop => "drop",
        }
    }
}

#[cfg(feature = "math")]
use crate::resources::{RenderResourcePolicy, ResourceLimitId};
#[cfg(feature = "math")]
use crate::text::split_mermaid_common_br_lines;
use crate::text::{TextMetrics, TextStyle, WrapMode};
use merman_model::presentation::PresentationConfig;
#[cfg(all(test, feature = "math-labels"))]
use serde::{Deserialize, Serialize};
#[cfg(any(
    feature = "math",
    all(test, any(feature = "math-labels", feature = "svg-validation"))
))]
use std::borrow::Cow;
#[cfg(all(test, feature = "math-labels"))]
use std::collections::HashMap;
#[cfg(all(test, feature = "math-labels"))]
use std::fmt::Write as _;
#[cfg(all(test, feature = "math-labels"))]
use std::io::Write as _;
#[cfg(all(test, feature = "math-labels"))]
use std::path::{Path, PathBuf};
#[cfg(all(test, feature = "math-labels"))]
use std::process::{Command, Stdio};
#[cfg(all(test, feature = "math-labels"))]
use std::sync::Mutex;

/// Optional math renderer used to transform label HTML and (optionally) provide measurements.
///
/// Implementations should be:
/// - deterministic (stable output across runs),
/// - side-effect free (no global mutations),
/// - non-panicking (return `None` to decline handling).
pub trait MathRenderer: std::fmt::Debug {
    #[doc(hidden)]
    fn prepare_renderer_owned_label(
        &self,
        _request: PrepareMathLabelRequest<'_>,
        _work: &std::sync::Arc<crate::resources::OperationWorkMeter>,
    ) -> Result<Option<std::sync::Arc<PreparedMathLabel>>, crate::resources::OperationWorkError>
    {
        Ok(None)
    }

    /// Attempts to render math fragments within an HTML label string.
    ///
    /// If the renderer declines to handle the input, it should return `None`.
    ///
    /// The returned string is treated as raw HTML and will still be sanitized by merman before
    /// emitting into an SVG `<foreignObject>`.
    fn render_html_label(&self, text: &str, config: &PresentationConfig) -> Option<String>;

    /// Attempts to render a Sequence `drawKatex(...)` label.
    ///
    /// Sequence uses a bare `foreignObject` with `width: fit-content` rather than Flowchart's
    /// HTML-label shell, so math backends may support a slightly different surface here.
    #[cfg(any(test, feature = "test-support"))]
    fn render_sequence_html_label(
        &self,
        text: &str,
        config: &PresentationConfig,
    ) -> Option<String> {
        self.render_html_label(text, config)
    }

    /// Optionally measures the rendered HTML label in pixels.
    ///
    /// This is intended to mirror upstream Mermaid's DOM measurement behavior for math labels.
    /// The default implementation returns `None`.
    fn measure_html_label(
        &self,
        _text: &str,
        _config: &PresentationConfig,
        _style: &TextStyle,
        _max_width_px: Option<f64>,
        _wrap_mode: WrapMode,
    ) -> Option<TextMetrics> {
        None
    }

    /// Optionally measures a Sequence `drawKatex(...)` label in pixels.
    ///
    /// Mermaid Sequence does not wrap KaTeX labels in the flowchart HTML-label shell; it appends
    /// a bare `<foreignObject><div style="width: fit-content;">...</div></foreignObject>`.
    /// This hook lets Sequence callers avoid inheriting flowchart-specific table-cell metrics.
    fn measure_sequence_html_label(
        &self,
        _text: &str,
        _config: &PresentationConfig,
    ) -> Option<TextMetrics> {
        None
    }

    /// Optionally measures a Sequence math label under its resolved terminal text style.
    ///
    /// This default preserves source compatibility for existing host backends. Implementations
    /// that can honor the resolved role font size may override it; older implementations retain
    /// their existing Sequence-specific measurement behavior.
    fn measure_sequence_html_label_with_style(
        &self,
        text: &str,
        config: &PresentationConfig,
        _style: &TextStyle,
    ) -> Option<TextMetrics> {
        self.measure_sequence_html_label(text, config)
    }
}

/// Explicit no-op math renderer for hosts that want a backend which declines every label.
#[cfg(any(test, feature = "test-support"))]
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopMathRenderer;

#[cfg(any(test, feature = "test-support"))]
impl MathRenderer for NoopMathRenderer {
    fn render_html_label(&self, _text: &str, _config: &PresentationConfig) -> Option<String> {
        None
    }
}

#[derive(Debug, Clone, Copy)]
pub struct DelimitedMathFragment<'a> {
    pub leading_text: &'a str,
    #[cfg(feature = "math")]
    pub(crate) formula: &'a str,
    pub delimited: &'a str,
}

#[derive(Debug)]
pub struct DelimitedMathLine<'a> {
    pub fragments: Vec<DelimitedMathFragment<'a>>,
    pub trailing_text: &'a str,
}

fn take_delimited_math_fragment<'a>(remaining: &mut &'a str) -> Option<DelimitedMathFragment<'a>> {
    let text = *remaining;
    let start = text.find("$$")?;
    let content_start = start + 2;
    let end_start = content_start + text[content_start..].find("$$")?;
    let end = end_start + 2;
    *remaining = &text[end..];
    Some(DelimitedMathFragment {
        leading_text: &text[..start],
        #[cfg(feature = "math")]
        formula: &text[content_start..end_start],
        delimited: &text[start..end],
    })
}

pub fn parse_delimited_math_line(mut text: &str) -> Option<DelimitedMathLine<'_>> {
    let fragments: Vec<_> =
        std::iter::from_fn(|| take_delimited_math_fragment(&mut text)).collect();
    (!fragments.is_empty()).then_some(DelimitedMathLine {
        fragments,
        trailing_text: text,
    })
}

pub fn contains_delimited_math(text: &str) -> bool {
    let mut delimiters = text.match_indices("$$");
    let Some((first, _)) = delimiters.next() else {
        return false;
    };
    let mut gap_start = first + 2;
    delimiters.any(|(next, _)| {
        let gap = &text[gap_start..next];
        gap_start = next + 2;
        // A break cannot contain a delimiter. Only the last '<' before each '>' can
        // start a valid break, so the shared splitter sees at most one break at a time.
        gap.split_inclusive('>').all(|piece| {
            piece.rfind('<').is_none_or(|start| {
                crate::text::split_mermaid_common_br_lines(&piece[start..]).len() == 1
            })
        })
    })
}

#[cfg(any(feature = "math", all(test, feature = "math-labels")))]
fn normalized_math_text(text: &str) -> Cow<'_, str> {
    if text.contains("\\\\") {
        Cow::Owned(text.replace("\\\\", "\\"))
    } else {
        Cow::Borrowed(text)
    }
}

#[cfg(feature = "math")]
fn ratex_formula_row_has_only_formulas<'a>(
    mut fragments: impl Iterator<Item = DelimitedMathFragment<'a>>,
) -> bool {
    // The browser flex row collapses ASCII spaces while preserving Unicode separators as prose.
    fragments.all(|fragment| {
        crate::text::trim_html_collapsible_ascii_whitespace(fragment.leading_text).is_empty()
    })
}

pub struct MathLabelMetricsRequest<'a> {
    pub measurer: &'a dyn crate::text::TextMeasurer,
    pub raw_label: &'a str,
    pub style: &'a TextStyle,
    pub max_width_px: Option<f64>,
    pub wrap_mode: WrapMode,
    pub config: &'a PresentationConfig,
    pub math_renderer: Option<&'a (dyn MathRenderer + Send + Sync)>,
}

fn measure_text_fragment(
    measurer: &dyn crate::text::TextMeasurer,
    text: &str,
    style: &TextStyle,
    max_width_px: Option<f64>,
    _config: &PresentationConfig,
) -> TextMetrics {
    #[cfg(feature = "math")]
    if contains_html_prose(text) {
        let xhtml = merman_markup::sanitize::sanitize_xhtml(text, _config.as_config());
        return measure_sanitized_math_prose(
            measurer,
            &xhtml,
            style,
            max_width_px,
            WrapMode::HtmlLike,
        );
    }
    measurer.measure_wrapped(text, style, max_width_px, WrapMode::HtmlLike)
}

#[cfg(feature = "math")]
fn contains_html_prose(text: &str) -> bool {
    text.contains(['<', '&'])
}

#[cfg(feature = "math")]
fn measure_sanitized_math_prose(
    measurer: &dyn crate::text::TextMeasurer,
    xhtml: &str,
    style: &TextStyle,
    max_width_px: Option<f64>,
    wrap_mode: WrapMode,
) -> TextMetrics {
    let xhtml = crate::text::trim_html_collapsible_ascii_whitespace(xhtml);
    if xhtml.is_empty() {
        return TextMetrics {
            width: 0.0,
            height: 0.0,
            line_count: 1,
        };
    }
    #[cfg(feature = "svg-parse")]
    if wrap_mode == WrapMode::HtmlLike {
        return crate::text::inline_html::measure_html_with_document_root(
            measurer,
            xhtml,
            style,
            max_width_px,
            16.0,
        );
    }
    let document = format!("<div>{xhtml}</div>");
    let visible = roxmltree::Document::parse(&document).map_or_else(
        |_| String::new(),
        |document| {
            document
                .descendants()
                .filter(roxmltree::Node::is_text)
                .filter_map(|node| node.text())
                .collect::<String>()
        },
    );
    measurer.measure_wrapped(&visible, style, max_width_px, wrap_mode)
}

fn measure_mixed_math_line(
    request: &MathLabelMetricsRequest<'_>,
    line: DelimitedMathLine<'_>,
    math_renderer: &(dyn MathRenderer + Send + Sync),
) -> Option<(f64, f64)> {
    let mut width = 0.0_f64;
    let mut height = 0.0_f64;
    for text in line
        .fragments
        .iter()
        .map(|fragment| fragment.leading_text)
        .chain(std::iter::once(line.trailing_text))
        .filter(|text| !text.is_empty())
    {
        let metrics =
            measure_text_fragment(request.measurer, text, request.style, None, request.config);
        width += metrics.width.max(0.0);
        height = height.max(metrics.height.max(0.0));
    }

    for fragment in line.fragments {
        let metrics = math_renderer.measure_html_label(
            fragment.delimited,
            request.config,
            request.style,
            Some(10_000.0),
            WrapMode::HtmlLike,
        )?;
        width += metrics.width.max(0.0);
        height = height.max(metrics.height.max(0.0));
    }

    Some((width, height.max(1.0)))
}

fn measure_mixed_math_label(
    request: &MathLabelMetricsRequest<'_>,
    math_renderer: &(dyn MathRenderer + Send + Sync),
) -> Option<TextMetrics> {
    if !request.raw_label.contains("$$") {
        return None;
    }
    math_renderer.render_html_label(request.raw_label, request.config)?;

    let mut saw_math = false;
    let mut width = 0.0_f64;
    let mut height = 0.0_f64;
    let mut line_count = 0usize;
    for line in crate::text::split_mermaid_common_br_lines(request.raw_label) {
        let (line_width, line_height) = if let Some(parsed) = parse_delimited_math_line(line) {
            saw_math = true;
            line_count += 1;
            measure_mixed_math_line(request, parsed, math_renderer)?
        } else {
            let metrics = measure_text_fragment(
                request.measurer,
                line,
                request.style,
                request.max_width_px,
                request.config,
            );
            line_count += metrics.line_count.max(1);
            (metrics.width.max(0.0), metrics.height.max(0.0))
        };
        width = width.max(line_width);
        height += line_height;
    }

    saw_math.then_some(TextMetrics {
        width,
        height: height.max(1.0),
        line_count: line_count.max(1),
    })
}

/// Measures a Mermaid HTML label after delegating its math fragments to the active backend.
pub fn math_label_metrics_for_layout(request: MathLabelMetricsRequest<'_>) -> Option<TextMetrics> {
    if request.wrap_mode != WrapMode::HtmlLike || !request.raw_label.contains("$$") {
        return None;
    }
    let math_renderer = request.math_renderer?;
    math_renderer
        .measure_html_label(
            request.raw_label,
            request.config,
            request.style,
            request.max_width_px,
            request.wrap_mode,
        )
        .or_else(|| measure_mixed_math_label(&request, math_renderer))
}

/// Renders, sanitizes, and XML-normalizes a shared Mermaid math label fragment.
#[cfg(feature = "math-labels")]
pub fn render_math_html_label(
    text: &str,
    config: &PresentationConfig,
    math_renderer: Option<&(dyn MathRenderer + Send + Sync)>,
) -> Option<String> {
    if !text.contains("$$") {
        return None;
    }
    let rendered = math_renderer?.render_html_label(text, config)?;
    Some(merman_markup::sanitize::sanitize_xhtml(
        &rendered,
        config.as_config(),
    ))
}

pub fn mark_math_html_native_unavailable(mut html: String) -> String {
    let prefix = format!("<span {BROWSER_ONLY_MATH_NATIVE_UNAVAILABLE_ATTRIBUTE}>");
    const SUFFIX: &str = "</span>";
    html.reserve(prefix.len().saturating_add(SUFFIX.len()));
    html.insert_str(0, &prefix);
    html.push_str(SUFFIX);
    html
}

/// Pure-Rust math renderer backed by RaTeX.
///
/// Formula-only rows combine intrinsic SVG metrics here. Labels with prose use the shared
/// mixed-label measurement path.
#[cfg(feature = "math")]
#[derive(Debug, Default, Clone, Copy)]
pub struct RatexMathRenderer;

#[cfg(feature = "math")]
#[derive(Debug, Clone)]
struct RatexMathMetrics {
    width_em: f64,
    height_em: f64,
    line_count: usize,
}

#[cfg(feature = "math")]
#[derive(Default)]
struct RatexMathLineMetrics {
    width: f64,
    height: f64,
}

#[cfg(feature = "math")]
impl RatexMathLineMetrics {
    /// Adds a formula's extent and returns its starting offset in the row.
    fn append(&mut self, width: f64, height: f64) -> f64 {
        let x = self.width;
        self.width += width;
        self.height = self.height.max(height);
        x
    }
}

#[cfg(feature = "math")]
const MAX_RATEX_LABEL_BYTES: usize = RenderResourcePolicy::interactive()
    .value(ResourceLimitId::MaxModelTextBytes)
    .expect("interactive model text ceiling");

#[cfg(feature = "math")]
fn ratex_label_source_fits(bytes: usize) -> bool {
    bytes <= MAX_RATEX_LABEL_BYTES
}

#[cfg(feature = "math")]
fn ratex_source_work(text: &str) -> usize {
    1 + text.len() / 64
}

#[cfg(feature = "math")]
struct LegacyRatexBudget {
    remaining_output_bytes: usize,
    remaining_work: usize,
}

#[cfg(feature = "math")]
impl Default for LegacyRatexBudget {
    fn default() -> Self {
        let policy = RenderResourcePolicy::interactive();
        Self {
            remaining_output_bytes: policy
                .value(ResourceLimitId::MaxSvgBytes)
                .expect("interactive SVG ceiling"),
            // Give one legacy label at most one upstream display-work allowance.
            remaining_work: ratex_layout::MAX_LAYOUT_OUTPUT_ITEMS.min(
                policy
                    .value(ResourceLimitId::MaxLayoutWorkUnits)
                    .expect("interactive layout ceiling"),
            ),
        }
    }
}

#[cfg(feature = "math")]
impl LegacyRatexBudget {
    fn charge_work(&mut self, units: usize) -> Option<()> {
        self.remaining_work = self.remaining_work.checked_sub(units)?;
        Some(())
    }

    fn charge_output(&mut self, bytes: usize) -> Option<()> {
        self.remaining_output_bytes = self.remaining_output_bytes.checked_sub(bytes)?;
        Some(())
    }

    fn append(&mut self, output: &mut String, markup: &str) -> Option<()> {
        self.charge_output(markup.len())?;
        output.try_reserve(markup.len()).ok()?;
        output.push_str(markup);
        Some(())
    }
}

#[cfg(feature = "math")]
fn ratex_math_only_lines(text: &str) -> Option<Vec<&str>> {
    let lines = split_mermaid_common_br_lines(text);
    let mut saw_math = false;
    for mut line in lines.iter().copied() {
        let first = take_delimited_math_fragment(&mut line);
        saw_math |= first.is_some();
        let fragments = first.into_iter().chain(std::iter::from_fn(|| {
            take_delimited_math_fragment(&mut line)
        }));
        if !ratex_formula_row_has_only_formulas(fragments)
            || !crate::text::trim_html_collapsible_ascii_whitespace(line).is_empty()
        {
            return None;
        }
    }
    saw_math.then_some(lines)
}

#[cfg(feature = "math")]
impl RatexMathRenderer {
    fn measure_math_only_label(
        text: &str,
        empty_line_height_em: f64,
        mut budget: LegacyRatexBudget,
    ) -> Option<RatexMathMetrics> {
        if !ratex_label_source_fits(text.len()) || !text.contains("$$") {
            return None;
        }
        let normalized = normalized_math_text(text);
        let lines = ratex_math_only_lines(&normalized)?;
        let mut width_em: f64 = 0.0;
        let mut height_em: f64 = 0.0;
        let line_count = lines.len();
        for mut line in lines {
            budget.charge_work(ratex_source_work(line))?;
            let Some(first) = take_delimited_math_fragment(&mut line) else {
                height_em += empty_line_height_em.max(1.0);
                continue;
            };
            let mut row = RatexMathLineMetrics::default();
            let fragments = std::iter::once(first).chain(std::iter::from_fn(|| {
                take_delimited_math_fragment(&mut line)
            }));
            for fragment in fragments {
                // Glyph SVG supplies the same fitted viewport used by the browser projection.
                let formula = prepared::render_compiled_ratex_formula(
                    fragment.formula,
                    Some(ratex_types::Color::BLACK),
                    Some(&mut budget),
                )?;
                budget.charge_output(formula.svg.len())?;
                row.append(formula.width_em, formula.height_em);
            }
            width_em = width_em.max(row.width);
            height_em += row.height;
        }
        Some(RatexMathMetrics {
            width_em,
            height_em,
            line_count: line_count.max(1),
        })
    }

    fn render_katex_like_label(text: &str, mut budget: LegacyRatexBudget) -> Option<String> {
        if !ratex_label_source_fits(text.len()) || !text.contains("$$") {
            return None;
        }
        let normalized = normalized_math_text(text);
        let mut html = String::new();
        let mut saw_math = false;
        for mut line in split_mermaid_common_br_lines(&normalized) {
            budget.charge_work(ratex_source_work(line))?;
            if let Some(first) = take_delimited_math_fragment(&mut line) {
                saw_math = true;
                budget.append(&mut html, r#"<div style="display: flex; align-items: center; justify-content: center; white-space: nowrap;">"#)?;
                let fragments = std::iter::once(first).chain(std::iter::from_fn(|| {
                    take_delimited_math_fragment(&mut line)
                }));
                for fragment in fragments {
                    budget.append(&mut html, fragment.leading_text)?;
                    let rendered = prepared::render_compiled_ratex_formula(
                        fragment.formula,
                        None,
                        Some(&mut budget),
                    )?;
                    budget.append(&mut html, &rendered.svg)?;
                }
            } else {
                budget.append(&mut html, "<div>")?;
            }
            budget.append(&mut html, line)?;
            budget.append(&mut html, "</div>")?;
        }
        saw_math.then_some(html)
    }

    fn metrics_from_em(measured: &RatexMathMetrics, font_size: f64) -> Option<TextMetrics> {
        let font_size = font_size.max(1.0);
        let width = measured.width_em * font_size;
        let height = measured.height_em * font_size;
        (width.is_finite() && height.is_finite()).then_some(TextMetrics {
            width,
            height,
            line_count: measured.line_count,
        })
    }
}

#[cfg(feature = "math")]
impl MathRenderer for RatexMathRenderer {
    fn prepare_renderer_owned_label(
        &self,
        request: PrepareMathLabelRequest<'_>,
        work: &std::sync::Arc<crate::resources::OperationWorkMeter>,
    ) -> Result<Option<std::sync::Arc<PreparedMathLabel>>, crate::resources::OperationWorkError>
    {
        Ok(
            match ConfiguredMathBackend::CompiledRatex.prepare(request, work)? {
                MathPreparationOutcome::Prepared(label) => Some(label),
                MathPreparationOutcome::Unavailable(_) => None,
            },
        )
    }

    fn render_html_label(&self, text: &str, _config: &PresentationConfig) -> Option<String> {
        Self::render_katex_like_label(text, LegacyRatexBudget::default())
    }

    #[cfg(any(test, feature = "test-support"))]
    fn render_sequence_html_label(
        &self,
        text: &str,
        _config: &PresentationConfig,
    ) -> Option<String> {
        Self::render_katex_like_label(text, LegacyRatexBudget::default())
    }

    fn measure_html_label(
        &self,
        text: &str,
        _config: &PresentationConfig,
        style: &TextStyle,
        _max_width_px: Option<f64>,
        wrap_mode: WrapMode,
    ) -> Option<TextMetrics> {
        if wrap_mode != WrapMode::HtmlLike {
            return None;
        }
        let measured = Self::measure_math_only_label(
            text,
            crate::text::flowchart_html_line_height_px(1.0),
            LegacyRatexBudget::default(),
        )?;
        Self::metrics_from_em(&measured, style.font_size)
    }

    fn measure_sequence_html_label(
        &self,
        text: &str,
        config: &PresentationConfig,
    ) -> Option<TextMetrics> {
        self.measure_sequence_html_label_with_style(text, config, &TextStyle::default())
    }

    fn measure_sequence_html_label_with_style(
        &self,
        text: &str,
        _config: &PresentationConfig,
        style: &TextStyle,
    ) -> Option<TextMetrics> {
        let measured = Self::measure_math_only_label(
            text,
            crate::text::sequence_text_line_step_px(1.0),
            LegacyRatexBudget::default(),
        )?;
        Self::metrics_from_em(&measured, style.font_size)
    }
}

#[cfg(all(test, feature = "math-labels"))]
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct RenderCacheKey {
    text: String,
    legacy_mathml: bool,
    force_legacy_mathml: bool,
}

#[cfg(all(test, feature = "math-labels"))]
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ProbeCacheKey {
    render: RenderCacheKey,
    font_family: Option<String>,
    font_size_bits: u64,
    font_weight: Option<String>,
    font_style: Option<String>,
    max_width_bits: u64,
}

#[cfg(all(test, feature = "math-labels"))]
#[derive(Debug, Clone)]
struct ProbeCacheValue {
    html: String,
    width: f64,
    height: f64,
    line_count: usize,
}

#[cfg(all(test, feature = "math-labels"))]
impl ProbeCacheValue {
    fn from_response(value: NodeProbeResponse) -> Option<Self> {
        if !value.width.is_finite() || !value.height.is_finite() {
            return None;
        }
        let height = value.height.max(0.0);
        if value.max_line_height_px.is_some_and(|line_height| {
            !line_height.is_finite() || line_height < 0.0 || (height > 0.0 && line_height == 0.0)
        }) {
            return None;
        }
        let line_count = value.html.match_indices("<div").count().max(1);
        Some(Self {
            html: value.html,
            width: value.width.max(0.0),
            height,
            line_count,
        })
    }
}

#[cfg(all(test, feature = "math-labels"))]
#[derive(Debug, Serialize)]
struct NodeRenderRequest {
    text: String,
    config: NodeMathConfig,
}

#[cfg(all(test, feature = "math-labels"))]
#[derive(Debug, Serialize)]
struct NodeProbeRequest {
    text: String,
    config: NodeMathConfig,
    #[serde(rename = "styleCss")]
    style_css: String,
    #[serde(rename = "maxWidthPx")]
    max_width_px: f64,
}

#[cfg(all(test, feature = "math-labels"))]
#[derive(Debug, Serialize)]
struct NodeMathConfig {
    #[serde(rename = "legacyMathML")]
    legacy_mathml: bool,
    #[serde(rename = "forceLegacyMathML")]
    force_legacy_mathml: bool,
}

#[cfg(all(test, feature = "math-labels"))]
#[derive(Debug, Deserialize)]
struct NodeRenderResponse {
    html: String,
}

#[cfg(all(test, feature = "math-labels"))]
#[derive(Debug, Deserialize)]
struct NodeProbeResponse {
    html: String,
    width: f64,
    height: f64,
    #[serde(rename = "maxLineHeightPx")]
    max_line_height_px: Option<f64>,
}

/// Optional KaTeX backend that shells out to a local Node.js toolchain.
///
/// This backend is intended for parity work where a real browser DOM is available. It mirrors
/// Mermaid's flowchart HTML-label KaTeX path closely by:
/// - rendering through Mermaid's resolved `katex` dependency when installed, or the host's
///   local `katex` package otherwise, and
/// - measuring the wrapped `<foreignObject>` HTML through local `puppeteer`.
///
/// The backend is completely opt-in; if the configured Node.js environment is unavailable or the
/// probe fails, it simply returns `None` and lets callers fall back to the default text path.
#[cfg(all(test, feature = "math-labels"))]
#[derive(Debug)]
pub(crate) struct NodeKatexMathRenderer {
    node_cwd: PathBuf,
    render_cache: Mutex<HashMap<RenderCacheKey, Option<String>>>,
    probe_cache: Mutex<HashMap<ProbeCacheKey, Option<ProbeCacheValue>>>,
    sequence_probe_cache: Mutex<HashMap<ProbeCacheKey, Option<ProbeCacheValue>>>,
}

#[cfg(all(test, feature = "math-labels"))]
impl NodeKatexMathRenderer {
    pub(crate) fn new(node_cwd: impl Into<PathBuf>) -> Self {
        Self {
            node_cwd: node_cwd.into(),
            render_cache: Mutex::new(HashMap::new()),
            probe_cache: Mutex::new(HashMap::new()),
            sequence_probe_cache: Mutex::new(HashMap::new()),
        }
    }

    fn script_path() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("assets")
            .join("katex_flowchart_probe.cjs")
    }

    fn math_config(config: &PresentationConfig) -> NodeMathConfig {
        let config_value = config.as_value();
        let legacy_mathml = config_value
            .get("legacyMathML")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        let force_legacy_mathml = config_value
            .get("forceLegacyMathML")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        NodeMathConfig {
            legacy_mathml,
            force_legacy_mathml,
        }
    }

    fn render_key(text: &str, config: &PresentationConfig) -> RenderCacheKey {
        let config = Self::math_config(config);
        RenderCacheKey {
            text: normalized_math_text(text).into_owned(),
            legacy_mathml: config.legacy_mathml,
            force_legacy_mathml: config.force_legacy_mathml,
        }
    }

    fn style_css(style: &TextStyle) -> String {
        let mut out = String::new();
        let font_family = style
            .font_family
            .as_deref()
            .unwrap_or("\"trebuchet ms\",verdana,arial,sans-serif");
        let _ = write!(&mut out, "font-size: {}px;", style.font_size);
        let _ = write!(&mut out, "font-family: {};", font_family);
        if let Some(font_weight) = style.font_weight.as_deref()
            && !font_weight.trim().is_empty()
        {
            let _ = write!(&mut out, "font-weight: {};", font_weight.trim());
        }
        if let Some(font_style) = style.font_style.as_deref()
            && !font_style.trim().is_empty()
        {
            let _ = write!(&mut out, "font-style: {};", font_style.trim());
        }
        out
    }

    fn run_node_request<T, R>(&self, mode: &str, payload: &T) -> Option<R>
    where
        T: Serialize,
        R: for<'de> Deserialize<'de>,
    {
        if !self.node_cwd.join("package.json").is_file() {
            return None;
        }

        let mut child = Command::new("node")
            .arg(Self::script_path())
            .arg(mode)
            .current_dir(&self.node_cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .ok()?;

        if let Some(mut stdin) = child.stdin.take() {
            if serde_json::to_writer(&mut stdin, payload).is_err() {
                return None;
            }
            let _ = stdin.flush();
        }

        let output = child.wait_with_output().ok()?;
        if !output.status.success() {
            return None;
        }

        serde_json::from_slice(&output.stdout).ok()
    }

    fn render_cached(&self, text: &str, config: &PresentationConfig) -> Option<String> {
        let key = Self::render_key(text, config);
        if let Some(cached) = self
            .render_cache
            .lock()
            .ok()
            .and_then(|cache| cache.get(&key).cloned())
        {
            return cached;
        }

        let response: Option<NodeRenderResponse> = self.run_node_request(
            "render",
            &NodeRenderRequest {
                text: key.text.clone(),
                config: NodeMathConfig {
                    legacy_mathml: key.legacy_mathml,
                    force_legacy_mathml: key.force_legacy_mathml,
                },
            },
        );
        let html = response.map(|value| value.html);

        if let Ok(mut cache) = self.render_cache.lock() {
            cache.insert(key, html.clone());
        }

        html
    }

    fn probe_cached(
        &self,
        text: &str,
        config: &PresentationConfig,
        style: &TextStyle,
        max_width_px: Option<f64>,
        _wrap_mode: WrapMode,
    ) -> Option<ProbeCacheValue> {
        let render = Self::render_key(text, config);
        let max_width = max_width_px.unwrap_or(200.0).max(1.0);
        let key = ProbeCacheKey {
            render: render.clone(),
            font_family: style.font_family.clone(),
            font_size_bits: style.font_size.to_bits(),
            font_weight: style.font_weight.clone(),
            font_style: style.font_style.clone(),
            max_width_bits: max_width.to_bits(),
        };
        if let Some(cached) = self
            .probe_cache
            .lock()
            .ok()
            .and_then(|cache| cache.get(&key).cloned())
        {
            return cached;
        }

        let style_css = Self::style_css(style);
        let response: Option<NodeProbeResponse> = self.run_node_request(
            "probe",
            &NodeProbeRequest {
                text: render.text.clone(),
                config: NodeMathConfig {
                    legacy_mathml: render.legacy_mathml,
                    force_legacy_mathml: render.force_legacy_mathml,
                },
                style_css,
                max_width_px: max_width,
            },
        );
        let probed = response.and_then(ProbeCacheValue::from_response);

        if let Some(probed_value) = probed.clone()
            && let Ok(mut render_cache) = self.render_cache.lock()
        {
            render_cache
                .entry(render)
                .or_insert_with(|| Some(probed_value.html.clone()));
        }
        if let Ok(mut cache) = self.probe_cache.lock() {
            cache.insert(key, probed.clone());
        }

        probed
    }

    fn sequence_probe_cached(
        &self,
        text: &str,
        config: &PresentationConfig,
        style: &TextStyle,
    ) -> Option<ProbeCacheValue> {
        let render = Self::render_key(text, config);
        let key = ProbeCacheKey {
            render: render.clone(),
            font_family: style.font_family.clone(),
            font_size_bits: style.font_size.to_bits(),
            font_weight: style.font_weight.clone(),
            font_style: style.font_style.clone(),
            max_width_bits: 0,
        };
        if let Some(cached) = self
            .sequence_probe_cache
            .lock()
            .ok()
            .and_then(|cache| cache.get(&key).cloned())
        {
            return cached;
        }

        let response: Option<NodeProbeResponse> = self.run_node_request(
            "probe-sequence",
            &NodeProbeRequest {
                text: render.text.clone(),
                config: NodeMathConfig {
                    legacy_mathml: render.legacy_mathml,
                    force_legacy_mathml: render.force_legacy_mathml,
                },
                style_css: Self::style_css(style),
                max_width_px: 0.0,
            },
        );
        let probed = response.and_then(ProbeCacheValue::from_response);

        if let Some(probed_value) = probed.clone()
            && let Ok(mut render_cache) = self.render_cache.lock()
        {
            render_cache
                .entry(render)
                .or_insert_with(|| Some(probed_value.html.clone()));
        }
        if let Ok(mut cache) = self.sequence_probe_cache.lock() {
            cache.insert(key, probed.clone());
        }

        probed
    }
}

#[cfg(all(test, feature = "math-labels"))]
impl MathRenderer for NodeKatexMathRenderer {
    fn render_html_label(&self, text: &str, config: &PresentationConfig) -> Option<String> {
        if !text.contains("$$") {
            return None;
        }
        self.render_cached(text, config)
    }

    fn measure_html_label(
        &self,
        text: &str,
        config: &PresentationConfig,
        style: &TextStyle,
        max_width_px: Option<f64>,
        wrap_mode: WrapMode,
    ) -> Option<TextMetrics> {
        if wrap_mode != WrapMode::HtmlLike || !text.contains("$$") {
            return None;
        }
        let probed = self.probe_cached(text, config, style, max_width_px, wrap_mode)?;
        Some(TextMetrics {
            width: probed.width,
            height: probed.height,
            line_count: probed.line_count,
        })
    }

    fn measure_sequence_html_label(
        &self,
        text: &str,
        config: &PresentationConfig,
    ) -> Option<TextMetrics> {
        if !text.contains("$$") {
            return None;
        }
        let probed = self.sequence_probe_cached(text, config, &TextStyle::default())?;
        Some(TextMetrics {
            width: probed.width,
            height: probed.height,
            line_count: probed.line_count,
        })
    }

    fn measure_sequence_html_label_with_style(
        &self,
        text: &str,
        config: &PresentationConfig,
        style: &TextStyle,
    ) -> Option<TextMetrics> {
        if !text.contains("$$") {
            return None;
        }
        let probed = self.sequence_probe_cached(text, config, style)?;
        Some(TextMetrics {
            width: probed.width,
            height: probed.height,
            line_count: probed.line_count,
        })
    }
}

#[cfg(all(test, feature = "math-labels"))]
fn test_presentation_config(value: serde_json::Value) -> PresentationConfig {
    use merman_model::resources::{InputResourcePolicy, ResourceProfile};
    use merman_model::{MermaidConfig, OperationControl};

    PresentationConfig::from_config_controlled(
        MermaidConfig::from_value(value),
        &InputResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput),
        &OperationControl::new(),
    )
    .unwrap()
    .unwrap()
}

#[cfg(all(test, feature = "math-labels"))]
mod tests {
    use super::*;

    #[test]
    fn node_probe_rejects_a_zero_line_height_for_visible_content() {
        let response = NodeProbeResponse {
            html: "<div>x</div>".to_string(),
            width: 12.0,
            height: 20.0,
            max_line_height_px: Some(0.0),
        };

        assert!(ProbeCacheValue::from_response(response).is_none());
    }

    #[test]
    fn node_probe_style_and_cache_identity_include_font_style() {
        let config = PresentationConfig::default();
        let render = NodeKatexMathRenderer::render_key("$$x$$", &config);
        let normal = TextStyle::default();
        let italic = TextStyle {
            font_style: Some("italic".to_string()),
            ..normal.clone()
        };
        let key = |style: &TextStyle| ProbeCacheKey {
            render: render.clone(),
            font_family: style.font_family.clone(),
            font_size_bits: style.font_size.to_bits(),
            font_weight: style.font_weight.clone(),
            font_style: style.font_style.clone(),
            max_width_bits: 200.0_f64.to_bits(),
        };

        assert_ne!(key(&normal), key(&italic));
        assert!(!NodeKatexMathRenderer::style_css(&normal).contains("font-style"));
        assert!(NodeKatexMathRenderer::style_css(&italic).contains("font-style: italic;"));
    }

    #[test]
    fn delimited_math_detection_requires_a_complete_pair_on_one_label_line() {
        for (label, expected) in [
            ("", false),
            ("Start", false),
            ("金额 $5<br/>退 $2", false),
            ("$<br>$", false),
            ("&#36;&#36;x&#36;&#36;", false),
            ("literal $$", false),
            ("$$$", false),
            ("$$$$", true),
            ("value: $$x^2$$", true),
            (r"\$$x$$", true),
            ("$$x$$ trailing $$", true),
            ("$$x\ny$$", true),
            ("$$<br class=x>$$", true),
            ("$$<br\u{0085}>$$", true),
            ("$$<unfinished<br>$$", false),
            ("literal $$<br>plain $$x$$", true),
            ("$$$<br>$$$", false),
        ] {
            assert_eq!(contains_delimited_math(label), expected, "{label:?}");
        }
        for br in ["<br>", "</BR >", "<br\u{feff}/>"] {
            assert!(contains_delimited_math(&format!("plain{br}value: $$x^2$$")));
            assert!(
                !contains_delimited_math(&format!("literal $${br}literal $$")),
                "delimiters across common break rows must not form a formula: {br:?}"
            );
        }
    }

    #[cfg(feature = "math")]
    #[test]
    fn ratex_math_renderer_splits_math_only_labels_with_source_br_shape() {
        assert_eq!(
            ratex_math_only_lines("$$x$$</BR > $$y$$<bR\u{feff}/>$$z$$"),
            Some(vec!["$$x$$", " $$y$$", "$$z$$"])
        );
        assert_eq!(
            ratex_math_only_lines("$$x$$<br></br>$$y$$"),
            Some(vec!["$$x$$", "", "$$y$$"])
        );
        assert!(
            ratex_math_only_lines("$$x$$<brx>$$y$$").is_none(),
            "non-source <br> lookalikes must not split a same-line multi-formula label"
        );
    }

    #[cfg(feature = "math")]
    #[test]
    fn ratex_legacy_label_ceiling_and_normalization_preserve_small_source() {
        assert!(ratex_label_source_fits(MAX_RATEX_LABEL_BYTES));
        assert!(!ratex_label_source_fits(MAX_RATEX_LABEL_BYTES + 1));
        assert!(matches!(
            normalized_math_text("$$x$$"),
            Cow::Borrowed("$$x$$")
        ));
        assert_eq!(normalized_math_text(r"$$\\sqrt{x}$$"), r"$$\sqrt{x}$$");
    }

    #[cfg(feature = "math")]
    #[test]
    fn ratex_legacy_caps_are_aggregate_across_rows() {
        let label = "$$x$$<br>$$y$$";
        let html = RatexMathRenderer::render_katex_like_label(label, LegacyRatexBudget::default())
            .expect("two ordinary formulas should render");
        let exact = || LegacyRatexBudget {
            remaining_output_bytes: html.len(),
            // Each row and formula costs one source unit and each formula paints one glyph.
            remaining_work: 6,
        };
        assert_eq!(
            RatexMathRenderer::render_katex_like_label(label, exact()).as_deref(),
            Some(html.as_str())
        );
        for budget in [
            LegacyRatexBudget {
                remaining_output_bytes: html.len() - 1,
                ..exact()
            },
            LegacyRatexBudget {
                remaining_work: 5,
                ..exact()
            },
        ] {
            assert!(RatexMathRenderer::render_katex_like_label(label, budget).is_none());
        }

        let formula_bytes = ["x", "y"]
            .into_iter()
            .map(|formula| {
                prepared::render_compiled_ratex_formula(
                    formula,
                    Some(ratex_types::Color::BLACK),
                    None,
                )
                .unwrap()
                .svg
                .len()
            })
            .sum::<usize>();
        let exact_measure = || LegacyRatexBudget {
            remaining_output_bytes: formula_bytes,
            remaining_work: 6,
        };
        assert!(RatexMathRenderer::measure_math_only_label(label, 1.0, exact_measure()).is_some());
        for budget in [
            LegacyRatexBudget {
                remaining_output_bytes: formula_bytes - 1,
                ..exact_measure()
            },
            LegacyRatexBudget {
                remaining_work: 5,
                ..exact_measure()
            },
        ] {
            assert!(RatexMathRenderer::measure_math_only_label(label, 1.0, budget).is_none());
        }
    }

    #[cfg(feature = "math")]
    #[test]
    fn ratex_math_metrics_preserve_emitted_em_precision() {
        let rendered = RatexMathMetrics {
            width_em: 0.6255,
            height_em: 1.2505,
            line_count: 1,
        };

        let metrics = RatexMathRenderer::metrics_from_em(&rendered, 16.0).unwrap();

        assert_eq!(metrics.width, rendered.width_em * 16.0);
        assert_eq!(metrics.height, rendered.height_em * 16.0);
    }

    #[cfg(feature = "math")]
    #[test]
    fn ratex_math_renderer_renders_pure_math_label_as_inline_svg() {
        let renderer = RatexMathRenderer;
        let config = test_presentation_config(serde_json::json!({ "securityLevel": "loose" }));

        let html = renderer
            .render_html_label("$$x^2$$", &config)
            .expect("ratex should render pure math labels");

        assert!(html.contains("<svg"), "expected inline SVG: {html}");
        assert!(
            html.contains("<path"),
            "expected outlined glyph paths: {html}"
        );
        assert!(
            html.contains(r#"width="0.97153em""#),
            "unexpected SVG size: {html}"
        );
        let sanitized = merman_markup::sanitize::sanitize_text(&html, config.as_config());
        assert!(
            sanitized.contains("<svg") && sanitized.contains("<path"),
            "sanitizer should preserve RaTeX inline SVG: {sanitized}"
        );
        let mixed_html = renderer
            .render_html_label("value: $$x^2$$", &config)
            .expect("RaTeX HTML rendering should support prose plus math");
        assert!(
            mixed_html.contains("value: ") && mixed_html.contains("<svg"),
            "unexpected mixed math HTML: {mixed_html}"
        );
        assert!(
            !mixed_html.contains("$$"),
            "mixed math HTML should replace source delimiters: {mixed_html}"
        );

        let mixed_sequence = renderer
            .render_sequence_html_label("value: $$x^2$$", &config)
            .expect("Sequence RaTeX labels should support prose plus math");
        assert!(
            mixed_sequence.contains("value: ") && mixed_sequence.contains("<svg"),
            "unexpected Sequence mixed math HTML: {mixed_sequence}"
        );
        assert!(
            !mixed_sequence.contains("$$"),
            "Sequence mixed math HTML should replace source delimiters: {mixed_sequence}"
        );
    }

    #[cfg(feature = "math")]
    #[test]
    fn ratex_formula_only_metrics_keep_nonbreaking_space_in_the_prose_path() {
        assert!(ratex_math_only_lines(" $$x$$\t $$y$$ ").is_some());
        for source in ["\u{a0}$$x$$", "$$x$$\u{a0}", "$$x$$\u{a0}$$y$$"] {
            assert!(ratex_math_only_lines(source).is_none(), "{source:?}");
        }
    }

    #[cfg(feature = "math")]
    #[test]
    fn ratex_math_renderer_renders_at_depth_limit_and_declines_deeper_input() {
        let renderer = RatexMathRenderer;
        let config = PresentationConfig::default();
        let nested_label =
            |depth: usize| format!("$${}x{}$$", "{".repeat(depth), "}".repeat(depth));

        let at_limit = nested_label(32);
        let html = renderer
            .render_html_label(&at_limit, &config)
            .expect("RaTeX should render input at its supported logical depth limit");
        assert!(html.contains("<svg"), "expected inline SVG: {html}");

        for depth in [33, 300] {
            let over_limit = nested_label(depth);
            assert!(
                renderer.render_html_label(&over_limit, &config).is_none(),
                "depth {depth} should be declined for plain-text fallback without panicking"
            );
        }
    }

    #[cfg(feature = "math")]
    #[test]
    fn ratex_math_renderer_renders_multiple_formulas_on_one_line_independently() {
        let renderer = RatexMathRenderer;
        let config = PresentationConfig::default();
        let label = "a $$x$$ b $$y$$ c";

        let html = renderer
            .render_html_label(label, &config)
            .expect("same-line formulas should render");
        assert_eq!(
            html.matches(r#"<svg xmlns="http://www.w3.org/2000/svg""#)
                .count(),
            2,
            "each non-greedy math fragment should render independently: {html}"
        );
        assert!(
            html.contains("a ") && html.contains(" b ") && html.contains(" c"),
            "plain text between formulas should be preserved: {html}"
        );
        assert!(
            !html.contains("$$"),
            "all complete math delimiters should be replaced: {html}"
        );

        let sequence_html = renderer
            .render_sequence_html_label(label, &config)
            .expect("Sequence should share the non-greedy delimiter policy");
        assert_eq!(
            sequence_html
                .matches(r#"<svg xmlns="http://www.w3.org/2000/svg""#)
                .count(),
            2,
            "Sequence should render both same-line formulas: {sequence_html}"
        );
    }

    #[cfg(feature = "math")]
    #[test]
    fn ratex_math_renderer_preserves_unclosed_delimiters_on_plain_lines() {
        let renderer = RatexMathRenderer;
        let config = PresentationConfig::default();

        assert!(
            renderer
                .render_sequence_html_label("literal $$", &config)
                .is_none(),
            "an unmatched delimiter alone must not enable Sequence math rendering"
        );

        let label = "valid $$x$$<br>literal $$";

        let html = renderer
            .render_sequence_html_label(label, &config)
            .expect("the complete formula should still render");

        assert_eq!(
            html.matches(r#"<svg xmlns="http://www.w3.org/2000/svg""#)
                .count(),
            1,
            "only the complete formula should render: {html}"
        );
        assert!(
            html.contains("<div>literal $$</div>"),
            "the unmatched delimiter should remain plain text: {html}"
        );
    }

    #[cfg(feature = "math")]
    #[test]
    fn ratex_math_measurements_match_emitted_svg_dimensions() {
        let renderer = RatexMathRenderer;
        let config = PresentationConfig::default();
        let style = TextStyle::default();
        let rendered =
            prepared::render_compiled_ratex_formula("x^2", Some(ratex_types::Color::BLACK), None)
                .expect("ratex should emit the formula SVG");
        let svg = rendered.svg;
        let width_em = rendered.width_em;
        let height_em = rendered.height_em;
        assert!(
            svg.contains(&format!("width=\"{}em\"", prepared::fmt_num(width_em))),
            "unexpected emitted SVG width: {svg}"
        );
        assert!(
            svg.contains(&format!("height=\"{}em\"", prepared::fmt_num(height_em))),
            "unexpected emitted SVG height: {svg}"
        );

        let flowchart = renderer
            .measure_html_label("$$x^2$$", &config, &style, Some(200.0), WrapMode::HtmlLike)
            .expect("ratex should measure pure flowchart math labels");
        assert_eq!(flowchart.width, width_em * style.font_size);
        assert_eq!(flowchart.height, height_em * style.font_size);
        assert_eq!(flowchart.line_count, 1);

        let sequence = renderer
            .measure_sequence_html_label("$$x^2$$", &config)
            .expect("ratex should measure pure sequence math labels");
        assert_eq!(sequence.width, flowchart.width);
        assert_eq!(sequence.height, flowchart.height);
        assert_eq!(sequence.line_count, 1);
    }

    #[cfg(feature = "math")]
    #[test]
    fn ratex_math_measurements_match_svg_viewports_across_formulas_and_lines() {
        let renderer = RatexMathRenderer;
        let config = PresentationConfig::default();
        for label in [
            "$$x^2$$",
            r"$$\frac{1}{\sqrt{x}}$$",
            r"$$\begin{array}{:c}x\end{array}$$",
            "$$α+β$$",
            r"$$\text{中文}$$",
            r"$$\smash{x^2}$$",
            r"$$\mathllap{x^2}$$",
            r"$$x^2$$<BR />$$\frac{1}{\sqrt{x}}$$<br>$$α+β$$",
        ] {
            let html = renderer.render_html_label(label, &config).unwrap();
            let document_source = format!("<div>{html}</div>");
            let document = roxmltree::Document::parse(&document_source).unwrap();
            let mut width_em = 0.0_f64;
            let mut height_em = 0.0_f64;
            let mut line_count = 0;
            for svg in document
                .descendants()
                .filter(|node| node.has_tag_name("svg"))
            {
                let dimension = |name| {
                    svg.attribute(name)
                        .unwrap()
                        .strip_suffix("em")
                        .unwrap()
                        .parse::<f64>()
                        .unwrap()
                };
                width_em = width_em.max(dimension("width"));
                height_em += dimension("height");
                line_count += 1;
            }
            assert!(line_count > 0, "expected formula SVGs for {label}");

            for font_size in [0.5, 16.0, 23.75] {
                let style = TextStyle {
                    font_size,
                    ..TextStyle::default()
                };
                let metrics = renderer
                    .measure_html_label(label, &config, &style, Some(1.0), WrapMode::HtmlLike)
                    .unwrap();
                assert_eq!(metrics.width, width_em * font_size.max(1.0), "{label}");
                assert_eq!(metrics.height, height_em * font_size.max(1.0), "{label}");
                assert_eq!(metrics.line_count, line_count, "{label}");
            }

            let sequence = renderer
                .measure_sequence_html_label(label, &config)
                .unwrap();
            let font_size = TextStyle::default().font_size;
            assert_eq!(sequence.width, width_em * font_size, "{label}");
            assert_eq!(sequence.height, height_em * font_size, "{label}");
            assert_eq!(sequence.line_count, line_count, "{label}");
        }
    }

    #[cfg(feature = "math")]
    #[test]
    fn ratex_math_measurement_preserves_declined_labels() {
        let renderer = RatexMathRenderer;
        let config = PresentationConfig::default();
        let style = TextStyle::default();
        for label in ["$$x", r"$$\frac{1}{$$", r"$$x$$<br>$$\frac{1}{$$"] {
            assert!(
                renderer.render_html_label(label, &config).is_none(),
                "{label}"
            );
            assert!(
                renderer
                    .measure_html_label(label, &config, &style, None, WrapMode::HtmlLike)
                    .is_none(),
                "{label}"
            );
            assert!(
                renderer
                    .measure_sequence_html_label(label, &config)
                    .is_none(),
                "{label}"
            );
        }
        for label in ["value: $$x$$", "$$x$$ &nbsp; $$y$$"] {
            assert!(
                renderer.render_html_label(label, &config).is_some(),
                "{label}"
            );
            assert!(
                renderer
                    .measure_html_label(label, &config, &style, None, WrapMode::HtmlLike)
                    .is_none(),
                "mixed labels must remain delegated to the existing fallback: {label}"
            );
            assert!(
                renderer
                    .measure_sequence_html_label(label, &config)
                    .is_none()
            );
        }
    }

    fn browser_probes_enabled() -> bool {
        std::env::var("MERMAN_RUN_BROWSER_PROBES").as_deref() == Ok("1")
    }

    const BROWSER_PROBE_REQUIRED: &str = "MERMAN_RUN_BROWSER_PROBES=1 requires a working Node/Puppeteer KaTeX probe. Check the Mermaid CLI dependencies and browser launch.";

    #[test]
    #[ignore = "opt-in browser probe; set MERMAN_RUN_BROWSER_PROBES=1 and pass --ignored"]
    fn node_katex_math_renderer_smoke() {
        if !browser_probes_enabled() {
            return;
        }
        let node_cwd = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("tools")
            .join("mermaid-cli");
        assert!(
            node_cwd.join("package.json").is_file() && node_cwd.join("node_modules").is_dir(),
            "{BROWSER_PROBE_REQUIRED}"
        );

        let renderer = NodeKatexMathRenderer::new(node_cwd);
        let config = PresentationConfig::default();
        let style = TextStyle::default();

        let html = renderer
            .render_html_label("$$x^2$$", &config)
            .expect(BROWSER_PROBE_REQUIRED);
        assert!(html.contains("katex"), "unexpected HTML: {html}");

        let metrics = renderer
            .measure_html_label("$$x^2$$", &config, &style, Some(200.0), WrapMode::HtmlLike)
            .expect(BROWSER_PROBE_REQUIRED);
        assert!(metrics.width.is_finite() && metrics.width > 0.0);
        assert!(metrics.height.is_finite() && metrics.height > 0.0);
    }

    #[test]
    fn node_katex_metrics_preserve_browser_probe_precision() {
        let renderer = NodeKatexMathRenderer::new("missing-node-environment");
        let config = PresentationConfig::default();
        let style = TextStyle::default();
        let render = NodeKatexMathRenderer::render_key("$$x$$", &config);
        let probe = ProbeCacheValue {
            html: "<div>x</div>".to_string(),
            width: 10.008,
            height: 20.008,
            line_count: 1,
        };
        let key = ProbeCacheKey {
            render: render.clone(),
            font_family: style.font_family.clone(),
            font_size_bits: style.font_size.to_bits(),
            font_weight: style.font_weight.clone(),
            font_style: style.font_style.clone(),
            max_width_bits: 200.0_f64.to_bits(),
        };
        renderer
            .probe_cache
            .lock()
            .unwrap()
            .insert(key, Some(probe.clone()));
        renderer.sequence_probe_cache.lock().unwrap().insert(
            ProbeCacheKey {
                render,
                font_family: style.font_family.clone(),
                font_size_bits: style.font_size.to_bits(),
                font_weight: style.font_weight.clone(),
                font_style: style.font_style.clone(),
                max_width_bits: 0,
            },
            Some(probe),
        );

        let flowchart = renderer
            .measure_html_label("$$x$$", &config, &style, Some(200.0), WrapMode::HtmlLike)
            .unwrap();
        let sequence = renderer
            .measure_sequence_html_label("$$x$$", &config)
            .unwrap();

        assert_eq!(flowchart.width, 10.008);
        assert_eq!(flowchart.height, 20.008);
        assert_eq!(sequence.width, 10.008);
        assert_eq!(sequence.height, 20.008);
    }

    #[test]
    #[ignore = "opt-in browser probe; set MERMAN_RUN_BROWSER_PROBES=1 and pass --ignored"]
    fn node_katex_math_renderer_measures_sanitized_flowchart_browser_shell() {
        if !browser_probes_enabled() {
            return;
        }
        let node_cwd = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("tools")
            .join("mermaid-cli");
        assert!(
            node_cwd.join("package.json").is_file() && node_cwd.join("node_modules").is_dir(),
            "{BROWSER_PROBE_REQUIRED}"
        );

        let renderer = NodeKatexMathRenderer::new(node_cwd);
        let config = PresentationConfig::default();
        let style = TextStyle::default();

        let long_integral = "$$f(\\relax{x}) = \\int_{-\\infty}^\\infty \\hat{f}(\\xi)\\,e^{2 \\pi i \\xi x}\\,d\\xi$$";
        let node_metrics = renderer
            .measure_html_label(
                long_integral,
                &config,
                &style,
                Some(200.0),
                WrapMode::HtmlLike,
            )
            .expect(BROWSER_PROBE_REQUIRED);
        assert!(
            (150.0..=260.0).contains(&node_metrics.width),
            "node width = {}",
            node_metrics.width
        );
        assert!(
            (20.0..=70.0).contains(&node_metrics.height),
            "node height = {}",
            node_metrics.height
        );

        let matrix_label =
            "$$x(t)=c_1\\begin{bmatrix}-\\cos{t}+\\sin{t}\\\\ 2\\cos{t} \\end{bmatrix}e^{2t}$$";
        let matrix_metrics = renderer
            .measure_html_label(
                matrix_label,
                &config,
                &style,
                Some(200.0),
                WrapMode::HtmlLike,
            )
            .expect(BROWSER_PROBE_REQUIRED);
        // This is a Node/KaTeX shell smoke, not a browser-font parity gate.
        assert!(
            (250.0..=290.0).contains(&matrix_metrics.width),
            "matrix width = {}",
            matrix_metrics.width
        );
        assert!(
            (20.0..=32.0).contains(&matrix_metrics.height),
            "matrix height = {}",
            matrix_metrics.height
        );

        let html = renderer
            .render_html_label(long_integral, &config)
            .expect(BROWSER_PROBE_REQUIRED);
        assert!(html.contains("<math"), "unexpected HTML: {html}");
        assert!(!html.contains("<semantics>"), "unsanitized HTML: {html}");

        let nested_delimiters = "$$\\Bigg(\\bigg(\\Big(\\big((\\frac{-b\\pm\\sqrt{b^2-4ac}}{2a})\\big)\\Big)\\bigg)\\Bigg)$$";
        let edge_metrics = renderer
            .measure_html_label(
                nested_delimiters,
                &config,
                &style,
                Some(200.0),
                WrapMode::HtmlLike,
            )
            .expect(BROWSER_PROBE_REQUIRED);
        assert!(
            (150.0..=320.0).contains(&edge_metrics.width),
            "edge width = {}",
            edge_metrics.width
        );
        assert!(
            (30.0..=100.0).contains(&edge_metrics.height),
            "edge height = {}",
            edge_metrics.height
        );
    }
}
