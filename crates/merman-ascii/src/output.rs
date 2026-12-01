use crate::color::AsciiColorMode;
use crate::operation::AsciiExecution;
use crate::options::TerminalWidthProfile;
use crate::resource::{AsciiResourceLimitId, ResourceContext};
use crate::text::display_width_with_profile;
use crate::{AsciiDiagram, AsciiError, AsciiSourceContext, Result};
use merman_model::OperationPhase;
use serde::Serialize;
use serde_json::Value;
use serde_json::value::RawValue;
use std::collections::BTreeMap;
use std::io::{self, Write as IoWrite};
use unicode_segmentation::UnicodeSegmentation;

#[cfg(feature = "diagram-agentflow")]
mod agentflow;
#[cfg(feature = "diagram-architecture")]
mod architecture;
#[cfg(feature = "diagram-block")]
mod block;
#[cfg(feature = "diagram-c4")]
mod c4;
#[cfg(feature = "diagram-gantt")]
pub(crate) mod gantt;
#[cfg(feature = "diagram-git-graph")]
pub(crate) mod git_graph;
#[cfg(any(
    feature = "diagram-flowchart",
    feature = "diagram-state",
    feature = "diagram-swimlane"
))]
mod graph;
#[cfg(feature = "diagram-packet")]
mod packet;
#[cfg(feature = "diagram-pie")]
mod pie;
#[cfg(any(
    feature = "diagram-flowchart",
    feature = "diagram-state",
    feature = "diagram-swimlane",
    feature = "diagram-class",
    feature = "diagram-er",
    feature = "diagram-usecase",
    feature = "diagram-agentflow",
    feature = "diagram-architecture",
    feature = "diagram-pie",
    feature = "diagram-requirement",
    feature = "diagram-block",
    feature = "diagram-c4",
    feature = "diagram-gantt",
    feature = "diagram-git-graph",
    feature = "diagram-zenuml"
))]
mod record;
#[cfg(any(feature = "diagram-class", feature = "diagram-er"))]
mod relation;
#[cfg(feature = "diagram-requirement")]
mod requirement;
#[cfg(any(
    feature = "diagram-agentflow",
    feature = "diagram-architecture",
    feature = "diagram-c4",
    feature = "diagram-requirement",
    feature = "diagram-pie",
    feature = "diagram-zenuml",
    feature = "diagram-gantt",
    feature = "diagram-git-graph"
))]
mod retained;
#[cfg(feature = "diagram-usecase")]
mod usecase;
#[cfg(feature = "diagram-zenuml")]
pub(crate) mod zenuml;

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

    #[cfg(test)]
    pub(crate) fn measure(text: &str, profile: TerminalWidthProfile) -> Self {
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

#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AsciiOutputOutcome {
    Primary,
    WideAllowed,
    Fallback,
    Empty,
}

impl AsciiOutputOutcome {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Primary => "primary",
            Self::WideAllowed => "wide_allowed",
            Self::Fallback => "fallback",
            Self::Empty => "empty",
        }
    }
}

#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AsciiFallbackCapability {
    Unsupported,
    Available,
}

impl AsciiFallbackCapability {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unsupported => "unsupported",
            Self::Available => "available",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FallbackMetadata {
    pub capability: AsciiFallbackCapability,
    pub attempted: bool,
    pub reason: Option<AsciiFallbackReason>,
}

impl Default for FallbackMetadata {
    fn default() -> Self {
        Self {
            capability: AsciiFallbackCapability::Unsupported,
            attempted: false,
            reason: None,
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

#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Lossiness {
    #[default]
    None,
    /// The fallback retains authored semantic fields but not the primary diagrammatic layout.
    PresentationOnly,
}

impl Lossiness {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::PresentationOnly => "presentation_only",
        }
    }
}

/// ASCII 输出的机器可读报告；`text` 仍是完整的兼容文本投影。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AsciiOutput {
    pub schema_version: u16,
    pub family: String,
    pub projection: AsciiProjection,
    pub encoding: AsciiOutputEncoding,
    pub text: String,
    /// Measured primary geometry, absent when graph planning did not produce a valid scene.
    pub primary_extent: Option<AsciiExtent>,
    pub emitted_extent: AsciiExtent,
    pub width_profile: TerminalWidthProfile,
    pub layout_profile: Option<crate::options::AsciiLayoutProfile>,
    pub requested_layout_profile: crate::options::AsciiLayoutProfile,
    pub requested_graph_presentation: crate::options::AsciiGraphPresentation,
    pub compact_attempted: bool,
    pub requested_max_width: Option<usize>,
    pub primary_overflowed: Option<bool>,
    pub emitted_overflowed: bool,
    pub outcome: AsciiOutputOutcome,
    pub fallback: FallbackMetadata,
    pub trimmed: bool,
    pub lossiness: Lossiness,
}

#[derive(Clone, Copy)]
pub(crate) struct OutputBuildContext<'a> {
    pub color_mode: AsciiColorMode,
    pub profile: TerminalWidthProfile,
    pub layout_profile: crate::options::AsciiLayoutProfile,
    pub policy: AsciiViewportPolicy,
    pub execution: crate::operation::AsciiExecution<'a>,
}

/// Metrics observed for one complete terminal candidate.
///
/// The candidate owns its text and the metrics are computed in the same pass. Report construction
/// and fallback admission consume this value instead of rescanning the emitted text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OutputMetrics {
    pub extent: AsciiExtent,
    pub document_cells: usize,
    pub grapheme_bytes: usize,
    pub encoded_bytes: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct RenderedPrimary {
    pub text: String,
    pub facts: PrimaryOutputFacts,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PrimaryDocument {
    /// The renderer has admitted its document through the shared ledger.
    Admitted,
    /// A complete reading document preserves authored whitespace and commits on selection.
    CompleteRecords,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PrimaryOutputFacts {
    pub projection: AsciiProjection,
    pub document: PrimaryDocument,
}

impl RenderedPrimary {
    pub(crate) fn new(text: String, projection: AsciiProjection) -> Self {
        Self {
            text,
            facts: PrimaryOutputFacts {
                projection,
                document: PrimaryDocument::Admitted,
            },
        }
    }

    #[cfg(any(
        test,
        feature = "diagram-agentflow",
        feature = "diagram-architecture",
        feature = "diagram-c4",
        feature = "diagram-requirement",
        feature = "diagram-pie",
        feature = "diagram-zenuml",
        feature = "diagram-gantt",
        feature = "diagram-git-graph"
    ))]
    pub(crate) fn records(text: String, projection: AsciiProjection) -> Self {
        Self {
            text,
            facts: PrimaryOutputFacts {
                projection,
                document: PrimaryDocument::CompleteRecords,
            },
        }
    }
}

#[derive(Debug)]
pub(crate) struct MeasuredOutput {
    text: String,
    metrics: OutputMetrics,
}

impl MeasuredOutput {
    pub(crate) fn measure(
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

    pub(crate) fn from_plain_metrics(text: String, metrics: OutputMetrics) -> Self {
        Self { text, metrics }
    }

    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    pub(crate) fn into_text(self) -> String {
        self.text
    }

    pub(crate) const fn metrics(&self) -> OutputMetrics {
        self.metrics
    }

    pub(crate) fn trim(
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

    pub(crate) fn admit_document(&self, execution: AsciiExecution<'_>) -> Result<()> {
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

/// Canonical metadata payload shared by CLI and binding transport adapters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct AsciiOutputMetadata {
    pub schema_version: u16,
    pub family: String,
    pub projection: String,
    pub encoding: String,
    pub primary_width: Option<u64>,
    pub primary_height: Option<u64>,
    pub emitted_width: u64,
    pub emitted_height: u64,
    pub width_profile: String,
    pub layout_profile: Option<String>,
    pub requested_layout_profile: String,
    pub requested_graph_presentation: String,
    pub compact_attempted: bool,
    pub requested_max_width: Option<u64>,
    pub primary_overflowed: Option<bool>,
    pub emitted_overflowed: bool,
    pub outcome: String,
    pub fallback_capability: String,
    pub fallback_attempted: bool,
    pub fallback_reason: Option<String>,
    pub trimmed: bool,
    pub lossiness: String,
}

/// Canonical CLI report payload. Binding metadata intentionally omits `text` because the
/// operation bytes already carry the exact text projection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AsciiOutputReport<'a> {
    #[serde(rename = "kind")]
    pub kind: &'static str,
    #[serde(flatten)]
    pub metadata: AsciiOutputMetadata,
    pub text: &'a str,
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

impl AsciiOutput {
    pub const fn schema_version(&self) -> u16 {
        self.schema_version
    }

    pub fn into_text(self) -> String {
        self.text
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.text.into_bytes()
    }

    pub fn as_text(&self) -> &str {
        &self.text
    }

    /// Returns the canonical transport metadata used by CLI and binding adapters.
    pub fn metadata(&self) -> AsciiOutputMetadata {
        AsciiOutputMetadata {
            schema_version: self.schema_version,
            family: self.family.clone(),
            projection: self.projection.as_str().to_owned(),
            encoding: self.encoding.as_str().to_owned(),
            primary_width: self.primary_extent.map(|extent| extent.width as u64),
            primary_height: self.primary_extent.map(|extent| extent.height as u64),
            emitted_width: self.emitted_extent.width as u64,
            emitted_height: self.emitted_extent.height as u64,
            width_profile: self.width_profile.as_str().to_owned(),
            layout_profile: self
                .layout_profile
                .map(|profile| profile.as_str().to_owned()),
            requested_layout_profile: self.requested_layout_profile.as_str().to_owned(),
            requested_graph_presentation: self.requested_graph_presentation.as_str().to_owned(),
            compact_attempted: self.compact_attempted,
            requested_max_width: self.requested_max_width.map(|value| value as u64),
            primary_overflowed: self.primary_overflowed,
            emitted_overflowed: self.emitted_overflowed,
            outcome: self.outcome.as_str().to_owned(),
            fallback_capability: self.fallback.capability.as_str().to_owned(),
            fallback_attempted: self.fallback.attempted,
            fallback_reason: self
                .fallback
                .reason
                .map(|reason| reason.as_str().to_owned()),
            trimmed: self.trimmed,
            lossiness: self.lossiness.as_str().to_owned(),
        }
    }

    /// Returns the complete CLI report, including the exact text projection.
    pub fn report(&self) -> AsciiOutputReport<'_> {
        AsciiOutputReport {
            kind: "ascii",
            metadata: self.metadata(),
            text: self.as_text(),
        }
    }
}

pub(crate) fn build_output(
    family: &str,
    primary: MeasuredOutput,
    projection: AsciiProjection,
    context: OutputBuildContext<'_>,
) -> Result<AsciiOutput> {
    let OutputBuildContext {
        color_mode,
        profile,
        layout_profile: _,
        policy,
        execution,
    } = context;
    policy.validate()?;
    let primary_extent = primary.metrics().extent;
    let overflowed = policy
        .max_width
        .is_some_and(|max_width| primary_extent.width > max_width);

    if overflowed {
        match policy.overflow {
            OverflowPolicy::Error => {
                return Err(AsciiError::WidthOverflow {
                    max_width: policy.max_width.expect("overflow requires a bound"),
                    actual_width: primary_extent.width,
                    profile,
                });
            }
            OverflowPolicy::Fallback => {
                return Err(AsciiError::FallbackUnavailable {
                    diagram_type: family.to_string(),
                    max_width: policy.max_width.expect("overflow requires a bound"),
                    actual_width: primary_extent.width,
                });
            }
            OverflowPolicy::Allow => {}
        }
    }

    let primary_is_empty = primary.text().is_empty();
    let (emitted, trimmed) = primary.trim(policy.trim, color_mode, profile, execution)?;
    execution.checkpoint(OperationPhase::Emit)?;
    Ok(assemble_output(
        OutputAssembly {
            family,
            projection,
            primary_extent: Some(primary_extent),
            emitted,
            outcome: if overflowed {
                AsciiOutputOutcome::WideAllowed
            } else if primary_is_empty {
                AsciiOutputOutcome::Empty
            } else {
                AsciiOutputOutcome::Primary
            },
            fallback: FallbackMetadata::default(),
            trimmed,
            lossiness: Lossiness::None,
        },
        context,
    ))
}

pub(crate) fn build_structured_fallback(
    family: &str,
    primary: MeasuredOutput,
    context: OutputBuildContext<'_>,
) -> Result<AsciiOutput> {
    let OutputBuildContext {
        color_mode,
        profile,
        layout_profile: _,
        policy,
        execution,
    } = context;
    policy.validate()?;
    let max_width = policy.max_width.expect("fallback requires a width bound");
    let primary_extent = primary.metrics().extent;
    if color_mode != AsciiColorMode::Plain {
        return Err(AsciiError::FallbackUnavailable {
            diagram_type: family.to_string(),
            max_width,
            actual_width: primary_extent.width,
        });
    }
    let reflowed = reflow_text(primary.text(), max_width, profile, execution)?;
    drop(primary);
    let candidate = MeasuredOutput::measure(reflowed, color_mode, profile, execution)?;
    finalize_fallback(
        family,
        Some(primary_extent),
        candidate,
        Lossiness::None,
        AsciiFallbackReason::PrimaryOverflow,
        context,
    )
}

fn finalize_fallback(
    family: &str,
    primary_extent: Option<AsciiExtent>,
    candidate: MeasuredOutput,
    lossiness: Lossiness,
    reason: AsciiFallbackReason,
    context: OutputBuildContext<'_>,
) -> Result<AsciiOutput> {
    let OutputBuildContext {
        color_mode,
        profile,
        layout_profile: _,
        policy,
        execution,
    } = context;
    policy.validate()?;
    let (emitted, trimmed) = candidate.trim(policy.trim, color_mode, profile, execution)?;
    let emitted_extent = emitted.metrics().extent;
    if let Some(max_width) = policy
        .max_width
        .filter(|limit| emitted_extent.width > *limit)
    {
        match policy.overflow {
            OverflowPolicy::Error => {
                return Err(AsciiError::WidthOverflow {
                    max_width,
                    actual_width: emitted_extent.width,
                    profile,
                });
            }
            OverflowPolicy::Fallback => {
                return Err(AsciiError::FallbackUnavailable {
                    diagram_type: family.to_string(),
                    max_width,
                    actual_width: emitted_extent.width,
                });
            }
            OverflowPolicy::Allow => {}
        }
    }
    emitted.admit_document(execution)?;
    execution.checkpoint(OperationPhase::Emit)?;
    Ok(assemble_output(
        OutputAssembly {
            family,
            projection: AsciiProjection::StructuredText,
            primary_extent,
            emitted,
            outcome: AsciiOutputOutcome::Fallback,
            fallback: FallbackMetadata {
                capability: AsciiFallbackCapability::Available,
                attempted: true,
                reason: Some(reason),
            },
            trimmed,
            lossiness,
        },
        context,
    ))
}

struct OutputAssembly<'a> {
    family: &'a str,
    projection: AsciiProjection,
    primary_extent: Option<AsciiExtent>,
    emitted: MeasuredOutput,
    outcome: AsciiOutputOutcome,
    fallback: FallbackMetadata,
    trimmed: bool,
    lossiness: Lossiness,
}

fn assemble_output(assembly: OutputAssembly<'_>, context: OutputBuildContext<'_>) -> AsciiOutput {
    let OutputBuildContext {
        color_mode,
        profile,
        layout_profile,
        policy,
        execution: _,
    } = context;
    let OutputAssembly {
        family,
        projection,
        primary_extent,
        emitted,
        outcome,
        fallback,
        trimmed,
        lossiness,
    } = assembly;
    let emitted_extent = emitted.metrics().extent;
    let text = emitted.into_text();
    AsciiOutput {
        schema_version: crate::ASCII_OUTPUT_SCHEMA_VERSION,
        family: family.to_string(),
        projection,
        encoding: AsciiOutputEncoding::from_color_mode(color_mode),
        text,
        primary_extent,
        emitted_extent,
        width_profile: profile,
        layout_profile: primary_extent.map(|_| layout_profile),
        requested_layout_profile: layout_profile,
        requested_graph_presentation: crate::AsciiGraphPresentation::Strict,
        compact_attempted: false,
        requested_max_width: policy.max_width,
        primary_overflowed: primary_extent
            .map(|extent| policy.max_width.is_some_and(|limit| extent.width > limit)),
        emitted_overflowed: policy
            .max_width
            .is_some_and(|limit| emitted_extent.width > limit),
        outcome,
        fallback,
        trimmed,
        lossiness,
    }
}

/// Streams a complete authored projection through the operation's output budgets.
///
/// This path is intentionally model-only: it never reparses Mermaid source and never truncates
/// authored values. Graph families use keyed entities and relationships; other families retain
/// their field projection. Both use the same grapheme-safe writer and operation ledger.
#[cfg(all(test, any(feature = "diagram-flowchart", feature = "diagram-sequence")))]
pub(crate) fn build_semantic_fallback(
    model: &AsciiDiagram<'_>,
    metadata: AsciiSourceContext<'_>,
    primary_extent: AsciiExtent,
    context: OutputBuildContext<'_>,
) -> Result<AsciiOutput> {
    build_semantic_fallback_for_family(model.kind(), model, metadata, primary_extent, context)
}

pub(crate) fn build_semantic_fallback_for_family(
    family: &str,
    model: &AsciiDiagram<'_>,
    metadata: AsciiSourceContext<'_>,
    primary_extent: AsciiExtent,
    context: OutputBuildContext<'_>,
) -> Result<AsciiOutput> {
    build_semantic_document(
        family,
        model,
        metadata,
        Some(primary_extent),
        AsciiFallbackReason::PrimaryOverflow,
        context,
    )
}

pub(crate) fn build_graph_recovery_for_family(
    family: &str,
    model: &AsciiDiagram<'_>,
    metadata: AsciiSourceContext<'_>,
    error: AsciiError,
    context: OutputBuildContext<'_>,
) -> Result<AsciiOutput> {
    let reason = match error.graph_planning_fallback_reason() {
        Some(reason) => reason,
        None => return Err(error),
    };
    build_semantic_document(family, model, metadata, None, reason, context)
}

fn build_semantic_document(
    family: &str,
    model: &AsciiDiagram<'_>,
    metadata: AsciiSourceContext<'_>,
    primary_extent: Option<AsciiExtent>,
    reason: AsciiFallbackReason,
    context: OutputBuildContext<'_>,
) -> Result<AsciiOutput> {
    let OutputBuildContext {
        color_mode,
        profile,
        layout_profile: _,
        policy,
        execution,
    } = context;
    policy.validate()?;
    // A topology recovery is a complete candidate in its own right. Allow and Error measure
    // its natural records; Fallback reflows those records without retrying the failed graph.
    let max_width = if policy.overflow == OverflowPolicy::Fallback {
        policy.max_width.unwrap_or(usize::MAX)
    } else {
        usize::MAX
    };
    if color_mode != AsciiColorMode::Plain {
        return Err(match primary_extent {
            Some(extent) => AsciiError::FallbackUnavailable {
                diagram_type: family.to_string(),
                max_width,
                actual_width: extent.width,
            },
            None => AsciiError::InvalidOption {
                field: "graph_presentation",
                message: "adaptive graph presentation requires Plain output",
            },
        });
    }
    preflight_semantic_model(model, metadata, execution)?;
    let projection =
        semantic_fallback_projection(model, metadata, execution).map_err(|error| match error {
            SemanticFallbackError::Cancelled(cancelled) => AsciiError::Cancelled(cancelled),
            SemanticFallbackError::Resource(error) => error,
            SemanticFallbackError::Unavailable => match primary_extent {
                Some(extent) => AsciiError::FallbackUnavailable {
                    diagram_type: family.to_string(),
                    max_width,
                    actual_width: extent.width,
                },
                None => AsciiError::UnsupportedFeature {
                    diagram_type: "graph",
                    feature: "invalid serialized semantic projection",
                },
            },
        })?;
    let mut fallback = SemanticFallbackWriter::new(execution, max_width, profile);
    let retains_projection = match model {
        #[cfg(feature = "diagram-agentflow")]
        AsciiDiagram::Agentflow(_) => true,
        #[cfg(feature = "diagram-architecture")]
        AsciiDiagram::Architecture(_) => true,
        #[cfg(feature = "diagram-requirement")]
        AsciiDiagram::Requirement(_) => true,
        #[cfg(feature = "diagram-c4")]
        AsciiDiagram::C4(_) => true,
        #[cfg(feature = "diagram-pie")]
        AsciiDiagram::Pie(_) => true,
        #[cfg(feature = "diagram-zenuml")]
        AsciiDiagram::Zenuml(_) => true,
        #[cfg(feature = "diagram-gantt")]
        AsciiDiagram::Gantt(_) => true,
        #[cfg(feature = "diagram-git-graph")]
        AsciiDiagram::GitGraph(_) => true,
        _ => false,
    };
    if retains_projection {
        fallback.candidate_resources = fallback
            .candidate_resources
            .clone()
            .with_additional_retained_output(projection.len())?;
    }
    fallback.push(format!("family: {family}"))?;
    #[cfg(any(
        feature = "diagram-flowchart",
        feature = "diagram-state",
        feature = "diagram-swimlane"
    ))]
    let graph_document = graph::write_if_graph(model, &projection, &mut fallback)?;
    #[cfg(not(any(
        feature = "diagram-flowchart",
        feature = "diagram-state",
        feature = "diagram-swimlane"
    )))]
    let graph_document = false;
    #[cfg(any(feature = "diagram-class", feature = "diagram-er"))]
    let relation_document = relation::write_if_relation(model, &projection, &mut fallback)?;
    #[cfg(not(any(feature = "diagram-class", feature = "diagram-er")))]
    let relation_document = false;
    #[cfg(feature = "diagram-packet")]
    let packet_document = packet::write_if_packet(model, &projection, &mut fallback)?;
    #[cfg(not(feature = "diagram-packet"))]
    let packet_document = false;
    #[cfg(feature = "diagram-pie")]
    let pie_document = pie::write_if_pie(model, &projection, &mut fallback)?;
    #[cfg(not(feature = "diagram-pie"))]
    let pie_document = false;
    #[cfg(feature = "diagram-usecase")]
    let usecase_document = usecase::write_if_usecase(model, &projection, &mut fallback)?;
    #[cfg(not(feature = "diagram-usecase"))]
    let usecase_document = false;
    #[cfg(feature = "diagram-block")]
    let block_document = block::write_if_block(model, &projection, &mut fallback)?;
    #[cfg(not(feature = "diagram-block"))]
    let block_document = false;
    #[cfg(feature = "diagram-agentflow")]
    let agentflow_document = agentflow::write_if_agentflow(model, &projection, &mut fallback)?;
    #[cfg(not(feature = "diagram-agentflow"))]
    let agentflow_document = false;
    #[cfg(feature = "diagram-architecture")]
    let architecture_document =
        architecture::write_if_architecture(model, &projection, &mut fallback)?;
    #[cfg(not(feature = "diagram-architecture"))]
    let architecture_document = false;
    #[cfg(feature = "diagram-requirement")]
    let requirement_document =
        requirement::write_if_requirement(model, &projection, &mut fallback)?;
    #[cfg(not(feature = "diagram-requirement"))]
    let requirement_document = false;
    #[cfg(feature = "diagram-c4")]
    let c4_document = c4::write_if_c4(model, &projection, &mut fallback)?;
    #[cfg(not(feature = "diagram-c4"))]
    let c4_document = false;
    #[cfg(feature = "diagram-zenuml")]
    let zenuml_document = zenuml::write_if_zenuml(model, &projection, &mut fallback)?;
    #[cfg(not(feature = "diagram-zenuml"))]
    let zenuml_document = false;
    #[cfg(feature = "diagram-gantt")]
    let gantt_document = gantt::write_if_gantt(model, &projection, &mut fallback)?;
    #[cfg(not(feature = "diagram-gantt"))]
    let gantt_document = false;
    #[cfg(feature = "diagram-git-graph")]
    let git_graph_document = git_graph::write_if_git_graph(model, &projection, &mut fallback)?;
    #[cfg(not(feature = "diagram-git-graph"))]
    let git_graph_document = false;
    if !graph_document
        && !relation_document
        && !packet_document
        && !pie_document
        && !usecase_document
        && !block_document
        && !agentflow_document
        && !architecture_document
        && !requirement_document
        && !c4_document
        && !zenuml_document
        && !gantt_document
        && !git_graph_document
    {
        flatten_serialized_json("model", &projection, &mut fallback)?;
    }
    let candidate = fallback.finish();
    drop(projection);
    // Semantic records have no trailing canvas padding. Row suffixes can contain authored
    // whitespace in a wrapped field, so trimming them would make the projection lossy.
    let context = OutputBuildContext {
        policy: policy.trim(AsciiTrimPolicy::Preserve),
        ..context
    };
    finalize_fallback(
        family,
        primary_extent,
        candidate,
        Lossiness::PresentationOnly,
        reason,
        context,
    )
}

/// Composes complete family-owned records and an optional indivisible spatial overview.
#[cfg(any(
    feature = "diagram-agentflow",
    feature = "diagram-architecture",
    feature = "diagram-c4",
    feature = "diagram-requirement",
    feature = "diagram-pie",
    feature = "diagram-zenuml",
    feature = "diagram-gantt",
    feature = "diagram-git-graph"
))]
pub(crate) use retained::render_primary as render_reading_primary;
#[cfg(any(feature = "diagram-agentflow", feature = "diagram-requirement"))]
pub(crate) use retained::render_primary_encoded_topology as render_reading_primary_encoded_topology;

/// Admits authored model and source-config depth before streaming their borrowed fields.
pub(crate) fn preflight_semantic_model(
    model: &AsciiDiagram<'_>,
    source: AsciiSourceContext<'_>,
    execution: AsciiExecution<'_>,
) -> Result<()> {
    execution.checkpoint(OperationPhase::Semantic)?;
    let resources = execution.new_resource_context(OperationPhase::Semantic);
    let complexity = model.complexity(&resources)?;
    let config = merman_model::resources::ModelComplexity::try_from_json_with_checkpoint(
        source.config.as_value(),
        |progress| {
            resources.checkpoint()?;
            resources.check(AsciiResourceLimitId::MaxOutputBytes, progress.text_bytes)?;
            resources.check_usage(progress.items, 0)
        },
    )?;
    resources.check_nesting_depth(complexity.nesting_depth)?;
    resources.check_nesting_depth(config.nesting_depth)?;
    resources.check(AsciiResourceLimitId::MaxOutputBytes, complexity.text_bytes)?;
    resources.check(AsciiResourceLimitId::MaxOutputBytes, config.text_bytes)?;
    resources.charge_layout_work(complexity.items)?;
    resources.charge_layout_work(config.items)?;
    execution.checkpoint(OperationPhase::Semantic)
}

enum SemanticFallbackError {
    Cancelled(merman_model::OperationCancelled),
    Resource(AsciiError),
    Unavailable,
}

#[derive(Serialize)]
struct SemanticFallbackEnvelope<'a, 'model> {
    #[serde(flatten)]
    model: &'a AsciiDiagram<'model>,
    #[serde(flatten)]
    tag: Option<SemanticFallbackTag<'a>>,
    #[serde(rename = "sourceConfig")]
    source_config: &'a Value,
    #[serde(rename = "sourceTitle")]
    source_title: Option<&'a str>,
}

#[derive(Serialize)]
struct SemanticFallbackTag<'a> {
    #[serde(rename = "type")]
    diagram_type: &'a str,
}

fn semantic_fallback_projection(
    model: &AsciiDiagram<'_>,
    metadata: AsciiSourceContext<'_>,
    execution: AsciiExecution<'_>,
) -> std::result::Result<Vec<u8>, SemanticFallbackError> {
    #[cfg(feature = "diagram-zenuml")]
    if let AsciiDiagram::Zenuml(model) = model {
        #[derive(Serialize)]
        struct Envelope<'a, 'model> {
            #[serde(flatten)]
            model: &'a zenuml::ControlledProjection<'model, 'a>,
            #[serde(rename = "type")]
            diagram_type: &'a str,
            #[serde(rename = "sourceConfig")]
            source_config: &'a Value,
            #[serde(rename = "sourceTitle")]
            source_title: Option<&'a str>,
        }
        let resources = execution.new_resource_context(OperationPhase::Semantic);
        let projection = zenuml::ControlledProjection::new(model, &resources);
        let result = serialize_bounded_json(
            &Envelope {
                model: &projection,
                diagram_type: metadata.diagram_type,
                source_config: metadata.config.as_value(),
                source_title: metadata.title,
            },
            execution,
        );
        if let Some(error) = projection.take_error() {
            return Err(map_semantic_fallback_error(error));
        }
        return result;
    }
    let tag = match model {
        #[cfg(feature = "diagram-class")]
        AsciiDiagram::Class(_) => None,
        #[cfg(feature = "diagram-sequence")]
        AsciiDiagram::Sequence(_) => None,
        #[cfg(feature = "diagram-git-graph")]
        AsciiDiagram::GitGraph(_) => None,
        _ => Some(SemanticFallbackTag {
            diagram_type: metadata.diagram_type,
        }),
    };
    serialize_bounded_json(
        &SemanticFallbackEnvelope {
            model,
            tag,
            source_config: metadata.config.as_value(),
            source_title: metadata.title,
        },
        execution,
    )
}

/// Serializes a typed semantic projection through the ASCII policy before materializing its
/// compatibility value. Serde writes in bounded chunks, so each chunk observes cancellation and
/// the detached candidate ledger can reject oversized intermediates before they reach the
/// flattening writer. The detached ledger is admitted again by [`SemanticFallbackWriter`] when
/// the terminal representation is constructed.
fn serialize_bounded_json<T: Serialize>(
    value: &T,
    execution: AsciiExecution<'_>,
) -> std::result::Result<Vec<u8>, SemanticFallbackError> {
    let resources = execution.new_resource_context(OperationPhase::Semantic);
    let mut writer = BoundedJsonWriter {
        output: Vec::new(),
        resources,
        execution,
        error: None,
    };
    let serialization = serde_json::to_writer(&mut writer, value);
    if let Some(error) = writer.error.take() {
        return Err(map_semantic_fallback_error(error));
    }
    serialization.map_err(|_| SemanticFallbackError::Unavailable)?;
    Ok(writer.output)
}

struct BoundedJsonWriter<'a> {
    output: Vec<u8>,
    resources: ResourceContext,
    execution: AsciiExecution<'a>,
    error: Option<AsciiError>,
}

impl BoundedJsonWriter<'_> {
    fn fail(&mut self, error: AsciiError) -> io::Result<usize> {
        self.error = Some(error);
        Err(io::Error::other(
            "bounded ASCII semantic projection rejected",
        ))
    }
}

impl IoWrite for BoundedJsonWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.execution
            .checkpoint(OperationPhase::Semantic)
            .map_err(|error| {
                self.error = Some(error);
                io::Error::other("ASCII semantic projection was cancelled")
            })?;
        if let Err(error) = self.resources.charge_layout_work(bytes.len()) {
            return self.fail(error);
        }
        let next_len = self.output.len().checked_add(bytes.len()).ok_or_else(|| {
            self.error = Some(
                self.resources
                    .overflow(AsciiResourceLimitId::MaxOutputBytes),
            );
            io::Error::other("ASCII semantic projection size overflow")
        })?;
        if let Err(error) = self
            .resources
            .check(AsciiResourceLimitId::MaxOutputBytes, next_len)
        {
            return self.fail(error);
        }
        self.output.try_reserve(bytes.len()).map_err(|_| {
            self.error = Some(AsciiError::allocation_failed("ascii_semantic_projection"));
            io::Error::other("ASCII semantic projection allocation failed")
        })?;
        self.output.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn map_semantic_fallback_error(error: AsciiError) -> SemanticFallbackError {
    match error {
        AsciiError::Cancelled(cancelled) => SemanticFallbackError::Cancelled(cancelled),
        error @ (AsciiError::ResourceLimitExceeded(_)
        | AsciiError::OperationResourceTerminal(_)
        | AsciiError::AllocationFailed { .. }) => SemanticFallbackError::Resource(error),
        _ => SemanticFallbackError::Unavailable,
    }
}

struct SemanticFallbackWriter<'a> {
    output: String,
    semantic_resources: ResourceContext,
    emit_resources: ResourceContext,
    candidate_resources: ResourceContext,
    execution: AsciiExecution<'a>,
    max_width: usize,
    profile: TerminalWidthProfile,
    output_bytes: usize,
    document_cells: usize,
    max_line_width: usize,
    max_grapheme_bytes: usize,
    work: usize,
    line_count: usize,
}

impl<'a> SemanticFallbackWriter<'a> {
    fn new(execution: AsciiExecution<'a>, max_width: usize, profile: TerminalWidthProfile) -> Self {
        Self {
            output: String::new(),
            semantic_resources: execution.new_resource_context(OperationPhase::Semantic),
            emit_resources: execution.new_resource_context(OperationPhase::Emit),
            candidate_resources: execution.detached_resource_context(OperationPhase::Emit),
            execution,
            max_width,
            profile,
            output_bytes: 0,
            document_cells: 0,
            max_line_width: 0,
            max_grapheme_bytes: 0,
            work: 0,
            line_count: 0,
        }
    }

    fn push(&mut self, line: impl AsRef<str>) -> Result<()> {
        let (mut width, mut has_content) = self.begin_line()?;
        let mut emit_resources = self.emit_resources.clone();
        crate::safe_text::visit_safe_line_fragments(
            &mut emit_resources,
            line.as_ref(),
            self.profile,
            |fragment, fragment_width, fragment_grapheme_bytes| {
                self.push_wrapped_fragment(
                    fragment,
                    fragment_width,
                    fragment_grapheme_bytes,
                    &mut width,
                    &mut has_content,
                )
            },
        )?;
        self.finish_line()
    }

    fn push_path_parts(&mut self, parts: &[&str]) -> Result<()> {
        let (mut width, mut has_content) = self.begin_line()?;
        let mut emit_resources = self.emit_resources.clone();
        for part in parts {
            crate::safe_text::visit_safe_line_fragments(
                &mut emit_resources,
                part,
                self.profile,
                |fragment, fragment_width, fragment_grapheme_bytes| {
                    self.push_wrapped_fragment(
                        fragment,
                        fragment_width,
                        fragment_grapheme_bytes,
                        &mut width,
                        &mut has_content,
                    )
                },
            )?;
        }
        self.finish_line()
    }

    fn push_quoted(&mut self, path: &str, value: &str) -> Result<()> {
        let (mut width, mut has_content) = self.begin_line()?;
        let mut prefix_resources = self.emit_resources.clone();
        for part in [path, ": "] {
            crate::safe_text::visit_safe_line_fragments(
                &mut prefix_resources,
                part,
                self.profile,
                |fragment, fragment_width, fragment_grapheme_bytes| {
                    self.push_wrapped_fragment(
                        fragment,
                        fragment_width,
                        fragment_grapheme_bytes,
                        &mut width,
                        &mut has_content,
                    )
                },
            )?;
        }

        let quoted_resources = self.emit_resources.clone();
        crate::safe_text::visit_quoted_terminal_text(value, &quoted_resources, |fragment| {
            let mut grapheme_count = 0usize;
            let mut fragment_grapheme_bytes = 0usize;
            for grapheme in fragment.graphemes(true) {
                grapheme_count = grapheme_count.saturating_add(1);
                fragment_grapheme_bytes = fragment_grapheme_bytes.max(grapheme.len());
            }
            quoted_resources.charge_layout_work(grapheme_count)?;
            self.push_wrapped_fragment(
                fragment,
                display_width_with_profile(fragment, self.profile),
                fragment_grapheme_bytes,
                &mut width,
                &mut has_content,
            )
        })?;
        self.finish_line()
    }

    fn begin_line(&mut self) -> Result<(usize, bool)> {
        self.execution.checkpoint(OperationPhase::Semantic)?;
        if self.line_count > 0 {
            self.push_fragment("\n", 1)?;
        }
        Ok((0, false))
    }

    fn push_wrapped_fragment(
        &mut self,
        fragment: &str,
        fragment_width: usize,
        fragment_grapheme_bytes: usize,
        width: &mut usize,
        has_content: &mut bool,
    ) -> Result<()> {
        self.execution
            .checkpoint_loop(OperationPhase::Emit, self.work)?;
        self.work = self.work.saturating_add(1);
        if *has_content
            && self
                .candidate_resources
                .checked_grid_add(*width, fragment_width)?
                > self.max_width
        {
            self.push_fragment("\n", 1)?;
            *width = 0;
        }
        let next_width = self
            .candidate_resources
            .checked_grid_add(*width, fragment_width)?;
        let next_document_cells = self
            .candidate_resources
            .checked_grid_add(self.document_cells, fragment_width)?;
        self.candidate_resources
            .check(AsciiResourceLimitId::MaxDocumentCells, next_document_cells)?;
        self.push_fragment(fragment, fragment_grapheme_bytes)?;
        *width = next_width;
        self.max_line_width = self.max_line_width.max(*width);
        self.max_grapheme_bytes = self.max_grapheme_bytes.max(fragment_grapheme_bytes);
        self.document_cells = next_document_cells;
        *has_content = true;
        Ok(())
    }

    fn finish_line(&mut self) -> Result<()> {
        self.line_count = self
            .candidate_resources
            .checked_grid_add(self.line_count, 1)?;
        Ok(())
    }

    fn admit_node(&self, depth: usize) -> Result<()> {
        self.semantic_resources.charge_layout_work(1)?;
        self.semantic_resources.check_nesting_depth(depth)
    }

    fn push_fragment(&mut self, fragment: &str, grapheme_bytes: usize) -> Result<()> {
        self.candidate_resources
            .check(AsciiResourceLimitId::MaxGraphemeBytes, grapheme_bytes)?;
        let output_bytes = self
            .output_bytes
            .checked_add(fragment.len())
            .ok_or_else(|| {
                self.candidate_resources
                    .overflow(AsciiResourceLimitId::MaxOutputBytes)
            })?;
        self.candidate_resources
            .check(AsciiResourceLimitId::MaxOutputBytes, output_bytes)?;
        self.output
            .try_reserve(fragment.len())
            .map_err(|_| AsciiError::allocation_failed("ascii_semantic_fallback"))?;
        self.output.push_str(fragment);
        self.output_bytes = output_bytes;
        Ok(())
    }

    fn finish(self) -> MeasuredOutput {
        let height = if self.output.is_empty() {
            0
        } else {
            self.output.bytes().filter(|byte| *byte == b'\n').count() + 1
        };
        MeasuredOutput::from_plain_metrics(
            self.output,
            OutputMetrics {
                extent: AsciiExtent::new(self.max_line_width, height),
                document_cells: self.document_cells,
                grapheme_bytes: self.max_grapheme_bytes,
                encoded_bytes: self.output_bytes,
            },
        )
    }
}

struct BoundedPathBuffer {
    buffer: String,
}

impl BoundedPathBuffer {
    fn try_new(root: &str, resources: &ResourceContext) -> Result<Self> {
        resources.check(AsciiResourceLimitId::MaxOutputBytes, root.len())?;
        let mut buffer = String::new();
        buffer
            .try_reserve(root.len())
            .map_err(|_| AsciiError::allocation_failed("ascii_semantic_fallback"))?;
        buffer.push_str(root);
        Ok(Self { buffer })
    }

    fn as_str(&self) -> &str {
        &self.buffer
    }

    fn truncate(&mut self, saved_len: usize) {
        self.buffer.truncate(saved_len);
    }

    fn reserve_additional(&mut self, additional: usize, resources: &ResourceContext) -> Result<()> {
        let next_len = self
            .buffer
            .len()
            .checked_add(additional)
            .ok_or_else(|| resources.overflow(AsciiResourceLimitId::MaxOutputBytes))?;
        resources.check(AsciiResourceLimitId::MaxOutputBytes, next_len)?;
        self.buffer
            .try_reserve(additional)
            .map_err(|_| AsciiError::allocation_failed("ascii_semantic_fallback"))
    }

    fn push_key(&mut self, key: &str, resources: &ResourceContext) -> Result<usize> {
        let saved_len = self.buffer.len();
        if key.is_empty()
            || key.chars().any(|character| {
                character.is_control()
                    || character.is_whitespace()
                    || matches!(character, '.' | '[' | ']' | ':' | '\\' | '"')
            })
        {
            use std::fmt::Write;
            let additional = formatted_byte_len(format_args!("[{key:?}]"))?;
            self.reserve_additional(additional, resources)?;
            let _ = write!(&mut self.buffer, "[{key:?}]");
        } else {
            let additional = key
                .len()
                .checked_add(1)
                .ok_or_else(|| resources.overflow(AsciiResourceLimitId::MaxOutputBytes))?;
            self.reserve_additional(additional, resources)?;
            self.buffer.push('.');
            self.buffer.push_str(key);
        }
        Ok(saved_len)
    }

    fn push_index(&mut self, index: usize, resources: &ResourceContext) -> Result<usize> {
        use std::fmt::Write;
        let saved_len = self.buffer.len();
        let additional = formatted_byte_len(format_args!("[{index}]"))?;
        self.reserve_additional(additional, resources)?;
        let _ = write!(&mut self.buffer, "[{index}]");
        Ok(saved_len)
    }
}

fn formatted_byte_len(args: std::fmt::Arguments<'_>) -> Result<usize> {
    struct ByteCounter {
        len: usize,
        overflowed: bool,
    }
    impl std::fmt::Write for ByteCounter {
        fn write_str(&mut self, s: &str) -> std::fmt::Result {
            match self.len.checked_add(s.len()) {
                Some(next) => {
                    self.len = next;
                    Ok(())
                }
                None => {
                    self.overflowed = true;
                    Err(std::fmt::Error)
                }
            }
        }
    }
    let mut counter = ByteCounter {
        len: 0,
        overflowed: false,
    };
    let _ = std::fmt::Write::write_fmt(&mut counter, args);
    if counter.overflowed {
        return Err(AsciiError::allocation_failed("ascii_semantic_fallback"));
    }
    Ok(counter.len)
}

#[cfg(test)]
fn flatten_json_value(
    path: &str,
    value: &Value,
    lines: &mut SemanticFallbackWriter<'_>,
) -> Result<()> {
    fn visit(
        path: &mut BoundedPathBuffer,
        value: &Value,
        lines: &mut SemanticFallbackWriter<'_>,
        depth: usize,
    ) -> Result<()> {
        lines.admit_node(depth)?;
        match value {
            Value::Object(object) => {
                let mut keys = object.keys().collect::<Vec<_>>();
                keys.sort();
                for key in keys {
                    let saved = path.push_key(key, &lines.semantic_resources)?;
                    let result = visit(path, &object[key], lines, depth + 1);
                    path.truncate(saved);
                    result?;
                }
                if object.is_empty() {
                    lines.push_path_parts(&[path.as_str(), ": {}"])?;
                }
            }
            Value::Array(values) => {
                for (index, value) in values.iter().enumerate() {
                    let saved = path.push_index(index, &lines.semantic_resources)?;
                    let result = visit(path, value, lines, depth + 1);
                    path.truncate(saved);
                    result?;
                }
                if values.is_empty() {
                    lines.push_path_parts(&[path.as_str(), ": []"])?;
                }
            }
            Value::String(value) => lines.push_quoted(path.as_str(), value)?,
            Value::Number(value) => {
                let rendered = value.to_string();
                lines.push_path_parts(&[path.as_str(), ": ", &rendered])?;
            }
            Value::Bool(value) => {
                lines
                    .push_path_parts(&[path.as_str(), if *value { ": true" } else { ": false" }])?;
            }
            Value::Null => lines.push_path_parts(&[path.as_str(), ": null"])?,
        }
        Ok(())
    }

    let mut path_buf = BoundedPathBuffer::try_new(path, &lines.semantic_resources)?;
    visit(&mut path_buf, value, lines, 0)
}

/// Flattens a bounded serialized projection while borrowing every nested value from the one
/// policy-limited byte buffer. Objects use a sorted map of raw slices, so deterministic field
/// ordering is retained without constructing a recursive `serde_json::Value` tree.
fn flatten_serialized_json(
    path: &str,
    bytes: &[u8],
    lines: &mut SemanticFallbackWriter<'_>,
) -> Result<()> {
    let raw =
        serde_json::from_slice::<&RawValue>(bytes).map_err(|_| AsciiError::UnsupportedFeature {
            diagram_type: "ascii",
            feature: "invalid serialized semantic projection",
        })?;

    fn visit(
        path: &mut BoundedPathBuffer,
        raw: &RawValue,
        lines: &mut SemanticFallbackWriter<'_>,
        depth: usize,
    ) -> Result<()> {
        lines.admit_node(depth)?;
        let json = raw.get().trim();
        match json.as_bytes().first().copied() {
            Some(b'{') => {
                let object =
                    serde_json::from_str::<BTreeMap<String, &RawValue>>(json).map_err(|_| {
                        AsciiError::UnsupportedFeature {
                            diagram_type: "ascii",
                            feature: "invalid serialized semantic object",
                        }
                    })?;
                if object.is_empty() {
                    lines.push_path_parts(&[path.as_str(), ": {}"])?;
                } else {
                    for (key, child) in object {
                        let saved = path.push_key(&key, &lines.semantic_resources)?;
                        let result = visit(path, child, lines, depth + 1);
                        path.truncate(saved);
                        result?;
                    }
                }
            }
            Some(b'[') => {
                let values = serde_json::from_str::<Vec<&RawValue>>(json).map_err(|_| {
                    AsciiError::UnsupportedFeature {
                        diagram_type: "ascii",
                        feature: "invalid serialized semantic array",
                    }
                })?;
                for (index, child) in values.iter().enumerate() {
                    let saved = path.push_index(index, &lines.semantic_resources)?;
                    let result = visit(path, child, lines, depth + 1);
                    path.truncate(saved);
                    result?;
                }
                if values.is_empty() {
                    lines.push_path_parts(&[path.as_str(), ": []"])?;
                }
            }
            Some(b'"') => {
                let value = serde_json::from_str::<String>(json).map_err(|_| {
                    AsciiError::UnsupportedFeature {
                        diagram_type: "ascii",
                        feature: "invalid serialized semantic string",
                    }
                })?;
                lines.push_quoted(path.as_str(), &value)?;
            }
            Some(b't' | b'f') => {
                let value = serde_json::from_str::<bool>(json).map_err(|_| {
                    AsciiError::UnsupportedFeature {
                        diagram_type: "ascii",
                        feature: "invalid serialized semantic boolean",
                    }
                })?;
                lines
                    .push_path_parts(&[path.as_str(), if value { ": true" } else { ": false" }])?;
            }
            Some(b'n') => {
                if json != "null" {
                    return Err(AsciiError::UnsupportedFeature {
                        diagram_type: "ascii",
                        feature: "invalid serialized semantic null",
                    });
                }
                lines.push_path_parts(&[path.as_str(), ": null"])?;
            }
            Some(_) => {
                let value = serde_json::from_str::<serde_json::Number>(json).map_err(|_| {
                    AsciiError::UnsupportedFeature {
                        diagram_type: "ascii",
                        feature: "invalid serialized semantic number",
                    }
                })?;
                let rendered = value.to_string();
                lines.push_path_parts(&[path.as_str(), ": ", &rendered])?;
            }
            None => {
                return Err(AsciiError::UnsupportedFeature {
                    diagram_type: "ascii",
                    feature: "empty serialized semantic projection",
                });
            }
        }
        Ok(())
    }

    let mut path_buf = BoundedPathBuffer::try_new(path, &lines.semantic_resources)?;
    visit(&mut path_buf, raw, lines, 0)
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

fn reflow_text(
    text: &str,
    max_width: usize,
    profile: TerminalWidthProfile,
    execution: crate::operation::AsciiExecution<'_>,
) -> Result<String> {
    reflow_lines(text.split('\n'), max_width, profile, execution)
}

fn reflow_lines<'a, I>(
    lines: I,
    max_width: usize,
    profile: TerminalWidthProfile,
    execution: crate::operation::AsciiExecution<'_>,
) -> Result<String>
where
    I: IntoIterator<Item = &'a str>,
{
    let mut output = String::new();
    let resources = execution.new_resource_context(OperationPhase::Emit);
    let candidate_resources = execution.detached_resource_context(OperationPhase::Emit);
    let mut output_bytes = 0usize;
    let mut document_cells = 0usize;
    let mut append_fragment = |fragment: &str, display_width: usize| -> Result<()> {
        candidate_resources.check(AsciiResourceLimitId::MaxGraphemeBytes, fragment.len())?;
        let next_output_bytes =
            candidate_resources.checked_grid_add(output_bytes, fragment.len())?;
        candidate_resources.check(AsciiResourceLimitId::MaxOutputBytes, next_output_bytes)?;
        let next_document_cells =
            candidate_resources.checked_grid_add(document_cells, display_width)?;
        candidate_resources.check(AsciiResourceLimitId::MaxDocumentCells, next_document_cells)?;
        output
            .try_reserve(fragment.len())
            .map_err(|_| AsciiError::allocation_failed("ascii_structured_fallback"))?;
        output.push_str(fragment);
        output_bytes = next_output_bytes;
        document_cells = next_document_cells;
        Ok(())
    };
    let mut work = 0usize;
    // `split('\n')` deliberately retains trailing empty rows so authored hard breaks and a final
    // newline survive the bounded projection. `str::lines()` would silently erase both.
    for (line_index, line) in lines.into_iter().enumerate() {
        execution.checkpoint(OperationPhase::Emit)?;
        if line_index > 0 {
            append_fragment("\n", 0)?;
        }
        let mut width = 0usize;
        let mut has_content = false;
        for grapheme in line.graphemes(true) {
            resources.charge_layout_work(1)?;
            execution.checkpoint_loop(OperationPhase::Emit, work)?;
            work = work.saturating_add(1);
            let grapheme_width = display_width_with_profile(grapheme, profile);
            if has_content && resources.checked_grid_add(width, grapheme_width)? > max_width {
                append_fragment("\n", 0)?;
                width = 0;
            }
            append_fragment(grapheme, grapheme_width)?;
            width = resources.checked_grid_add(width, grapheme_width)?;
            has_content = true;
        }
    }
    Ok(output)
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

#[cfg(all(test, feature = "diagram-timeline", feature = "diagram-git-graph"))]
fn capability_for(
    model: &merman_model::presentation::RenderSemanticModel,
) -> Option<crate::AsciiCapability> {
    let diagram_type = merman_model::family::diagram_type_metadata_id(model.kind())?;
    crate::ascii_capabilities()
        .iter()
        .find(|capability| capability.diagram_type == diagram_type)
        .copied()
}

pub(crate) fn projection_for(capability: Option<crate::AsciiCapability>) -> AsciiProjection {
    match capability.map(|capability| capability.primary_projection) {
        Some(crate::AsciiPrimaryProjection::StructuredText) => AsciiProjection::StructuredText,
        Some(crate::AsciiPrimaryProjection::Diagrammatic)
        | Some(crate::AsciiPrimaryProjection::None)
        | None => AsciiProjection::Diagrammatic,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(any(feature = "diagram-flowchart", feature = "diagram-sequence"))]
    fn build_semantic_fallback(
        model: &merman_model::presentation::RenderSemanticModel,
        metadata: &merman_model::presentation::PresentationMetadata,
        primary_extent: AsciiExtent,
        context: OutputBuildContext<'_>,
    ) -> Result<AsciiOutput> {
        super::build_semantic_fallback(
            &crate::full_test_support::view(model),
            crate::full_test_support::source(metadata),
            primary_extent,
            context,
        )
    }

    #[cfg(any(
        feature = "diagram-flowchart",
        feature = "diagram-swimlane",
        feature = "diagram-sequence"
    ))]
    fn preflight_semantic_model(
        model: &merman_model::presentation::RenderSemanticModel,
        execution: AsciiExecution<'_>,
    ) -> Result<()> {
        let config = merman_model::MermaidConfig::from_value(serde_json::json!({}));
        super::preflight_semantic_model(
            &crate::full_test_support::view(model),
            AsciiSourceContext {
                diagram_type: model.kind(),
                config: &config,
                semantic_config: &config,
                title: None,
            },
            execution,
        )
    }

    #[cfg(any(feature = "diagram-flowchart", feature = "diagram-sequence"))]
    fn semantic_fallback_projection(
        model: &merman_model::presentation::RenderSemanticModel,
        metadata: &merman_model::presentation::PresentationMetadata,
        execution: AsciiExecution<'_>,
    ) -> std::result::Result<Vec<u8>, SemanticFallbackError> {
        super::semantic_fallback_projection(
            &crate::full_test_support::view(model),
            crate::full_test_support::source(metadata),
            execution,
        )
    }

    #[cfg(feature = "diagram-sequence")]
    fn sequence_model_with_property(
        value: Value,
    ) -> merman_model::presentation::RenderSemanticModel {
        let parsed = merman_core::presentation::MermaidEngine::new()
            .parse_diagram_for_render_model_sync(
                "sequenceDiagram\nparticipant A",
                merman_core::ParseOptions::strict(),
            )
            .expect("sequence diagram should parse")
            .expect("sequence diagram should be detected");
        let (_, mut model) = parsed.into_parts();
        let merman_model::presentation::RenderSemanticModel::Sequence(sequence) = &mut model else {
            unreachable!("fixture is a sequence diagram");
        };
        sequence
            .actors
            .get_mut("A")
            .expect("fixture actor should exist")
            .properties
            .insert("payload".to_string(), value);
        model
    }

    #[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
    fn flowchart_model_with_subgraph_metadata(
        value: Value,
    ) -> merman_model::presentation::RenderSemanticModel {
        let parsed = merman_core::presentation::MermaidEngine::new()
            .parse_diagram_for_render_model_sync(
                "flowchart TD\nsubgraph G\nA\nend",
                merman_core::ParseOptions::strict(),
            )
            .expect("flowchart diagram should parse")
            .expect("flowchart diagram should be detected");
        let (_, mut model) = parsed.into_parts();
        let merman_model::presentation::RenderSemanticModel::Flowchart(flowchart) = &mut model
        else {
            unreachable!("fixture is a flowchart diagram");
        };
        flowchart
            .subgraphs
            .first_mut()
            .expect("fixture subgraph should exist")
            .metadata = Some(value);
        model
    }

    #[test]
    fn empty_extent_is_zero_by_zero() {
        assert_eq!(
            AsciiExtent::measure("", TerminalWidthProfile::Unicode),
            AsciiExtent::default()
        );
    }

    #[test]
    fn extent_preserves_authored_empty_rows_without_counting_the_line_terminator() {
        assert_eq!(
            AsciiExtent::measure("alpha\n\n", TerminalWidthProfile::Unicode),
            AsciiExtent::new(5, 2)
        );
    }

    #[test]
    fn viewport_rejects_zero_width() {
        let error = AsciiViewportPolicy::with_max_width(0)
            .validate()
            .expect_err("zero viewport width must be rejected");
        assert!(matches!(
            error,
            AsciiError::InvalidOption {
                field: "ascii_viewport.max_width",
                ..
            }
        ));
    }

    #[test]
    fn reflow_preserves_graphemes_and_fits_bound() {
        let context = merman_model::runtime::RuntimePolicy::deterministic()
            .begin_operation()
            .expect("operation context");
        let control = merman_model::OperationControl::new();
        let resources = crate::AsciiResourcePolicy::default();
        let execution = crate::operation::AsciiExecution::new(&control, &resources);
        let text = reflow_text("é 👩‍💻 超长", 4, TerminalWidthProfile::Unicode, execution)
            .expect("grapheme-safe reflow");
        let _ = context;
        assert!(
            text.lines()
                .all(|line| AsciiExtent::measure(line, TerminalWidthProfile::Unicode).width <= 4)
        );
        assert!(text.contains("é"));
        assert!(text.contains("👩‍💻"));
        assert!(text.contains("超"));
    }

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

    #[test]
    fn reflow_preserves_trailing_newlines() {
        let resources = crate::AsciiResourcePolicy::unbounded();
        let execution = crate::operation::AsciiExecution::for_test(&resources);
        let reflowed = reflow_text("alpha\n\n", 3, TerminalWidthProfile::Unicode, execution)
            .expect("reflow should preserve empty trailing rows");
        assert_eq!(reflowed, "alp\nha\n\n");
    }

    #[test]
    fn measured_candidate_keeps_extent_and_terminal_metrics_together() {
        let resources = crate::AsciiResourcePolicy::unbounded();
        let execution = crate::operation::AsciiExecution::for_test(&resources);
        let candidate = MeasuredOutput::measure(
            "a\n超".to_string(),
            AsciiColorMode::Plain,
            TerminalWidthProfile::Unicode,
            execution,
        )
        .expect("candidate should be measurable");

        assert_eq!(
            candidate.metrics(),
            OutputMetrics {
                extent: AsciiExtent::new(2, 2),
                document_cells: 3,
                grapheme_bytes: "超".len(),
                encoded_bytes: "a\n超".len(),
            }
        );
    }

    #[test]
    fn measured_candidate_counts_terminal_terminator_work_without_counting_an_extra_row() {
        let exact_resources = crate::AsciiResourcePolicy::default()
            .with_limit(AsciiResourceLimitId::MaxLayoutWorkUnits, 3)
            .expect("positive layout-work limit");
        let candidate = MeasuredOutput::measure(
            "a\n".to_string(),
            AsciiColorMode::Plain,
            TerminalWidthProfile::Unicode,
            crate::operation::AsciiExecution::for_test(&exact_resources),
        )
        .expect("the exact terminator-work boundary should succeed");
        assert_eq!(candidate.metrics().extent, AsciiExtent::new(1, 1));

        let below_resources = crate::AsciiResourcePolicy::default()
            .with_limit(AsciiResourceLimitId::MaxLayoutWorkUnits, 2)
            .expect("positive layout-work limit");
        let error = MeasuredOutput::measure(
            "a\n".to_string(),
            AsciiColorMode::Plain,
            TerminalWidthProfile::Unicode,
            crate::operation::AsciiExecution::for_test(&below_resources),
        )
        .expect_err("the N-1 terminator-work boundary should fail");
        assert!(matches!(
            error,
            AsciiError::ResourceLimitExceeded(details)
                if details.limit == AsciiResourceLimitId::MaxLayoutWorkUnits
                    && details.actual == 3
                    && details.max == 2
        ));
    }

    #[test]
    #[cfg(all(feature = "diagram-timeline", feature = "diagram-git-graph"))]
    fn projection_resolution_is_capability_owned() {
        let timeline =
            merman_model::presentation::RenderSemanticModel::Timeline(Default::default());
        assert_eq!(
            projection_for(capability_for(&timeline)),
            AsciiProjection::StructuredText
        );

        let parsed = merman_core::presentation::MermaidEngine::new()
            .parse_diagram_for_render_model_sync(
                "gitGraph\ncommit id:\"root\"",
                merman_core::ParseOptions::strict(),
            )
            .expect("GitGraph should parse")
            .expect("GitGraph should be detected");
        let (_, git_graph) = parsed.into_parts();
        let capability = capability_for(&git_graph).expect("GitGraph capability should resolve");
        assert_eq!(capability.diagram_type, "gitgraph");
        assert_eq!(
            projection_for(Some(capability)),
            AsciiProjection::Diagrammatic
        );
        assert!(capability.structured_text_fallback);
    }

    #[test]
    fn bounded_semantic_projection_rejects_json_before_flattening() {
        let control = merman_model::OperationControl::new();
        let resources = crate::AsciiResourcePolicy::default()
            .with_limit(AsciiResourceLimitId::MaxOutputBytes, 4)
            .expect("positive output limit");
        let execution = crate::operation::AsciiExecution::new(&control, &resources);
        let value = serde_json::json!({"payload": "abcdef"});

        let result = serialize_bounded_json(&value, execution);
        assert!(matches!(
            result,
            Err(SemanticFallbackError::Resource(
                AsciiError::ResourceLimitExceeded(details)
            )) if details.limit == AsciiResourceLimitId::MaxOutputBytes
        ));
    }

    #[test]
    fn semantic_projection_preserves_allocation_failure() {
        let error = AsciiError::allocation_failed("ascii_semantic_projection");
        assert!(matches!(
            map_semantic_fallback_error(error.clone()),
            SemanticFallbackError::Resource(actual) if actual == error
        ));
    }

    #[test]
    fn bounded_semantic_projection_reports_semantic_cancellation() {
        let control = merman_model::OperationControl::new();
        control.cancel_after_checkpoints(0);
        let resources = crate::AsciiResourcePolicy::default();
        let execution = crate::operation::AsciiExecution::new(&control, &resources);
        let value = serde_json::json!({"payload": "abcdef"});

        let result = serialize_bounded_json(&value, execution);
        assert!(matches!(
            result,
            Err(SemanticFallbackError::Cancelled(cancelled))
                if cancelled.phase == OperationPhase::Semantic
        ));
    }

    #[test]
    fn serialized_semantic_projection_flattens_sorted_fields_without_value_materialization() {
        let resources = crate::AsciiResourcePolicy::unbounded();
        let execution = crate::operation::AsciiExecution::for_test(&resources);
        let mut fallback =
            SemanticFallbackWriter::new(execution, 80, TerminalWidthProfile::Unicode);

        flatten_serialized_json(
            "model",
            br#"{"z":{"value":"last"},"a":[true,2],"empty":{},"items":[]}"#,
            &mut fallback,
        )
        .expect("serialized semantic projection should flatten");

        assert_eq!(
            fallback.finish().into_text(),
            "model.a[0]: true\nmodel.a[1]: 2\nmodel.empty: {}\nmodel.items: []\nmodel.z.value: \"last\""
        );
    }

    #[test]
    fn value_semantic_projection_preserves_empty_containers() {
        let resources = crate::AsciiResourcePolicy::unbounded();
        let execution = crate::operation::AsciiExecution::for_test(&resources);
        let mut fallback =
            SemanticFallbackWriter::new(execution, 80, TerminalWidthProfile::Unicode);

        flatten_json_value(
            "model",
            &serde_json::json!({"empty": {}, "items": []}),
            &mut fallback,
        )
        .expect("value semantic projection should flatten");

        assert_eq!(
            fallback.finish().into_text(),
            "model.empty: {}\nmodel.items: []"
        );
    }

    #[test]
    fn semantic_fallback_writer_normalizes_terminal_controls_with_exact_output_budget() {
        let authored = "prefix \u{202e} suffix";
        let expected = "prefix \\u{202E} suffix";
        let exact_resources = crate::AsciiResourcePolicy::unbounded()
            .with_limit(AsciiResourceLimitId::MaxOutputBytes, expected.len())
            .expect("positive output-byte limit");
        let exact_execution = crate::operation::AsciiExecution::for_test(&exact_resources);
        let mut exact =
            SemanticFallbackWriter::new(exact_execution, 80, TerminalWidthProfile::Unicode);

        exact
            .push(authored)
            .expect("the exact normalized output-byte boundary should succeed");
        assert_eq!(exact.finish().into_text(), expected);

        let below_resources = crate::AsciiResourcePolicy::unbounded()
            .with_limit(AsciiResourceLimitId::MaxOutputBytes, expected.len() - 1)
            .expect("positive output-byte limit");
        let below_execution = crate::operation::AsciiExecution::for_test(&below_resources);
        let mut below =
            SemanticFallbackWriter::new(below_execution, 80, TerminalWidthProfile::Unicode);

        let error = below
            .push(authored)
            .expect_err("the N-1 normalized output-byte boundary should fail");
        assert!(matches!(
            error,
            AsciiError::ResourceLimitExceeded(details)
                if details.limit == AsciiResourceLimitId::MaxOutputBytes
                    && details.actual == expected.len()
                    && details.max == expected.len() - 1
        ));
    }

    #[test]
    fn semantic_fallback_writer_keeps_visible_escapes_atomic_when_they_fit() {
        let resources = crate::AsciiResourcePolicy::unbounded();
        let execution = crate::operation::AsciiExecution::for_test(&resources);
        let mut fallback = SemanticFallbackWriter::new(execution, 8, TerminalWidthProfile::Unicode);

        fallback
            .push("a\u{202e}b")
            .expect("terminal-safe fallback should render");

        assert_eq!(fallback.finish().into_text(), "a\n\\u{202E}\nb");
    }

    #[test]
    #[cfg(feature = "diagram-flowchart")]
    fn flowchart_semantic_fallback_observes_cancellation_before_projection() {
        let parsed = merman_core::presentation::MermaidEngine::new()
            .parse_diagram_for_render_model_sync(
                "flowchart LR\nA[Alpha] --> B[Beta]",
                merman_core::ParseOptions::strict(),
            )
            .expect("flowchart should parse")
            .expect("flowchart should be detected");
        let (metadata, model) = parsed.into_parts();
        let control = merman_model::OperationControl::new();
        control.cancel_after_checkpoints(0);
        let resources = crate::AsciiResourcePolicy::default();
        let execution = crate::operation::AsciiExecution::new(&control, &resources);

        let error = build_semantic_fallback(
            &model,
            &metadata,
            AsciiExtent::new(80, 5),
            OutputBuildContext {
                color_mode: AsciiColorMode::Plain,
                profile: TerminalWidthProfile::Unicode,
                layout_profile: crate::AsciiLayoutProfile::Canonical,
                policy: AsciiViewportPolicy::with_max_width(12).overflow(OverflowPolicy::Fallback),
                execution,
            },
        )
        .expect_err("cancelled fallback must not emit a partial projection");

        assert!(matches!(
            error,
            AsciiError::Cancelled(cancelled)
                if cancelled.phase == OperationPhase::Semantic
        ));
    }

    #[test]
    #[cfg(feature = "diagram-flowchart")]
    fn flowchart_semantic_fallback_honors_exact_output_budget() {
        let parsed = merman_core::presentation::MermaidEngine::new()
            .parse_diagram_for_render_model_sync(
                "flowchart LR\nA[Alpha] --> B[Beta]",
                merman_core::ParseOptions::strict(),
            )
            .expect("flowchart should parse")
            .expect("flowchart should be detected");
        let (metadata, model) = parsed.into_parts();
        let unbounded_resources = crate::AsciiResourcePolicy::unbounded();
        let unbounded_execution = crate::operation::AsciiExecution::for_test(&unbounded_resources);
        let unbounded = build_semantic_fallback(
            &model,
            &metadata,
            AsciiExtent::new(80, 5),
            OutputBuildContext {
                color_mode: AsciiColorMode::Plain,
                profile: TerminalWidthProfile::Unicode,
                layout_profile: crate::AsciiLayoutProfile::Canonical,
                policy: AsciiViewportPolicy::with_max_width(12).overflow(OverflowPolicy::Fallback),
                execution: unbounded_execution,
            },
        )
        .expect("unbounded flowchart fallback should render");
        let serialized_len = semantic_fallback_projection(&model, &metadata, unbounded_execution)
            .unwrap_or_else(|_| panic!("flowchart projection should serialize"))
            .len();
        let exact_bytes = serialized_len.max(unbounded.text.len());

        let exact_resources = crate::AsciiResourcePolicy::default()
            .with_limit(AsciiResourceLimitId::MaxOutputBytes, exact_bytes)
            .expect("positive output-byte limit");
        let exact_execution = crate::operation::AsciiExecution::for_test(&exact_resources);
        build_semantic_fallback(
            &model,
            &metadata,
            AsciiExtent::new(80, 5),
            OutputBuildContext {
                color_mode: AsciiColorMode::Plain,
                profile: TerminalWidthProfile::Unicode,
                layout_profile: crate::AsciiLayoutProfile::Canonical,
                policy: AsciiViewportPolicy::with_max_width(12).overflow(OverflowPolicy::Fallback),
                execution: exact_execution,
            },
        )
        .expect("the exact semantic output boundary should succeed");

        let below_resources = crate::AsciiResourcePolicy::default()
            .with_limit(AsciiResourceLimitId::MaxOutputBytes, exact_bytes - 1)
            .expect("positive output-byte limit");
        let below_execution = crate::operation::AsciiExecution::for_test(&below_resources);
        let error = build_semantic_fallback(
            &model,
            &metadata,
            AsciiExtent::new(80, 5),
            OutputBuildContext {
                color_mode: AsciiColorMode::Plain,
                profile: TerminalWidthProfile::Unicode,
                layout_profile: crate::AsciiLayoutProfile::Canonical,
                policy: AsciiViewportPolicy::with_max_width(12).overflow(OverflowPolicy::Fallback),
                execution: below_execution,
            },
        )
        .expect_err("the N-1 semantic output boundary should fail");

        assert!(matches!(
            error,
            AsciiError::ResourceLimitExceeded(details)
                if details.limit == AsciiResourceLimitId::MaxOutputBytes
                    && details.actual == exact_bytes
                    && details.max == exact_bytes - 1
        ));
    }

    #[test]
    #[cfg(feature = "diagram-sequence")]
    fn sequence_semantic_fallback_honors_exact_output_budget() {
        let parsed = merman_core::presentation::MermaidEngine::new()
            .parse_diagram_for_render_model_sync(
                concat!(
                    "sequenceDiagram\n",
                    "participant A\n",
                    "properties A: {\"payload\": {}}\n",
                    "participant B\n",
                    "A->>B: A long authored message forcing a wide primary projection",
                ),
                merman_core::ParseOptions::strict(),
            )
            .expect("sequence diagram should parse")
            .expect("sequence diagram should be detected");
        let (metadata, model) = parsed.into_parts();
        let unbounded_resources = crate::AsciiResourcePolicy::unbounded();
        let unbounded_execution = crate::operation::AsciiExecution::for_test(&unbounded_resources);
        let unbounded = build_semantic_fallback(
            &model,
            &metadata,
            AsciiExtent::new(80, 5),
            OutputBuildContext {
                color_mode: AsciiColorMode::Plain,
                profile: TerminalWidthProfile::Unicode,
                layout_profile: crate::AsciiLayoutProfile::Canonical,
                policy: AsciiViewportPolicy::with_max_width(12).overflow(OverflowPolicy::Fallback),
                execution: unbounded_execution,
            },
        )
        .expect("unbounded sequence fallback should render");
        let flattened = unbounded.text.replace('\n', "");
        assert!(
            flattened.contains("model.actors.A.properties.payload: {}"),
            "{}",
            unbounded.text
        );
        let serialized_len = semantic_fallback_projection(&model, &metadata, unbounded_execution)
            .unwrap_or_else(|_| panic!("sequence projection should serialize"))
            .len();
        let exact_bytes = serialized_len.max(unbounded.text.len());

        let exact_resources = crate::AsciiResourcePolicy::unbounded()
            .with_limit(AsciiResourceLimitId::MaxOutputBytes, exact_bytes)
            .expect("positive output-byte limit");
        let exact_execution = crate::operation::AsciiExecution::for_test(&exact_resources);
        build_semantic_fallback(
            &model,
            &metadata,
            AsciiExtent::new(80, 5),
            OutputBuildContext {
                color_mode: AsciiColorMode::Plain,
                profile: TerminalWidthProfile::Unicode,
                layout_profile: crate::AsciiLayoutProfile::Canonical,
                policy: AsciiViewportPolicy::with_max_width(12).overflow(OverflowPolicy::Fallback),
                execution: exact_execution,
            },
        )
        .expect("the exact sequence output boundary should succeed");

        let below_resources = crate::AsciiResourcePolicy::unbounded()
            .with_limit(AsciiResourceLimitId::MaxOutputBytes, exact_bytes - 1)
            .expect("positive output-byte limit");
        let below_execution = crate::operation::AsciiExecution::for_test(&below_resources);
        let error = build_semantic_fallback(
            &model,
            &metadata,
            AsciiExtent::new(80, 5),
            OutputBuildContext {
                color_mode: AsciiColorMode::Plain,
                profile: TerminalWidthProfile::Unicode,
                layout_profile: crate::AsciiLayoutProfile::Canonical,
                policy: AsciiViewportPolicy::with_max_width(12).overflow(OverflowPolicy::Fallback),
                execution: below_execution,
            },
        )
        .expect_err("the N-1 sequence output boundary should fail");

        assert!(matches!(
            error,
            AsciiError::ResourceLimitExceeded(details)
                if details.limit == AsciiResourceLimitId::MaxOutputBytes
                    && details.actual == exact_bytes
                    && details.max == exact_bytes - 1
        ));
    }

    #[test]
    fn serialized_semantic_projection_observes_semantic_cancellation_before_first_row() {
        let control = merman_model::OperationControl::new();
        control.cancel_after_checkpoints(0);
        let resources = crate::AsciiResourcePolicy::default();
        let execution = crate::operation::AsciiExecution::new(&control, &resources);
        let mut fallback =
            SemanticFallbackWriter::new(execution, 80, TerminalWidthProfile::Unicode);

        let result = flatten_serialized_json("model", br#"{"value":"first"}"#, &mut fallback);
        assert!(matches!(
            result,
            Err(AsciiError::Cancelled(cancelled))
                if cancelled.phase == OperationPhase::Semantic
        ));
    }

    #[test]
    fn serialized_projection_rejects_container_amplification_before_appending_bytes() {
        let policy = crate::AsciiResourcePolicy::default()
            .with_limit(AsciiResourceLimitId::MaxOutputBytes, 256)
            .expect("positive output limit");
        let execution = AsciiExecution::for_test(&policy);
        let error = serialize_bounded_json(&vec![""; 512], execution)
            .expect_err("the streaming output budget should reject container amplification");

        assert!(matches!(
            error,
            SemanticFallbackError::Resource(AsciiError::ResourceLimitExceeded(details))
                if details.limit == AsciiResourceLimitId::MaxOutputBytes && details.actual > details.max
        ));
    }

    #[test]
    fn serialized_projection_records_the_operation_terminal() {
        let control = merman_model::OperationControl::new();
        let policy = crate::AsciiResourcePolicy::default()
            .with_limit(AsciiResourceLimitId::MaxOutputBytes, 256)
            .expect("positive output limit");
        let execution = crate::operation::AsciiExecution::new(&control, &policy);
        let first = match serialize_bounded_json(&vec![""; 512], execution) {
            Err(SemanticFallbackError::Resource(error)) => error,
            _ => panic!("the streaming output budget should reject container amplification"),
        };
        let replayed = execution
            .checkpoint(OperationPhase::Emit)
            .expect_err("later phases must replay the first resource terminal");

        assert_eq!(replayed, first);
    }

    #[test]
    #[cfg(feature = "diagram-sequence")]
    fn sequence_semantic_preflight_enforces_json_nesting_before_serialization() {
        let mut nested = Value::Null;
        for _ in 0..300 {
            nested = Value::Array(vec![nested]);
        }
        let model = sequence_model_with_property(nested);
        let complexity = merman_model::resources::model_complexity_from_render_model(&model);

        let exact_policy = crate::AsciiResourcePolicy::unbounded()
            .with_limit(
                AsciiResourceLimitId::MaxNestingDepth,
                complexity.nesting_depth,
            )
            .expect("positive nesting limit");
        let exact_control = merman_model::OperationControl::new();
        let exact_execution = crate::operation::AsciiExecution::new(&exact_control, &exact_policy);
        preflight_semantic_model(&model, exact_execution)
            .expect("the exact JSON nesting boundary should pass");

        let below_policy = crate::AsciiResourcePolicy::unbounded()
            .with_limit(
                AsciiResourceLimitId::MaxNestingDepth,
                complexity.nesting_depth - 1,
            )
            .expect("positive nesting limit");
        let below_control = merman_model::OperationControl::new();
        let below_execution = crate::operation::AsciiExecution::new(&below_control, &below_policy);
        let error = preflight_semantic_model(&model, below_execution)
            .expect_err("the N-1 JSON nesting boundary should fail before serde");

        assert!(matches!(
            error,
            AsciiError::ResourceLimitExceeded(details)
                if details.limit == AsciiResourceLimitId::MaxNestingDepth
                    && details.actual == complexity.nesting_depth
                    && details.max == complexity.nesting_depth - 1
        ));
    }

    #[test]
    #[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
    fn flowchart_semantic_preflight_enforces_subgraph_metadata_nesting_before_serialization() {
        let mut nested = Value::Null;
        for _ in 0..300 {
            nested = Value::Array(vec![nested]);
        }
        let model = flowchart_model_with_subgraph_metadata(nested);
        let complexity = crate::full_test_support::view(&model)
            .complexity(&ResourceContext::new(crate::AsciiResourcePolicy::default()))
            .unwrap();
        assert!(complexity.nesting_depth >= 299);

        let exact_policy = crate::AsciiResourcePolicy::unbounded()
            .with_limit(
                AsciiResourceLimitId::MaxNestingDepth,
                complexity.nesting_depth,
            )
            .expect("positive nesting limit");
        let exact_control = merman_model::OperationControl::new();
        let exact_execution = crate::operation::AsciiExecution::new(&exact_control, &exact_policy);
        preflight_semantic_model(&model, exact_execution)
            .expect("the exact subgraph metadata boundary should pass");

        let below_policy = crate::AsciiResourcePolicy::unbounded()
            .with_limit(
                AsciiResourceLimitId::MaxNestingDepth,
                complexity.nesting_depth - 1,
            )
            .expect("positive nesting limit");
        let below_control = merman_model::OperationControl::new();
        let below_execution = crate::operation::AsciiExecution::new(&below_control, &below_policy);
        let error = preflight_semantic_model(&model, below_execution)
            .expect_err("the N-1 subgraph metadata boundary should fail before serde");
        assert!(matches!(
            error,
            AsciiError::ResourceLimitExceeded(details)
                if details.limit == AsciiResourceLimitId::MaxNestingDepth
                    && details.actual == complexity.nesting_depth
                    && details.max == complexity.nesting_depth - 1
        ));
    }

    #[test]
    #[cfg(feature = "diagram-sequence")]
    fn sequence_semantic_preflight_charges_json_items_as_layout_work() {
        let model = sequence_model_with_property(Value::Array(vec![Value::Null; 4_096]));
        let mut complexity = merman_model::resources::model_complexity_from_render_model(&model);
        complexity.items +=
            merman_model::resources::ModelComplexity::from_json(&serde_json::json!({})).items;
        assert!(complexity.items > 4_096);

        let exact_policy = crate::AsciiResourcePolicy::unbounded()
            .with_limit(AsciiResourceLimitId::MaxLayoutWorkUnits, complexity.items)
            .expect("positive work limit");
        let exact_control = merman_model::OperationControl::new();
        let exact_execution = crate::operation::AsciiExecution::new(&exact_control, &exact_policy);
        preflight_semantic_model(&model, exact_execution)
            .expect("the exact JSON item work boundary should pass");

        let below_policy = crate::AsciiResourcePolicy::unbounded()
            .with_limit(
                AsciiResourceLimitId::MaxLayoutWorkUnits,
                complexity.items - 1,
            )
            .expect("positive work limit");
        let below_control = merman_model::OperationControl::new();
        let below_execution = crate::operation::AsciiExecution::new(&below_control, &below_policy);
        let error = preflight_semantic_model(&model, below_execution)
            .expect_err("the N-1 JSON item work boundary should fail before serde");

        assert!(matches!(
            error,
            AsciiError::ResourceLimitExceeded(details)
                if details.limit == AsciiResourceLimitId::MaxLayoutWorkUnits
                    && details.actual == complexity.items
                    && details.max == complexity.items - 1
        ));
    }

    #[test]
    #[cfg(feature = "diagram-sequence")]
    fn sequence_semantic_projection_bounds_nested_properties_while_streaming() {
        let parsed = merman_core::presentation::MermaidEngine::new()
            .parse_diagram_for_render_model_sync(
                "sequenceDiagram\nparticipant A",
                merman_core::ParseOptions::strict(),
            )
            .expect("sequence diagram should parse")
            .expect("sequence diagram should be detected");
        let (metadata, mut model) = parsed.into_parts();
        let merman_model::presentation::RenderSemanticModel::Sequence(sequence) = &mut model else {
            unreachable!("fixture is a sequence diagram");
        };
        sequence
            .actors
            .get_mut("A")
            .expect("fixture actor should exist")
            .properties
            .insert(
                "payload".to_string(),
                Value::Array((0..4_096).map(Value::from).collect()),
            );
        let control = merman_model::OperationControl::new();
        let resources = crate::AsciiResourcePolicy::unbounded()
            .with_limit(AsciiResourceLimitId::MaxOutputBytes, 256)
            .expect("positive output limit");
        let execution = crate::operation::AsciiExecution::new(&control, &resources);

        let result = semantic_fallback_projection(&model, &metadata, execution);

        assert!(matches!(
            result,
            Err(SemanticFallbackError::Resource(
                AsciiError::ResourceLimitExceeded(details)
            )) if details.limit == AsciiResourceLimitId::MaxOutputBytes
                && details.actual > details.max
        ));
    }

    #[test]
    #[cfg(feature = "diagram-sequence")]
    fn sequence_semantic_projection_observes_cancellation_during_streaming_properties() {
        let parsed = merman_core::presentation::MermaidEngine::new()
            .parse_diagram_for_render_model_sync(
                "sequenceDiagram\nparticipant A",
                merman_core::ParseOptions::strict(),
            )
            .expect("sequence diagram should parse")
            .expect("sequence diagram should be detected");
        let (metadata, mut model) = parsed.into_parts();
        let merman_model::presentation::RenderSemanticModel::Sequence(sequence) = &mut model else {
            unreachable!("fixture is a sequence diagram");
        };
        sequence
            .actors
            .get_mut("A")
            .expect("fixture actor should exist")
            .properties
            .insert(
                "payload".to_string(),
                Value::Array((0..4_096).map(Value::from).collect()),
            );
        let control = merman_model::OperationControl::new();
        control.cancel_after_checkpoints(64);
        let resources = crate::AsciiResourcePolicy::unbounded();
        let execution = crate::operation::AsciiExecution::new(&control, &resources);

        let result = semantic_fallback_projection(&model, &metadata, execution);

        assert!(matches!(
            result,
            Err(SemanticFallbackError::Cancelled(cancelled))
                if cancelled.phase == OperationPhase::Semantic
        ));
    }
}
