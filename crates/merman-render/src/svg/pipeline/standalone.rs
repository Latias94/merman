use std::borrow::Cow;

use merman_model::OperationPhase;

use crate::Result;
use crate::environment::RenderSession;
use crate::math::PreparedMathEvidenceLease;
use crate::theme::ThemePortabilityRequirement;

use super::{
    ResvgCompatibleSvg, SvgFinalizationReport, SvgPipeline, SvgPipelinePreset,
    SvgPostprocessExecution, SvgPostprocessMetadata,
};

/// Native compatibility of the exact selected standalone SVG bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StandaloneSvgTerminalStatus {
    /// Native compatibility was not requested.
    Unverified,
    /// The selected bytes passed native structural and resource admission.
    Compatible,
    /// The selected bytes do not satisfy native compatibility.
    ValidationFailed,
}

impl StandaloneSvgTerminalStatus {
    pub const fn id(self) -> &'static str {
        match self {
            Self::Unverified => "unverified",
            Self::Compatible => "compatible",
            Self::ValidationFailed => "validation-failed",
        }
    }
}

/// Renderer-certified origin permanently bound to an immutable [`StandaloneSvgArtifact`].
///
/// Never exposed as a detached token, preventing untrusted SVG text from borrowing a family
/// capability or prepared-math lease minted for a different document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CertifiedSvgOrigin {
    pub(crate) family_id: crate::DiagramFamilyId,
    pub(crate) diagram_type: Option<String>,
    pub(crate) diagram_title: Option<String>,
    pub(crate) prepared_math_evidence: Option<PreparedMathEvidenceLease>,
}

/// Immutable SVG output, with native admission only when it was requested.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StandaloneSvgArtifact {
    inner: StandaloneSvgArtifactKind,
    origin: Option<CertifiedSvgOrigin>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum StandaloneSvgArtifactKind {
    ResvgCompatible(ResvgCompatibleSvg),
    Standalone(StandaloneSvg),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct StandaloneSvg {
    svg: String,
    selected_pipeline: SvgPipelinePreset,
    terminal_status: StandaloneSvgTerminalStatus,
    finalization_report: Option<SvgFinalizationReport>,
    native_math_fallback_count: usize,
}

impl StandaloneSvgArtifact {
    pub(crate) fn from_resvg_compatible(
        svg: ResvgCompatibleSvg,
        origin: Option<CertifiedSvgOrigin>,
    ) -> Self {
        Self {
            inner: StandaloneSvgArtifactKind::ResvgCompatible(svg),
            origin,
        }
    }

    pub(crate) fn finalize_exact(
        svg: String,
        pipeline: &SvgPipeline,
        family: Option<crate::DiagramFamilyId>,
        origin: Option<CertifiedSvgOrigin>,
        split_publication: bool,
        session: &RenderSession,
        native_math_fallback_count: usize,
    ) -> Result<Self> {
        let execution = SvgPostprocessExecution::new(session);
        execution.checkpoint()?;
        execution.preflight_svg_byte_count(svg.len())?;
        let (terminal_status, finalization_report) = if session.portability_requirement()
            == ThemePortabilityRequirement::BestEffort
            && pipeline.preset() != SvgPipelinePreset::ResvgSafe
            && native_math_fallback_count == 0
        {
            // The producer owns serialization. Ordinary SVG generation does not request
            // native admission or a second interpretation of its completed document.
            (StandaloneSvgTerminalStatus::Unverified, None)
        } else {
            #[cfg(not(feature = "parity-svg"))]
            {
                let _ = split_publication;
                return Err(super::missing_parity(family.map(|id| id.as_str())));
            }
            #[cfg(feature = "parity-svg")]
            {
                let validation = if pipeline.preset() == SvgPipelinePreset::ResvgSafe {
                    execution.validation().validate_native(&svg)
                } else {
                    execution.validation().observe_native_compatibility(&svg)
                };
                execution.checkpoint()?;
                match validation {
                    Ok(terminal) => (
                        StandaloneSvgTerminalStatus::Compatible,
                        Some(SvgFinalizationReport::from_pipeline(
                            pipeline,
                            family,
                            split_publication,
                            terminal,
                            native_math_fallback_count,
                        )),
                    ),
                    Err(crate::Error::SvgPostprocess { .. })
                        if pipeline.preset() != SvgPipelinePreset::ResvgSafe =>
                    {
                        execution.validation().check_resource_budget(&svg)?;
                        (StandaloneSvgTerminalStatus::ValidationFailed, None)
                    }
                    Err(crate::Error::ResourceLimitExceeded(limit))
                        if pipeline.preset() != SvgPipelinePreset::ResvgSafe
                            && limit.is_svg_backend_compatibility_ceiling() =>
                    {
                        execution.validation().check_resource_budget(&svg)?;
                        (StandaloneSvgTerminalStatus::ValidationFailed, None)
                    }
                    Err(crate::Error::ResourceLimitExceeded(limit)) => {
                        return Err(execution.terminate_resource_error(limit));
                    }
                    Err(error) => return Err(error),
                }
            }
        };
        session.checkpoint(OperationPhase::Postprocess)?;
        Ok(Self {
            inner: StandaloneSvgArtifactKind::Standalone(StandaloneSvg {
                svg,
                selected_pipeline: pipeline.preset(),
                terminal_status,
                finalization_report,
                native_math_fallback_count,
            }),
            origin,
        })
    }

    pub fn as_str(&self) -> &str {
        match &self.inner {
            StandaloneSvgArtifactKind::ResvgCompatible(svg) => svg.as_str(),
            StandaloneSvgArtifactKind::Standalone(svg) => &svg.svg,
        }
    }

    /// Returns the exact selected SVG bytes.
    pub fn native_export_svg(&self) -> &str {
        self.as_str()
    }

    pub const fn selected_pipeline(&self) -> SvgPipelinePreset {
        match &self.inner {
            StandaloneSvgArtifactKind::ResvgCompatible(svg) => svg.finalization_report.preset,
            StandaloneSvgArtifactKind::Standalone(svg) => svg.selected_pipeline,
        }
    }

    pub const fn terminal_status(&self) -> StandaloneSvgTerminalStatus {
        match &self.inner {
            StandaloneSvgArtifactKind::ResvgCompatible(_) => {
                StandaloneSvgTerminalStatus::Compatible
            }
            StandaloneSvgArtifactKind::Standalone(svg) => svg.terminal_status,
        }
    }

    pub const fn finalization_report(&self) -> Option<&SvgFinalizationReport> {
        match &self.inner {
            StandaloneSvgArtifactKind::ResvgCompatible(svg) => Some(&svg.finalization_report),
            StandaloneSvgArtifactKind::Standalone(svg) => svg.finalization_report.as_ref(),
        }
    }

    /// Returns whether native math fallback substituted readable text for unavailable math,
    /// independent of whether native validation succeeded.
    pub const fn native_math_fallback_residual(&self) -> bool {
        self.native_math_fallback_count() != 0
    }

    /// Number of emitted math occurrences handled by the configured fallback.
    pub const fn native_math_fallback_count(&self) -> usize {
        match &self.inner {
            StandaloneSvgArtifactKind::ResvgCompatible(svg) => {
                svg.finalization_report.native_math_fallback_count()
            }
            StandaloneSvgArtifactKind::Standalone(svg) => svg.native_math_fallback_count,
        }
    }

    /// Returns whether terminal source validation proves that no authored SVG text requires
    /// external fonts. Potential text, including whitespace and local `<tref>`s, is
    /// conservatively treated as unresolved even when a native backend would not paint it.
    pub fn text_fonts_are_self_contained(&self) -> bool {
        self.finalization_report()
            .is_some_and(|report| report.font_seal().is_complete())
    }

    pub fn as_resvg_compatible(&self) -> Option<&ResvgCompatibleSvg> {
        match &self.inner {
            StandaloneSvgArtifactKind::ResvgCompatible(svg) => Some(svg),
            StandaloneSvgArtifactKind::Standalone(_) => None,
        }
    }

    pub fn into_string(self) -> String {
        match self.inner {
            StandaloneSvgArtifactKind::ResvgCompatible(svg) => svg.into_string(),
            StandaloneSvgArtifactKind::Standalone(svg) => svg.svg,
        }
    }

    fn postprocess_metadata(
        svg: &str,
        origin: Option<&CertifiedSvgOrigin>,
        session: &RenderSession,
    ) -> Result<SvgPostprocessMetadata> {
        let execution = SvgPostprocessExecution::new(session);
        let mut metadata = SvgPostprocessMetadata::from_svg_with_execution(svg, execution)?;
        if let Some(origin) = origin {
            metadata = metadata.with_family_id(origin.family_id);
            if let Some(diagram_type) = origin.diagram_type.as_deref() {
                metadata = metadata.with_diagram_type(diagram_type);
            }
            metadata = metadata.with_optional_diagram_title(origin.diagram_title.clone());
        }
        Ok(metadata)
    }

    /// Runs an [`SvgPipeline`] over these immutable SVG bytes while preserving the renderer-owned
    /// family identity, diagram metadata, and prepared-math evidence bound to this artifact.
    pub fn process_with_pipeline(
        &self,
        pipeline: &SvgPipeline,
        session: &RenderSession,
    ) -> Result<String> {
        let svg = self.as_str();
        let metadata = Self::postprocess_metadata(svg, self.origin.as_ref(), session)?;
        let math_evidence = self
            .origin
            .as_ref()
            .and_then(|origin| origin.prepared_math_evidence.as_ref());
        Ok(pipeline
            .process_cow_with_metadata_and_math_evidence(
                Cow::Borrowed(svg),
                &metadata,
                session,
                math_evidence,
            )?
            .into_owned())
    }

    /// Consumes this artifact and runs an [`SvgPipeline`] while preserving the renderer-owned
    /// family identity, diagram metadata, and prepared-math evidence bound to this artifact.
    pub fn into_processed_with_pipeline(
        self,
        pipeline: &SvgPipeline,
        session: &RenderSession,
    ) -> Result<String> {
        let Self { inner, origin } = self;
        let svg = match inner {
            StandaloneSvgArtifactKind::ResvgCompatible(svg) => svg.into_string(),
            StandaloneSvgArtifactKind::Standalone(svg) => svg.svg,
        };
        let metadata = Self::postprocess_metadata(&svg, origin.as_ref(), session)?;
        let math_evidence = origin
            .as_ref()
            .and_then(|origin| origin.prepared_math_evidence.as_ref());
        Ok(pipeline
            .process_cow_with_metadata_and_math_evidence(
                Cow::Owned(svg),
                &metadata,
                session,
                math_evidence,
            )?
            .into_owned())
    }
}

impl From<ResvgCompatibleSvg> for StandaloneSvgArtifact {
    fn from(svg: ResvgCompatibleSvg) -> Self {
        Self::from_resvg_compatible(svg, None)
    }
}

impl AsRef<str> for StandaloneSvgArtifact {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

#[cfg(all(test, feature = "parity-svg"))]
mod tests {
    #[cfg(feature = "diagram-journey")]
    use super::super::test_support;
    use super::*;
    use crate::resources::{RenderResourcePolicy, ResourceLimitId};

    fn session_with_max_svg_elements(max_svg_elements: usize) -> RenderSession {
        let policy = RenderResourcePolicy::unbounded_for_trusted_input()
            .with_limit(ResourceLimitId::MaxSvgElements, max_svg_elements)
            .unwrap();
        crate::environment::RenderEnvironment::deterministic()
            .with_resource_policy(policy)
            .begin_session()
            .unwrap()
    }

    #[test]
    #[cfg(feature = "diagram-journey")]
    fn ordinary_generated_svg_does_not_run_terminal_document_observers() {
        for source in [
            #[cfg(all(
                feature = "diagram-class",
                any(feature = "layout-dagre", feature = "layout-elk")
            ))]
            "classDiagram\nA --> B",
            "journey\n  title Release\n  section Delivery\n    Ship: 5: Maintainer",
        ] {
            let parsed = merman_core::MermaidEngine::new()
                .parse_diagram_for_render_model_sync(source, merman_core::ParseOptions::strict())
                .unwrap()
                .unwrap()
                .into_presentation();
            let session = crate::environment::RenderEnvironment::deterministic()
                .begin_session()
                .unwrap();
            let artifact = crate::family::prepare(
                &parsed,
                &crate::LayoutOptions::headless_svg_defaults(),
                session,
            )
            .unwrap();
            let ((svg, terminal_work), xml_work) =
                test_support::measure_xml_validation_work(|| {
                    test_support::measure_terminal_validation_work(|| {
                        artifact
                            .render_svg(
                                &crate::svg::SvgRenderOptions::default(),
                                &crate::svg::SvgDebugOptions::default(),
                            )
                            .unwrap()
                            .finalize_standalone(Some(&SvgPipeline::parity()))
                            .unwrap()
                            .into_string()
                    })
                });
            assert!(!svg.is_empty());
            assert_eq!(xml_work.calls, 0);
            assert_eq!(terminal_work.calls, 0);
            crate::xml_dom::Document::parse(&svg).expect("producer emits valid SVG XML");
        }
    }

    #[test]
    fn foreign_object_finalization_retains_svg_without_native_assurance() {
        let dag = r##"<defs><g id="leaf"><path/></g><g id="branch"><use href="#leaf"/><use href="#leaf"/></g></defs><use href="#branch"/><use href="#branch"/>"##;
        for svg in [
            format!(r#"<svg xmlns="http://www.w3.org/2000/svg"><foreignObject/>{dag}</svg>"#),
            format!(r#"<svg xmlns="http://www.w3.org/2000/svg">{dag}<foreignObject/></svg>"#),
        ] {
            let session = session_with_max_svg_elements(64);
            let artifact = StandaloneSvgArtifact::finalize_exact(
                svg.clone(),
                &SvgPipeline::parity(),
                None,
                None,
                false,
                &session,
                0,
            )
            .expect("ordinary observation retains native-incompatible SVG bytes");

            assert_eq!(
                artifact.terminal_status(),
                StandaloneSvgTerminalStatus::Unverified
            );
            assert!(artifact.finalization_report().is_none());
            assert_eq!(artifact.as_str(), svg);
        }
    }

    #[test]
    fn parity_backend_depth_ceiling_remains_observational() {
        let depth = crate::resources::MAX_RESVG_TREE_DEPTH + 1;
        let mut svg =
            String::from(r#"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1">"#);
        svg.push_str(&"<g>".repeat(depth));
        svg.push_str(&"</g>".repeat(depth));
        svg.push_str("</svg>");

        for (portability, expected_status) in [
            (
                ThemePortabilityRequirement::BestEffort,
                StandaloneSvgTerminalStatus::Unverified,
            ),
            (
                ThemePortabilityRequirement::RequirePortable,
                StandaloneSvgTerminalStatus::ValidationFailed,
            ),
        ] {
            let control = merman_model::OperationControl::new();
            let session = crate::environment::RenderEnvironment::deterministic()
                .with_resource_policy(RenderResourcePolicy::unbounded_for_trusted_input())
                .with_theme_portability_requirement(portability)
                .begin_session_with_control(control.clone())
                .unwrap();
            let artifact = StandaloneSvgArtifact::finalize_exact(
                svg.clone(),
                &SvgPipeline::parity(),
                None,
                None,
                false,
                &session,
                0,
            )
            .expect("backend incompatibility is evidence, not a standalone SVG resource failure");

            assert_eq!(artifact.terminal_status(), expected_status);
            assert!(artifact.finalization_report().is_none());
            assert_eq!(
                control.terminal_checkpoint_at(OperationPhase::Export),
                Ok(())
            );
        }
    }

    #[test]
    fn standalone_validation_failed_artifact_retains_native_math_fallback_residual() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg"><foreignObject/></svg>"#.to_owned();
        for portability in [
            ThemePortabilityRequirement::BestEffort,
            ThemePortabilityRequirement::RequirePortable,
        ] {
            let session = crate::environment::RenderEnvironment::deterministic()
                .with_theme_portability_requirement(portability)
                .begin_session()
                .unwrap();
            let artifact = StandaloneSvgArtifact::finalize_exact(
                svg.clone(),
                &SvgPipeline::parity(),
                None,
                None,
                false,
                &session,
                1,
            )
            .unwrap();
            assert_eq!(
                artifact.terminal_status(),
                StandaloneSvgTerminalStatus::ValidationFailed
            );
            assert!(artifact.finalization_report().is_none());
            assert_eq!(artifact.native_math_fallback_count(), 1);
        }
    }
}
