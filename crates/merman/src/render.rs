//! Canonical source-to-target rendering facade.
//!
//! `Renderer` owns long-lived defaults. Each [`RenderRequest`] owns one operation control and is
//! executed synchronously through the same internal operation runner. Target-specific layout and
//! emission remain private to their adapters.

use crate::operation_runner::Operation;
#[cfg(feature = "svg")]
use crate::operation_runner::OperationExecution;
#[cfg(feature = "svg")]
use crate::theme::{ThemeOutcome, ThemeOutcomeNotice};
use crate::{TerminalDiagnostic, TerminalRuntimePolicyError};
use merman_core::{ParseOptions, SemanticParser};
#[cfg(any(feature = "ascii", feature = "svg"))]
use merman_model::OperationPhase;
#[cfg(all(feature = "ascii", feature = "lean-presentation"))]
use merman_model::presentation::RenderSemanticModel;
use merman_model::{
    OperationCancelled, OperationControl, OperationResourceDomain, OperationResourceOverride,
    OperationResourceProvenance, resources::InputResourcePolicy,
};

#[cfg(feature = "ascii")]
use merman_ascii::{
    AsciiError, AsciiOutput, AsciiRenderOptions, AsciiResourcePolicy, AsciiViewportPolicy,
};
#[cfg(any(
    feature = "png",
    feature = "jpeg",
    feature = "pdf",
    feature = "outlined-svg"
))]
use merman_export::ExportError;
#[cfg(feature = "svg")]
mod document;
#[cfg(any(
    feature = "svg",
    feature = "lean-draw-list",
    feature = "lean-compact-svg"
))]
mod environment;
mod ergonomic;
#[cfg(any(feature = "lean-draw-list", feature = "lean-compact-svg"))]
mod scene;
#[cfg(feature = "lean-compact-svg")]
pub use scene::SceneRequest;
#[cfg(feature = "lean-compact-svg")]
use scene::render_lean_compact_svg_target;
#[cfg(all(feature = "lean-draw-list", not(feature = "native-compact")))]
use scene::{render_draw_list_binary_target, render_draw_list_target};
#[cfg(feature = "svg")]
mod evidence;
#[cfg(any(
    feature = "svg",
    feature = "lean-draw-list",
    feature = "lean-compact-svg"
))]
mod profile;
#[cfg(feature = "svg")]
mod target_admission {
    #[cfg(all(
        feature = "native-compact",
        any(
            feature = "png",
            feature = "jpeg",
            feature = "pdf",
            feature = "outlined-svg"
        )
    ))]
    pub(super) fn compact_export_portability(
        evidence: &RenderEvidence,
    ) -> DocumentPortabilityReport {
        // Compact export has a closed typed vocabulary. The scene seam excludes prepared math
        // requiring an SVG occurrence receipt, and successful encoding validates native resources.
        portability_report(
            evidence,
            None,
            merman_render::svg::StandaloneSvgTerminalStatus::Compatible,
        )
    }

    include!("render/target_admission/mod.rs");
}

#[cfg(any(
    feature = "png",
    feature = "jpeg",
    feature = "pdf",
    feature = "outlined-svg"
))]
pub use document::ExportPreparationStage;
#[cfg(feature = "jpeg")]
pub use document::PreparedJpegExport;
#[cfg(feature = "png")]
pub use document::PreparedPngExport;
#[cfg(any(feature = "png", feature = "jpeg"))]
pub use document::RasterOutput;
#[cfg(feature = "svg")]
use document::finish_standalone_svg_target;
#[cfg(feature = "outlined-svg")]
pub use document::{OutlinedSvgOutput, PreparedOutlinedSvgExport};
#[cfg(feature = "pdf")]
pub use document::{PdfOutput, PreparedPdfExport};
#[cfg(feature = "svg")]
pub use document::{RenderedDocument, SvgOutput};
#[cfg(any(
    feature = "svg",
    feature = "lean-draw-list",
    feature = "lean-compact-svg"
))]
pub use environment::SvgEnvironment;
pub use ergonomic::{LayoutBackend, RendererBuilder, RendererBuilderError};
#[cfg(feature = "native-fonts")]
pub use evidence::NativeFontDiagnostics;
#[cfg(feature = "svg")]
pub use evidence::RenderEvidence;
#[cfg(any(feature = "native-compact", feature = "lean-draw-list"))]
pub use merman_render::draw_list::{DRAW_LIST_SCHEMA_VERSION, DrawList};

/// Identifies the canonical facade path that produced a completed render artifact.
#[cfg(feature = "svg")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum OperationExecutionPath {
    Renderer,
}

#[cfg(feature = "svg")]
impl OperationExecutionPath {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Renderer => "renderer",
        }
    }
}
#[cfg(all(feature = "lean-compact-svg", not(feature = "svg")))]
use merman_render::SvgRenderOptions;
#[cfg(feature = "svg")]
pub use merman_render::svg::SvgOutputProfile;
#[cfg(feature = "svg")]
use merman_render::svg::{SvgDebugOptions, SvgPipeline, SvgRenderOptions};
#[cfg(feature = "svg")]
use merman_render::theme::ThemePortabilityRequirement;
#[cfg(any(
    feature = "svg",
    feature = "lean-draw-list",
    feature = "lean-compact-svg"
))]
use merman_render::{LayoutOptions, ResourceLimitExceeded as SvgResourceLimitExceeded};
#[cfg(feature = "svg")]
pub use profile::SvgProfilePreference;
#[cfg(feature = "svg")]
pub use target_admission::{
    DocumentPortabilityReport, RenderArtifactKind, TargetAdmissionError, TargetAdmissionReason,
    TargetAdmissionReceipt, TargetAdmissionStatus, TargetFontSource,
};

#[cfg(feature = "lean-presentation")]
pub use crate::operation_runner::PresentationArtifact;
pub use crate::operation_runner::SemanticArtifact;
#[cfg(feature = "lean-presentation")]
pub(crate) mod prepared;
#[cfg(feature = "lean-presentation")]
use merman_core::MermaidEngine;
#[cfg(feature = "lean-presentation")]
pub use prepared::{PrepareSourceRequest, PreparedSource};
#[cfg(feature = "lean-presentation")]
use std::sync::OnceLock;

/// Successful SVG layout inspection output.
#[cfg(feature = "svg")]
#[derive(Debug, Clone, PartialEq)]
pub struct SvgLayoutOutput {
    layout: merman_model::ManagedJson,
    gantt_time_axis: Option<merman_render::family::GanttTimeAxisDiagnostics>,
}

#[cfg(feature = "svg")]
impl SvgLayoutOutput {
    /// Writes the projected layout with an encoded-byte budget and cooperative cancellation.
    pub fn write_json_controlled(
        &self,
        writer: impl std::io::Write,
        pretty: bool,
        resources: merman_render::resources::RenderResourcePolicy,
        control: &OperationControl,
    ) -> Result<(), RenderError> {
        merman_render::model::write_layout_snapshot_json(
            &self.layout,
            writer,
            pretty,
            resources,
            control,
        )?;
        Ok(())
    }

    fn new(
        layout: merman_model::ManagedJson,
        gantt_time_axis: Option<merman_render::family::GanttTimeAxisDiagnostics>,
    ) -> Self {
        Self {
            layout,
            gantt_time_axis,
        }
    }

    pub fn layout(&self) -> &merman_model::ManagedJson {
        &self.layout
    }

    pub fn gantt_time_axis_diagnostics(
        &self,
    ) -> Option<merman_render::family::GanttTimeAxisDiagnostics> {
        self.gantt_time_axis
    }

    pub fn into_parts(
        self,
    ) -> (
        merman_model::ManagedJson,
        Option<merman_render::family::GanttTimeAxisDiagnostics>,
    ) {
        (self.layout, self.gantt_time_axis)
    }
}

/// Structured error returned by the canonical rendering facade.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum RenderError {
    #[cfg(any(feature = "svg", feature = "ascii"))]
    #[error(transparent)]
    Theme(#[from] crate::theme::ThemeError),
    #[cfg(feature = "native-fonts")]
    #[error(transparent)]
    NativeFont(#[from] merman_export::NativeFontError),
    #[error("no Mermaid diagram detected")]
    NoDiagram,
    #[error(transparent)]
    Cancelled(#[from] OperationCancelled),
    #[error(transparent)]
    Parse(#[from] TerminalDiagnostic),
    #[error(transparent)]
    RuntimePolicy(#[from] TerminalRuntimePolicyError),
    #[error(transparent)]
    ResourceLimitExceeded(#[from] ResourceLimitExceeded),
    #[cfg(any(
        feature = "svg",
        feature = "lean-draw-list",
        feature = "lean-compact-svg"
    ))]
    #[error(transparent)]
    Svg(merman_render::Error),
    #[cfg(any(
        feature = "svg",
        feature = "lean-draw-list",
        feature = "lean-compact-svg"
    ))]
    #[error(transparent)]
    SvgEnvironment(merman_render::environment::RenderEnvironmentError),
    #[cfg(feature = "svg")]
    #[error(transparent)]
    TargetAdmission(#[from] TargetAdmissionError),
    #[cfg(any(
        feature = "svg",
        feature = "lean-draw-list",
        feature = "lean-compact-svg"
    ))]
    #[error(
        "render target `{target}` does not support RequirePortable because it has no target portability admission"
    )]
    PortabilityUnavailableForTarget { target: &'static str },
    #[cfg(feature = "ascii")]
    #[error(transparent)]
    Ascii(AsciiError),
    #[cfg(any(
        feature = "png",
        feature = "jpeg",
        feature = "pdf",
        feature = "outlined-svg"
    ))]
    #[error(transparent)]
    Export(ExportError),
    #[error("render target is not available in this feature configuration: {0}")]
    UnsupportedTarget(&'static str),
}

impl From<merman_core::Error> for RenderError {
    fn from(error: merman_core::Error) -> Self {
        match error {
            merman_core::Error::OperationCancelled(error) => Self::Cancelled(error),
            merman_core::Error::OperationResourceTerminal(error) => {
                crate::operation_runner::operation_terminal_error(error)
            }
            merman_core::Error::RuntimePolicy(error) => {
                Self::RuntimePolicy(TerminalRuntimePolicyError::from(error))
            }
            error => Self::Parse(TerminalDiagnostic::from(error)),
        }
    }
}

impl From<merman_model::runtime::RuntimePolicyError> for RenderError {
    fn from(error: merman_model::runtime::RuntimePolicyError) -> Self {
        Self::RuntimePolicy(TerminalRuntimePolicyError::from(error))
    }
}

#[cfg(any(
    feature = "svg",
    feature = "lean-draw-list",
    feature = "lean-compact-svg"
))]
impl From<merman_render::Error> for RenderError {
    fn from(error: merman_render::Error) -> Self {
        match error {
            merman_render::Error::Cancelled(cancelled) => Self::Cancelled(cancelled),
            #[cfg(feature = "svg")]
            merman_render::Error::SemanticProjection(error) => {
                let (diagram_type, message) = error.into_parts();
                Self::from(merman_core::Error::diagram_parse_fallback(
                    diagram_type,
                    message,
                ))
            }
            merman_render::Error::PortabilityUnavailableForTarget { target } => {
                Self::PortabilityUnavailableForTarget { target }
            }
            merman_render::Error::ResourceLimitExceeded(resource) => {
                Self::from(ResourceLimitExceeded::from(resource))
            }
            merman_render::Error::OperationResourceTerminal(error) => {
                crate::operation_runner::operation_terminal_error(error)
            }
            other => Self::Svg(other),
        }
    }
}

/// Transport-neutral resource rejection projected by the common facade.
///
/// Target adapters retain their richer policy types internally. Hosts can classify every
/// source, layout, output, ASCII-grid, and export quota through this stable descriptor without
/// matching backend-specific errors.
#[derive(Debug, Clone, Eq, thiserror::Error)]
#[error(
    "resource limit `{id}` exceeded during {phase}: actual={actual} maximum={maximum} cause={cause}{hint}",
    hint = self.recovery_hint()
)]
#[non_exhaustive]
pub struct ResourceLimitExceeded {
    pub id: &'static str,
    pub phase: &'static str,
    pub actual: u64,
    pub maximum: u64,
    pub cause: ResourceLimitCause,
    pub provenance: Option<OperationResourceProvenance>,
    pub(crate) detail_resource: Option<&'static str>,
}

impl PartialEq for ResourceLimitExceeded {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
            && self.phase == other.phase
            && self.actual == other.actual
            && self.maximum == other.maximum
            && self.cause == other.cause
            && self.provenance == other.provenance
    }
}

/// Stable facade-level reason for a resource rejection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResourceLimitCause {
    Ceiling,
    ArithmeticOverflow,
}

impl ResourceLimitCause {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ceiling => "ceiling",
            Self::ArithmeticOverflow => "arithmetic_overflow",
        }
    }
}

impl std::fmt::Display for ResourceLimitCause {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl ResourceLimitExceeded {
    /// Returns the adapter-level native font discovery resource identifier when present.
    #[doc(hidden)]
    #[must_use]
    pub const fn detail_resource(&self) -> Option<&'static str> {
        self.detail_resource
    }

    fn recovery_hint(&self) -> &'static str {
        match (self.id, self.cause) {
            ("native_font_bytes", ResourceLimitCause::Ceiling) => {
                ". Select smaller fonts or increase NativeFontLimits::max_bytes via NativeFontOptions::with_limits before loading fonts."
            }
            ("native_font_measurements", ResourceLimitCause::Ceiling) => {
                "; simplify the diagram or increase NativeFontLimits::max_measurements via NativeFontOptions::with_limits before loading fonts; render resource profiles do not change this limit"
            }
            (id, ResourceLimitCause::Ceiling) => {
                merman_model::operation::resource_limit_recovery_hint(id)
            }
            (_, ResourceLimitCause::ArithmeticOverflow) => "",
        }
    }

    pub(crate) fn from_input(error: merman_model::resources::InputResourceLimitExceeded) -> Self {
        Self {
            id: error.limit,
            phase: error.phase.as_str(),
            actual: error.actual as u64,
            maximum: error.max as u64,
            cause: ResourceLimitCause::Ceiling,
            provenance: Some(OperationResourceProvenance::new(
                OperationResourceDomain::Input,
                Some(error.profile),
                error
                    .explicit_overrides
                    .into_iter()
                    .map(|override_| OperationResourceOverride {
                        id: override_.id.as_str(),
                        value: override_.value as u64,
                    }),
            )),
            detail_resource: None,
        }
    }

    #[cfg(feature = "ascii")]
    fn from_ascii(error: merman_ascii::AsciiResourceLimitExceeded) -> Self {
        Self {
            id: error.limit.as_str(),
            phase: error.phase().as_str(),
            actual: error.actual as u64,
            maximum: error.max as u64,
            cause: match error.cause {
                merman_ascii::AsciiResourceLimitCause::Ceiling => ResourceLimitCause::Ceiling,
                merman_ascii::AsciiResourceLimitCause::ArithmeticOverflow => {
                    ResourceLimitCause::ArithmeticOverflow
                }
                _ => ResourceLimitCause::Ceiling,
            },
            provenance: None,
            detail_resource: None,
        }
    }

    #[cfg(any(
        feature = "svg",
        feature = "lean-draw-list",
        feature = "lean-compact-svg"
    ))]
    fn from_svg(error: SvgResourceLimitExceeded) -> Self {
        Self {
            id: error.limit,
            phase: error.phase.as_str(),
            actual: error.actual as u64,
            maximum: error.max as u64,
            cause: match error.cause {
                merman_render::ResourceLimitCause::Ceiling => ResourceLimitCause::Ceiling,
                merman_render::ResourceLimitCause::ArithmeticOverflow => {
                    ResourceLimitCause::ArithmeticOverflow
                }
                _ => ResourceLimitCause::Ceiling,
            },
            provenance: Some(OperationResourceProvenance::new(
                OperationResourceDomain::Render,
                Some(error.profile),
                error
                    .explicit_overrides
                    .into_iter()
                    .map(|override_| OperationResourceOverride {
                        id: override_.id.as_str(),
                        value: override_.value as u64,
                    }),
            )),
            detail_resource: None,
        }
    }

    #[cfg(any(
        feature = "png",
        feature = "jpeg",
        feature = "pdf",
        feature = "outlined-svg"
    ))]
    fn from_export(
        details: merman_export::ExportResourceLimitDetails,
        provenance: OperationResourceProvenance,
    ) -> Self {
        Self {
            id: details.limit_id,
            phase: details.phase,
            actual: details.actual,
            maximum: details.max,
            cause: match details.cause {
                merman_export::ExportResourceLimitCause::Ceiling => ResourceLimitCause::Ceiling,
                merman_export::ExportResourceLimitCause::ArithmeticOverflow => {
                    ResourceLimitCause::ArithmeticOverflow
                }
                _ => ResourceLimitCause::Ceiling,
            },
            provenance: Some(provenance),
            detail_resource: details.detail_resource,
        }
    }
}

#[cfg(any(
    feature = "svg",
    feature = "lean-draw-list",
    feature = "lean-compact-svg"
))]
impl From<SvgResourceLimitExceeded> for ResourceLimitExceeded {
    fn from(error: SvgResourceLimitExceeded) -> Self {
        Self::from_svg(error)
    }
}

#[cfg(feature = "ascii")]
impl From<AsciiError> for RenderError {
    fn from(error: AsciiError) -> Self {
        match error {
            AsciiError::Cancelled(cancelled) => Self::Cancelled(cancelled),
            AsciiError::ResourceLimitExceeded(resource) => {
                Self::from(ResourceLimitExceeded::from_ascii(resource))
            }
            AsciiError::OperationResourceTerminal(error) => {
                crate::operation_runner::operation_terminal_error(error)
            }
            other => Self::Ascii(other),
        }
    }
}

#[cfg(any(
    feature = "svg",
    feature = "lean-draw-list",
    feature = "lean-compact-svg"
))]
impl From<merman_render::environment::RenderEnvironmentError> for RenderError {
    fn from(error: merman_render::environment::RenderEnvironmentError) -> Self {
        match error {
            merman_render::environment::RenderEnvironmentError::Cancelled(cancelled) => {
                Self::Cancelled(cancelled)
            }
            merman_render::environment::RenderEnvironmentError::Runtime(runtime) => {
                Self::RuntimePolicy(TerminalRuntimePolicyError::from(runtime))
            }
            other => Self::SvgEnvironment(other),
        }
    }
}

#[cfg(feature = "ascii")]
fn map_ascii_error(error: AsciiError) -> RenderError {
    RenderError::from(error)
}

#[cfg(any(
    feature = "png",
    feature = "jpeg",
    feature = "pdf",
    feature = "outlined-svg"
))]
impl From<ExportError> for RenderError {
    fn from(error: ExportError) -> Self {
        match error.into_operation_terminal() {
            Ok(terminal) => crate::operation_runner::operation_terminal_error(terminal),
            Err(other) => match other.resource_limit_details() {
                Some(details) => match other.resource_limit_provenance() {
                    Some(provenance) => {
                        Self::from(ResourceLimitExceeded::from_export(details, provenance))
                    }
                    None => Self::Export(other),
                },
                None => Self::Export(other),
            },
        }
    }
}

#[cfg(any(
    feature = "png",
    feature = "jpeg",
    feature = "pdf",
    feature = "outlined-svg"
))]
fn map_export_error(error: ExportError) -> RenderError {
    RenderError::from(error)
}

/// Target request for the canonical facade.
///
/// The semantic target is available in every feature configuration. SVG, ASCII, and terminal
/// export variants are feature-gated leaves of the same dispatch seam.
// Keep the request enum by-value: callers construct a single target request directly and the
// feature-gated variants already own their complete render policy. Boxing only the ASCII leaf
// would make the public constructors inconsistent without reducing the actual render payload.
#[allow(
    clippy::large_enum_variant,
    reason = "Public request enum keeps target variants by value for consistent caller ergonomics."
)]
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum RenderTarget {
    Semantic,
    #[cfg(feature = "lean-presentation")]
    Presentation,
    #[cfg(feature = "svg")]
    Svg(SvgRequest),
    #[cfg(any(feature = "native-compact", feature = "lean-draw-list"))]
    DrawListJson(DrawListRequest),
    #[cfg(any(feature = "native-compact", feature = "lean-draw-list"))]
    DrawListBinary(DrawListRequest),
    #[cfg(feature = "lean-compact-svg")]
    CompactSvg(SceneRequest),
    #[cfg(feature = "svg")]
    Document(SvgRequest),
    #[cfg(feature = "svg")]
    /// Emits versioned layout geometry.
    LayoutJson(SvgRequest),
    #[cfg(feature = "svg")]
    /// Emits geometry, metadata, compatibility semantics, and effective configuration.
    LayoutSnapshot(SvgRequest),
    #[cfg(feature = "svg")]
    EdgeGeometryJson(SvgRequest),
    #[cfg(feature = "svg")]
    /// Plans layout and session requirements. A plan can be returned with missing capabilities.
    SvgPlan(SvgRequest),
    #[cfg(feature = "ascii")]
    Ascii(AsciiRequest),
    #[cfg(feature = "png")]
    Png(PngRequest),
    #[cfg(feature = "jpeg")]
    Jpeg(JpegRequest),
    #[cfg(feature = "pdf")]
    Pdf(PdfRequest),
    #[cfg(feature = "outlined-svg")]
    OutlinedSvg(OutlinedSvgRequest),
}

impl RenderTarget {
    #[cfg(feature = "svg")]
    fn svg_request_mut(&mut self) -> Option<&mut SvgRequest> {
        match self {
            Self::Svg(request)
            | Self::Document(request)
            | Self::LayoutJson(request)
            | Self::LayoutSnapshot(request)
            | Self::EdgeGeometryJson(request)
            | Self::SvgPlan(request) => Some(request),
            #[cfg(feature = "png")]
            Self::Png(request) => Some(&mut request.svg),
            #[cfg(feature = "jpeg")]
            Self::Jpeg(request) => Some(&mut request.svg),
            #[cfg(feature = "pdf")]
            Self::Pdf(request) => Some(&mut request.svg),
            #[cfg(feature = "outlined-svg")]
            Self::OutlinedSvg(request) => Some(&mut request.svg),
            _ => None,
        }
    }

    #[cfg(feature = "native-fonts")]
    fn normalize_native_font_context(self) -> Result<Self, RenderError> {
        match self {
            #[cfg(feature = "png")]
            Self::Png(mut request) => {
                normalize_binary_font_context(
                    &mut request.svg.environment,
                    &mut request.options.font_context,
                )?;
                Ok(Self::Png(request))
            }
            #[cfg(feature = "jpeg")]
            Self::Jpeg(mut request) => {
                normalize_binary_font_context(
                    &mut request.svg.environment,
                    &mut request.options.font_context,
                )?;
                Ok(Self::Jpeg(request))
            }
            #[cfg(feature = "pdf")]
            Self::Pdf(mut request) => {
                normalize_binary_font_context(
                    &mut request.svg.environment,
                    &mut request.options.font_context,
                )?;
                Ok(Self::Pdf(request))
            }
            #[cfg(feature = "outlined-svg")]
            Self::OutlinedSvg(mut request) => {
                normalize_binary_font_context(
                    &mut request.svg.environment,
                    &mut request.options.font_context,
                )?;
                Ok(Self::OutlinedSvg(request))
            }
            other => Ok(other),
        }
    }

    #[cfg(feature = "native-fonts")]
    fn activate_native_font_context(self, control: &OperationControl) -> Self {
        fn activate(environment: &mut SvgEnvironment, control: &OperationControl) {
            if let Some(selected) = environment.selected_native_font_context() {
                *environment = environment
                    .clone()
                    .with_active_native_font_context(selected.for_operation(control));
            }
        }

        match self {
            #[cfg(feature = "svg")]
            Self::Svg(mut request) => {
                activate(&mut request.environment, control);
                Self::Svg(request)
            }
            #[cfg(feature = "svg")]
            Self::Document(mut request) => {
                activate(&mut request.environment, control);
                Self::Document(request)
            }
            #[cfg(feature = "svg")]
            Self::LayoutJson(mut request) => {
                activate(&mut request.environment, control);
                Self::LayoutJson(request)
            }
            #[cfg(feature = "svg")]
            Self::LayoutSnapshot(mut request) => {
                activate(&mut request.environment, control);
                Self::LayoutSnapshot(request)
            }
            #[cfg(feature = "svg")]
            Self::EdgeGeometryJson(mut request) => {
                activate(&mut request.environment, control);
                Self::EdgeGeometryJson(request)
            }
            #[cfg(feature = "svg")]
            Self::SvgPlan(mut request) => {
                activate(&mut request.environment, control);
                Self::SvgPlan(request)
            }
            #[cfg(feature = "png")]
            Self::Png(mut request) => {
                activate(&mut request.svg.environment, control);
                Self::Png(request)
            }
            #[cfg(feature = "jpeg")]
            Self::Jpeg(mut request) => {
                activate(&mut request.svg.environment, control);
                Self::Jpeg(request)
            }
            #[cfg(feature = "pdf")]
            Self::Pdf(mut request) => {
                activate(&mut request.svg.environment, control);
                Self::Pdf(request)
            }
            #[cfg(feature = "outlined-svg")]
            Self::OutlinedSvg(mut request) => {
                activate(&mut request.svg.environment, control);
                Self::OutlinedSvg(request)
            }
            other => other,
        }
    }

    #[cfg(feature = "native-fonts")]
    fn native_font_svg_request_mut(&mut self) -> Option<&mut SvgRequest> {
        let request = match self {
            Self::Svg(request)
            | Self::Document(request)
            | Self::LayoutJson(request)
            | Self::LayoutSnapshot(request)
            | Self::EdgeGeometryJson(request)
            | Self::SvgPlan(request) => request,
            #[cfg(feature = "png")]
            Self::Png(request) => &mut request.svg,
            #[cfg(feature = "jpeg")]
            Self::Jpeg(request) => &mut request.svg,
            #[cfg(feature = "pdf")]
            Self::Pdf(request) => &mut request.svg,
            #[cfg(feature = "outlined-svg")]
            Self::OutlinedSvg(request) => &mut request.svg,
            _ => return None,
        };
        request.environment.native_fonts.as_ref()?;
        request
            .environment
            .native_font_fallback_reason
            .is_none()
            .then_some(request)
    }

    #[cfg(any(feature = "lean-draw-list", feature = "lean-compact-svg"))]
    fn uses_lean_scene_defaults(&self) -> bool {
        match self {
            #[cfg(feature = "lean-compact-svg")]
            Self::CompactSvg(_) => true,
            #[cfg(all(feature = "lean-draw-list", not(feature = "native-compact")))]
            Self::DrawListJson(_) | Self::DrawListBinary(_) => true,
            // Prepared sources in a lean-only build use the same appearance as direct output.
            #[cfg(not(feature = "presentation"))]
            Self::Presentation => true,
            _ => false,
        }
    }

    #[cfg(feature = "lean-presentation")]
    fn svg_input_resource_policy(&self) -> Option<InputResourcePolicy> {
        #[cfg(feature = "svg")]
        let input_policy =
            |request: &SvgRequest| *request.environment.resource_policy().input_policy();
        match self {
            Self::Semantic => None,
            #[cfg(feature = "lean-presentation")]
            Self::Presentation => None,
            #[cfg(feature = "ascii")]
            Self::Ascii(_) => None,
            #[cfg(feature = "svg")]
            Self::Svg(request)
            | Self::Document(request)
            | Self::LayoutJson(request)
            | Self::LayoutSnapshot(request)
            | Self::EdgeGeometryJson(request)
            | Self::SvgPlan(request) => Some(input_policy(request)),
            #[cfg(any(feature = "native-compact", feature = "lean-draw-list"))]
            Self::DrawListJson(request) | Self::DrawListBinary(request) => {
                Some(*request.environment.resource_policy().input_policy())
            }
            #[cfg(feature = "lean-compact-svg")]
            Self::CompactSvg(request) => {
                Some(*request.environment.resource_policy().input_policy())
            }
            #[cfg(feature = "png")]
            Self::Png(request) => Some(input_policy(&request.svg)),
            #[cfg(feature = "jpeg")]
            Self::Jpeg(request) => Some(input_policy(&request.svg)),
            #[cfg(feature = "pdf")]
            Self::Pdf(request) => Some(input_policy(&request.svg)),
            #[cfg(feature = "outlined-svg")]
            Self::OutlinedSvg(request) => Some(input_policy(&request.svg)),
        }
    }
}

#[cfg(all(
    feature = "native-fonts",
    any(
        feature = "png",
        feature = "jpeg",
        feature = "pdf",
        feature = "outlined-svg"
    )
))]
fn normalize_binary_font_context(
    environment: &mut SvgEnvironment,
    painting: &mut Option<merman_export::NativeFontContext>,
) -> Result<(), RenderError> {
    let measurement = if environment.text_measurement_is_default {
        environment::NativeFontMeasurementState::Default
    } else {
        environment::NativeFontMeasurementState::Explicit
    };
    let context = environment::resolve_native_font_context(
        environment.native_fonts.as_ref(),
        painting.as_ref(),
        measurement,
    )?;
    if environment.native_fonts.is_none()
        && let Some(context) = &context
    {
        *environment = environment
            .clone()
            .with_native_font_context(context.clone())?;
    }
    *painting = context;
    Ok(())
}

/// Target-local configuration for SVG, layout, and SVG-backed export operations.
#[cfg(feature = "svg")]
#[derive(Debug, Clone)]
pub struct SvgRequest {
    /// Host services (theme, fonts, text measurement, capability/resource policy).
    pub environment: SvgEnvironment,
    /// Layout algorithm, spacing, viewport, and responsive adaptation options.
    pub layout: LayoutOptions,
    /// SVG output styling, accessibility metadata, and markup options.
    pub options: SvgRenderOptions,
    /// Optional SVG debug overlay instrumentation.
    pub debug: SvgDebugOptions,
    /// Optional explicit SVG postprocessing pipeline (for example resvg-safe finalization).
    pub pipeline: Option<SvgPipeline>,
    /// Selects the standalone SVG producer or the preferred terminal export projection.
    ///
    /// Direct assignment of `NativeCompact` selects Compact. Assigning `MermaidV12Parity`
    /// preserves Auto only if the request already uses Auto. Use [`Self::with_output_profile`]
    /// for explicit Parity or [`Self::with_auto_output_profile`] to restore Auto.
    pub output_profile: SvgOutputProfile,
}

#[cfg(feature = "svg")]
impl Default for SvgRequest {
    fn default() -> Self {
        Self::for_environment(SvgEnvironment::deterministic())
    }
}

#[cfg(feature = "svg")]
impl SvgRequest {
    fn for_environment(environment: SvgEnvironment) -> Self {
        Self {
            environment,
            layout: LayoutOptions::headless_svg_defaults(),
            options: SvgRenderOptions::default(),
            debug: SvgDebugOptions::default(),
            pipeline: None,
            output_profile: SvgOutputProfile::default(),
        }
    }

    /// Selects the SVG generation and postprocessing pipeline for this request.
    pub fn with_pipeline(mut self, pipeline: SvgPipeline) -> Self {
        self.pipeline = Some(pipeline);
        self.environment.export_pipeline_is_default = false;
        self
    }

    /// Supplies the default terminal SVG fallback pipeline while allowing direct paint.
    /// Hosts should use this only for a pipeline they would otherwise apply implicitly.
    #[doc(hidden)]
    pub fn with_export_fallback_pipeline(mut self, pipeline: SvgPipeline) -> Self {
        self.pipeline = Some(pipeline);
        self.environment.export_pipeline_is_default = true;
        self
    }

    /// Starts a fresh request using the environment's Shoal and SVG profile preferences.
    /// Layout options, rendering options, and pipeline start at their defaults.
    pub fn from_environment(mut environment: SvgEnvironment) -> Self {
        environment.projected_config = None;
        environment.export_pipeline_is_default = false;
        let profile = environment.output_profile_selection;
        let mut request = Self::for_environment(environment);
        if profile == SvgProfilePreference::Compact {
            request.output_profile = SvgOutputProfile::NativeCompact;
        }
        request
    }

    /// Reports the request preference before family, site, and source layout selection.
    pub fn prefers_shoal_layout(&self) -> bool {
        self.environment
            .prefer_shoal_layout
            .unwrap_or_else(environment::default_prefer_shoal_layout)
    }

    /// Replaces host services while retaining this request's Shoal preference, SVG profile,
    /// pipeline, and layout options. Use [`Self::from_environment`] to inherit preferences
    /// from the supplied environment instead.
    pub fn with_environment(mut self, mut environment: SvgEnvironment) -> Self {
        environment.output_profile_selection = self.profile_preference();
        environment.prefer_shoal_layout = self.environment.prefer_shoal_layout;
        environment.export_pipeline_is_default = self.environment.export_pipeline_is_default;
        environment.projected_config = None;
        self.environment = environment;
        self
    }

    /// Sets the layout and viewport options.
    pub fn with_layout(mut self, layout: LayoutOptions) -> Self {
        self.layout = layout;
        self
    }

    /// Sets the SVG rendering options.
    pub fn with_options(mut self, options: SvgRenderOptions) -> Self {
        self.options = options;
        self
    }

    /// Selects the graphical output profile. Layout-only targets ignore this setting.
    ///
    /// This clears Auto. Explicit `MermaidV12Parity` requires `parity-svg`. Keep Auto for
    /// ordinary PNG, JPEG and PDF exports so eligible scenes can use `DirectPaint`.
    pub fn with_output_profile(mut self, profile: SvgOutputProfile) -> Self {
        self.output_profile = profile;
        self.environment.output_profile_selection = profile.into();
        self
    }

    /// Prefers compact native SVG with compatible unowned defaults, and uses Mermaid parity
    /// when compact admission is unavailable. Terminal exports prefer direct paint.
    pub fn with_auto_output_profile(mut self) -> Self {
        self.output_profile = SvgOutputProfile::MermaidV12Parity;
        self.environment.output_profile_selection = profile::SvgProfilePreference::Auto;
        self
    }

    /// Controls whether supported families prefer Shoal when no layout is authored.
    pub fn with_prefer_shoal_layout(mut self, prefer: bool) -> Self {
        self.environment.prefer_shoal_layout = Some(prefer);
        self
    }

    /// Prefers Shoal for families accepting it, subject to compiled capabilities and explicit config.
    #[doc(hidden)]
    pub fn with_preferred_shoal_layout(self) -> Self {
        self.with_prefer_shoal_layout(true)
    }

    /// Selects a native theme for this graphical target, including prepared-source renders.
    pub fn with_native_theme(mut self, theme: crate::theme::ThemeSelection) -> Self {
        self.environment.native_theme = Some(theme);
        self
    }

    /// Replaces the canvas base in both native and Mermaid rendering.
    pub fn with_background(mut self, color: crate::theme::Color) -> Self {
        self.environment.background = Some(color);
        self
    }
}

/// Layout and rendering inputs for a native DrawList render.
///
/// The compact family renderer determines viewport bounds and padding.
#[cfg(any(feature = "native-compact", feature = "lean-draw-list"))]
#[derive(Debug, Clone)]
pub struct DrawListRequest {
    /// Host services, theme selection, DrawList options, and resource limits.
    pub environment: SvgEnvironment,
    /// Layout algorithm, spacing, and viewport options.
    pub layout: LayoutOptions,
}

#[cfg(any(feature = "native-compact", feature = "lean-draw-list"))]
impl Default for DrawListRequest {
    fn default() -> Self {
        Self {
            environment: SvgEnvironment::default(),
            layout: LayoutOptions::headless_svg_defaults(),
        }
    }
}

#[cfg(all(
    feature = "svg",
    any(feature = "native-compact", feature = "lean-draw-list")
))]
impl From<SvgRequest> for DrawListRequest {
    fn from(request: SvgRequest) -> Self {
        let mut environment = request.environment;
        #[cfg(feature = "native-compact")]
        if let Some(pipeline) = request.pipeline {
            environment.draw_list_math_fallback = pipeline.native_math_fallback_policy();
        }
        Self {
            environment,
            layout: request.layout,
        }
    }
}

#[cfg(any(feature = "native-compact", feature = "lean-draw-list"))]
impl DrawListRequest {
    /// Selects the DrawList projection options.
    pub fn with_options(mut self, options: crate::draw_list::DrawListOptions) -> Self {
        self.environment.draw_list_options = options;
        self
    }

    /// Bakes endpoint markers and edge overlays into ordinary paths when enabled.
    pub fn with_expand_markers(mut self, expand_markers: bool) -> Self {
        self.environment.draw_list_options.expand_markers = expand_markers;
        self
    }

    /// Returns whether endpoint markers and edge overlays will be expanded into plain paths.
    pub const fn expand_markers(&self) -> bool {
        self.environment.draw_list_options.expand_markers
    }

    /// Selects the fallback policy for native math projection.
    #[cfg(feature = "native-compact")]
    pub fn with_native_math_fallback(
        mut self,
        policy: crate::svg::NativeMathFallbackPolicy,
    ) -> Self {
        self.environment.draw_list_math_fallback = policy;
        self
    }

    /// Returns the configured fallback policy for native math labels.
    #[cfg(feature = "native-compact")]
    pub const fn native_math_fallback(&self) -> crate::svg::NativeMathFallbackPolicy {
        self.environment.draw_list_math_fallback
    }

    /// Selects a native theme for the drawing.
    #[cfg(feature = "svg")]
    pub fn with_native_theme(mut self, theme: crate::theme::ThemeSelection) -> Self {
        self.environment.native_theme = Some(theme);
        self
    }

    /// Overrides the canvas background.
    pub fn with_background(mut self, color: merman_render::theme::Color) -> Self {
        self.environment.background = Some(color);
        self
    }

    #[cfg(feature = "native-compact")]
    fn into_compact_request(self) -> SvgRequest {
        let mut request = SvgRequest::for_environment(self.environment)
            .with_output_profile(SvgOutputProfile::NativeCompact);
        request.layout = self.layout;
        request
    }
}

#[cfg(feature = "ascii")]
/// Target-local configuration for one ASCII render operation.
///
/// Presentation and family layout settings remain reusable in `options`; resource budgets belong
/// to this request and are passed unchanged to the model backend.
#[derive(Debug, Clone, Default)]
pub struct AsciiRequest {
    pub options: AsciiRenderOptions,
    pub resources: AsciiResourcePolicy,
    pub viewport: AsciiViewportPolicy,
    /// Native palette selection for colored output.
    pub native_theme: Option<crate::theme::ThemeSelection>,
}

#[cfg(feature = "ascii")]
impl AsciiRequest {
    /// Projects the native theme into the terminal palette when color is enabled.
    pub fn with_native_theme(mut self, theme: crate::theme::ThemeSelection) -> Self {
        self.native_theme = Some(theme);
        self
    }

    fn apply_palette_with_outcome(
        &mut self,
        config: &merman_model::MermaidConfig,
        effective_config: &merman_model::MermaidConfig,
        diagram_type: &str,
    ) -> Result<Option<crate::theme::ThemeOutcome>, RenderError> {
        use merman_ascii::AsciiColorTheme;

        if self.options.color_mode == merman_ascii::AsciiColorMode::Plain
            || self.options.has_explicit_color_theme()
        {
            return Ok(None);
        }

        if let Some(selection) = &self.native_theme {
            if let Some(theme) = selection.resolve(config, diagram_type)? {
                let family = merman_model::family::diagram_type_presentation_family_id(
                    diagram_type,
                    effective_config.get_str("layout"),
                );
                let background = selection.background();
                self.options.color_theme = match family {
                    Some(family) => AsciiColorTheme::from_family_with_background(
                        theme.family(family.as_str()),
                        theme.appearance(),
                        background,
                    ),
                    None => AsciiColorTheme::from_resolved_with_background(&theme, background),
                };
                return Ok(Some(selection.outcome(Some(&theme))));
            }
            if let Some(mermaid_palette) = AsciiColorTheme::from_mermaid_config(effective_config)
                .or_else(|| AsciiColorTheme::from_mermaid_config(config))
            {
                self.options.color_theme = mermaid_palette;
            }
            return Ok(Some(selection.outcome(None)));
        }

        if let Some(mermaid_palette) = AsciiColorTheme::from_mermaid_config(effective_config)
            .or_else(|| AsciiColorTheme::from_mermaid_config(config))
        {
            self.options.color_theme = mermaid_palette;
        }
        Ok(None)
    }
}

/// Combined SVG render and raster encoding request for PNG output.
#[cfg(feature = "png")]
#[derive(Debug, Clone, Default)]
pub struct PngRequest {
    /// Upstream SVG generation and layout settings.
    pub svg: SvgRequest,
    /// Raster scaling, matte, font, and size-limit options.
    pub options: merman_export::RasterOptions,
}

#[cfg(feature = "png")]
impl PngRequest {
    /// Sets the layout and SVG generation request.
    pub fn with_svg(mut self, svg: SvgRequest) -> Self {
        self.svg = svg;
        self
    }

    /// Sets the raster export options.
    pub fn with_options(mut self, options: merman_export::RasterOptions) -> Self {
        self.options = options;
        self
    }
}

/// Combined SVG render and raster encoding request for JPEG output.
#[cfg(feature = "jpeg")]
#[derive(Debug, Clone, Default)]
pub struct JpegRequest {
    /// Upstream SVG generation and layout settings.
    pub svg: SvgRequest,
    /// Raster scaling, opaque matte, JPEG quality, font, and size-limit options.
    pub options: merman_export::RasterOptions,
}

#[cfg(feature = "jpeg")]
impl JpegRequest {
    /// Sets the layout and SVG generation request.
    pub fn with_svg(mut self, svg: SvgRequest) -> Self {
        self.svg = svg;
        self
    }

    /// Sets the raster export options.
    pub fn with_options(mut self, options: merman_export::RasterOptions) -> Self {
        self.options = options;
        self
    }
}

/// Combined SVG render and vector PDF export request.
#[cfg(feature = "pdf")]
#[derive(Debug, Clone, Default)]
pub struct PdfRequest {
    /// Upstream SVG generation and layout settings.
    pub svg: SvgRequest,
    /// Page sizing, page paint, filter scaling, font, and conversion limits.
    pub options: merman_export::PdfOptions,
}

#[cfg(feature = "pdf")]
impl PdfRequest {
    /// Sets the layout and SVG generation request.
    pub fn with_svg(mut self, svg: SvgRequest) -> Self {
        self.svg = svg;
        self
    }

    /// Sets the page and PDF export options.
    pub fn with_options(mut self, options: merman_export::PdfOptions) -> Self {
        self.options = options;
        self
    }
}

/// Combined SVG render and glyph-outlined SVG serialization request.
#[cfg(feature = "outlined-svg")]
#[derive(Debug, Clone, Default)]
pub struct OutlinedSvgRequest {
    /// Upstream SVG generation and layout settings.
    pub svg: SvgRequest,
    /// Precision, matte, font, and conversion limits for outlined SVG serialization.
    pub options: merman_export::OutlinedSvgOptions,
}

#[cfg(feature = "outlined-svg")]
impl OutlinedSvgRequest {
    /// Sets the layout and SVG generation request.
    pub fn with_svg(mut self, svg: SvgRequest) -> Self {
        self.svg = svg;
        self
    }

    /// Sets the outlining and serialization options.
    pub fn with_options(mut self, options: merman_export::OutlinedSvgOptions) -> Self {
        self.options = options;
        self
    }
}

/// One source-to-target request. The control is cloneable so a host can retain a handle and cancel
/// the synchronous worker from another task or thread.
#[derive(Debug, Clone)]
pub struct RenderRequest<'a> {
    source: &'a str,
    target: RenderTarget,
    control: OperationControl,
    parse_options: Option<ParseOptions>,
    resources: Option<InputResourcePolicy>,
    allow_missing_diagram: bool,
}

impl<'a> RenderRequest<'a> {
    /// Creates a typed operation request that inherits the renderer's parse defaults.
    ///
    /// Input limits come from an explicit request override, then an explicit renderer policy,
    /// then a graphical target's SVG environment, or otherwise the renderer's default policy.
    pub fn new(source: &'a str, target: RenderTarget, control: OperationControl) -> Self {
        Self {
            source,
            target,
            control,
            parse_options: None,
            resources: None,
            allow_missing_diagram: false,
        }
    }

    pub fn semantic(source: &'a str, control: OperationControl) -> Self {
        Self::new(source, RenderTarget::Semantic, control)
    }

    /// Selects full Mermaid presentation and its explicit handoff APIs.
    #[cfg(feature = "lean-presentation")]
    pub fn presentation(source: &'a str, control: OperationControl) -> Self {
        Self::new(source, RenderTarget::Presentation, control)
    }

    #[cfg(feature = "svg")]
    pub fn svg(source: &'a str, control: OperationControl, request: SvgRequest) -> Self {
        Self::new(source, RenderTarget::Svg(request), control)
    }

    /// Requests bounded DrawList JSON for an admitted compact diagram.
    #[cfg(any(feature = "native-compact", feature = "lean-draw-list"))]
    pub fn draw_list_json(
        source: &'a str,
        control: OperationControl,
        request: DrawListRequest,
    ) -> Self {
        Self::new(source, RenderTarget::DrawListJson(request), control)
    }

    /// Requests bounded DrawListBin v1 (`MDLB`) bytes for an admitted compact diagram.
    #[cfg(any(feature = "native-compact", feature = "lean-draw-list"))]
    pub fn draw_list_binary(
        source: &'a str,
        control: OperationControl,
        request: DrawListRequest,
    ) -> Self {
        Self::new(source, RenderTarget::DrawListBinary(request), control)
    }

    /// Requests one completed graphical document that can project every enabled native target.
    #[cfg(feature = "svg")]
    pub fn document(source: &'a str, control: OperationControl, request: SvgRequest) -> Self {
        Self::new(source, RenderTarget::Document(request), control)
    }

    #[cfg(feature = "svg")]
    /// Requests the versioned geometry response.
    pub fn layout_json(source: &'a str, control: OperationControl, request: SvgRequest) -> Self {
        Self::new(source, RenderTarget::LayoutJson(request), control)
    }

    #[cfg(feature = "svg")]
    /// Requests the full layout snapshot, including compatibility semantics and configuration.
    pub fn layout_snapshot(
        source: &'a str,
        control: OperationControl,
        request: SvgRequest,
    ) -> Self {
        Self::new(source, RenderTarget::LayoutSnapshot(request), control)
    }

    #[cfg(feature = "svg")]
    pub fn edge_geometry_json(
        source: &'a str,
        control: OperationControl,
        request: SvgRequest,
    ) -> Self {
        Self::new(source, RenderTarget::EdgeGeometryJson(request), control)
    }

    #[cfg(feature = "svg")]
    pub fn svg_plan(source: &'a str, control: OperationControl, request: SvgRequest) -> Self {
        Self::new(source, RenderTarget::SvgPlan(request), control)
    }

    #[cfg(feature = "ascii")]
    pub fn ascii(source: &'a str, control: OperationControl, request: AsciiRequest) -> Self {
        Self::new(source, RenderTarget::Ascii(request), control)
    }

    #[cfg(feature = "png")]
    pub fn png(source: &'a str, control: OperationControl, request: PngRequest) -> Self {
        Self::new(source, RenderTarget::Png(request), control)
    }

    #[cfg(feature = "jpeg")]
    pub fn jpeg(source: &'a str, control: OperationControl, request: JpegRequest) -> Self {
        Self::new(source, RenderTarget::Jpeg(request), control)
    }

    #[cfg(feature = "pdf")]
    pub fn pdf(source: &'a str, control: OperationControl, request: PdfRequest) -> Self {
        Self::new(source, RenderTarget::Pdf(request), control)
    }

    #[cfg(feature = "outlined-svg")]
    pub fn outlined_svg(
        source: &'a str,
        control: OperationControl,
        request: OutlinedSvgRequest,
    ) -> Self {
        Self::new(source, RenderTarget::OutlinedSvg(request), control)
    }

    pub fn with_parse_options(mut self, parse_options: ParseOptions) -> Self {
        self.parse_options = Some(parse_options);
        self
    }

    /// Overrides input admission for this operation, ahead of renderer and target policies.
    /// Target-local layout and output limits remain unchanged.
    pub fn with_resource_policy(mut self, resources: InputResourcePolicy) -> Self {
        self.resources = Some(resources);
        self
    }

    /// Selects a native theme for the graphical or terminal target.
    #[cfg(any(feature = "svg", feature = "ascii"))]
    pub fn with_native_theme(mut self, theme: crate::theme::ThemeSelection) -> Self {
        #[cfg(all(
            feature = "svg",
            any(feature = "native-compact", feature = "lean-draw-list")
        ))]
        if let RenderTarget::DrawListJson(request) | RenderTarget::DrawListBinary(request) =
            &mut self.target
        {
            request.environment.native_theme = Some(theme);
            return self;
        }
        #[cfg(feature = "svg")]
        if let Some(request) = self.target.svg_request_mut() {
            request.environment.native_theme = Some(theme);
            return self;
        }
        #[cfg(feature = "ascii")]
        if let RenderTarget::Ascii(request) = &mut self.target {
            request.native_theme = Some(theme);
        }
        self
    }
}

/// Successful output from a canonical request.
#[derive(Debug)]
#[non_exhaustive]
#[allow(
    clippy::large_enum_variant,
    reason = "Output variants preserve typed ownership of target-specific render artifacts."
)]
pub enum RenderOutput {
    Semantic(Option<SemanticArtifact>),
    #[cfg(feature = "lean-presentation")]
    Presentation(Option<PresentationArtifact>),
    #[cfg(feature = "svg")]
    Svg(Option<SvgOutput>),
    #[cfg(any(feature = "native-compact", feature = "lean-draw-list"))]
    DrawListJson(Option<String>),
    #[cfg(any(feature = "native-compact", feature = "lean-draw-list"))]
    DrawListBinary(Option<Vec<u8>>),
    #[cfg(feature = "lean-compact-svg")]
    CompactSvg(Option<String>),
    #[cfg(feature = "svg")]
    Document(Option<RenderedDocument>),
    #[cfg(feature = "svg")]
    LayoutJson(Option<SvgLayoutOutput>),
    #[cfg(feature = "svg")]
    EdgeGeometryJson(Option<merman_render::model::EdgePaintGeometryOutput>),
    #[cfg(feature = "svg")]
    /// Check the plan's `is_ready()` and `missing_capabilities()` before rendering.
    /// Readiness covers session requirements only. Model validation, SVG producer
    /// admission, and resource limits can still fail during rendering.
    SvgPlan(Option<merman_render::family::RenderCapabilityPlan>),
    #[cfg(feature = "ascii")]
    Ascii(Option<AsciiOutput>),
    #[cfg(feature = "png")]
    Png(Option<RasterOutput>),
    #[cfg(feature = "jpeg")]
    Jpeg(Option<RasterOutput>),
    #[cfg(feature = "pdf")]
    Pdf(Option<PdfOutput>),
    #[cfg(feature = "outlined-svg")]
    OutlinedSvg(Option<OutlinedSvgOutput>),
}

/// Long-lived renderer defaults and host-independent engine configuration.
#[derive(Debug, Clone)]
pub struct Renderer {
    parser: SemanticParser,
    #[cfg(feature = "lean-presentation")]
    presentation_engine: PresentationEngineSource,
    #[cfg(any(feature = "lean-draw-list", feature = "lean-compact-svg"))]
    scene_engine: OnceLock<MermaidEngine>,
    parse_options: ParseOptions,
    resources: InputResourcePolicy,
    resources_explicit: bool,
    #[cfg(any(
        feature = "svg",
        feature = "ascii",
        feature = "lean-draw-list",
        feature = "lean-compact-svg"
    ))]
    ergonomic_defaults: Option<std::sync::Arc<ergonomic::ErgonomicDefaults>>,
}

#[cfg(feature = "lean-presentation")]
#[derive(Debug, Clone)]
enum PresentationEngineSource {
    Inherited(OnceLock<MermaidEngine>),
    Explicit(MermaidEngine),
}

impl Default for Renderer {
    fn default() -> Self {
        Self {
            parser: SemanticParser::new(),
            #[cfg(feature = "lean-presentation")]
            presentation_engine: PresentationEngineSource::Inherited(OnceLock::new()),
            #[cfg(any(feature = "lean-draw-list", feature = "lean-compact-svg"))]
            scene_engine: OnceLock::new(),
            parse_options: ParseOptions::default(),
            resources: InputResourcePolicy::default(),
            resources_explicit: false,
            #[cfg(any(
                feature = "svg",
                feature = "ascii",
                feature = "lean-draw-list",
                feature = "lean-compact-svg"
            ))]
            ergonomic_defaults: None,
        }
    }
}

impl Renderer {
    /// Creates a deterministic renderer with Mermaid 13 input semantics and bounded resources.
    /// With default features, eligible families prefer Shoal and Auto selects `NativeCompact`
    /// SVG for plain diagrams.
    pub fn new() -> Self {
        Self::default()
    }

    /// Selects the canonical parser used by semantic and terminal operations.
    /// Inherited presentation defaults follow the new parser even after earlier full operations.
    /// Full-only adapters installed with `with_presentation_engine` are independent.
    pub fn with_semantic_parser(mut self, parser: SemanticParser) -> Self {
        self.parser = parser;
        #[cfg(any(feature = "lean-draw-list", feature = "lean-compact-svg"))]
        {
            self.scene_engine = OnceLock::new();
        }
        #[cfg(feature = "lean-presentation")]
        if matches!(
            self.presentation_engine,
            PresentationEngineSource::Inherited(_)
        ) {
            self.presentation_engine = PresentationEngineSource::Inherited(OnceLock::new());
        }
        self
    }

    /// Installs a full-only Mermaid engine, including its custom adapters and configuration.
    /// This replaces the inherited presentation engine, including builder site layout and
    /// compatibility settings. Configure those on the supplied engine as needed. Semantic
    /// and ASCII requests continue to use the canonical parser. Target defaults still apply.
    #[cfg(feature = "lean-presentation")]
    pub fn with_presentation_engine(mut self, engine: MermaidEngine) -> Self {
        self.presentation_engine = PresentationEngineSource::Explicit(engine);
        #[cfg(any(feature = "lean-draw-list", feature = "lean-compact-svg"))]
        {
            self.scene_engine = OnceLock::new();
        }
        self
    }

    pub fn with_runtime_policy(mut self, policy: merman_model::runtime::RuntimePolicy) -> Self {
        self.parser = self.parser.with_runtime_policy(policy.clone());
        #[cfg(any(feature = "lean-draw-list", feature = "lean-compact-svg"))]
        {
            self.scene_engine = OnceLock::new();
        }
        #[cfg(feature = "lean-presentation")]
        match &mut self.presentation_engine {
            PresentationEngineSource::Inherited(cache) => {
                if let Some(engine) = cache.get_mut() {
                    *engine = engine.clone().with_runtime_policy(policy);
                }
            }
            PresentationEngineSource::Explicit(engine) => {
                *engine = engine.clone().with_runtime_policy(policy);
            }
        }
        self
    }

    /// Selects the input semantic compatibility policy (ADR-0107 Layer 0) for semantic and
    /// presentation parsing on this renderer.
    pub fn with_compatibility_policy(
        mut self,
        policy: merman_model::config::CompatibilityPolicy,
    ) -> Self {
        self.parser = self.parser.with_compatibility_policy(policy);
        #[cfg(any(feature = "lean-draw-list", feature = "lean-compact-svg"))]
        {
            self.scene_engine = OnceLock::new();
        }
        #[cfg(feature = "lean-presentation")]
        match &mut self.presentation_engine {
            PresentationEngineSource::Inherited(_) => {
                self.presentation_engine = PresentationEngineSource::Inherited(OnceLock::new());
            }
            PresentationEngineSource::Explicit(engine) => {
                *engine = engine.clone().with_compatibility_policy(policy);
            }
        }
        self
    }

    /// Returns the input semantic compatibility policy configured on this renderer's parser.
    pub const fn compatibility_policy(&self) -> merman_model::config::CompatibilityPolicy {
        self.parser.compatibility_policy()
    }

    #[cfg(any(
        feature = "svg",
        feature = "lean-draw-list",
        feature = "lean-compact-svg"
    ))]
    pub(super) fn graphical_compatibility_policy(
        &self,
    ) -> merman_model::config::CompatibilityPolicy {
        #[cfg(feature = "lean-presentation")]
        if let PresentationEngineSource::Explicit(engine) = &self.presentation_engine {
            return engine.compatibility_policy();
        }
        self.parser.compatibility_policy()
    }

    pub fn with_parse_options(mut self, parse_options: ParseOptions) -> Self {
        self.parse_options = parse_options;
        self
    }

    /// Sets an explicit input policy ahead of graphical targets' SVG environment defaults.
    /// A request's explicit input policy can still override this policy.
    pub fn with_resource_policy(mut self, resources: InputResourcePolicy) -> Self {
        self.resources = resources;
        self.resources_explicit = true;
        self
    }

    pub fn semantic_parser(&self) -> &SemanticParser {
        &self.parser
    }

    /// Initializes full presentation defaults only when a full operation requests them.
    #[cfg(feature = "lean-presentation")]
    pub fn presentation_engine(&self) -> &MermaidEngine {
        match &self.presentation_engine {
            PresentationEngineSource::Explicit(engine) => engine,
            PresentationEngineSource::Inherited(cache) => cache.get_or_init(|| {
                MermaidEngine::new()
                    .with_compatibility_policy(self.parser.compatibility_policy())
                    .with_site_config(
                        merman_core::presentation::SourcePresentationConfig::from_config(
                            self.parser.site_config_overrides().clone(),
                        ),
                    )
                    .with_runtime_policy(self.parser.runtime_policy().clone())
            }),
        }
    }

    pub fn parse_options(&self) -> ParseOptions {
        self.parse_options
    }

    pub fn resource_policy(&self) -> &InputResourcePolicy {
        &self.resources
    }

    /// Executes one typed target request through the canonical operation runner.
    ///
    /// Input admission uses the request's explicit policy, then the renderer's explicit policy,
    /// then the graphical target's SVG environment policy. Semantic and ASCII targets use the
    /// renderer's input defaults when neither the request nor the renderer overrides them.
    ///
    /// # Errors
    ///
    /// Returns [`RenderError`] on parse failure, unsupported diagram or target, resource limit
    /// rejection, cancellation, runtime-policy mismatch, portability rejection, or export failure.
    pub fn render(&self, request: RenderRequest<'_>) -> Result<RenderOutput, RenderError> {
        match &request.target {
            RenderTarget::Semantic => {
                let (artifact, target) = self.parse_semantic_request(request)?;
                match artifact {
                    Some(artifact) => artifact.render(target),
                    None => Ok(RenderOutput::empty(target)),
                }
            }
            #[cfg(feature = "ascii")]
            RenderTarget::Ascii(_) => {
                let (artifact, target) = self.parse_semantic_request(request)?;
                artifact.ok_or(RenderError::NoDiagram)?.render(target)
            }
            #[cfg(feature = "lean-presentation")]
            _ => {
                let (artifact, target) = self.parse_presentation_request(request)?;
                match artifact {
                    Some(artifact) => artifact.render(target),
                    None => Ok(RenderOutput::empty(target)),
                }
            }
        }
    }

    /// Renders an ASCII request and returns both the rendered output and any resolved native
    /// theme outcome.
    ///
    /// Returns `None` for the theme outcome when color output is `Plain`, when the caller set an
    /// explicit terminal color palette, or when no native theme selection was configured.
    #[cfg(feature = "ascii")]
    pub fn render_ascii_with_theme_outcome(
        &self,
        request: RenderRequest<'_>,
    ) -> Result<(AsciiOutput, Option<crate::theme::ThemeOutcome>), RenderError> {
        if !matches!(&request.target, RenderTarget::Ascii(_)) {
            return Err(RenderError::UnsupportedTarget(
                "render_ascii_with_theme_outcome requires an ASCII request",
            ));
        }
        let (artifact, target) = self.parse_semantic_request(request)?;
        let artifact = artifact.ok_or(RenderError::NoDiagram)?;
        let RenderTarget::Ascii(request) = target else {
            unreachable!("ASCII request retains its target");
        };
        render_ascii_target_with_outcome(artifact, request)
    }

    /// Renders an SVG request into its bytes without constructing unrequested output metadata.
    ///
    /// Parse, resource, pipeline, native-font and cancellation behavior matches [`Self::render`].
    /// `RequirePortable` still evaluates the actual selected output and returns the same admission
    /// errors. This method accepts only requests constructed for [`RenderTarget::Svg`].
    #[cfg(feature = "svg")]
    pub fn render_svg_data(
        &self,
        request: RenderRequest<'_>,
    ) -> Result<Option<String>, RenderError> {
        if !matches!(&request.target, RenderTarget::Svg(_)) {
            return Err(RenderError::UnsupportedTarget(
                "render_svg_data requires an SVG request",
            ));
        }
        let (semantic, target) = self.parse_presentation_request(request)?;
        let Some(semantic) = semantic else {
            return Ok(None);
        };
        let RenderTarget::Svg(request) = semantic.admit_target(target)? else {
            unreachable!("SVG data request retains its target during admission");
        };
        render_svg_data_target(semantic, request).map(Some)
    }

    /// Renders an owned DrawList v1. With `native-compact`, all 35 diagram families are
    /// supported for admitted inputs. Lean builds support only the selected families.
    ///
    /// # Errors
    ///
    /// Returns [`RenderError::NoDiagram`] when no Mermaid diagram is detected, or a typed parse,
    /// layout, capability, resource, cancellation, or compact-admission error.
    #[cfg(any(feature = "native-compact", feature = "lean-draw-list"))]
    pub fn render_draw_list(&self, source: &str) -> Result<DrawList, RenderError> {
        self.render_draw_list_with(
            source,
            self.default_draw_list_request(),
            OperationControl::new(),
        )
    }

    /// Renders a DrawList with explicit layout, theme, resources, and cancellation.
    #[cfg(any(feature = "native-compact", feature = "lean-draw-list"))]
    pub fn render_draw_list_with(
        &self,
        source: &str,
        request: DrawListRequest,
        control: OperationControl,
    ) -> Result<DrawList, RenderError> {
        self.with_draw_list(source, request, control, |draw_list, _| Ok(draw_list))
    }

    /// Renders compact DrawList JSON under the configured layout JSON byte ceiling.
    #[cfg(any(feature = "native-compact", feature = "lean-draw-list"))]
    pub fn render_draw_list_json(&self, source: &str) -> Result<String, RenderError> {
        self.render_draw_list_json_with(
            source,
            self.default_draw_list_request(),
            OperationControl::new(),
        )
    }

    /// Renders compact DrawList JSON with explicit layout, theme, resources, and cancellation.
    ///
    /// # Errors
    ///
    /// Returns [`RenderError::NoDiagram`] when no Mermaid diagram is detected, or a typed parse,
    /// layout, capability, resource, cancellation, or compact-admission error.
    #[cfg(any(feature = "native-compact", feature = "lean-draw-list"))]
    pub fn render_draw_list_json_with(
        &self,
        source: &str,
        request: DrawListRequest,
        control: OperationControl,
    ) -> Result<String, RenderError> {
        self.with_draw_list(source, request, control, project_draw_list_json)
    }

    /// Renders DrawListBin v1 under the configured layout JSON byte ceiling.
    #[cfg(any(feature = "native-compact", feature = "lean-draw-list"))]
    pub fn render_draw_list_binary(&self, source: &str) -> Result<Vec<u8>, RenderError> {
        self.render_draw_list_binary_with(
            source,
            self.default_draw_list_request(),
            OperationControl::new(),
        )
    }

    /// Renders DrawListBin v1 with explicit layout, theme, resources, and cancellation.
    #[cfg(any(feature = "native-compact", feature = "lean-draw-list"))]
    pub fn render_draw_list_binary_with(
        &self,
        source: &str,
        request: DrawListRequest,
        control: OperationControl,
    ) -> Result<Vec<u8>, RenderError> {
        let request = self.with_ergonomic_input_defaults(RenderRequest::draw_list_binary(
            source, control, request,
        ));
        match self.render(request)? {
            RenderOutput::DrawListBinary(Some(bytes)) => Ok(bytes),
            RenderOutput::DrawListBinary(None) => Err(RenderError::NoDiagram),
            _ => unreachable!("a DrawListBinary target returns DrawListBinary"),
        }
    }

    /// Writes compact JSON after byte admission and cancellation checks. Once writing starts,
    /// only a writer failure can interrupt publication. The writer is left unflushed.
    #[cfg(any(feature = "native-compact", feature = "lean-draw-list"))]
    pub fn write_draw_list_json(
        &self,
        source: &str,
        request: DrawListRequest,
        control: OperationControl,
        writer: impl std::io::Write,
    ) -> Result<(), RenderError> {
        self.with_draw_list(source, request, control, |draw_list, meter| {
            Ok(draw_list.write_draw_list_json(writer, meter)?)
        })
    }

    #[cfg(any(feature = "native-compact", feature = "lean-draw-list"))]
    fn with_draw_list<T>(
        &self,
        source: &str,
        request: DrawListRequest,
        control: OperationControl,
        project: impl FnOnce(
            DrawList,
            &merman_render::resources::OperationWorkMeter,
        ) -> Result<T, RenderError>,
    ) -> Result<T, RenderError> {
        let request = self
            .with_ergonomic_input_defaults(RenderRequest::draw_list_json(source, control, request));
        let (semantic, target) = self.parse_presentation_request(request)?;
        let semantic = semantic.ok_or(RenderError::NoDiagram)?;
        let target = semantic.admit_target(target)?;
        let RenderTarget::DrawListJson(request) = target else {
            unreachable!("parsing retains the DrawList request");
        };
        render_draw_list_target(semantic, request, project)
    }

    /// Writes one [`RenderTarget::LayoutJson`] request as compact or pretty JSON.
    ///
    /// Returns `Ok(false)` for an input with no diagram, or `Ok(true)` after writing the value.
    /// The writer receives no trailing newline and is left for the caller to flush. Admission,
    /// layout, and bounded serialization precede publication. A cancellation after publication
    /// begins does not interrupt the write. Only a writer failure can leave partial output.
    #[cfg(feature = "svg")]
    pub fn write_layout_json(
        &self,
        request: RenderRequest<'_>,
        writer: impl std::io::Write,
        pretty: bool,
    ) -> Result<bool, RenderError> {
        if !matches!(&request.target, RenderTarget::LayoutJson(_)) {
            return Err(RenderError::UnsupportedTarget(
                "write_layout_json requires a layout JSON request",
            ));
        }
        let (semantic, target) = self.parse_presentation_request(request)?;
        let Some(semantic) = semantic else {
            return Ok(false);
        };
        let RenderTarget::LayoutJson(request) = semantic.admit_target(target)? else {
            unreachable!("layout JSON writer request retains its target during admission");
        };
        #[cfg(feature = "native-fonts")]
        let control = semantic.control().clone();
        with_prepared_layout_json(semantic, &request, |artifact| {
            #[cfg(feature = "native-fonts")]
            {
                crate::operation_runner::checkpoint(&control, OperationPhase::Emit)?;
                request.environment.check_native_fonts()?;
            }
            artifact.write_layout_geometry_json(writer, pretty)?;
            Ok(true)
        })
    }

    #[cfg(feature = "lean-presentation")]
    fn parse_presentation_request(
        &self,
        request: RenderRequest<'_>,
    ) -> Result<(Option<PresentationArtifact>, RenderTarget), RenderError> {
        let RenderRequest {
            source,
            target,
            control,
            parse_options,
            resources,
            allow_missing_diagram,
        } = request;
        let resources = resources.unwrap_or_else(|| {
            if self.resources_explicit {
                self.resources
            } else {
                target.svg_input_resource_policy().unwrap_or(self.resources)
            }
        });
        let operation_engine = self.presentation_engine();
        #[cfg(any(feature = "lean-draw-list", feature = "lean-compact-svg"))]
        let operation_engine = if target.uses_lean_scene_defaults() {
            self.scene_engine.get_or_init(|| {
                operation_engine
                    .clone()
                    .with_site_config_defaults(scene::compact_site_defaults())
            })
        } else {
            operation_engine
        };
        let operation = Operation::begin(
            operation_engine.runtime_policy(),
            source,
            control,
            resources,
        )?;
        let semantic = operation.parse_presentation(
            operation_engine,
            source,
            parse_options.unwrap_or(self.parse_options),
            allow_missing_diagram,
        )?;
        Ok((semantic, target))
    }

    fn parse_semantic_request(
        &self,
        request: RenderRequest<'_>,
    ) -> Result<(Option<SemanticArtifact>, RenderTarget), RenderError> {
        let resources = request.resources.unwrap_or(self.resources);
        let operation = Operation::begin(
            self.parser.runtime_policy(),
            request.source,
            request.control,
            resources,
        )?;
        let artifact = operation.parse_semantic(
            &self.parser,
            request.source,
            request.parse_options.unwrap_or(self.parse_options),
            request.allow_missing_diagram,
        )?;
        Ok((artifact, request.target))
    }

    /// Parses canonical meaning without presentation or compatibility projections.
    pub fn parse_semantic(
        &self,
        source: &str,
        control: OperationControl,
    ) -> Result<Option<SemanticArtifact>, RenderError> {
        self.parse_semantic_request(RenderRequest::semantic(source, control))
            .map(|(artifact, _)| artifact)
    }

    /// Prepares full Mermaid presentation for a later output in the same operation.
    #[cfg(feature = "lean-presentation")]
    pub fn prepare_presentation(
        &self,
        source: &str,
        control: OperationControl,
    ) -> Result<Option<PresentationArtifact>, RenderError> {
        self.prepare_presentation_with(source, control, self.parse_options, self.resources)
    }

    #[cfg(feature = "lean-presentation")]
    pub fn prepare_presentation_with(
        &self,
        source: &str,
        control: OperationControl,
        parse_options: ParseOptions,
        resources: InputResourcePolicy,
    ) -> Result<Option<PresentationArtifact>, RenderError> {
        self.parse_presentation_request(
            RenderRequest::presentation(source, control)
                .with_parse_options(parse_options)
                .with_resource_policy(resources),
        )
        .map(|(artifact, _)| artifact)
    }
}

#[cfg(feature = "native-fonts")]
fn unsupported_native_font_theme_typography(
    diagram_type: &str,
    config: &merman_model::presentation::PresentationConfig,
) -> Option<String> {
    let family = match diagram_type {
        "flowchart" | "flowchart-v2" | "flowchart-elk" | "agentflow" => "Flowchart",
        "classDiagram" | "class" => "Class",
        _ => return None,
    };
    // These families measure explicit px sizes but preserve the theme value in root CSS.
    // Other families resolve or override their sizes independently before SVG emission.
    if let Some(size) = config.get_path(&["themeVariables", "fontSize"]) {
        let supported = size.as_str().is_some_and(|size| {
            let size = size.trim();
            let size = if family == "Class" {
                size.trim_end_matches(';')
                    .trim()
                    .trim_end_matches("!important")
                    .trim()
            } else {
                size
            };
            size.strip_suffix("px")
                .and_then(|number| number.trim().parse::<f64>().ok())
                .is_some_and(|number| number.is_finite() && number >= 1.0)
        }) || size.as_f64() == Some(16.0);
        if !supported {
            return Some(format!(
                "native {family} measurement requires themeVariables.fontSize as a positive px string"
            ));
        }
    }
    if family == "Flowchart"
        && config
            .get_str("fontWeight")
            .is_some_and(|weight| !matches!(weight.trim(), "" | "normal" | "400"))
    {
        return Some("native Flowchart measurement does not support root fontWeight".to_owned());
    }
    None
}

impl SemanticArtifact {
    /// Consumes canonical meaning into semantic inspection or terminal output.
    /// Graphical targets require an independently requested full presentation parse.
    pub fn render(self, target: RenderTarget) -> Result<RenderOutput, RenderError> {
        crate::operation_runner::checkpoint(
            self.control(),
            merman_model::OperationPhase::Semantic,
        )?;
        match target {
            RenderTarget::Semantic => Ok(RenderOutput::Semantic(Some(self))),
            #[cfg(feature = "ascii")]
            RenderTarget::Ascii(request) => {
                render_ascii_target(self, request).map(RenderOutput::Ascii)
            }
            #[cfg(feature = "lean-presentation")]
            _ => Err(RenderError::UnsupportedTarget(
                "graphical output requires full presentation",
            )),
        }
    }
}

#[cfg(feature = "ascii")]
fn execute_ascii_render(
    mut request: AsciiRequest,
    config: &merman_model::MermaidConfig,
    effective_config: &merman_model::MermaidConfig,
    diagram_type: &str,
    control: &OperationControl,
    render_fn: impl FnOnce(
        &merman_ascii::AsciiRenderer,
        AsciiViewportPolicy,
        AsciiResourcePolicy,
    ) -> Result<AsciiOutput, AsciiError>,
) -> Result<(AsciiOutput, Option<crate::theme::ThemeOutcome>), RenderError> {
    crate::operation_runner::checkpoint(control, OperationPhase::Admission)?;
    let theme_outcome =
        request.apply_palette_with_outcome(config, effective_config, diagram_type)?;
    let renderer = merman_ascii::AsciiRenderer::new(request.options).map_err(map_ascii_error)?;
    crate::operation_runner::checkpoint(control, OperationPhase::Admission)?;
    let result = render_fn(&renderer, request.viewport, request.resources);
    match result {
        Ok(output) => Ok((output, theme_outcome)),
        Err(error @ AsciiError::ResourceLimitExceeded(_)) => {
            match control.terminal_checkpoint_at(OperationPhase::Emit) {
                Err(terminal) => Err(crate::operation_runner::operation_terminal_error(terminal)),
                Ok(()) => Err(map_ascii_error(error)),
            }
        }
        Err(error) => Err(map_ascii_error(error)),
    }
}

#[cfg(feature = "ascii")]
fn render_ascii_target_with_outcome(
    semantic: SemanticArtifact,
    request: AsciiRequest,
) -> Result<(AsciiOutput, Option<crate::theme::ThemeOutcome>), RenderError> {
    let (parsed, operation) = semantic.into_parts();
    let metadata = &parsed.metadata;
    execute_ascii_render(
        request,
        &metadata.config,
        &metadata.semantic_config,
        &metadata.diagram_type,
        &operation.control,
        |renderer, viewport, resources| {
            renderer.render_parsed_report(
                &parsed,
                viewport,
                &operation.control,
                &operation.context,
                resources,
            )
        },
    )
}

#[cfg(feature = "ascii")]
fn render_ascii_target(
    semantic: SemanticArtifact,
    request: AsciiRequest,
) -> Result<Option<AsciiOutput>, RenderError> {
    render_ascii_target_with_outcome(semantic, request).map(|(output, _)| Some(output))
}

#[cfg(feature = "lean-presentation")]
impl PresentationArtifact {
    /// Returns Mermaid's compatibility semantic JSON projection without exposing family internals.
    #[cfg(feature = "compat-json")]
    pub fn compatibility_json(&self) -> Result<merman_model::ManagedJson, RenderError> {
        self.parsed()
            .compatibility_json_controlled(self.control())
            .map_err(RenderError::Cancelled)?
            .map_err(merman_core::Error::from)
            .map_err(RenderError::from)
    }

    fn admit_target(
        &self,
        #[allow(unused_mut)] mut target: RenderTarget,
    ) -> Result<RenderTarget, RenderError> {
        #[cfg(any(
            feature = "svg",
            feature = "lean-draw-list",
            feature = "lean-compact-svg"
        ))]
        profile::admit_graphical_target(self, &mut target)?;
        #[cfg(feature = "native-fonts")]
        let mut target = target
            .normalize_native_font_context()?
            .activate_native_font_context(self.control());
        #[cfg(feature = "native-fonts")]
        if let Some(request) = target.native_font_svg_request_mut() {
            let metadata = self.parsed().metadata();
            let effective_config = request
                .environment
                .projected_config
                .as_ref()
                .unwrap_or(&metadata.effective_config);
            request.environment.native_render_config = match &request.environment.native_theme {
                Some(selection)
                    if !selection.prefer_source(&metadata.config, &metadata.diagram_type) =>
                {
                    merman_render::theme::NativeRenderConfig::prepare_for_family(
                        effective_config,
                        self.family_id(),
                        self.control(),
                    )?
                }
                _ => None,
            };
            let config = request
                .environment
                .native_render_config
                .as_ref()
                .map_or(effective_config, |projected| projected.config());
            if let Some(reason) = self.native_font_measurement_incompatibility(request, config)? {
                if request.environment.allow_native_font_fallback {
                    request
                        .environment
                        .fall_back_to_deterministic_measurement(reason);
                } else {
                    return Err(merman_export::NativeFontError::Measurement(format!(
                        "{reason}. Use --font-measurement deterministic for compatibility"
                    ))
                    .into());
                }
            }
        }
        Ok(target)
    }

    #[cfg(feature = "native-fonts")]
    fn native_font_measurement_incompatibility(
        &self,
        request: &SvgRequest,
        config: &merman_model::presentation::PresentationConfig,
    ) -> Result<Option<String>, RenderError> {
        let parsed = self.parsed();
        if let Some(reason) =
            unsupported_native_font_theme_typography(&parsed.metadata().diagram_type, config)
        {
            return Ok(Some(reason));
        }
        if config
            .get_str("themeCSS")
            .is_some_and(|css| !css.trim().is_empty())
        {
            return Ok(Some(
                "native font measurement does not support themeCSS".to_owned(),
            ));
        }
        if request
            .pipeline
            .as_ref()
            .is_some_and(|pipeline| pipeline.has_scoped_css_for_family(self.family_id()))
        {
            return Ok(Some(
                "native font measurement does not support scoped CSS applied after layout"
                    .to_owned(),
            ));
        }
        if let Some(property) = merman_render::__private::unsupported_native_html_style_with_config(
            parsed,
            config,
            request.environment.capability_policy(),
            self.control(),
        )? {
            return Ok(Some(format!(
                "native font measurement does not support the inline HTML text geometry style `{property}`"
            )));
        }
        Ok(
            merman_render::__private::unsupported_native_text_style_with_config(
                parsed,
                config,
                self.control(),
            )?
            .map(|property| {
                format!(
                    "native font measurement does not support the text geometry style `{property}`"
                )
            }),
        )
    }

    /// Consumes this operation-owned presentation artifact into one typed output target.
    pub fn render(
        self,
        #[allow(unused_mut)] mut target: RenderTarget,
    ) -> Result<RenderOutput, RenderError> {
        #[cfg(feature = "svg")]
        if let RenderTarget::EdgeGeometryJson(request) = &mut target {
            crate::operation_runner::checkpoint(self.control(), OperationPhase::Layout)?;
            if !merman_render::family::has_edge_geometry(self.parsed())? {
                check_edge_geometry_portability(request)?;
                profile::project_graphical_defaults(&self, &mut request.environment, false)?;
                let (parsed, operation) = self.into_parts();
                let input = parsed.projected_diagram(
                    request.environment.projected_config.as_ref(),
                    &operation.control,
                )?;
                let diagram = input.parsed();
                let metadata = diagram.metadata();
                if metadata
                    .effective_config
                    .compatibility_policy()
                    .is_mermaid_13()
                    && profile::owns_layout(&metadata.effective_config, &metadata.diagram_type)
                {
                    let session = request.environment.begin_session_in_context(
                        metadata,
                        operation.context,
                        operation.control.clone(),
                    )?;
                    let plan = merman_render::family::plan_render_with_options(
                        diagram,
                        &request.layout,
                        &session,
                    )?;
                    if let Some(capability) = plan
                        .missing_capabilities()
                        .iter()
                        .copied()
                        .find(|capability| *capability != merman_render::RenderCapability::Math)
                    {
                        return Err(merman_render::Error::MissingCapability {
                            capability,
                            diagram_type: metadata.diagram_type.clone(),
                        }
                        .into());
                    }
                }
                merman_render::family::validate_layout_options(
                    diagram,
                    &request.layout,
                    request.environment.capability_policy(),
                )?;
                crate::operation_runner::checkpoint(&operation.control, OperationPhase::Emit)?;
                return Ok(RenderOutput::EdgeGeometryJson(Some(
                    merman_render::model::EdgePaintGeometryOutput::new(
                        metadata.diagram_type.clone(),
                        Vec::new(),
                    ),
                )));
            }
        }
        let target = self.admit_target(target)?;
        match target {
            RenderTarget::Semantic => Err(RenderError::UnsupportedTarget(
                "canonical semantic output requires a semantic parse operation",
            )),
            RenderTarget::Presentation => {
                crate::operation_runner::checkpoint(
                    self.control(),
                    merman_model::OperationPhase::Semantic,
                )?;
                Ok(RenderOutput::Presentation(Some(self)))
            }
            #[cfg(feature = "svg")]
            RenderTarget::Svg(request) => render_svg_target(self, request).map(RenderOutput::Svg),
            #[cfg(any(feature = "native-compact", feature = "lean-draw-list"))]
            RenderTarget::DrawListJson(request) => {
                render_draw_list_target(self, request, project_draw_list_json)
                    .map(|json| RenderOutput::DrawListJson(Some(json)))
            }
            #[cfg(any(feature = "native-compact", feature = "lean-draw-list"))]
            RenderTarget::DrawListBinary(request) => render_draw_list_binary_target(self, request)
                .map(|bytes| RenderOutput::DrawListBinary(Some(bytes))),
            #[cfg(feature = "lean-compact-svg")]
            RenderTarget::CompactSvg(request) => render_lean_compact_svg_target(self, request)
                .map(|svg| RenderOutput::CompactSvg(Some(svg))),
            #[cfg(feature = "svg")]
            RenderTarget::Document(request) => {
                render_document_target(self, request).map(RenderOutput::Document)
            }
            #[cfg(feature = "svg")]
            RenderTarget::LayoutJson(request) => {
                render_layout_json_target(self, request, false).map(RenderOutput::LayoutJson)
            }
            #[cfg(feature = "svg")]
            RenderTarget::LayoutSnapshot(request) => {
                render_layout_json_target(self, request, true).map(RenderOutput::LayoutJson)
            }
            #[cfg(feature = "svg")]
            RenderTarget::EdgeGeometryJson(request) => {
                render_edge_geometry_json_target(self, request).map(RenderOutput::EdgeGeometryJson)
            }
            #[cfg(feature = "svg")]
            RenderTarget::SvgPlan(request) => {
                render_svg_plan_target(self, request).map(RenderOutput::SvgPlan)
            }
            #[cfg(feature = "ascii")]
            RenderTarget::Ascii(request) => {
                render_presentation_ascii_target(self, request).map(RenderOutput::Ascii)
            }
            #[cfg(feature = "png")]
            target @ RenderTarget::Png(..) => self.render_admitted_export(
                target,
                &mut document::ExportAdmission {
                    max_output_bytes: None,
                    visit: &mut |_| Ok(()),
                },
            ),
            #[cfg(feature = "jpeg")]
            target @ RenderTarget::Jpeg(..) => self.render_admitted_export(
                target,
                &mut document::ExportAdmission {
                    max_output_bytes: None,
                    visit: &mut |_| Ok(()),
                },
            ),
            #[cfg(feature = "pdf")]
            target @ RenderTarget::Pdf(..) => self.render_admitted_export(
                target,
                &mut document::ExportAdmission {
                    max_output_bytes: None,
                    visit: &mut |_| Ok(()),
                },
            ),
            #[cfg(feature = "outlined-svg")]
            target @ RenderTarget::OutlinedSvg(..) => self.render_admitted_export(
                target,
                &mut document::ExportAdmission {
                    max_output_bytes: None,
                    visit: &mut |_| Ok(()),
                },
            ),
        }
    }

    /// Renders an encoded graphical target with host admission at both backend preparation
    /// and encoding. The callback receives the retained input first, then the actual prepared
    /// export plan. It runs synchronously, may wait on a host resource permit, and may reject
    /// either stage with a host error. The operation keeps its original control and session.
    ///
    /// `max_output_bytes` additionally limits the encoded result. Outlined SVG also retains
    /// its existing SVG byte ceiling. Only PNG, JPEG, PDF, and outlined SVG targets are accepted.
    #[cfg(any(
        feature = "png",
        feature = "jpeg",
        feature = "pdf",
        feature = "outlined-svg"
    ))]
    pub fn render_encoded_with_admission<E: From<RenderError> + Send>(
        self,
        target: RenderTarget,
        max_output_bytes: Option<u64>,
        mut visit: impl FnMut(ExportPreparationStage<'_>) -> Result<(), E> + Send,
    ) -> Result<RenderOutput, E> {
        let target = self.admit_target(target)?;
        self.render_admitted_export(
            target,
            &mut document::ExportAdmission {
                max_output_bytes,
                visit: &mut visit,
            },
        )
    }

    #[cfg(any(
        feature = "png",
        feature = "jpeg",
        feature = "pdf",
        feature = "outlined-svg"
    ))]
    fn render_admitted_export<E: From<RenderError> + Send>(
        self,
        target: RenderTarget,
        admission: &mut document::ExportAdmission<'_, E>,
    ) -> Result<RenderOutput, E> {
        match target {
            #[cfg(feature = "png")]
            RenderTarget::Png(request) => render_encoded_target(
                self,
                request.svg,
                document::EncodedTarget::Png(&request.options),
                admission,
            ),
            #[cfg(feature = "jpeg")]
            RenderTarget::Jpeg(request) => render_encoded_target(
                self,
                request.svg,
                document::EncodedTarget::Jpeg(&request.options),
                admission,
            ),
            #[cfg(feature = "pdf")]
            RenderTarget::Pdf(request) => render_encoded_target(
                self,
                request.svg,
                document::EncodedTarget::Pdf(&request.options),
                admission,
            ),
            #[cfg(feature = "outlined-svg")]
            RenderTarget::OutlinedSvg(request) => render_encoded_target(
                self,
                request.svg,
                document::EncodedTarget::OutlinedSvg(&request.options),
                admission,
            ),
            _ => Err(RenderError::UnsupportedTarget(
                "encoded export admission requires an encoded graphical target",
            )
            .into()),
        }
    }
}

#[cfg(any(feature = "native-compact", feature = "lean-draw-list"))]
fn project_draw_list_json(
    draw_list: DrawList,
    meter: &merman_render::resources::OperationWorkMeter,
) -> Result<String, RenderError> {
    Ok(draw_list.to_json_bounded(meter)?)
}

#[cfg(feature = "native-compact")]
fn emit_draw_list_target<T>(
    semantic: PresentationArtifact,
    request: DrawListRequest,
    emit: impl FnOnce(
        &merman_render::family::FamilyRenderArtifact<'_>,
        &SvgRenderOptions,
        &merman_render::draw_list::DrawListOptions,
    ) -> merman_render::Result<T>,
) -> Result<
    (
        T,
        std::sync::Arc<merman_render::resources::OperationWorkMeter>,
    ),
    RenderError,
> {
    let draw_list_options = request.environment.draw_list_options;
    let fallback = request.native_math_fallback();
    let mut request = request.into_compact_request();
    profile::admit_draw_list_request(&semantic, &mut request)?;
    crate::operation_runner::checkpoint(semantic.control(), OperationPhase::Layout)?;
    if request.environment.theme_portability_requirement()
        == ThemePortabilityRequirement::RequirePortable
    {
        return Err(RenderError::PortabilityUnavailableForTarget {
            target: "draw-list",
        });
    }
    #[cfg(feature = "native-fonts")]
    request.environment.check_native_fonts()?;
    let (parsed, operation) = semantic.into_parts();
    let session = request
        .environment
        .begin_session_in_context(parsed.metadata(), operation.context, operation.control)?
        .with_native_math_fallback(fallback)
        .with_native_math_vectors();
    let meter = session.work_meter().clone();
    let artifact = merman_render::family::prepare_with_config(
        parsed.parsed(),
        &request.layout,
        session,
        request.environment.projected_config.take(),
    );
    #[cfg(feature = "native-fonts")]
    request.environment.check_native_font_discovery()?;
    let emitted = emit(&artifact?, &request.options, &draw_list_options);
    #[cfg(feature = "native-fonts")]
    request.environment.check_native_fonts()?;
    let emitted = emitted?;
    meter
        .checkpoint(OperationPhase::Emit)
        .map_err(merman_render::Error::from)?;
    Ok((emitted, meter))
}

#[cfg(feature = "native-compact")]
fn render_draw_list_target<T>(
    semantic: PresentationArtifact,
    request: DrawListRequest,
    project: impl FnOnce(
        DrawList,
        &merman_render::resources::OperationWorkMeter,
    ) -> Result<T, RenderError>,
) -> Result<T, RenderError> {
    let (draw_list, meter) =
        emit_draw_list_target(semantic, request, |artifact, options, draw_list_options| {
            artifact.render_draw_list_with_options(options, draw_list_options)
        })?;
    project(draw_list, &meter)
}

#[cfg(feature = "native-compact")]
fn render_draw_list_binary_target(
    semantic: PresentationArtifact,
    request: DrawListRequest,
) -> Result<Vec<u8>, RenderError> {
    let (bytes, _) =
        emit_draw_list_target(semantic, request, |artifact, options, draw_list_options| {
            artifact.render_draw_list_binary_with_options(options, draw_list_options)
        })?;
    Ok(bytes)
}

impl RenderOutput {
    fn empty(target: RenderTarget) -> Self {
        match target {
            RenderTarget::Semantic => Self::Semantic(None),
            #[cfg(feature = "lean-presentation")]
            RenderTarget::Presentation => Self::Presentation(None),
            #[cfg(feature = "svg")]
            RenderTarget::Svg(_) => Self::Svg(None),
            #[cfg(any(feature = "native-compact", feature = "lean-draw-list"))]
            RenderTarget::DrawListJson(_) => Self::DrawListJson(None),
            #[cfg(any(feature = "native-compact", feature = "lean-draw-list"))]
            RenderTarget::DrawListBinary(_) => Self::DrawListBinary(None),
            #[cfg(feature = "lean-compact-svg")]
            RenderTarget::CompactSvg(_) => Self::CompactSvg(None),
            #[cfg(feature = "svg")]
            RenderTarget::Document(_) => Self::Document(None),
            #[cfg(feature = "svg")]
            RenderTarget::LayoutJson(_) | RenderTarget::LayoutSnapshot(_) => Self::LayoutJson(None),
            #[cfg(feature = "svg")]
            RenderTarget::EdgeGeometryJson(_) => Self::EdgeGeometryJson(None),
            #[cfg(feature = "svg")]
            RenderTarget::SvgPlan(_) => Self::SvgPlan(None),
            #[cfg(feature = "ascii")]
            RenderTarget::Ascii(_) => Self::Ascii(None),
            #[cfg(feature = "png")]
            RenderTarget::Png(_) => Self::Png(None),
            #[cfg(feature = "jpeg")]
            RenderTarget::Jpeg(_) => Self::Jpeg(None),
            #[cfg(feature = "pdf")]
            RenderTarget::Pdf(_) => Self::Pdf(None),
            #[cfg(feature = "outlined-svg")]
            RenderTarget::OutlinedSvg(_) => Self::OutlinedSvg(None),
        }
    }
}

#[cfg(feature = "svg")]
fn render_svg_target(
    semantic: PresentationArtifact,
    request: SvgRequest,
) -> Result<Option<SvgOutput>, RenderError> {
    #[cfg(feature = "native-fonts")]
    request.environment.check_native_fonts()?;
    let (rendered, operation, theme_outcome) =
        prepare_rendered_family_svg(semantic, &request, crate::svg::SvgGeneration::Full, true)?;
    let required_capabilities = rendered.required_capabilities().to_vec();
    let output_profile = rendered.output_profile();
    let finalized = rendered.finalize_standalone(request.pipeline.as_ref())?;
    let completion = finalized.into_completion();
    let layout_adaptation = completion.layout_adaptation();
    let shoal_layout_frame = completion.shoal_layout_frame();
    let (svg, family) = completion.into_output_and_report();
    let output = finish_standalone_svg_target(
        svg,
        output_profile,
        family,
        required_capabilities,
        &operation.control,
        layout_adaptation,
        shoal_layout_frame,
        theme_outcome,
        #[cfg(feature = "native-fonts")]
        request.environment.native_fonts.as_ref(),
        #[cfg(feature = "native-fonts")]
        request.environment.native_font_fallback_reason.clone(),
    );
    #[cfg(feature = "native-fonts")]
    request.environment.check_native_fonts()?;
    let output = output?;
    Ok(Some(output))
}

#[cfg(feature = "svg")]
fn render_svg_data_target(
    semantic: PresentationArtifact,
    mut request: SvgRequest,
) -> Result<String, RenderError> {
    request.layout = request.layout.with_shoal_frame_capture(false);
    #[cfg(feature = "native-fonts")]
    request.environment.check_native_fonts()?;
    let (rendered, operation, _) =
        prepare_rendered_family_svg(semantic, &request, crate::svg::SvgGeneration::Full, false)?;
    let finalized = rendered.finalize_standalone(request.pipeline.as_ref())?;
    #[cfg(feature = "native-fonts")]
    let explicit_fixed_native_fonts = request.environment.native_font_fallback_reason.is_none()
        && request
            .environment
            .native_fonts
            .as_ref()
            .is_some_and(|context| !context.uses_system_fonts());
    #[cfg(not(feature = "native-fonts"))]
    let explicit_fixed_native_fonts = false;
    let has_host_measurements = finalized.has_host_measurements() && !explicit_fixed_native_fonts;
    let result = finish_standalone_svg_data(
        finalized,
        has_host_measurements,
        request.environment.theme_portability_requirement(),
        &operation.control,
    );
    #[cfg(feature = "native-fonts")]
    request.environment.check_native_fonts()?;
    result
}

#[cfg(feature = "svg")]
fn finish_standalone_svg_data(
    finalized: merman_render::family::RenderedStandaloneSvg,
    has_host_measurements: bool,
    requirement: ThemePortabilityRequirement,
    control: &OperationControl,
) -> Result<String, RenderError> {
    crate::operation_runner::checkpoint(control, OperationPhase::Postprocess)?;
    let admission = if requirement == ThemePortabilityRequirement::RequirePortable {
        Some(target_admission::standalone_svg_admission_from_summary(
            finalized.artifact(),
            finalized.family_id(),
            has_host_measurements,
        ))
    } else {
        None
    };
    crate::operation_runner::checkpoint(control, OperationPhase::Postprocess)?;
    if let Some(admission) = admission {
        target_admission::enforce_required_portability(&admission)?;
    }
    Ok(finalized.into_string())
}

#[cfg(feature = "svg")]
fn render_layout_json_target(
    semantic: PresentationArtifact,
    request: SvgRequest,
    snapshot: bool,
) -> Result<Option<SvgLayoutOutput>, RenderError> {
    with_prepared_layout_json(semantic, &request, |artifact| {
        let gantt_time_axis = artifact.gantt_time_axis_diagnostics();
        let layout = if snapshot {
            artifact.layout_json()
        } else {
            artifact.layout_geometry_json()
        }?;
        #[cfg(feature = "native-fonts")]
        request.environment.check_native_fonts()?;
        Ok(Some(SvgLayoutOutput::new(layout, gantt_time_axis)))
    })
}

#[cfg(feature = "svg")]
fn with_prepared_layout_json<T>(
    semantic: PresentationArtifact,
    request: &SvgRequest,
    project: impl FnOnce(&merman_render::__private::FamilyLayoutArtifact<'_>) -> Result<T, RenderError>,
) -> Result<T, RenderError> {
    // A prepared artifact keeps the operation's sticky terminal state. Observe it before
    // rejecting a target-specific portability requirement so cancellation/deadline errors cannot
    // be masked by a later target-admission error.
    crate::operation_runner::checkpoint(semantic.control(), OperationPhase::Layout)?;
    if request.environment.theme_portability_requirement()
        == ThemePortabilityRequirement::RequirePortable
    {
        return Err(RenderError::PortabilityUnavailableForTarget {
            target: "layout-json",
        });
    }
    let (parsed, operation) = semantic.into_parts();
    let input = parsed.projected_diagram(
        request.environment.projected_config.as_ref(),
        &operation.control,
    )?;
    let diagram = input.parsed();
    let session = request.environment.begin_session_in_context(
        diagram.metadata(),
        operation.context,
        operation.control,
    )?;
    let layout = request.layout.clone().with_shoal_frame_capture(false);
    let artifact = merman_render::__private::prepare_layout(diagram, &layout, session)?;
    project(&artifact)
}

#[cfg(feature = "svg")]
fn check_edge_geometry_portability(request: &SvgRequest) -> Result<(), RenderError> {
    if request.environment.theme_portability_requirement()
        == ThemePortabilityRequirement::RequirePortable
    {
        return Err(RenderError::PortabilityUnavailableForTarget {
            target: "edge-geometry-json",
        });
    }
    Ok(())
}

#[cfg(feature = "svg")]
fn render_edge_geometry_json_target(
    semantic: PresentationArtifact,
    mut request: SvgRequest,
) -> Result<Option<merman_render::model::EdgePaintGeometryOutput>, RenderError> {
    crate::operation_runner::checkpoint(semantic.control(), OperationPhase::Layout)?;
    check_edge_geometry_portability(&request)?;
    let (parsed, operation) = semantic.into_parts();
    let session = request.environment.begin_session_in_context(
        parsed.metadata(),
        operation.context,
        operation.control,
    )?;
    let layout = request.layout.with_shoal_frame_capture(false);
    let artifact = merman_render::family::prepare_with_config(
        parsed.parsed(),
        &layout,
        session,
        request.environment.projected_config.take(),
    )
    .map_err(RenderError::from)?;
    let diagram_type = artifact.metadata().diagram_type.clone();
    let geometry = artifact.edge_geometry_json().map_err(RenderError::from)?;
    #[cfg(feature = "native-fonts")]
    request.environment.check_native_fonts()?;
    Ok(Some(merman_render::model::EdgePaintGeometryOutput::new(
        diagram_type,
        geometry,
    )))
}

#[cfg(feature = "svg")]
fn render_svg_plan_target(
    semantic: PresentationArtifact,
    request: SvgRequest,
) -> Result<Option<merman_render::family::RenderCapabilityPlan>, RenderError> {
    let (parsed, operation) = semantic.into_parts();
    let input = parsed.projected_diagram(
        request.environment.projected_config.as_ref(),
        &operation.control,
    )?;
    let diagram = input.parsed();
    let session = request.environment.begin_session_in_context(
        diagram.metadata(),
        operation.context,
        operation.control,
    )?;
    merman_render::family::plan_render_with_options(diagram, &request.layout, &session)
        .map(Some)
        .map_err(RenderError::from)
}

#[cfg(feature = "svg")]
fn prepare_document_target(
    semantic: PresentationArtifact,
    request: SvgRequest,
    default_generation: crate::svg::SvgGeneration,
) -> Result<(RenderedDocument, OperationExecution), RenderError> {
    #[cfg(feature = "native-fonts")]
    request.environment.check_native_fonts()?;
    #[cfg(any(
        feature = "png",
        feature = "jpeg",
        feature = "pdf",
        feature = "outlined-svg"
    ))]
    let theme_matte = mermaid_theme_matte(semantic.metadata(), &request.environment);
    let (rendered, operation, theme_outcome) =
        prepare_rendered_family_svg(semantic, &request, default_generation, true)?;
    finish_document_target(
        request,
        rendered,
        operation,
        theme_outcome,
        #[cfg(any(
            feature = "png",
            feature = "jpeg",
            feature = "pdf",
            feature = "outlined-svg"
        ))]
        theme_matte,
    )
}

#[cfg(feature = "svg")]
fn finish_document_target(
    request: SvgRequest,
    rendered: merman_render::family::RenderedFamilySvg,
    operation: OperationExecution,
    theme_outcome: ThemeOutcome,
    #[cfg(any(
        feature = "png",
        feature = "jpeg",
        feature = "pdf",
        feature = "outlined-svg"
    ))]
    theme_matte: Option<crate::theme::Color>,
) -> Result<(RenderedDocument, OperationExecution), RenderError> {
    let required_capabilities = rendered.required_capabilities().to_vec();
    let pipeline = request
        .pipeline
        .unwrap_or_else(SvgPipeline::resvg_safe)
        .into_resvg_safe();
    let sealed = rendered
        .finalize_resvg(&pipeline)
        .map_err(RenderError::from);
    #[cfg(feature = "native-fonts")]
    request.environment.check_native_fonts()?;
    let completion = sealed?.into_completion();
    crate::operation_runner::checkpoint(&operation.control, OperationPhase::Postprocess)?;
    #[cfg(feature = "outlined-svg")]
    let max_svg_bytes = request
        .environment
        .resource_policy()
        .value(merman_render::resources::ResourceLimitId::MaxSvgBytes)
        .map(|limit| limit as u64);
    let document = RenderedDocument::new(
        completion,
        required_capabilities,
        theme_outcome,
        #[cfg(any(
            feature = "png",
            feature = "jpeg",
            feature = "pdf",
            feature = "outlined-svg"
        ))]
        theme_matte,
        #[cfg(feature = "outlined-svg")]
        max_svg_bytes,
        #[cfg(feature = "native-fonts")]
        request.environment.native_fonts,
        #[cfg(feature = "native-fonts")]
        request.environment.native_font_fallback_reason,
        #[cfg(all(
            feature = "native-fonts",
            any(
                feature = "png",
                feature = "jpeg",
                feature = "pdf",
                feature = "outlined-svg"
            )
        ))]
        request.environment.selected_native_fonts,
    );
    Ok((document, operation))
}

#[cfg(any(
    feature = "png",
    feature = "jpeg",
    feature = "pdf",
    feature = "outlined-svg"
))]
fn mermaid_theme_matte(
    metadata: &merman_model::presentation::PresentationMetadata,
    environment: &SvgEnvironment,
) -> Option<crate::theme::Color> {
    use crate::MermaidThemeId;
    use crate::theme::Color;

    let config = environment
        .projected_config
        .as_ref()
        .unwrap_or(&metadata.effective_config);
    if environment.background.is_some() {
        return None;
    }
    let theme = MermaidThemeId::parse(config.get_str("theme")?).ok()?;
    let paint = config.get_str("themeVariables.background")?.trim();
    let [r, g, b, a] = merman_model::css_color::parse_rgba8(paint)?;
    if a == 0 {
        return None;
    }
    let color = Color::rgba(r, g, b, a);
    let dark_background =
        Color::rgb(255, 255, 255).contrast(color) > Color::rgb(0, 0, 0).contrast(color);
    if !theme.is_dark()
        && !(theme == MermaidThemeId::Base
            && config.get_bool("themeVariables.darkMode") == Some(true)
            && dark_background)
    {
        return None;
    }
    Some(color)
}

#[cfg(feature = "svg")]
fn prepare_rendered_family_svg(
    semantic: PresentationArtifact,
    request: &SvgRequest,
    default_generation: crate::svg::SvgGeneration,
    include_theme_outcome: bool,
) -> Result<
    (
        merman_render::family::RenderedFamilySvg,
        OperationExecution,
        ThemeOutcome,
    ),
    RenderError,
> {
    let auto = request.profile_preference() == profile::SvgProfilePreference::Auto;
    with_prepared_family(
        semantic,
        request,
        include_theme_outcome,
        |artifact, _operation, _| {
            artifact
                .render_svg_for_target_with_fallback(
                    &request.options,
                    &request.debug,
                    request.pipeline.as_ref(),
                    default_generation,
                    if auto {
                        SvgOutputProfile::NativeCompact
                    } else {
                        request.output_profile
                    },
                    auto,
                )
                .map_err(RenderError::from)
        },
    )
}

#[cfg(feature = "svg")]
fn with_prepared_family<T>(
    semantic: PresentationArtifact,
    request: &SvgRequest,
    include_theme_outcome: bool,
    visit: impl FnOnce(
        merman_render::family::FamilyRenderArtifact<'_>,
        &OperationExecution,
        &ThemeOutcome,
    ) -> Result<T, RenderError>,
) -> Result<(T, OperationExecution, ThemeOutcome), RenderError> {
    let (parsed, operation) = semantic.into_parts();
    let session = request.environment.begin_session_in_context(
        parsed.metadata(),
        operation.context.clone(),
        operation.control.clone(),
    )?;
    #[cfg(feature = "native-compact")]
    let session = if request.output_profile == SvgOutputProfile::NativeCompact {
        session
            .with_native_math_fallback(
                request
                    .pipeline
                    .as_ref()
                    .map_or_else(Default::default, SvgPipeline::native_math_fallback_policy),
            )
            .with_native_math_vectors()
    } else {
        session
    };
    let theme_outcome = match &request.environment.native_theme {
        Some(selection) if include_theme_outcome => {
            let resolved = session.native_theme().map(|theme| theme.resolved());
            let mut outcome = selection.outcome(resolved);
            if outcome.preset_id.is_none()
                && let (Some(theme), Some(family_id)) = (resolved, parsed.family_id())
            {
                outcome.notices.extend(
                    merman_render::theme::unsupported_features(theme, family_id)
                        .map(ThemeOutcomeNotice::Rendering),
                );
            }
            outcome
        }
        _ => ThemeOutcome::default(),
    };
    let layout = request
        .layout
        .clone()
        .with_svg_viewbox_padding(request.options.viewbox_padding);
    let artifact = merman_render::family::prepare_with_config(
        parsed.parsed(),
        &layout,
        session,
        request.environment.projected_config.clone(),
    )
    .map_err(RenderError::from);
    #[cfg(feature = "native-fonts")]
    request.environment.check_native_font_discovery()?;
    let rendered = visit(artifact?, &operation, &theme_outcome);
    #[cfg(feature = "native-fonts")]
    request.environment.check_native_font_discovery()?;
    Ok((rendered?, operation, theme_outcome))
}

#[cfg(feature = "svg")]
fn render_document_target(
    semantic: PresentationArtifact,
    request: SvgRequest,
) -> Result<Option<RenderedDocument>, RenderError> {
    let (document, operation) =
        prepare_document_target(semantic, request, crate::svg::SvgGeneration::Full)?;
    crate::operation_runner::checkpoint(&operation.control, OperationPhase::Postprocess)?;
    Ok(Some(document))
}

#[cfg(all(feature = "ascii", feature = "lean-presentation"))]
fn ascii_diagram_from_full(model: &RenderSemanticModel) -> merman_ascii::AsciiDiagram<'_> {
    use merman_ascii::AsciiDiagram;

    match model {
        #[cfg(feature = "diagram-agentflow")]
        RenderSemanticModel::Agentflow(model) => AsciiDiagram::Agentflow(model),
        #[cfg(feature = "diagram-architecture")]
        RenderSemanticModel::Architecture(model) => AsciiDiagram::Architecture(model),
        #[cfg(feature = "diagram-zenuml")]
        RenderSemanticModel::Zenuml(model) => AsciiDiagram::Zenuml(model),
        #[cfg(feature = "diagram-block")]
        RenderSemanticModel::Block(model) => AsciiDiagram::Block(&model.semantic),
        #[cfg(feature = "diagram-c4")]
        RenderSemanticModel::C4(model) => AsciiDiagram::C4(model),
        #[cfg(feature = "diagram-class")]
        RenderSemanticModel::Class(model) => AsciiDiagram::Class(Box::new(model.topology_view())),
        #[cfg(feature = "diagram-er")]
        RenderSemanticModel::Er(model) => AsciiDiagram::Er(model),
        #[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
        RenderSemanticModel::Flowchart(model) => AsciiDiagram::Flowchart(model),
        #[cfg(feature = "diagram-gantt")]
        RenderSemanticModel::Gantt(model) => AsciiDiagram::Gantt(
            merman_model::families::gantt::GanttTerminalView::from_render(model),
        ),
        #[cfg(feature = "diagram-git-graph")]
        RenderSemanticModel::GitGraph(model) => AsciiDiagram::GitGraph(model),
        #[cfg(feature = "diagram-journey")]
        RenderSemanticModel::Journey(model) => AsciiDiagram::Journey(model),
        #[cfg(feature = "diagram-json")]
        RenderSemanticModel::Json(model) => AsciiDiagram::Json(model),
        #[cfg(feature = "diagram-kanban")]
        RenderSemanticModel::Kanban(model) => AsciiDiagram::Kanban(
            merman_model::families::kanban::KanbanTerminalView::from_render(model),
        ),
        #[cfg(feature = "diagram-mindmap")]
        RenderSemanticModel::Mindmap(model) => AsciiDiagram::Mindmap(
            merman_model::families::mindmap::MindmapTerminalView::from_render(model),
        ),
        #[cfg(feature = "diagram-packet")]
        RenderSemanticModel::Packet(model) => AsciiDiagram::Packet(model),
        #[cfg(feature = "diagram-pie")]
        RenderSemanticModel::Pie(model) => AsciiDiagram::Pie(model),
        #[cfg(feature = "diagram-requirement")]
        RenderSemanticModel::Requirement(model) => AsciiDiagram::Requirement(model),
        #[cfg(feature = "diagram-sequence")]
        RenderSemanticModel::Sequence(model) => AsciiDiagram::Sequence(model),
        #[cfg(feature = "diagram-state")]
        RenderSemanticModel::State(model) => AsciiDiagram::State(
            merman_model::families::state::StateTerminalView::from_render(model),
        ),
        #[cfg(feature = "diagram-timeline")]
        RenderSemanticModel::Timeline(model) => AsciiDiagram::Timeline(model),
        #[cfg(feature = "diagram-tree-view")]
        RenderSemanticModel::TreeView(model) => AsciiDiagram::TreeView(model),
        #[cfg(feature = "diagram-usecase")]
        RenderSemanticModel::Usecase(model) => AsciiDiagram::Usecase(model),
        #[cfg(feature = "diagram-xychart")]
        RenderSemanticModel::XyChart(model) => AsciiDiagram::XyChart {
            model: &model.semantic,
            display: model.display,
        },
        _ => AsciiDiagram::Unsupported(model.kind()),
    }
}

#[cfg(all(feature = "ascii", feature = "lean-presentation"))]
fn render_presentation_ascii_target(
    semantic: PresentationArtifact,
    request: AsciiRequest,
) -> Result<Option<AsciiOutput>, RenderError> {
    let (parsed, operation) = semantic.into_parts();
    let parsed = parsed.parsed();
    let metadata = parsed.metadata();
    let view = ascii_diagram_from_full(parsed.model());
    let source = merman_ascii::AsciiSourceContext {
        diagram_type: &metadata.diagram_type,
        config: &metadata.config,
        semantic_config: metadata.effective_config.as_config(),
        title: metadata.title.as_deref(),
    };
    execute_ascii_render(
        request,
        &metadata.config,
        metadata.effective_config.as_config(),
        &metadata.diagram_type,
        &operation.control,
        |renderer, viewport, resources| {
            renderer.render_model_report(
                &view,
                source,
                viewport,
                &operation.control,
                &operation.context,
                resources,
            )
        },
    )
    .map(|(output, _)| Some(output))
}

#[cfg(any(
    feature = "png",
    feature = "jpeg",
    feature = "pdf",
    feature = "outlined-svg"
))]
fn render_encoded_target<E: From<RenderError> + Send>(
    semantic: PresentationArtifact,
    mut request: SvgRequest,
    target: document::EncodedTarget<'_>,
    admission: &mut document::ExportAdmission<'_, E>,
) -> Result<RenderOutput, E> {
    #[cfg(feature = "native-fonts")]
    request.environment.check_native_fonts()?;
    target.configure(&mut request);
    let matte = mermaid_theme_matte(semantic.metadata(), &request.environment);
    #[cfg(feature = "native-compact")]
    let try_direct = request.prefers_compact();
    // Terminal fallback uses the regular static parity draft and its original pipeline.
    request.output_profile = SvgOutputProfile::MermaidV12Parity;
    #[cfg(not(feature = "native-compact"))]
    type Direct = std::convert::Infallible;
    let (outcome, operation, theme_outcome) =
        with_prepared_family(semantic, &request, true, |artifact, _operation, _theme| {
            #[cfg(feature = "native-compact")]
            if try_direct {
                let matte = matte.filter(|_| _theme.mode == crate::theme::ThemeMode::MermaidParity);
                if let Some(completion) =
                    target.try_direct(&artifact, &request, &_operation.control, matte, admission)?
                {
                    return Ok(Ok(completion));
                }
            }
            artifact
                .render_svg_for_target(
                    &request.options,
                    &request.debug,
                    request.pipeline.as_ref(),
                    crate::svg::SvgGeneration::Static,
                    SvgOutputProfile::MermaidV12Parity,
                )
                .map(|rendered| {
                    #[cfg(feature = "native-compact")]
                    let result = Err::<document::CompletedPaint<E>, _>(rendered);
                    #[cfg(not(feature = "native-compact"))]
                    let result = Err::<Direct, _>(rendered);
                    result
                })
                .map_err(RenderError::from)
        })?;
    let rendered = match outcome {
        #[cfg(feature = "native-compact")]
        Ok(completion) => return completion.finish(&request.environment, theme_outcome),
        #[cfg(not(feature = "native-compact"))]
        Ok(never) => match never {},
        Err(rendered) => rendered,
    };
    let (document, operation) =
        finish_document_target(request, rendered, operation, theme_outcome, matte)?;
    target.export(&document, operation.control, admission)
}

#[cfg(all(test, feature = "svg"))]
mod tests {
    use super::RenderError;

    #[cfg(any(
        feature = "png",
        feature = "jpeg",
        feature = "pdf",
        feature = "outlined-svg"
    ))]
    #[test]
    fn mermaid_matte_uses_trimmed_visible_backgrounds() {
        use merman_model::presentation::{PresentationConfig, PresentationMetadata};

        let background = |paint| {
            let config = crate::MermaidConfig::from_value(serde_json::json!({
                "theme": "dark",
                "themeVariables": { "background": paint }
            }));
            let effective_config = PresentationConfig::from_config_controlled(
                config.clone(),
                &Default::default(),
                &super::OperationControl::new(),
            )
            .unwrap()
            .unwrap();
            super::mermaid_theme_matte(
                &PresentationMetadata {
                    config,
                    effective_config,
                    diagram_type: "info".to_string(),
                    title: None,
                },
                &super::SvgEnvironment::default(),
            )
        };
        assert_eq!(
            background(" #1238 "),
            Some(crate::theme::Color::rgba(0x11, 0x22, 0x33, 0x88))
        );
        assert_eq!(background(" #1230 "), None);

        let base_dark_background = |paint| {
            let config = crate::MermaidConfig::from_value(serde_json::json!({
                "theme": "base",
                "themeVariables": { "darkMode": true, "background": paint }
            }));
            let effective_config = PresentationConfig::from_config_controlled(
                config.clone(),
                &Default::default(),
                &super::OperationControl::new(),
            )
            .unwrap()
            .unwrap();
            super::mermaid_theme_matte(
                &PresentationMetadata {
                    config,
                    effective_config,
                    diagram_type: "info".to_string(),
                    title: None,
                },
                &super::SvgEnvironment::default(),
            )
        };
        assert_eq!(
            base_dark_background("#1F2020"),
            Some(crate::theme::Color::rgb(0x1F, 0x20, 0x20))
        );
        assert_eq!(
            base_dark_background("#0008"),
            Some(crate::theme::Color::rgba(0x00, 0x00, 0x00, 0x88))
        );
        // Light gray (#B0B0B0, WCAG luminance ~0.43) must not be treated as dark (Khroma's
        // luminance < 0.5 check misclassified mid-to-light grays up to #BBBBBB as dark).
        assert_eq!(base_dark_background("#B0B0B0"), None);
    }

    #[cfg(feature = "diagram-flowchart")]
    #[test]
    fn layout_json_writer_checks_cancellation_at_emit() {
        use super::{OperationControl, OperationPhase, RenderTarget, Renderer, SvgRequest};

        let control = OperationControl::new();
        let semantic = Renderer::new()
            .prepare_presentation("flowchart LR\nA --> B", control.clone())
            .unwrap()
            .unwrap();
        let mut written = Vec::new();
        let RenderTarget::LayoutJson(request) = semantic
            .admit_target(RenderTarget::LayoutJson(SvgRequest::default()))
            .unwrap()
        else {
            unreachable!("the admitted target remains layout JSON");
        };
        let error = super::with_prepared_layout_json(semantic, &request, |artifact| {
            control.cancel();
            artifact.write_layout_geometry_json(&mut written, false)?;
            Ok(())
        })
        .unwrap_err();
        assert!(matches!(
            error,
            RenderError::Cancelled(cancellation) if cancellation.phase == OperationPhase::Emit
        ));
        assert!(written.is_empty());
    }

    #[test]
    fn themed_document_input_admission_preserves_request_renderer_environment_precedence() {
        use super::{RenderRequest, Renderer, SvgEnvironment, SvgRequest};
        use crate::theme::{BuiltinPreset, ThemeSelection};
        use merman_model::{
            OperationControl,
            resources::{InputResourceLimitId, InputResourcePolicy},
        };
        use merman_render::resources::{RenderResourcePolicy, ResourceLimitId};

        let theme = ThemeSelection::preset(BuiltinPreset::Studio, None);
        let environment = SvgEnvironment::default().with_resource_policy(
            RenderResourcePolicy::default()
                .with_limit(ResourceLimitId::MaxSourceBytes, 4)
                .unwrap(),
        );
        let request = || {
            RenderRequest::document(
                "flowchart TD\nA --> B",
                OperationControl::new(),
                SvgRequest {
                    environment: environment.clone(),
                    ..Default::default()
                },
            )
            .with_native_theme(theme.clone())
        };
        let input_policy = |limit| {
            InputResourcePolicy::default()
                .with_limit(InputResourceLimitId::MaxSourceBytes, limit)
                .unwrap()
        };
        let explicit_renderer = Renderer::new().with_resource_policy(input_policy(3));
        for (result, maximum) in [
            (Renderer::new().render(request()), 4),
            (explicit_renderer.render(request()), 3),
            (
                explicit_renderer.render(request().with_resource_policy(input_policy(2))),
                2,
            ),
        ] {
            let RenderError::ResourceLimitExceeded(resource) = result.unwrap_err() else {
                panic!("input should be rejected before theme preparation or family admission");
            };
            assert_eq!(resource.id, "max_source_bytes");
            assert_eq!(resource.maximum, maximum);
        }
    }

    #[test]
    fn render_environment_cancellation_maps_to_the_common_cancelled_variant() {
        let cancelled = merman_model::OperationCancelled {
            phase: merman_model::OperationPhase::Layout,
            reason: merman_model::CancelReason::Requested,
        };

        let error = RenderError::from(
            merman_render::environment::RenderEnvironmentError::Cancelled(cancelled),
        );
        let RenderError::Cancelled(mapped) = error else {
            panic!("render-environment cancellation must use the common cancelled variant");
        };
        assert_eq!(mapped, cancelled);
    }

    #[cfg(all(
        feature = "native-fonts",
        any(
            feature = "png",
            feature = "jpeg",
            feature = "pdf",
            feature = "outlined-svg"
        )
    ))]
    #[test]
    fn export_native_font_operation_errors_map_to_canonical_render_terminals() {
        use merman_export::{ExportError, NativeFontError};
        use merman_model::{
            CancelReason, OperationCancelled, OperationLedgerError, OperationPhase,
            OperationResourceDomain, OperationResourceLimitExceeded, OperationResourceOverride,
            OperationResourceProvenance, resources::ResourceProfile,
        };

        let cancelled = OperationCancelled {
            phase: OperationPhase::Layout,
            reason: CancelReason::Requested,
        };
        let mapped_cancelled = RenderError::from(ExportError::NativeFont(
            NativeFontError::Operation(OperationLedgerError::Cancelled(cancelled)),
        ));
        assert!(matches!(mapped_cancelled, RenderError::Cancelled(actual) if actual == cancelled));

        let limit_provenance = OperationResourceProvenance::new(
            OperationResourceDomain::Render,
            Some(ResourceProfile::Constrained),
            [OperationResourceOverride {
                id: "native_font_measurements",
                value: 64,
            }],
        );
        let mapped_limit = RenderError::from(ExportError::NativeFont(NativeFontError::Operation(
            OperationResourceLimitExceeded {
                id: "native_font_measurements",
                phase: OperationPhase::Layout,
                resource_phase: "native-font-measurement",
                limit: 64,
                consumed: 60,
                requested: 5,
                provenance: limit_provenance.clone(),
            }
            .into(),
        )));
        assert!(matches!(
            mapped_limit,
            RenderError::ResourceLimitExceeded(limit)
                if limit.id == "native_font_measurements"
                    && limit.phase == "native-font-measurement"
                    && limit.actual == 65
                    && limit.maximum == 64
                    && limit.cause == super::ResourceLimitCause::Ceiling
                    && limit.provenance == Some(limit_provenance)
        ));

        let overflow_provenance = OperationResourceProvenance::new(
            OperationResourceDomain::Render,
            Some(ResourceProfile::Interactive),
            [OperationResourceOverride {
                id: "max_svg_bytes",
                value: 17,
            }],
        );
        let mapped_overflow = RenderError::from(ExportError::NativeFont(
            NativeFontError::Operation(OperationLedgerError::ArithmeticOverflow {
                id: "max_svg_bytes",
                phase: OperationPhase::Postprocess,
                resource_phase: "svg_postprocess",
                actual: u64::MAX,
                maximum: 17,
                provenance: overflow_provenance.clone(),
            }),
        ));
        assert!(matches!(
            mapped_overflow,
            RenderError::ResourceLimitExceeded(limit)
                if limit.id == "max_svg_bytes"
                    && limit.phase == "svg_postprocess"
                    && limit.actual == u64::MAX
                    && limit.maximum == 17
                    && limit.cause == super::ResourceLimitCause::ArithmeticOverflow
                    && limit.provenance == Some(overflow_provenance)
        ));
    }

    #[cfg(all(
        feature = "native-fonts",
        feature = "png",
        feature = "jpeg",
        feature = "pdf"
    ))]
    #[test]
    fn png_jpeg_and_pdf_export_with_terminated_native_font_context_return_canonical_render_errors()
    {
        use merman_export::{
            NativeFontContext, NativeFontLimits, PdfOptions, RasterOptions, svg_to_jpeg_controlled,
            svg_to_pdf_controlled, svg_to_png_controlled,
        };
        use merman_model::{
            CancelReason, OperationControl, OperationPhase, OperationResourceDomain,
            OperationResourceLimitExceeded, OperationResourceOverride, OperationResourceProvenance,
            resources::ResourceProfile,
        };

        let session = crate::svg::RenderEnvironment::deterministic()
            .begin_session()
            .expect("deterministic render session");
        let svg = crate::svg::finalize_resvg_svg(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="24"><text x="4" y="16">Hello</text></svg>"#,
            &session,
        )
        .expect("sealed SVG");
        let font_bytes = include_bytes!("../../merman-export/tests/fonts/Cousine-Regular.ttf");

        let new_context = |c_ctx: &OperationControl| {
            NativeFontContext::from_font_bytes(
                [font_bytes.to_vec()],
                NativeFontLimits::default(),
                c_ctx,
            )
            .expect("fixture native font context")
        };

        let c_ctx = OperationControl::new();
        let ctx = new_context(&c_ctx);
        c_ctx.cancel();
        let png_err = RenderError::from(
            svg_to_png_controlled(
                &svg,
                &RasterOptions::default().with_font_context(ctx.clone()),
                OperationControl::new(),
            )
            .expect_err("cancelled font context must fail PNG export"),
        );
        let jpeg_err = RenderError::from(
            svg_to_jpeg_controlled(
                &svg,
                &RasterOptions::default().with_font_context(ctx.clone()),
                OperationControl::new(),
            )
            .expect_err("cancelled font context must fail JPEG export"),
        );
        let pdf_err = RenderError::from(
            svg_to_pdf_controlled(
                &svg,
                &PdfOptions::default().with_font_context(ctx),
                OperationControl::new(),
            )
            .expect_err("cancelled font context must fail PDF export"),
        );
        for err in [png_err, jpeg_err, pdf_err] {
            assert!(matches!(
                err,
                RenderError::Cancelled(cancelled)
                    if cancelled.phase == OperationPhase::Layout
                        && cancelled.reason == CancelReason::Requested
            ));
        }

        let c_ctx = OperationControl::new();
        let ctx = new_context(&c_ctx);
        let limit_provenance = OperationResourceProvenance::new(
            OperationResourceDomain::Render,
            Some(ResourceProfile::Constrained),
            [OperationResourceOverride {
                id: "native_font_measurements",
                value: 64,
            }],
        );
        c_ctx.terminate_resource_limit(OperationResourceLimitExceeded {
            id: "native_font_measurements",
            phase: OperationPhase::Layout,
            resource_phase: "native-font-measurement",
            limit: 64,
            consumed: 60,
            requested: 5,
            provenance: limit_provenance.clone(),
        });
        let png_err = RenderError::from(
            svg_to_png_controlled(
                &svg,
                &RasterOptions::default().with_font_context(ctx.clone()),
                OperationControl::new(),
            )
            .expect_err("resource-limited font context must fail PNG export"),
        );
        let jpeg_err = RenderError::from(
            svg_to_jpeg_controlled(
                &svg,
                &RasterOptions::default().with_font_context(ctx.clone()),
                OperationControl::new(),
            )
            .expect_err("resource-limited font context must fail JPEG export"),
        );
        let pdf_err = RenderError::from(
            svg_to_pdf_controlled(
                &svg,
                &PdfOptions::default().with_font_context(ctx),
                OperationControl::new(),
            )
            .expect_err("resource-limited font context must fail PDF export"),
        );
        for err in [png_err, jpeg_err, pdf_err] {
            assert!(matches!(
                err,
                RenderError::ResourceLimitExceeded(limit)
                    if limit.id == "native_font_measurements"
                        && limit.phase == "native-font-measurement"
                        && limit.actual == 65
                        && limit.maximum == 64
                        && limit.cause == super::ResourceLimitCause::Ceiling
                        && limit.provenance == Some(limit_provenance.clone())
            ));
        }

        let c_ctx = OperationControl::new();
        let ctx = new_context(&c_ctx);
        let overflow_provenance = OperationResourceProvenance::new(
            OperationResourceDomain::Render,
            Some(ResourceProfile::Constrained),
            [OperationResourceOverride {
                id: "max_svg_bytes",
                value: 17,
            }],
        );
        c_ctx.terminate_resource_overflow(
            "max_svg_bytes",
            OperationPhase::Postprocess,
            "svg_postprocess",
            u64::MAX,
            17,
            overflow_provenance.clone(),
        );
        let png_err = RenderError::from(
            svg_to_png_controlled(
                &svg,
                &RasterOptions::default().with_font_context(ctx.clone()),
                OperationControl::new(),
            )
            .expect_err("overflow-terminated font context must fail PNG export"),
        );
        let jpeg_err = RenderError::from(
            svg_to_jpeg_controlled(
                &svg,
                &RasterOptions::default().with_font_context(ctx.clone()),
                OperationControl::new(),
            )
            .expect_err("overflow-terminated font context must fail JPEG export"),
        );
        let pdf_err = RenderError::from(
            svg_to_pdf_controlled(
                &svg,
                &PdfOptions::default().with_font_context(ctx),
                OperationControl::new(),
            )
            .expect_err("overflow-terminated font context must fail PDF export"),
        );
        for err in [png_err, jpeg_err, pdf_err] {
            assert!(matches!(
                err,
                RenderError::ResourceLimitExceeded(limit)
                    if limit.id == "max_svg_bytes"
                        && limit.phase == "svg_postprocess"
                        && limit.actual == u64::MAX
                        && limit.maximum == 17
                        && limit.cause == super::ResourceLimitCause::ArithmeticOverflow
                        && limit.provenance == Some(overflow_provenance.clone())
            ));
        }
    }
}
