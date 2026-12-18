//! Terminal viewport policy and measured candidates shared with layout selection.

use crate::color::AsciiColorMode;
use crate::operation::AsciiExecution;
use crate::options::TerminalWidthProfile;
use crate::resource::AsciiResourceLimitId;
#[cfg(any(test, feature = "test-support"))]
use crate::text::display_width_with_profile;
use crate::{AsciiError, Result};
use merman_model::OperationPhase;
use unicode_segmentation::UnicodeSegmentation;

pub const ASCII_OUTPUT_SCHEMA_VERSION: u16 = 4;
const EXTENT_CHECKPOINT_INTERVAL: usize = 64;

/// 宽度超限时的输出策略。
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OverflowPolicy {
    /// 保留完整主投影，即使它超过请求宽度。
    #[default]
    Allow,
    /// 尝试完整的结构化文本投影；无法安全适配时返回错误。
    Fallback,
    /// 宽度超限立即返回独立的宽度错误。
    Error,
}

impl OverflowPolicy {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Fallback => "fallback",
            Self::Error => "error",
        }
    }
}

impl std::str::FromStr for OverflowPolicy {
    type Err = crate::options::AsciiOptionParseError;

    fn from_str(value: &str) -> std::result::Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "allow" => Ok(Self::Allow),
            "fallback" => Ok(Self::Fallback),
            "error" => Ok(Self::Error),
            _ => Err(crate::options::AsciiOptionParseError::new(
                "expected `allow`, `fallback`, or `error`",
            )),
        }
    }
}

/// `OverflowPolicy` 的 ASCII 命名别名，便于调用方表达目标边界。
pub type AsciiOverflowPolicy = OverflowPolicy;

/// Encoded representation carried by the emitted output bytes.
///
/// This is intentionally distinct from [`AsciiColorMode`]: color mode is a render request,
/// while output encoding is stable result metadata that transport consumers can inspect without
/// scanning the returned bytes.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AsciiOutputEncoding {
    Plain,
    Ansi16,
    Ansi256,
    TrueColor,
    Html,
}

impl AsciiOutputEncoding {
    #[must_use]
    pub const fn from_color_mode(color_mode: AsciiColorMode) -> Self {
        match color_mode {
            AsciiColorMode::Plain => Self::Plain,
            AsciiColorMode::Ansi16 => Self::Ansi16,
            AsciiColorMode::Ansi256 => Self::Ansi256,
            AsciiColorMode::TrueColor => Self::TrueColor,
            AsciiColorMode::Html => Self::Html,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Plain => "plain",
            Self::Ansi16 => "ansi16",
            Self::Ansi256 => "ansi256",
            Self::TrueColor => "truecolor",
            Self::Html => "html",
        }
    }
}

/// Trailing canvas-space policy. Complete semantic fallback records preserve authored whitespace.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AsciiTrimPolicy {
    #[default]
    Preserve,
    /// Removes trailing diagram padding; semantic fallback retains data spaces and reports untrimmed.
    TrimTrailingSpaces,
}

impl AsciiTrimPolicy {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Preserve => "preserve",
            Self::TrimTrailingSpaces => "trim_trailing_spaces",
        }
    }
}

/// Provider-neutral 的终端 viewport 请求策略。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AsciiViewportPolicy {
    pub max_width: Option<usize>,
    pub overflow: OverflowPolicy,
    pub trim: AsciiTrimPolicy,
}

impl AsciiViewportPolicy {
    pub const fn unrestricted() -> Self {
        Self {
            max_width: None,
            overflow: OverflowPolicy::Allow,
            trim: AsciiTrimPolicy::Preserve,
        }
    }

    pub const fn with_max_width(max_width: usize) -> Self {
        Self {
            max_width: Some(max_width),
            ..Self::unrestricted()
        }
    }

    pub const fn max_width(mut self, max_width: usize) -> Self {
        self.max_width = Some(max_width);
        self
    }

    pub const fn overflow(mut self, overflow: OverflowPolicy) -> Self {
        self.overflow = overflow;
        self
    }

    pub const fn trim(mut self, trim: AsciiTrimPolicy) -> Self {
        self.trim = trim;
        self
    }

    pub fn validate(self) -> Result<()> {
        if self.max_width == Some(0) {
            return Err(AsciiError::InvalidOption {
                field: "ascii_viewport.max_width",
                message: "must be greater than 0",
            });
        }
        Ok(())
    }
}

/// 逻辑终端 extent，宽度按 display cells、行数按逻辑文本行计算。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AsciiExtent {
    pub width: usize,
    pub height: usize,
}

impl AsciiExtent {
    pub const fn new(width: usize, height: usize) -> Self {
        Self { width, height }
    }

    pub const fn width(self) -> usize {
        self.width
    }

    pub const fn height(self) -> usize {
        self.height
    }

    #[doc(hidden)]
    #[cfg(any(test, feature = "test-support"))]
    pub fn measure(text: &str, profile: TerminalWidthProfile) -> Self {
        if text.is_empty() {
            return Self::default();
        }
        let mut extent = Self::default();
        for line in text.lines() {
            extent.width = extent.width.max(display_width_with_profile(line, profile));
            extent.height = extent.height.saturating_add(1);
        }
        extent
    }
}

#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AsciiProjection {
    Diagrammatic,
    StructuredText,
}

impl AsciiProjection {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Diagrammatic => "diagrammatic",
            Self::StructuredText => "structured_text",
        }
    }
}

/// Stable reason attached to a fallback attempt.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AsciiFallbackReason {
    PrimaryOverflow,
    RoutingSearchExhausted,
    PortCapacityExceeded,
}

impl AsciiFallbackReason {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PrimaryOverflow => "primary_overflow",
            Self::RoutingSearchExhausted => "routing_search_exhausted",
            Self::PortCapacityExceeded => "port_capacity_exceeded",
        }
    }
}

/// Metrics observed for one complete terminal candidate.
///
/// The candidate owns its text and the metrics are computed in the same pass. Report construction
/// and fallback admission consume this value instead of rescanning the emitted text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutputMetrics {
    pub extent: AsciiExtent,
    pub document_cells: usize,
    pub grapheme_bytes: usize,
    pub encoded_bytes: usize,
}

#[derive(Clone, Copy)]
pub struct FamilyContext<'a> {
    pub policies: &'a crate::options::ResolvedAsciiPolicies,
    pub source: crate::AsciiSourceContext<'a>,
    pub local_time_zone: &'a merman_model::time::LocalTimeZone,
    pub execution: AsciiExecution<'a>,
}

pub struct FallbackContext<'a> {
    pub family: FamilyContext<'a>,
    pub max_width: usize,
}

impl<'a> FamilyContext<'a> {
    /// Keep the primary measurable even when one grapheme exceeds the viewport.
    /// Only the selected fallback must wrap strictly to the requested width.
    pub fn reading_primary(
        self,
        default_width: usize,
        build: impl Fn(usize) -> Result<crate::reading::ReadingDoc<'a>>,
    ) -> Result<RenderedPrimary> {
        let resources = self.execution.new_resource_context(OperationPhase::Emit);
        let width = self.execution.max_width().unwrap_or(default_width);
        let doc = match resources.transaction_preserving_layout_work(|_| build(width)) {
            Err(AsciiError::WidthOverflow { .. }) => build(usize::MAX)?,
            result => result?,
        };
        let mut primary = RenderedPrimary::reading(doc)?;
        if self.policies.options.color_mode == AsciiColorMode::Html {
            primary.text = crate::safe_text::encode_safe_html_document(&primary.text, &resources)?;
        }
        Ok(primary)
    }

    pub fn reading(self, max_width: usize) -> Result<crate::reading::ReadingDoc<'a>> {
        let resources = self
            .execution
            .new_resource_context(OperationPhase::Semantic);
        crate::reading::ReadingDoc::new(&self.policies.options, max_width, &resources)
    }
}

impl<'a> FallbackContext<'a> {
    pub fn reading(&self) -> Result<crate::reading::ReadingDoc<'a>> {
        self.family.reading(self.max_width)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct RenderedPrimary {
    pub text: String,
    pub facts: PrimaryOutputFacts,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrimaryDocument {
    /// The renderer has admitted its document through the shared ledger.
    Admitted,
    /// A complete reading document preserves authored whitespace and commits on selection.
    Deferred,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PrimaryOutputFacts {
    pub projection: AsciiProjection,
    pub document: PrimaryDocument,
}

impl RenderedPrimary {
    pub fn reading(doc: crate::reading::ReadingDoc<'_>) -> Result<Self> {
        Ok(Self::deferred(
            doc.finish()?,
            AsciiProjection::StructuredText,
        ))
    }

    pub fn diagrammatic(text: String) -> Self {
        Self::new(text, AsciiProjection::Diagrammatic)
    }

    pub fn structured(text: String) -> Self {
        Self::new(text, AsciiProjection::StructuredText)
    }
    pub fn new(text: String, projection: AsciiProjection) -> Self {
        Self {
            text,
            facts: PrimaryOutputFacts {
                projection,
                document: PrimaryDocument::Admitted,
            },
        }
    }

    pub fn deferred(text: String, projection: AsciiProjection) -> Self {
        Self {
            text,
            facts: PrimaryOutputFacts {
                projection,
                document: PrimaryDocument::Deferred,
            },
        }
    }
}

#[derive(Debug)]
pub struct MeasuredOutput {
    text: String,
    metrics: OutputMetrics,
}

impl MeasuredOutput {
    pub fn measure(
        text: String,
        color_mode: AsciiColorMode,
        profile: TerminalWidthProfile,
        execution: AsciiExecution<'_>,
    ) -> Result<Self> {
        let encoded_bytes = text.len();
        let metrics = measure_text(&text, color_mode, profile, execution)?;
        Ok(Self {
            text,
            metrics: OutputMetrics {
                encoded_bytes,
                ..metrics
            },
        })
    }

    pub fn from_plain_metrics(text: String, metrics: OutputMetrics) -> Self {
        Self { text, metrics }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn into_text(self) -> String {
        self.text
    }

    pub const fn metrics(&self) -> OutputMetrics {
        self.metrics
    }

    pub fn trim(
        self,
        trim: AsciiTrimPolicy,
        color_mode: AsciiColorMode,
        profile: TerminalWidthProfile,
        execution: AsciiExecution<'_>,
    ) -> Result<(Self, bool)> {
        if trim == AsciiTrimPolicy::Preserve {
            return Ok((self, false));
        }
        let trimmed = trim_text(&self.text, trim)?;
        if trimmed == self.text {
            return Ok((self, false));
        }
        Ok((
            Self::measure(trimmed, color_mode, profile, execution)?,
            true,
        ))
    }

    pub fn admit_document(&self, execution: AsciiExecution<'_>) -> Result<()> {
        let resources = execution.new_resource_context(OperationPhase::Emit);
        resources.transaction(|resources| {
            resources.charge_document_cells(self.metrics.document_cells)?;
            resources.check(
                AsciiResourceLimitId::MaxOutputBytes,
                self.metrics.encoded_bytes,
            )?;
            resources.check(
                AsciiResourceLimitId::MaxGraphemeBytes,
                self.metrics.grapheme_bytes,
            )?;
            execution.checkpoint(OperationPhase::Emit)
        })
    }
}

fn measure_text(
    text: &str,
    color_mode: AsciiColorMode,
    profile: TerminalWidthProfile,
    execution: AsciiExecution<'_>,
) -> Result<OutputMetrics> {
    if text.is_empty() {
        return Ok(OutputMetrics {
            extent: AsciiExtent::default(),
            document_cells: 0,
            grapheme_bytes: 0,
            encoded_bytes: 0,
        });
    }

    let resources = execution.new_resource_context(OperationPhase::Emit);
    resources.check(AsciiResourceLimitId::MaxOutputBytes, text.len())?;
    let mut extent = AsciiExtent::default();
    let mut document_cells = 0usize;
    let mut grapheme_bytes = 0usize;
    for (line_index, line) in text.lines().enumerate() {
        execution.checkpoint(OperationPhase::Emit)?;
        resources.charge_layout_work(1)?;
        let visible = match color_mode {
            AsciiColorMode::Plain => std::borrow::Cow::Borrowed(line),
            AsciiColorMode::Ansi16
            | AsciiColorMode::Ansi256
            | AsciiColorMode::TrueColor
            | AsciiColorMode::Html => std::borrow::Cow::Owned(strip_encoding(line, color_mode)?),
        };
        let mut line_width = 0usize;
        let mut line_grapheme_count = 0usize;
        for (grapheme_index, grapheme) in visible.graphemes(true).enumerate() {
            execution.checkpoint_loop(OperationPhase::Emit, grapheme_index)?;
            let width = single_grapheme_terminal_width(grapheme, profile);
            line_width = line_width
                .checked_add(width)
                .ok_or_else(|| resources.overflow(AsciiResourceLimitId::MaxDocumentCells))?;
            document_cells = document_cells
                .checked_add(width)
                .ok_or_else(|| resources.overflow(AsciiResourceLimitId::MaxDocumentCells))?;
            grapheme_bytes = grapheme_bytes.max(grapheme.len());
            resources.check(AsciiResourceLimitId::MaxGraphemeBytes, grapheme.len())?;
            line_grapheme_count = line_grapheme_count
                .checked_add(1)
                .ok_or_else(|| resources.overflow(AsciiResourceLimitId::MaxLayoutWorkUnits))?;
        }
        extent.width = extent.width.max(line_width);
        extent.height = line_index
            .checked_add(1)
            .ok_or_else(|| resources.overflow(AsciiResourceLimitId::MaxGridCells))?;

        let grapheme_work = line_grapheme_count.div_ceil(EXTENT_CHECKPOINT_INTERVAL);
        resources.charge_layout_work(grapheme_work)?;
        execution.checkpoint_loop(OperationPhase::Emit, line_index)?;
    }
    if text.ends_with('\n') {
        // The final line terminator is encoded work, but it is not another logical content row.
        execution.checkpoint(OperationPhase::Emit)?;
        resources.charge_layout_work(1)?;
    }
    Ok(OutputMetrics {
        extent,
        document_cells,
        grapheme_bytes,
        encoded_bytes: text.len(),
    })
}

fn single_grapheme_terminal_width(grapheme: &str, profile: TerminalWidthProfile) -> usize {
    if !merman_model::text::terminal::terminal_grapheme_requires_normalization(grapheme) {
        return crate::safe_text::grapheme_display_width(grapheme, profile);
    }
    if grapheme == "\r\n" || grapheme == "\n" {
        return merman_model::text::terminal::visible_escape_len('\n');
    }
    grapheme
        .chars()
        .map(|ch| {
            if merman_model::text::terminal::scalar_requires_visible_escape(ch)
                || unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0) == 0
            {
                merman_model::text::terminal::visible_escape_len(ch)
            } else {
                let mut buffer = [0u8; 4];
                crate::safe_text::grapheme_display_width(ch.encode_utf8(&mut buffer), profile)
            }
        })
        .sum()
}

fn trim_text(text: &str, trim: AsciiTrimPolicy) -> Result<String> {
    match trim {
        AsciiTrimPolicy::Preserve => {
            let mut output = String::new();
            output
                .try_reserve(text.len())
                .map_err(|_| AsciiError::allocation_failed("emit"))?;
            output.push_str(text);
            Ok(output)
        }
        AsciiTrimPolicy::TrimTrailingSpaces => {
            let mut output = String::new();
            output
                .try_reserve(text.len())
                .map_err(|_| AsciiError::allocation_failed("emit"))?;
            for (index, line) in text.split('\n').enumerate() {
                if index > 0 {
                    output.push('\n');
                }
                output.push_str(line.trim_end_matches([' ', '\t']));
            }
            Ok(output)
        }
    }
}

fn strip_encoding(text: &str, color_mode: AsciiColorMode) -> Result<String> {
    match color_mode {
        AsciiColorMode::Plain => {
            let mut output = String::new();
            output
                .try_reserve(text.len())
                .map_err(|_| AsciiError::allocation_failed("emit"))?;
            output.push_str(text);
            Ok(output)
        }
        AsciiColorMode::Ansi16 | AsciiColorMode::Ansi256 | AsciiColorMode::TrueColor => {
            strip_ansi(text)
        }
        AsciiColorMode::Html => strip_html(text),
    }
}

fn strip_ansi(text: &str) -> Result<String> {
    let mut output = String::new();
    output
        .try_reserve(text.len())
        .map_err(|_| AsciiError::allocation_failed("emit"))?;
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch != '\u{1b}' {
            output.push(ch);
            continue;
        }
        if chars.next() != Some('[') {
            continue;
        }
        // ECMA-48 CSI final bytes occupy 0x40..=0x7E ('@'..='~').
        for code in chars.by_ref() {
            if ('\u{40}'..='\u{7e}').contains(&code) {
                break;
            }
        }
    }
    Ok(output)
}

fn strip_html(text: &str) -> Result<String> {
    let mut output = String::new();
    output
        .try_reserve(text.len())
        .map_err(|_| AsciiError::allocation_failed("emit"))?;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '<' {
            for tag in chars.by_ref() {
                if tag == '>' {
                    break;
                }
            }
            continue;
        }
        if ch == '&' {
            let mut entity_buf = [0u8; 64];
            let mut entity_len = 0usize;
            while let Some(&next) = chars.peek() {
                let char_len = next.len_utf8();
                if entity_len + char_len > 16 {
                    break;
                }
                next.encode_utf8(&mut entity_buf[entity_len..]);
                entity_len += char_len;
                chars.next();
                if next == ';' {
                    break;
                }
            }
            let entity = std::str::from_utf8(&entity_buf[..entity_len]).unwrap_or("");
            match entity {
                "amp;" => output.push('&'),
                "lt;" => output.push('<'),
                "gt;" => output.push('>'),
                "quot;" => output.push('"'),
                "#39;" => output.push('\''),
                _ => {
                    output.push('&');
                    output.push_str(entity);
                }
            }
            continue;
        }
        output.push(ch);
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trim_policy_preserves_newlines_and_only_removes_row_suffixes() {
        assert_eq!(
            trim_text("a  \n\n b\t", AsciiTrimPolicy::TrimTrailingSpaces)
                .expect("trim should succeed"),
            "a\n\n b"
        );
        assert_eq!(
            trim_text("a  \n\n b\t", AsciiTrimPolicy::Preserve).expect("preserve should succeed"),
            "a  \n\n b\t"
        );
    }

    #[test]
    fn strip_ansi_terminates_on_full_ecma48_csi_final_byte_range() {
        assert_eq!(
            strip_ansi("\u{1b}[1@hello\u{1b}[3~world\u{1b}[10`!")
                .expect("strip_ansi should succeed"),
            "helloworld!"
        );
    }
}
