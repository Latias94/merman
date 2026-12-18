#[cfg(any(
    feature = "diagram-git-graph",
    all(
        test,
        any(
            feature = "diagram-flowchart",
            feature = "diagram-swimlane",
            feature = "diagram-sequence",
            feature = "diagram-architecture",
            feature = "diagram-gantt"
        )
    )
))]
use crate::AsciiSourceContext;
use crate::color::AsciiColorMode;
use crate::operation::AsciiExecution;
use crate::options::TerminalWidthProfile;
#[cfg(any(test, feature = "diagram-git-graph"))]
use crate::resource::AsciiResourceLimitId;
#[cfg(test)]
use crate::resource::ResourceContext;
use crate::{
    AsciiDiagram, AsciiError, AsciiExtent, AsciiFallbackReason, AsciiOutputEncoding,
    AsciiProjection, AsciiTrimPolicy, AsciiViewportPolicy, OverflowPolicy, Result,
};
use merman_ascii_core::output::MeasuredOutput;
#[cfg(test)]
use merman_ascii_core::output::OutputMetrics;
use merman_model::OperationPhase;
use serde::Serialize;
#[cfg(test)]
use serde_json::Value;
#[cfg(test)]
use serde_json::value::RawValue;
#[cfg(test)]
use std::collections::BTreeMap;
#[cfg(test)]
use std::io::{self, Write as IoWrite};

#[cfg(feature = "diagram-agentflow")]
mod agentflow;
#[cfg(feature = "diagram-architecture")]
mod architecture;
#[cfg(feature = "diagram-block")]
mod block;
#[cfg(feature = "diagram-c4")]
mod c4;
pub(crate) mod dispatch;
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
mod model;
#[cfg(feature = "diagram-packet")]
mod packet;
#[cfg(feature = "diagram-pie")]
mod pie;
#[cfg(test)]
mod record;
#[cfg(any(feature = "diagram-class", feature = "diagram-er"))]
mod relation;
#[cfg(feature = "diagram-requirement")]
mod requirement;
#[cfg(all(test, any(feature = "diagram-architecture", feature = "diagram-gantt")))]
mod retained;
#[cfg(feature = "diagram-usecase")]
mod usecase;
#[cfg(feature = "diagram-zenuml")]
pub(crate) mod zenuml;

pub(crate) use model::prepare_model;
#[cfg(test)]
use record::SemanticRecordWriter;

/// High-level outcome of an ASCII/Unicode render pass under the requested viewport policy.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AsciiOutputOutcome {
    /// Emitted the primary projection within the requested width bound (or without a bound).
    Primary,
    /// Emitted the primary projection even though it exceeded `max_width` (`allow` overflow policy).
    WideAllowed,
    /// Fell back to structured text after the primary projection overflowed or could not be laid out.
    Fallback,
    /// Emitted an empty output because the diagram contained no renderable content.
    Empty,
}

impl AsciiOutputOutcome {
    /// Returns the stable wire identifier (`"primary"`, `"wide_allowed"`, `"fallback"`, `"empty"`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Primary => "primary",
            Self::WideAllowed => "wide_allowed",
            Self::Fallback => "fallback",
            Self::Empty => "empty",
        }
    }
}

/// Whether structured-text fallback is supported for the rendered diagram and color encoding.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AsciiFallbackCapability {
    /// No structured-text fallback is available for this diagram or encoding.
    Unsupported,
    /// Structured-text fallback is available when primary rendering overflows or fails planning.
    Available,
}

impl AsciiFallbackCapability {
    /// Returns the stable wire identifier (`"unsupported"` or `"available"`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unsupported => "unsupported",
            Self::Available => "available",
        }
    }
}

/// Metadata describing whether structured-text fallback was available, attempted, and why.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FallbackMetadata {
    /// Whether structured-text fallback is supported for this render configuration.
    pub capability: AsciiFallbackCapability,
    /// Whether fallback rendering was actually executed.
    pub attempted: bool,
    /// Reason that triggered fallback rendering, if any.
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

/// Degree of information loss introduced when emitting the ASCII projection.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Lossiness {
    /// No layout or semantic fidelity was lost relative to the diagram's primary projection.
    #[default]
    None,
    /// The fallback retains authored semantic fields but not the primary diagrammatic layout.
    PresentationOnly,
}

impl Lossiness {
    /// Returns the stable wire identifier (`"none"` or `"presentation_only"`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::PresentationOnly => "presentation_only",
        }
    }
}

/// Machine-readable report for an ASCII/Unicode render; `text` remains the complete rendered output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AsciiOutput {
    /// ASCII report schema version (matches [`crate::ASCII_OUTPUT_SCHEMA_VERSION`]).
    pub schema_version: u16,
    /// Canonical diagram family identifier.
    pub family: String,
    /// Projection actually emitted (diagrammatic or structured text).
    pub projection: AsciiProjection,
    /// Output encoding (plain text or ANSI color escapes).
    pub encoding: AsciiOutputEncoding,
    /// Rendered terminal text payload.
    pub text: String,
    /// Measured primary geometry, absent when graph planning did not produce a valid scene.
    pub primary_extent: Option<AsciiExtent>,
    /// Measured extent (columns and rows) of the emitted `text`.
    pub emitted_extent: AsciiExtent,
    /// Terminal cell-width measurement profile used during layout and trimming.
    pub width_profile: TerminalWidthProfile,
    /// Effective graph layout profile used for rendering, when applicable.
    pub layout_profile: Option<crate::options::AsciiLayoutProfile>,
    /// Layout profile originally requested by the caller.
    pub requested_layout_profile: crate::options::AsciiLayoutProfile,
    /// Graph presentation mode originally requested by the caller.
    pub requested_graph_presentation: crate::options::AsciiGraphPresentation,
    /// Whether compact graph layout was attempted to satisfy `requested_max_width`.
    pub compact_attempted: bool,
    /// Maximum column width requested by the viewport policy, if any.
    pub requested_max_width: Option<usize>,
    /// Whether the primary projection exceeded `requested_max_width`, if primary layout ran.
    pub primary_overflowed: Option<bool>,
    /// Whether the emitted `text` still exceeds `requested_max_width`.
    pub emitted_overflowed: bool,
    /// High-level render outcome.
    pub outcome: AsciiOutputOutcome,
    /// Structured-text fallback availability and trigger metadata.
    pub fallback: FallbackMetadata,
    /// Whether lines or columns were trimmed according to the viewport trim policy.
    pub trimmed: bool,
    /// Degree of presentation loss relative to the primary projection.
    pub lossiness: Lossiness,
}

#[derive(Clone, Copy)]
pub(crate) struct OutputBuildContext<'a> {
    pub color_mode: AsciiColorMode,
    pub profile: TerminalWidthProfile,
    pub layout_profile: crate::options::AsciiLayoutProfile,
    pub policy: AsciiViewportPolicy,
    pub execution: AsciiExecution<'a>,
}

/// Canonical metadata payload shared by CLI and binding transport adapters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct AsciiOutputMetadata {
    /// ASCII report schema version.
    pub schema_version: u16,
    /// Canonical diagram family identifier.
    pub family: String,
    /// Wire identifier for the emitted projection.
    pub projection: String,
    /// Wire identifier for the output encoding (`"plain"` or ANSI mode).
    pub encoding: String,
    /// Measured column width of the primary projection, if produced.
    pub primary_width: Option<u64>,
    /// Measured line height of the primary projection, if produced.
    pub primary_height: Option<u64>,
    /// Measured column width of the emitted text.
    pub emitted_width: u64,
    /// Measured line height of the emitted text.
    pub emitted_height: u64,
    /// Wire identifier for the terminal width measurement profile.
    pub width_profile: String,
    /// Wire identifier for the effective layout profile, when applicable.
    pub layout_profile: Option<String>,
    /// Wire identifier for the caller-requested layout profile.
    pub requested_layout_profile: String,
    /// Wire identifier for the caller-requested graph presentation mode.
    pub requested_graph_presentation: String,
    /// Whether compact graph layout was attempted to fit within `requested_max_width`.
    pub compact_attempted: bool,
    /// Maximum column width requested by the viewport policy, if any.
    pub requested_max_width: Option<u64>,
    /// Whether the primary projection exceeded `requested_max_width`, if primary layout ran.
    pub primary_overflowed: Option<bool>,
    /// Whether the emitted text still exceeds `requested_max_width`.
    pub emitted_overflowed: bool,
    /// Wire identifier for [`AsciiOutputOutcome`].
    pub outcome: String,
    /// Wire identifier for [`AsciiFallbackCapability`].
    pub fallback_capability: String,
    /// Whether structured-text fallback was attempted.
    pub fallback_attempted: bool,
    /// Wire identifier for the fallback trigger reason, if any.
    pub fallback_reason: Option<String>,
    /// Whether output trimming was applied.
    pub trimmed: bool,
    /// Wire identifier for [`Lossiness`].
    pub lossiness: String,
}

/// Canonical CLI report payload. Binding metadata intentionally omits `text` because the
/// operation bytes already carry the exact text projection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AsciiOutputReport<'a> {
    /// Report discriminator (always `"ascii"`).
    #[serde(rename = "kind")]
    pub kind: &'static str,
    /// Flattened canonical render metadata.
    #[serde(flatten)]
    pub metadata: AsciiOutputMetadata,
    /// Exact rendered terminal text projection.
    pub text: &'a str,
}

impl AsciiOutput {
    /// Returns the ASCII report schema version.
    pub const fn schema_version(&self) -> u16 {
        self.schema_version
    }

    /// Consumes this report and returns the rendered text payload.
    pub fn into_text(self) -> String {
        self.text
    }

    /// Consumes this report and returns the rendered text as UTF-8 bytes.
    pub fn into_bytes(self) -> Vec<u8> {
        self.text.into_bytes()
    }

    /// Borrows the rendered text payload.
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
            _ => {}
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

pub(crate) fn build_family_fallback(
    model: &AsciiDiagram<'_>,
    render: merman_ascii_core::output::FamilyContext<'_>,
    primary_extent: Option<AsciiExtent>,
    reading: Option<MeasuredOutput>,
    reason: AsciiFallbackReason,
    context: OutputBuildContext<'_>,
) -> Result<AsciiOutput> {
    let family = render.source.diagram_type;
    let OutputBuildContext {
        policy,
        execution,
        profile,
        color_mode,
        ..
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
    let text = dispatch::render_fallback(
        model,
        merman_ascii_core::output::FallbackContext {
            family: render,
            max_width,
        },
    )
    .map_err(|error| match error {
        AsciiError::WidthOverflow { actual_width, .. }
            if policy.overflow == OverflowPolicy::Fallback =>
        {
            AsciiError::FallbackUnavailable {
                diagram_type: family.to_string(),
                max_width,
                actual_width,
            }
        }
        other => other,
    })?;
    let lossiness = if reading.is_some() {
        Lossiness::None
    } else {
        Lossiness::PresentationOnly
    };
    drop(reading);
    let candidate = MeasuredOutput::measure(text, color_mode, profile, execution)?;
    finalize_fallback(
        family,
        primary_extent,
        candidate,
        lossiness,
        reason,
        OutputBuildContext {
            policy: policy.trim(AsciiTrimPolicy::Preserve),
            ..context
        },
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
            _ => {}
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
    let family = model.kind();
    let candidate = legacy_semantic_document(
        family,
        model,
        metadata,
        Some(primary_extent),
        context.policy.max_width.unwrap_or(usize::MAX),
        context,
    )?;
    finalize_fallback(
        family,
        Some(primary_extent),
        candidate,
        Lossiness::PresentationOnly,
        AsciiFallbackReason::PrimaryOverflow,
        context,
    )
}

#[cfg(all(test, any(feature = "diagram-flowchart", feature = "diagram-sequence")))]
fn legacy_semantic_document(
    family: &str,
    model: &AsciiDiagram<'_>,
    metadata: AsciiSourceContext<'_>,
    primary_extent: Option<AsciiExtent>,
    max_width: usize,
    context: OutputBuildContext<'_>,
) -> Result<MeasuredOutput> {
    let OutputBuildContext {
        execution, profile, ..
    } = context;
    preflight_semantic_model(model, metadata, execution)?;
    let mut fallback = SemanticRecordWriter::new(execution, max_width, profile);
    fallback.push(format!("family: {family}"))?;
    let handled = try_write_typed_semantic_document(model, metadata, &mut fallback)?;
    if !handled {
        let projection = semantic_fallback_projection(model, metadata, execution).map_err(
            |error| match error {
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
            },
        )?;
        flatten_serialized_json("model", &projection, &mut fallback)?;
    }
    Ok(fallback.finish())
}

#[allow(
    unused_variables,
    reason = "Minimal feature builds without specialized diagram adapters fall through directly"
)]
#[allow(
    clippy::needless_bool,
    reason = "single-diagram slim feature sets leave only one active cfg branch before Ok(false)"
)]
#[cfg(all(test, any(feature = "diagram-flowchart", feature = "diagram-sequence")))]
fn try_write_typed_semantic_document(
    model: &AsciiDiagram<'_>,
    source: AsciiSourceContext<'_>,
    lines: &mut SemanticRecordWriter<'_>,
) -> Result<bool> {
    #[cfg(any(
        feature = "diagram-flowchart",
        feature = "diagram-state",
        feature = "diagram-swimlane"
    ))]
    if graph::write_if_graph(model, source, lines)? {
        return Ok(true);
    }
    #[cfg(any(feature = "diagram-class", feature = "diagram-er"))]
    if relation::write_if_relation(model, source, lines)? {
        return Ok(true);
    }
    #[cfg(feature = "diagram-packet")]
    if packet::write_if_packet(model, source, lines)? {
        return Ok(true);
    }
    #[cfg(feature = "diagram-pie")]
    if pie::write_if_pie(model, source, lines)? {
        return Ok(true);
    }
    #[cfg(feature = "diagram-usecase")]
    if usecase::write_if_usecase(model, source, lines)? {
        return Ok(true);
    }
    #[cfg(feature = "diagram-block")]
    if block::write_if_block(model, source, lines)? {
        return Ok(true);
    }
    #[cfg(feature = "diagram-agentflow")]
    if agentflow::write_if_agentflow(model, source, lines)? {
        return Ok(true);
    }
    #[cfg(feature = "diagram-architecture")]
    if architecture::write_if_architecture(model, source, lines)? {
        return Ok(true);
    }
    #[cfg(feature = "diagram-requirement")]
    if requirement::write_if_requirement(model, source, lines)? {
        return Ok(true);
    }
    #[cfg(feature = "diagram-c4")]
    if c4::write_if_c4(model, source, lines)? {
        return Ok(true);
    }
    #[cfg(feature = "diagram-zenuml")]
    if zenuml::write_if_zenuml(model, source, lines)? {
        return Ok(true);
    }
    #[cfg(feature = "diagram-gantt")]
    if gantt::write_if_gantt(model, source, lines)? {
        return Ok(true);
    }
    #[cfg(feature = "diagram-git-graph")]
    if git_graph::write_if_git_graph(model, source, lines)? {
        return Ok(true);
    }
    Ok(false)
}

/// Admits authored model and source-config depth before streaming their borrowed fields.
#[cfg(any(
    feature = "diagram-git-graph",
    all(
        test,
        any(
            feature = "diagram-flowchart",
            feature = "diagram-swimlane",
            feature = "diagram-sequence",
            feature = "diagram-architecture",
            feature = "diagram-gantt"
        )
    )
))]
fn preflight_semantic_model(
    model: &AsciiDiagram<'_>,
    source: AsciiSourceContext<'_>,
    execution: AsciiExecution<'_>,
) -> Result<()> {
    execution.checkpoint(OperationPhase::Semantic)?;
    let resources = execution.new_resource_context(OperationPhase::Semantic);
    let complexity = model::complexity(model, &resources)?;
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

#[cfg(test)]
enum SemanticFallbackError {
    Cancelled(merman_model::OperationCancelled),
    Resource(AsciiError),
    Unavailable,
}

#[derive(Serialize)]
#[cfg(all(test, any(feature = "diagram-flowchart", feature = "diagram-sequence")))]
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
#[cfg(all(test, any(feature = "diagram-flowchart", feature = "diagram-sequence")))]
struct SemanticFallbackTag<'a> {
    #[serde(rename = "type")]
    diagram_type: &'a str,
}

#[cfg(all(test, any(feature = "diagram-flowchart", feature = "diagram-sequence")))]
fn semantic_fallback_projection(
    model: &AsciiDiagram<'_>,
    metadata: AsciiSourceContext<'_>,
    execution: AsciiExecution<'_>,
) -> std::result::Result<Vec<u8>, SemanticFallbackError> {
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
#[cfg(test)]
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

#[cfg(test)]
struct BoundedJsonWriter<'a> {
    output: Vec<u8>,
    resources: ResourceContext,
    execution: AsciiExecution<'a>,
    error: Option<AsciiError>,
}

#[cfg(test)]
impl BoundedJsonWriter<'_> {
    fn fail(&mut self, error: AsciiError) -> io::Result<usize> {
        self.error = Some(error);
        Err(io::Error::other(
            "bounded ASCII semantic projection rejected",
        ))
    }
}

#[cfg(test)]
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

#[cfg(test)]
fn map_semantic_fallback_error(error: AsciiError) -> SemanticFallbackError {
    match error {
        AsciiError::Cancelled(cancelled) => SemanticFallbackError::Cancelled(cancelled),
        error @ (AsciiError::ResourceLimitExceeded(_)
        | AsciiError::OperationResourceTerminal(_)
        | AsciiError::AllocationFailed { .. }) => SemanticFallbackError::Resource(error),
        _ => SemanticFallbackError::Unavailable,
    }
}

#[cfg(test)]
struct BoundedPathBuffer {
    buffer: String,
}

#[cfg(test)]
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

    fn push_str(&mut self, chunk: &str, resources: &ResourceContext) -> Result<()> {
        let next_len = self
            .buffer
            .len()
            .checked_add(chunk.len())
            .ok_or_else(|| resources.overflow(AsciiResourceLimitId::MaxOutputBytes))?;
        resources.check(AsciiResourceLimitId::MaxOutputBytes, next_len)?;
        self.buffer
            .try_reserve(chunk.len())
            .map_err(|_| AsciiError::allocation_failed("ascii_semantic_fallback"))?;
        self.buffer.push_str(chunk);
        Ok(())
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
            crate::safe_text::try_write_fmt(format_args!("[{key:?}]"), |chunk| {
                self.push_str(chunk, resources)
            })?;
        } else {
            self.push_str(".", resources)?;
            self.push_str(key, resources)?;
        }
        Ok(saved_len)
    }

    fn push_index(&mut self, index: usize, resources: &ResourceContext) -> Result<usize> {
        let saved_len = self.buffer.len();
        crate::safe_text::try_write_fmt(format_args!("[{index}]"), |chunk| {
            self.push_str(chunk, resources)
        })?;
        Ok(saved_len)
    }
}

#[cfg(any(test, feature = "diagram-packet"))]
#[cfg(test)]
fn flatten_json_value(
    path: &str,
    value: &Value,
    lines: &mut SemanticRecordWriter<'_>,
) -> Result<()> {
    fn visit(
        path: &mut BoundedPathBuffer,
        value: &Value,
        lines: &mut SemanticRecordWriter<'_>,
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
#[cfg(test)]
fn flatten_serialized_json(
    path: &str,
    bytes: &[u8],
    lines: &mut SemanticRecordWriter<'_>,
) -> Result<()> {
    let raw =
        serde_json::from_slice::<&RawValue>(bytes).map_err(|_| AsciiError::UnsupportedFeature {
            diagram_type: "ascii",
            feature: "invalid serialized semantic projection",
        })?;

    fn visit(
        path: &mut BoundedPathBuffer,
        raw: &RawValue,
        lines: &mut SemanticRecordWriter<'_>,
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

#[cfg(test)]
fn reflow_text(
    text: &str,
    max_width: usize,
    profile: TerminalWidthProfile,
    execution: crate::operation::AsciiExecution<'_>,
) -> Result<String> {
    reflow_lines(text.split('\n'), max_width, profile, execution)
}

#[cfg(test)]
fn reflow_lines<'a, I>(
    lines: I,
    max_width: usize,
    profile: TerminalWidthProfile,
    execution: crate::operation::AsciiExecution<'_>,
) -> Result<String>
where
    I: IntoIterator<Item = &'a str>,
{
    let mut writer = SemanticRecordWriter::new(execution, max_width, profile);
    // `split('\n')` deliberately retains trailing empty rows so authored hard breaks and a final
    // newline survive the bounded projection. `str::lines()` would silently erase both.
    for line in lines {
        writer.push_reflowed_line(line)?;
    }
    Ok(writer.finish().into_text())
}

#[cfg(all(test, feature = "diagram-timeline", feature = "diagram-git-graph"))]
#[cfg(test)]
fn capability_for(
    model: &merman_model::presentation::RenderSemanticModel,
) -> Option<crate::AsciiCapability> {
    let diagram_type = merman_model::family::diagram_type_metadata_id(model.kind())?;
    crate::ascii_capabilities()
        .iter()
        .find(|capability| capability.diagram_type == diagram_type)
        .copied()
}

#[cfg(all(test, feature = "diagram-timeline", feature = "diagram-git-graph"))]
#[cfg(test)]
fn projection_for(capability: Option<crate::AsciiCapability>) -> AsciiProjection {
    match capability.map(|capability| capability.primary_projection) {
        Some(crate::AsciiPrimaryProjection::StructuredText) => AsciiProjection::StructuredText,
        _ => AsciiProjection::Diagrammatic,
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

    #[cfg(feature = "diagram-sequence")]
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
            AsciiProjection::Diagrammatic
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
        let mut fallback = SemanticRecordWriter::new(execution, 80, TerminalWidthProfile::Unicode);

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
        let mut fallback = SemanticRecordWriter::new(execution, 80, TerminalWidthProfile::Unicode);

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
            SemanticRecordWriter::new(exact_execution, 80, TerminalWidthProfile::Unicode);

        exact
            .push(authored)
            .expect("the exact normalized output-byte boundary should succeed");
        assert_eq!(exact.finish().into_text(), expected);

        let below_resources = crate::AsciiResourcePolicy::unbounded()
            .with_limit(AsciiResourceLimitId::MaxOutputBytes, expected.len() - 1)
            .expect("positive output-byte limit");
        let below_execution = crate::operation::AsciiExecution::for_test(&below_resources);
        let mut below =
            SemanticRecordWriter::new(below_execution, 80, TerminalWidthProfile::Unicode);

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
        let mut fallback = SemanticRecordWriter::new(execution, 8, TerminalWidthProfile::Unicode);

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
        let exact_bytes = unbounded.text.len();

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
        let mut fallback = SemanticRecordWriter::new(execution, 80, TerminalWidthProfile::Unicode);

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
        let complexity = model::complexity(
            &crate::full_test_support::view(&model),
            &ResourceContext::new(crate::AsciiResourcePolicy::default()),
        )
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
