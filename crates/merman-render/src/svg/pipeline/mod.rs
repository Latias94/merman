fn missing_parity(diagram_type: Option<&str>) -> Error {
    Error::MissingCapability {
        capability: crate::RenderCapability::ParitySvg,
        diagram_type: diagram_type.unwrap_or("svg").to_owned(),
    }
}

#[cfg(feature = "parity-svg")]
fn require_parity(session: &RenderSession, diagram_type: Option<&str>) -> Result<()> {
    if !session.supports_capability(crate::RenderCapability::ParitySvg) {
        return Err(missing_parity(diagram_type));
    }
    Ok(())
}

mod builtin;
mod context;
#[cfg(feature = "parity-svg")]
mod embedding;
mod policy;
mod preset;
mod standalone;
#[cfg(feature = "parity-svg")]
mod step_animation;

pub use builtin::{
    CssOverridePolicy, CssOverridePostprocessor, ForeignObjectFallbackPostprocessor,
    RootBackgroundPostprocessor, SanitizeCssPostprocessor, SanitizeSvgAttributesPostprocessor,
    ScopedCssPostprocessor, StripForeignObjectPostprocessor,
};
pub(crate) use builtin::{GitGraphBranchLabelBaselinePostprocessor, RebaseSvgIdsPostprocessor};
pub(crate) use context::SvgPostprocessExecution;
pub use context::{SvgPostprocessContext, SvgPostprocessMetadata};
pub use merman_render_core::math::NativeMathFallbackPolicy;
use merman_render_core::svg_report::{InlineRasterSources, SvgFontSeal};
pub use merman_render_core::svg_report::{SvgReferencePlan, SvgResourceClosure};
#[cfg(feature = "parity-svg")]
use merman_render_core::svg_validation::TerminalSvgValidation;
#[cfg(test)]
#[cfg(feature = "parity-svg")]
use merman_render_core::svg_validation::test_support;
#[cfg(feature = "parity-svg")]
pub(crate) use merman_render_core::svg_xml::SvgStructureMetrics;
pub use policy::SvgOutputPolicy;
pub use preset::SvgPipelinePreset;
pub(crate) use standalone::CertifiedSvgOrigin;
pub use standalone::{StandaloneSvgArtifact, StandaloneSvgTerminalStatus};

/// Internal cross-crate adapter for rebasing ids in Merman-produced SVG.
#[doc(hidden)]
pub fn rebase_svg_ids(
    svg: &str,
    prefix: impl Into<String>,
    session: &RenderSession,
) -> Result<String> {
    SvgPipeline::parity()
        .with_rebased_ids(prefix)
        .process_to_string(svg, session)
}

/// Validates sanitized SVG for Merman's known-host static-inline embedding policy.
///
/// This policy permits ordinary navigation links and same-document fragment references. It is not
/// a general DOM-mount admission contract: the host must not inject or inherit a `<base>` URL that
/// changes how fragment-only references resolve.
#[doc(hidden)]
pub fn validate_static_inline_svg(svg: &str, session: &RenderSession) -> Result<()> {
    #[cfg(not(feature = "parity-svg"))]
    {
        let _ = (svg, session);
        Err(missing_parity(None))
    }
    #[cfg(feature = "parity-svg")]
    {
        require_parity(session, None)?;
        SvgPostprocessExecution::new(session)
            .validation()
            .validate_static_inline(svg)
    }
}

/// Validates renderer output before static-inline fallback and compatibility transformations.
#[doc(hidden)]
pub fn validate_static_inline_svg_admission(svg: &str, session: &RenderSession) -> Result<()> {
    #[cfg(not(feature = "parity-svg"))]
    {
        let _ = (svg, session);
        Err(missing_parity(None))
    }
    #[cfg(feature = "parity-svg")]
    {
        require_parity(session, None)?;
        SvgPostprocessExecution::new(session)
            .validation()
            .validate_static_inline_admission(svg)
    }
}

use crate::environment::RenderSession;
use crate::math::{PreparedMathEvidenceLease, PreparedMathTerminalReceipt};
use crate::svg::SvgOutputProfile;
use crate::{Error, Result};
#[cfg(all(feature = "math", feature = "svg-inline-contract"))]
use merman_model::OperationPhase;
use std::borrow::Cow;
use std::fmt;
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq)]
enum PipelineTerminalValidation {
    Immediate,
    #[cfg(feature = "parity-svg")]
    Deferred,
}

struct PipelineRunResult<'a> {
    svg: Cow<'a, str>,
    #[cfg(feature = "parity-svg")]
    terminal: Option<TerminalSvgValidation>,
    native_math_fallback_count: usize,
}

pub trait SvgPostprocessor: Send + Sync {
    fn name(&self) -> &'static str;

    /// Host CSS injected by this pass after layout, when applicable.
    fn scoped_css(&self) -> Option<&str> {
        None
    }

    fn process<'a>(
        &self,
        svg: Cow<'a, str>,
        ctx: &SvgPostprocessContext<'_>,
    ) -> Result<Cow<'a, str>>;
}

/// SVG that has passed the terminal resvg compatibility and rendering-resource finalizer.
///
/// The inner string cannot be constructed directly. Custom postprocessors operate on an SVG draft
/// before finalization and therefore cannot claim this type. Structural resources are limited to
/// same-document fragments, ordinary image elements require approved, syntactically valid inline
/// raster data URLs, and `feImage` accepts either form. Theme font resources are not embedded.
///
/// ```compile_fail
/// use merman_render::svg::ResvgCompatibleSvg;
///
/// let forged = ResvgCompatibleSvg { svg: "<svg/>".to_string() };
/// ```
#[derive(Clone)]
pub struct ResvgCompatibleSvg {
    svg: String,
    inline_raster_sources: InlineRasterSources,

    prepared_math_evidence: PreparedMathEvidenceLease,
    prepared_math_terminal_receipt: Option<PreparedMathTerminalReceipt>,
    prepared_math_evidence_valid: bool,
    finalization_report: SvgFinalizationReport,
    font_catalog: crate::text::FontCatalog,
    font_source_policy: crate::text::FontSourcePolicy,
}

/// Immutable evidence produced by the terminal SVG finalizer.
///
/// Raw SVG drafts do not carry this report. It is created only after the exact selected artifact
/// has completed XML, CSS, reference, and resource validation. The retained preset identifies the
/// pipeline that produced those exact bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SvgFinalizationReport {
    preset: SvgPipelinePreset,
    postprocessor_names: Box<[String]>,
    drop_native_duplicate_fallbacks: bool,
    reference_plan: SvgReferencePlan,
    resource_closure: SvgResourceClosure,
    text_element_count: usize,
    font_seal: SvgFontSeal,
    fallback_css_residual: bool,
    native_math_fallback_count: usize,
}

impl SvgFinalizationReport {
    pub const fn preset(&self) -> SvgPipelinePreset {
        self.preset
    }

    pub fn postprocessor_names(&self) -> &[String] {
        &self.postprocessor_names
    }

    pub const fn drop_native_duplicate_fallbacks(&self) -> bool {
        self.drop_native_duplicate_fallbacks
    }

    pub const fn reference_plan(&self) -> &SvgReferencePlan {
        &self.reference_plan
    }

    pub const fn resource_closure(&self) -> &SvgResourceClosure {
        &self.resource_closure
    }

    /// Counts authored SVG `<text>` elements with descendant character data (including
    /// whitespace) or an effective local `<tref>`. It does not inspect the referenced text,
    /// count `<use>` instances, or predict visibility, whitespace trimming, or native font use.
    pub const fn text_element_count(&self) -> usize {
        self.text_element_count
    }

    /// Returns whether readable HTML projection encountered CSS whose native rendering may differ.
    ///
    /// This diagnostic only lowers fidelity admission; it does not establish resource or font safety.
    pub const fn fallback_css_residual(&self) -> bool {
        self.fallback_css_residual
    }

    pub const fn native_math_fallback_residual(&self) -> bool {
        self.native_math_fallback_count() != 0
    }

    /// Number of emitted math occurrences handled by the configured fallback.
    pub const fn native_math_fallback_count(&self) -> usize {
        self.native_math_fallback_count
    }

    pub(crate) const fn font_seal(&self) -> &SvgFontSeal {
        &self.font_seal
    }

    #[cfg(feature = "parity-svg")]
    fn from_pipeline(
        pipeline: &SvgPipeline,
        family: Option<crate::DiagramFamilyId>,
        split_publication: bool,
        terminal: TerminalSvgValidation,
        native_math_fallback_count: usize,
    ) -> Self {
        Self {
            preset: pipeline.preset,
            postprocessor_names: pipeline.executed_postprocessor_names(family, split_publication),
            drop_native_duplicate_fallbacks: pipeline.drop_native_duplicate_fallbacks,
            reference_plan: terminal.reference_plan,
            resource_closure: terminal.resource_closure,
            text_element_count: terminal.text_elements,
            font_seal: terminal.font_seal,
            fallback_css_residual: terminal.fallback_css_residual,
            native_math_fallback_count,
        }
    }
}

impl ResvgCompatibleSvg {
    #[allow(
        clippy::too_many_arguments,
        reason = "Terminal sealing binds the exact artifact, family scope, math evidence, and session."
    )]
    #[cfg(feature = "parity-svg")]
    fn seal(
        svg: String,
        terminal: Option<TerminalSvgValidation>,
        family: Option<crate::DiagramFamilyId>,
        prepared_math_evidence: PreparedMathEvidenceLease,
        prepared_math_evidence_valid: bool,
        native_math_fallback_count: usize,
        pipeline: &SvgPipeline,
        session: &RenderSession,
    ) -> Result<Self> {
        let execution = SvgPostprocessExecution::new(session);
        let had_prepared_math = prepared_math_evidence_valid && !prepared_math_evidence.is_empty();
        let prepared_math_evidence = if prepared_math_evidence_valid {
            if native_math_fallback_count != 0 {
                prepared_math_evidence.without_unavailable()
            } else {
                prepared_math_evidence
            }
        } else {
            PreparedMathEvidenceLease::default()
        };
        // Math evidence errors precede terminal resource errors. The receipt remains bound to
        // the exact SVG bytes retained by the sealed artifact.
        let prepared_math_terminal_receipt = if prepared_math_evidence.is_empty() {
            None
        } else {
            PreparedMathTerminalReceipt::from_terminal_svg_with_checkpoints(
                &svg,
                &prepared_math_evidence,
                &mut || execution.checkpoint(),
            )?
        };
        let mut terminal = match terminal {
            Some(terminal) => terminal,
            None => execution.validation().validate_native(&svg)?,
        };
        execution.checkpoint()?;
        let font_catalog = session.font_catalog().clone();
        let font_source_policy = session.font_source_policy().clone();
        execution.checkpoint()?;
        Ok(Self {
            svg,
            inline_raster_sources: std::mem::take(&mut terminal.inline_raster_sources),

            prepared_math_evidence,
            prepared_math_terminal_receipt,
            prepared_math_evidence_valid,
            finalization_report: SvgFinalizationReport::from_pipeline(
                pipeline,
                family,
                pipeline.splits_publication(had_prepared_math),
                terminal,
                native_math_fallback_count,
            ),
            font_catalog,
            font_source_policy,
        })
    }

    pub fn as_str(&self) -> &str {
        &self.svg
    }

    pub(crate) const fn prepared_math_terminal_receipt(
        &self,
    ) -> Option<&PreparedMathTerminalReceipt> {
        self.prepared_math_terminal_receipt.as_ref()
    }

    pub(crate) fn prepared_math_evidence_count(&self) -> usize {
        self.prepared_math_evidence.entries().len()
    }

    pub(crate) const fn prepared_math_evidence_valid(&self) -> bool {
        self.prepared_math_evidence_valid
    }

    pub(crate) const fn prepared_math_evidence_lease(&self) -> &PreparedMathEvidenceLease {
        &self.prepared_math_evidence
    }

    /// Projects the sealed artifact to SVG text and discards its export resources and proofs.
    pub fn into_string(self) -> String {
        self.svg
    }

    /// Returns the reference-expansion preflight retained at terminal finalization.
    pub const fn reference_plan(&self) -> &SvgReferencePlan {
        self.finalization_report.reference_plan()
    }

    /// Returns the terminal same-document and inline-resource inventory.
    pub const fn resource_closure(&self) -> &SvgResourceClosure {
        self.finalization_report.resource_closure()
    }

    /// Yields each effective inline raster href with its reference-expanded occurrence count.
    #[doc(hidden)]
    pub fn inline_raster_sources(&self) -> impl Iterator<Item = (&str, usize)> {
        self.inline_raster_sources
            .iter(self.as_str())
            .map(|(element, href)| {
                (
                    href,
                    self.reference_plan().raw_element_occurrences()[element],
                )
            })
    }

    /// Returns the exact font catalog authorized by the render session.
    pub const fn font_catalog(&self) -> &crate::text::FontCatalog {
        &self.font_catalog
    }

    /// Returns the host-authorized source priority retained for native font resolution.
    pub const fn font_source_policy(&self) -> &crate::text::FontSourcePolicy {
        &self.font_source_policy
    }

    pub const fn finalization_report(&self) -> &SvgFinalizationReport {
        &self.finalization_report
    }
}

impl fmt::Debug for ResvgCompatibleSvg {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResvgCompatibleSvg")
            .field("svg", &self.svg)
            .field(
                "prepared_math_occurrence_count",
                &self.prepared_math_evidence.entries().len(),
            )
            .field(
                "prepared_math_evidence_valid",
                &self.prepared_math_evidence_valid,
            )
            .field(
                "prepared_math_terminal_receipt",
                &self.prepared_math_terminal_receipt,
            )
            .field("finalization_report", &self.finalization_report)
            .field("font_catalog", &self.font_catalog.fingerprint())
            .field("font_source_policy", &self.font_source_policy)
            .finish()
    }
}

impl PartialEq for ResvgCompatibleSvg {
    fn eq(&self, other: &Self) -> bool {
        self.svg == other.svg
            && self.prepared_math_evidence == other.prepared_math_evidence
            && self.prepared_math_terminal_receipt == other.prepared_math_terminal_receipt
            && self.prepared_math_evidence_valid == other.prepared_math_evidence_valid
            && self.finalization_report == other.finalization_report
            && self.font_catalog.fingerprint() == other.font_catalog.fingerprint()
            && self.font_source_policy == other.font_source_policy
    }
}

impl Eq for ResvgCompatibleSvg {}

impl AsRef<str> for ResvgCompatibleSvg {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InlineContract {
    Browser,
    Static,
}

#[derive(Clone)]
#[cfg_attr(not(feature = "parity-svg"), allow(dead_code))]
struct SvgPostprocessorEntry {
    processor: Arc<dyn SvgPostprocessor>,
    families: Option<Box<[crate::DiagramFamilyId]>>,
    preserves_prepared_math: bool,
    preserves_palette_slots: bool,
    publication: bool,
    supports_compact: bool,
    builtin: bool,
}

impl SvgPostprocessorEntry {
    fn untrusted(processor: Arc<dyn SvgPostprocessor>) -> Self {
        Self {
            processor,
            families: None,
            preserves_prepared_math: false,
            preserves_palette_slots: false,
            publication: false,
            supports_compact: false,
            builtin: false,
        }
    }

    // Family-scoped passes run only when rendered family metadata matches the selected family.
    fn applies_to(&self, family: Option<crate::DiagramFamilyId>) -> bool {
        match &self.families {
            Some(required) => family.is_some_and(|actual| required.contains(&actual)),
            None => true,
        }
    }
}

/// Selects which generated styles an SVG consumer needs.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum SvgGeneration {
    /// Retain the complete generated styles for Mermaid-compatible and mutable SVGs.
    #[default]
    Full,
    /// Generate container palette rules only for slots used by the static document.
    ///
    /// This preserves authored CSS and SVG content. Consumer compatibility, animation
    /// projection, and embedding admission are handled by the selected output pipeline.
    Static,
}

#[derive(Clone)]
pub struct SvgPipeline {
    preset: SvgPipelinePreset,
    generation: Option<SvgGeneration>,
    postprocessors: Vec<SvgPostprocessorEntry>,
    drop_native_duplicate_fallbacks: bool,
    native_math_fallback: NativeMathFallbackPolicy,
    inline_contract: Option<InlineContract>,
    isolate_ids: bool,
}

impl fmt::Debug for SvgPipeline {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names = self
            .postprocessors
            .iter()
            .map(|pass| pass.processor.name())
            .collect::<Vec<_>>();

        f.debug_struct("SvgPipeline")
            .field("preset", &self.preset)
            .field("generation", &self.generation)
            .field("postprocessors", &names)
            .field(
                "drop_native_duplicate_fallbacks",
                &self.drop_native_duplicate_fallbacks,
            )
            .field("inline_contract", &self.inline_contract)
            .field("native_math_fallback", &self.native_math_fallback)
            .field("isolate_ids", &self.isolate_ids)
            .finish()
    }
}

impl Default for SvgPipeline {
    fn default() -> Self {
        Self::parity()
    }
}

impl SvgPipeline {
    /// Default browser-facing SVG; preserves Mermaid labels and styles without text overlays.
    pub fn parity() -> Self {
        Self::from_preset(SvgPipelinePreset::Parity)
    }

    /// Advanced text overlay for consumers that ignore HTML labels.
    ///
    /// Browsers may show duplicate text. Prefer [`Self::parity`] for browser previews or
    /// [`Self::resvg_safe`] for resvg/usvg compatibility. See [`SvgPipelinePreset::Readable`].
    pub fn readable() -> Self {
        Self::from_preset(SvgPipelinePreset::Readable)
    }

    /// Converts HTML labels and applies terminal resvg compatibility cleanup and validation.
    pub fn resvg_safe() -> Self {
        Self::from_preset(SvgPipelinePreset::ResvgSafe)
    }

    pub fn from_preset(preset: SvgPipelinePreset) -> Self {
        Self {
            preset,
            generation: None,
            postprocessors: Vec::new(),
            drop_native_duplicate_fallbacks: false,
            native_math_fallback: NativeMathFallbackPolicy::Strict,
            inline_contract: None,
            isolate_ids: false,
        }
    }

    /// Returns whether any registered postprocessor (built-in or host-supplied) applies to this output.
    pub(crate) fn has_any_postprocessors(&self, family: Option<crate::DiagramFamilyId>) -> bool {
        self.postprocessors
            .iter()
            .any(|entry| entry.applies_to(family))
    }

    /// Returns whether a host-provided postprocessor applies to this output.
    pub(crate) fn has_host_postprocessors(&self, family: Option<crate::DiagramFamilyId>) -> bool {
        self.postprocessors
            .iter()
            .any(|entry| !entry.builtin && entry.applies_to(family))
    }

    pub fn preset(&self) -> SvgPipelinePreset {
        self.preset
    }

    /// Returns whether the pipeline enforces an inline embedding contract or ID isolation.
    pub(crate) const fn requires_inline_or_id_processing(&self) -> bool {
        self.inline_contract.is_some() || self.isolate_ids
    }

    pub(crate) fn validate_output_profile(
        &self,
        profile: SvgOutputProfile,
        family: Option<crate::DiagramFamilyId>,
    ) -> Result<()> {
        if profile == SvgOutputProfile::NativeCompact
            && ((self.preset != SvgPipelinePreset::Parity
                && self.native_math_fallback == NativeMathFallbackPolicy::Strict)
                || self.postprocessors.iter().any(|entry| {
                    entry.applies_to(family)
                        && (!entry.supports_compact || self.preset != SvgPipelinePreset::Parity)
                }))
        {
            return Err(Error::UnsupportedSvgOutputProfile {
                profile,
                reason: "the compact profile does not support SVG transformations",
            });
        }
        Ok(())
    }

    pub(crate) fn splits_publication(&self, has_prepared_math: bool) -> bool {
        has_prepared_math && self.inline_contract.is_some()
    }

    #[cfg(feature = "parity-svg")]
    fn executed_postprocessor_names(
        &self,
        family: Option<crate::DiagramFamilyId>,
        split_publication: bool,
    ) -> Box<[String]> {
        if split_publication {
            self.postprocessors
                .iter()
                .filter(|entry| !entry.publication && entry.applies_to(family))
                .chain(
                    self.postprocessors
                        .iter()
                        .filter(|entry| entry.publication && entry.applies_to(family)),
                )
                .map(|entry| entry.processor.name().to_string())
                .collect::<Vec<_>>()
                .into_boxed_slice()
        } else {
            self.postprocessors
                .iter()
                .filter(|entry| entry.applies_to(family))
                .map(|entry| entry.processor.name().to_string())
                .collect::<Vec<_>>()
                .into_boxed_slice()
        }
    }

    /// Selects the generation policy for renderer-owned Mermaid SVG drafts.
    ///
    /// Ordinary SVG defaults to [`SvgGeneration::Full`]. Resvg-safe SVG and encoded export
    /// targets default to [`SvgGeneration::Static`]. Opaque postprocessors receive the full
    /// draft because they can introduce new palette slots. Processing existing SVG runs the
    /// same stages in either mode.
    pub fn with_generation(mut self, generation: SvgGeneration) -> Self {
        self.generation = Some(generation);
        self
    }

    pub(crate) fn generation_for(
        &self,
        family: crate::DiagramFamilyId,
        default: SvgGeneration,
    ) -> SvgGeneration {
        let default = if self.preset == SvgPipelinePreset::ResvgSafe {
            SvgGeneration::Static
        } else {
            default
        };
        match self.generation.unwrap_or(default) {
            SvgGeneration::Static
                if self.inline_contract != Some(InlineContract::Browser)
                    && self.postprocessors.iter().all(|entry| {
                        !entry.applies_to(Some(family)) || entry.preserves_palette_slots
                    }) =>
            {
                SvgGeneration::Static
            }
            _ => SvgGeneration::Full,
        }
    }

    /// Keeps every configured draft transformation while replacing the terminal output contract.
    pub fn with_preset(mut self, preset: SvgPipelinePreset) -> Self {
        self.preset = preset;
        self
    }

    pub fn into_resvg_safe(self) -> Self {
        self.with_preset(SvgPipelinePreset::ResvgSafe)
    }

    pub fn with_drop_native_duplicate_fallbacks(mut self, drop: bool) -> Self {
        self.drop_native_duplicate_fallbacks = drop;
        self
    }

    /// Returns the policy used for unavailable native math.
    pub const fn native_math_fallback_policy(&self) -> NativeMathFallbackPolicy {
        self.native_math_fallback
    }

    /// Selects a policy for unavailable native math.
    pub fn with_native_math_fallback(mut self, policy: NativeMathFallbackPolicy) -> Self {
        self.native_math_fallback = policy;
        self
    }

    /// Adds Merman's static-inline publication contract to this pipeline.
    ///
    /// Admission runs before any lossy compatibility transform. Final validation runs after all
    /// configured transforms and XML 1.0 character cleanup, while the renderer-owned session is
    /// still available for cancellation and cumulative resource accounting.
    #[doc(hidden)]
    pub fn with_static_inline_contract(mut self, id_prefix: impl Into<String>) -> Self {
        self.inline_contract = Some(InlineContract::Static);
        self.push_inline_postprocessors();
        self.with_rebased_ids(id_prefix)
    }

    /// Adds Merman's static-inline publication contract without rebasing SVG IDs.
    ///
    /// Callers embedding the same `(source, theme)` multiple times can render once with this
    /// pipeline and apply [`Self::with_rebased_ids`] + [`validate_static_inline_svg`] per
    /// occurrence to avoid repeated parse, layout, and sanitization passes.
    #[doc(hidden)]
    pub fn with_static_inline_unrebased(mut self) -> Self {
        self.inline_contract = Some(InlineContract::Static);
        self.isolate_ids = true;
        self.push_inline_postprocessors();
        self
    }

    fn push_inline_postprocessors(&mut self) {
        self.push_publication_postprocessor(ForeignObjectFallbackPostprocessor);
        self.push_publication_postprocessor(SanitizeCssPostprocessor);
        self.push_publication_postprocessor(SanitizeSvgAttributesPostprocessor);
    }

    /// Adds Merman's browser-inline publication contract without converting HTML labels.
    ///
    /// Resource and selector-scope checks run before any configured transformation and again
    /// after terminal processing. Safe XHTML labels and browser CSS remain available; select a
    /// compatible preset separately when the consumer also needs a text-only SVG. Custom CSS
    /// animation names remain document-global, matching Mermaid.
    ///
    /// As with the static-inline contract, the host must not introduce a `<base>` URL that changes
    /// the resolution of same-document fragment references.
    #[doc(hidden)]
    pub fn with_browser_inline_contract(mut self, id_prefix: impl Into<String>) -> Self {
        self.inline_contract = Some(InlineContract::Browser);
        self.with_rebased_ids(id_prefix)
    }

    /// Isolates SVG IDs and their references without imposing an embedding safety contract.
    ///
    /// Renderer-certified Mindmap output first drops the redundant background-shape ID retained
    /// by raw Mermaid parity. Other duplicate IDs remain errors.
    #[doc(hidden)]
    pub fn with_rebased_ids(mut self, id_prefix: impl Into<String>) -> Self {
        self.isolate_ids = true;
        let processor = RebaseSvgIdsPostprocessor::new(id_prefix);
        self.postprocessors.push(SvgPostprocessorEntry {
            publication: self.inline_contract.is_some(),
            supports_compact: true,
            builtin: true,
            ..SvgPostprocessorEntry::untrusted(Arc::new(processor))
        });
        self
    }

    pub fn with_postprocessor<P>(mut self, postprocessor: P) -> Self
    where
        P: SvgPostprocessor + 'static,
    {
        self.postprocessors
            .push(SvgPostprocessorEntry::untrusted(Arc::new(postprocessor)));
        self
    }

    pub fn with_shared_postprocessor(mut self, postprocessor: Arc<dyn SvgPostprocessor>) -> Self {
        self.postprocessors
            .push(SvgPostprocessorEntry::untrusted(postprocessor));
        self
    }

    pub fn push_postprocessor<P>(&mut self, postprocessor: P)
    where
        P: SvgPostprocessor + 'static,
    {
        self.postprocessors
            .push(SvgPostprocessorEntry::untrusted(Arc::new(postprocessor)));
    }

    /// Registers a host pass for one diagram family.
    pub fn with_family_postprocessor<P: SvgPostprocessor + 'static>(
        mut self,
        family: crate::DiagramFamilyId,
        postprocessor: P,
    ) -> Self {
        self.push_family_postprocessor(family, postprocessor);
        self
    }

    /// Registers a shared host pass for one diagram family.
    pub fn with_shared_family_postprocessor(
        self,
        family: crate::DiagramFamilyId,
        postprocessor: Arc<dyn SvgPostprocessor>,
    ) -> Self {
        self.with_shared_families_postprocessor([family], postprocessor)
    }

    /// Appends a host pass that runs only on the selected diagram family.
    pub fn push_family_postprocessor<P: SvgPostprocessor + 'static>(
        &mut self,
        family: crate::DiagramFamilyId,
        postprocessor: P,
    ) {
        self.push_families_postprocessor([family], postprocessor);
    }

    /// Registers a host pass for any of the selected families. Duplicate families run once.
    pub fn with_families_postprocessor<P: SvgPostprocessor + 'static>(
        mut self,
        families: impl IntoIterator<Item = crate::DiagramFamilyId>,
        postprocessor: P,
    ) -> Self {
        self.push_families_postprocessor(families, postprocessor);
        self
    }

    /// Registers a shared host pass for any of the selected families.
    pub fn with_shared_families_postprocessor(
        mut self,
        families: impl IntoIterator<Item = crate::DiagramFamilyId>,
        postprocessor: Arc<dyn SvgPostprocessor>,
    ) -> Self {
        self.push_shared_families_postprocessor(families, postprocessor);
        self
    }

    /// Appends a host pass for any of the selected families.
    pub fn push_families_postprocessor<P: SvgPostprocessor + 'static>(
        &mut self,
        families: impl IntoIterator<Item = crate::DiagramFamilyId>,
        postprocessor: P,
    ) {
        self.push_shared_families_postprocessor(families, Arc::new(postprocessor));
    }

    fn push_shared_families_postprocessor(
        &mut self,
        families: impl IntoIterator<Item = crate::DiagramFamilyId>,
        postprocessor: Arc<dyn SvgPostprocessor>,
    ) {
        let families = families.into_iter().collect::<Box<[_]>>();
        if !families.is_empty() {
            self.postprocessors.push(SvgPostprocessorEntry {
                families: Some(families),
                ..SvgPostprocessorEntry::untrusted(postprocessor)
            });
        }
    }

    fn push_publication_postprocessor<P: SvgPostprocessor + 'static>(&mut self, postprocessor: P) {
        self.postprocessors.push(SvgPostprocessorEntry {
            publication: true,
            supports_compact: true,
            builtin: true,
            ..SvgPostprocessorEntry::untrusted(Arc::new(postprocessor))
        });
    }

    /// Registers the built-in root paint pass for either standalone producer.
    fn push_root_background(&mut self, postprocessor: RootBackgroundPostprocessor) {
        self.postprocessors.push(SvgPostprocessorEntry {
            processor: Arc::new(postprocessor),
            families: None,
            preserves_prepared_math: true,
            preserves_palette_slots: true,
            publication: false,
            supports_compact: true,
            builtin: false,
        });
    }

    /// The renderer owns this pass; public host passes must pass runtime verification.
    pub(crate) fn push_family_postprocessor_preserving_prepared_math<P>(
        &mut self,
        family: crate::DiagramFamilyId,
        postprocessor: P,
    ) where
        P: SvgPostprocessor + 'static,
    {
        self.postprocessors.push(SvgPostprocessorEntry {
            processor: Arc::new(postprocessor),
            families: Some(Box::new([family])),
            preserves_prepared_math: true,
            preserves_palette_slots: true,
            publication: false,
            supports_compact: false,
            builtin: true,
        });
    }

    fn push_css_postprocessor<P>(&mut self, postprocessor: P)
    where
        P: SvgPostprocessor + 'static,
    {
        self.postprocessors.push(SvgPostprocessorEntry {
            processor: Arc::new(postprocessor),
            families: None,
            preserves_prepared_math: false,
            preserves_palette_slots: true,
            publication: false,
            supports_compact: false,
            builtin: false,
        });
    }

    /// Whether the pipeline injects host CSS after text layout has completed.
    pub fn has_scoped_css(&self) -> bool {
        self.postprocessors.iter().any(|entry| {
            entry
                .processor
                .scoped_css()
                .is_some_and(|css| !css.trim().is_empty())
        })
    }

    /// Whether the pipeline injects host CSS for the given diagram family after text layout.
    pub fn has_scoped_css_for_family(&self, family: Option<crate::DiagramFamilyId>) -> bool {
        self.postprocessors.iter().any(|entry| {
            entry.applies_to(family)
                && entry
                    .processor
                    .scoped_css()
                    .is_some_and(|css| !css.trim().is_empty())
        })
    }

    pub fn process<'a>(&self, svg: &'a str, session: &RenderSession) -> Result<Cow<'a, str>> {
        let execution = SvgPostprocessExecution::new(session);
        let metadata = SvgPostprocessMetadata::from_svg_with_execution(svg, execution)?;
        self.process_with_metadata(svg, &metadata, session)
    }

    pub fn process_with_metadata<'a>(
        &self,
        svg: &'a str,
        metadata: &SvgPostprocessMetadata,
        session: &RenderSession,
    ) -> Result<Cow<'a, str>> {
        self.process_cow_with_metadata(Cow::Borrowed(svg), metadata, session)
    }

    fn process_cow_with_metadata<'a>(
        &self,
        svg: Cow<'a, str>,
        metadata: &SvgPostprocessMetadata,
        session: &RenderSession,
    ) -> Result<Cow<'a, str>> {
        self.process_cow_with_metadata_and_math_evidence(svg, metadata, session, None)
    }

    pub(super) fn process_cow_with_metadata_and_math_evidence<'a>(
        &self,
        svg: Cow<'a, str>,
        metadata: &SvgPostprocessMetadata,
        session: &RenderSession,
        prepared_math_evidence: Option<&PreparedMathEvidenceLease>,
    ) -> Result<Cow<'a, str>> {
        Ok(self
            .run(
                svg,
                metadata,
                session,
                prepared_math_evidence,
                PipelineTerminalValidation::Immediate,
            )?
            .svg)
    }

    fn is_identity_for(&self, metadata: &SvgPostprocessMetadata) -> bool {
        self.preset == SvgPipelinePreset::Parity
            && self.inline_contract.is_none()
            && !self.isolate_ids
            && self
                .postprocessors
                .iter()
                .all(|entry| !entry.applies_to(metadata.family_id()))
    }

    fn run<'a>(
        &self,
        svg: Cow<'a, str>,
        metadata: &SvgPostprocessMetadata,
        session: &RenderSession,
        prepared_math_evidence: Option<&PreparedMathEvidenceLease>,
        terminal_validation: PipelineTerminalValidation,
    ) -> Result<PipelineRunResult<'a>> {
        #[cfg(not(feature = "parity-svg"))]
        {
            let _ = (svg, session, prepared_math_evidence, terminal_validation);
            Err(missing_parity(metadata.diagram_type()))
        }
        #[cfg(feature = "parity-svg")]
        {
            require_parity(session, metadata.diagram_type())?;
            let execution = SvgPostprocessExecution::new(session);
            execution.checkpoint()?;
            execution.preflight_svg_byte_count(svg.len())?;
            let mut current =
                crate::xml::strip_forbidden_xml_1_0_chars_cow_with_checkpoints(svg, || {
                    execution.checkpoint()
                })?;
            execution.preflight_svg_byte_count(current.len())?;
            if self.is_identity_for(metadata) {
                // Raw SVG enters through admission once; generated identity output bypasses run.
                execution
                    .validation()
                    .check_resource_budget(current.as_ref())?;
                execution.checkpoint()?;
                return Ok(PipelineRunResult {
                    svg: current,
                    terminal: None,
                    native_math_fallback_count: 0,
                });
            }

            let mut structure = match execution.validation().validate_xml(current.as_ref()) {
                Ok(structure) => structure,
                Err(initial_error)
                    if self.preset == SvgPipelinePreset::ResvgSafe
                        && self.inline_contract.is_none() =>
                {
                    // Browser-facing SVG may contain HTML named entities in serialized attribute
                    // values (for example `&colon;`). They are not XML entities, so run the same
                    // resource-aware attribute sanitizer once before retrying structural validation.
                    // Text/entity errors remain rejected because this pass never rewrites text nodes.
                    let sanitized =
                    merman_render_core::svg_safety::sanitize_element_attributes_cow_with_checkpoints(
                        current.clone(),
                        &mut || execution.checkpoint(),
                    )?;
                    execution.preflight_svg_byte_count(sanitized.len())?;
                    if sanitized.as_ref() == current.as_ref() {
                        return Err(initial_error);
                    }
                    current = sanitized;
                    execution.validation().validate_xml(current.as_ref())?
                }
                Err(error) => return Err(error),
            };
            let has_prepared_math =
                prepared_math_evidence.is_some_and(|evidence| !evidence.is_empty());
            let inline = self.inline_contract.is_some();
            let prepare_for_postprocessors = |mut svg: Cow<'a, str>, structure| {
                for stage in preset::builtin_stages_before_postprocessors(self.preset) {
                    execution.checkpoint()?;
                    let (output, _) =
                        stage.apply(svg, metadata, execution, structure, prepared_math_evidence)?;
                    svg = output;
                    execution.checkpoint()?;
                    execution.preflight_svg_byte_count(svg.len())?;
                }
                if self.isolate_ids {
                    svg = embedding::normalize_renderer_ids(svg, metadata, execution)?;
                }
                Ok::<_, Error>(svg)
            };
            if has_prepared_math || inline {
                current = prepare_for_postprocessors(current, structure)?;
            }
            if self.inline_contract == Some(InlineContract::Static) {
                current = step_animation::project_static(current, execution)?;
            }
            if inline {
                // Admit the input before host passes or any lossy compatibility projection.
                execution
                    .validation()
                    .validate_static_inline_admission(&current)?;
            }

            let mut next_pass_index = 0usize;
            if has_prepared_math {
                let (output, host_output) = self.run_postprocessors(
                    current,
                    metadata,
                    session,
                    Some(false),
                    true,
                    &mut next_pass_index,
                )?;
                current = output;
                if host_output && (self.preset != SvgPipelinePreset::Parity || inline) {
                    current = crate::xml::strip_forbidden_xml_1_0_chars_cow_with_checkpoints(
                        current,
                        || execution.checkpoint(),
                    )?;
                    structure = execution.validation().validate_xml(&current)?;
                    if inline {
                        execution
                            .validation()
                            .validate_static_inline_admission(&current)?;
                    }
                }
            }

            let (output, native_math_fallback_count) =
                self.apply_native_math_fallback(current, prepared_math_evidence, execution)?;
            current = output;
            let fallback_changed = native_math_fallback_count != 0;
            let native_only = prepared_math_evidence
                .filter(|_| fallback_changed)
                .map(PreparedMathEvidenceLease::without_unavailable);
            let effective_evidence = native_only.as_ref().or(prepared_math_evidence);
            if fallback_changed {
                structure = execution.validation().validate_xml(&current)?;
            }

            if inline {
                // Browser XHTML supplies placement. Native geometry comes from the evidence lease.
                execution.checkpoint()?;
                let (projected, math_changed) = preset::BuiltinSvgStage::PreparedMathProjection
                    .apply(current, metadata, execution, structure, effective_evidence)?;
                current = projected;
                execution.checkpoint()?;
                execution.preflight_svg_byte_count(current.len())?;
                if math_changed {
                    structure = execution.validation().validate_xml(&current)?;
                }
                if fallback_changed || math_changed {
                    execution
                        .validation()
                        .validate_static_inline_admission(&current)?;
                }
            } else if !has_prepared_math {
                current = prepare_for_postprocessors(current, structure)?;
            }

            if !has_prepared_math || inline {
                let (output, opaque_output) = self.run_postprocessors(
                    current,
                    metadata,
                    session,
                    has_prepared_math.then_some(true),
                    false,
                    &mut next_pass_index,
                )?;
                current = output;
                if opaque_output && (self.preset != SvgPipelinePreset::Parity || inline) {
                    current = crate::xml::strip_forbidden_xml_1_0_chars_cow_with_checkpoints(
                        current,
                        || execution.checkpoint(),
                    )?;
                    structure = execution.validation().validate_xml(&current)?;
                }
            }
            execution.checkpoint()?;
            let (finalized, _) = preset::apply_preset_cow(
                self.preset,
                current,
                metadata,
                execution,
                structure,
                self.drop_native_duplicate_fallbacks,
                effective_evidence,
            )?;
            let finalized =
                crate::xml::strip_forbidden_xml_1_0_chars_cow_with_checkpoints(finalized, || {
                    execution.checkpoint()
                })?;
            execution.preflight_svg_byte_count(finalized.len())?;
            match self.inline_contract {
                Some(InlineContract::Static) => {
                    execution
                        .validation()
                        .validate_static_inline(finalized.as_ref())?;
                }
                Some(InlineContract::Browser) => {
                    execution
                        .validation()
                        .validate_static_inline_admission(finalized.as_ref())?;
                }
                None => {}
            }
            if terminal_validation == PipelineTerminalValidation::Immediate
                && (self.preset == SvgPipelinePreset::ResvgSafe || self.inline_contract.is_some())
                && let Some(evidence) = effective_evidence.filter(|evidence| !evidence.is_empty())
            {
                PreparedMathTerminalReceipt::from_terminal_svg_with_checkpoints(
                    finalized.as_ref(),
                    evidence,
                    &mut || execution.checkpoint(),
                )?;
            }
            let terminal = if self.preset == SvgPipelinePreset::ResvgSafe
                && terminal_validation == PipelineTerminalValidation::Immediate
            {
                Some(execution.validation().validate_native(finalized.as_ref())?)
            } else {
                if self.preset != SvgPipelinePreset::ResvgSafe && self.inline_contract.is_none() {
                    execution
                        .validation()
                        .check_resource_budget(finalized.as_ref())?;
                }
                None
            };
            // The deferred Resvg path transfers both terminal validation and its trailing checkpoint
            // to `seal`, keeping math-receipt failures ahead of terminal validation failures.
            if self.preset != SvgPipelinePreset::ResvgSafe
                || terminal_validation == PipelineTerminalValidation::Immediate
            {
                execution.checkpoint()?;
            }
            Ok(PipelineRunResult {
                svg: finalized,
                terminal,
                native_math_fallback_count,
            })
        }
    }

    #[cfg(feature = "parity-svg")]
    fn apply_native_math_fallback<'a>(
        &self,
        svg: Cow<'a, str>,
        evidence: Option<&PreparedMathEvidenceLease>,
        execution: SvgPostprocessExecution<'_>,
    ) -> Result<(Cow<'a, str>, usize)> {
        if self.native_math_fallback != NativeMathFallbackPolicy::Strict
            && (self.preset == SvgPipelinePreset::ResvgSafe
                || self.inline_contract == Some(InlineContract::Static))
        {
            return crate::math::fallback_unavailable_math(
                svg,
                evidence,
                execution.work_meter(),
                self.native_math_fallback,
            );
        }
        Ok((svg, 0))
    }

    #[cfg(feature = "svg-inline-contract")]
    pub(crate) fn supports_compact_inline(&self, metadata: &SvgPostprocessMetadata) -> bool {
        self.preset == SvgPipelinePreset::Parity
            && self.isolate_ids
            && self.inline_contract != Some(InlineContract::Static)
            && self
                .postprocessors
                .iter()
                .filter(|entry| entry.applies_to(metadata.family_id()))
                .all(|entry| entry.supports_compact)
    }

    #[cfg(feature = "svg-inline-contract")]
    pub(crate) fn process_compact_inline(
        &self,
        svg: String,
        metadata: &SvgPostprocessMetadata,
        session: &RenderSession,
    ) -> Result<String> {
        let validation = SvgPostprocessExecution::new(session).validation();
        if self.inline_contract.is_some() {
            validation.validate_static_inline_admission(&svg)?;
        }
        let (output, _) =
            self.run_postprocessors(Cow::Owned(svg), metadata, session, None, false, &mut 0)?;
        if self.inline_contract.is_some() {
            validation.validate_static_inline_admission(&output)?;
        }
        Ok(output.into_owned())
    }

    #[cfg(feature = "svg-inline-contract")]
    fn run_postprocessors<'a>(
        &self,
        mut current: Cow<'a, str>,
        metadata: &SvgPostprocessMetadata,
        session: &RenderSession,
        publication_filter: Option<bool>,
        verify_math: bool,
        next_pass_index: &mut usize,
    ) -> Result<(Cow<'a, str>, bool)> {
        let execution = SvgPostprocessExecution::new(session);
        let mut needs_revalidation = false;
        #[cfg(feature = "math")]
        let mut baseline = None;
        for entry in &self.postprocessors {
            if publication_filter.is_some_and(|publication| entry.publication != publication)
                || !entry.applies_to(metadata.family_id())
            {
                continue;
            }
            execution.checkpoint()?;
            let pass_index = *next_pass_index;
            *next_pass_index = next_pass_index.saturating_add(1);
            let postprocessor = &entry.processor;
            let verify_pass = cfg!(feature = "math")
                && verify_math
                && !entry.publication
                && !entry.preserves_prepared_math;
            let ctx = SvgPostprocessContext::new(
                self.preset,
                pass_index,
                postprocessor.name(),
                metadata,
                session,
            )
            .with_prepared_math_preservation(verify_pass);
            #[cfg(feature = "math")]
            let result = if verify_pass {
                let output = postprocessor.process(Cow::Borrowed(current.as_ref()), &ctx);
                match output {
                    Ok(Cow::Borrowed(output))
                        if std::ptr::eq(output.as_ptr(), current.as_ptr())
                            && output.len() == current.len() =>
                    {
                        Ok(current)
                    }
                    Ok(output) => {
                        execution.preflight_svg_byte_count(output.len())?;
                        execution.checkpoint()?;
                        let work = execution.work_meter();
                        work.charge_work(
                            1 + current.len().min(output.len()) / (16 * 1024),
                            OperationPhase::Postprocess,
                        )?;
                        if output.as_ref() == current.as_ref() {
                            Ok(current)
                        } else {
                            let snapshot = match &baseline {
                                Some(snapshot) => snapshot,
                                None => baseline.insert(
                                    crate::math::PreparedMathCarrierSnapshot::capture(
                                        &current,
                                        work,
                                        self.preset == SvgPipelinePreset::ResvgSafe,
                                    )?,
                                ),
                            };
                            snapshot.verify_after_pass(&output, work, postprocessor.name())?;
                            needs_revalidation = true;
                            Ok(Cow::Owned(output.into_owned()))
                        }
                    }
                    Err(error) => Err(error),
                }
            } else {
                baseline = None;
                needs_revalidation = true;
                postprocessor.process(current, &ctx)
            };
            #[cfg(not(feature = "math"))]
            let result = {
                needs_revalidation = true;
                postprocessor.process(current, &ctx)
            };
            execution.checkpoint()?;
            current = match result {
                Ok(current) => current,
                Err(error @ Error::Cancelled(_)) => return Err(error),
                #[cfg(feature = "math")]
                Err(error)
                    if verify_pass
                        && matches!(&error, Error::SvgPostprocess { pass, .. }
                    if pass == "prepared-math-terminal-receipt") =>
                {
                    return Err(
                        crate::math::PreparedMathCarrierSnapshot::attribute_pass_error(
                            error,
                            postprocessor.name(),
                        ),
                    );
                }
                Err(Error::ResourceLimitExceeded(error)) => {
                    return Err(execution.terminate_resource_error(error));
                }
                Err(error) => {
                    return Err(Error::svg_postprocess(
                        postprocessor.name(),
                        error.to_string(),
                    ));
                }
            };
            execution.preflight_svg_byte_count(current.len())?;
        }
        Ok((current, needs_revalidation))
    }

    pub fn process_to_string(&self, svg: &str, session: &RenderSession) -> Result<String> {
        Ok(self.process(svg, session)?.into_owned())
    }

    pub fn process_owned_to_string(&self, svg: String, session: &RenderSession) -> Result<String> {
        let execution = SvgPostprocessExecution::new(session);
        let metadata = SvgPostprocessMetadata::from_svg_with_execution(&svg, execution)?;
        self.process_owned_to_string_with_metadata(svg, &metadata, session)
    }

    pub fn process_to_string_with_metadata(
        &self,
        svg: &str,
        metadata: &SvgPostprocessMetadata,
        session: &RenderSession,
    ) -> Result<String> {
        Ok(self
            .process_with_metadata(svg, metadata, session)?
            .into_owned())
    }

    pub fn process_owned_to_string_with_metadata(
        &self,
        svg: String,
        metadata: &SvgPostprocessMetadata,
        session: &RenderSession,
    ) -> Result<String> {
        Ok(self
            .process_cow_with_metadata(Cow::Owned(svg), metadata, session)?
            .into_owned())
    }

    pub(crate) fn process_generated_with_metadata_and_math_evidence(
        &self,
        svg: String,
        metadata: &SvgPostprocessMetadata,
        session: &RenderSession,
        prepared_math_evidence: Option<&PreparedMathEvidenceLease>,
    ) -> Result<(String, usize)> {
        // An identity pipeline has no input-admission responsibility for our own output.
        // Opaque callbacks remain outside this producer-owned path even if they return equal bytes.
        if self.is_identity_for(metadata) {
            let execution = SvgPostprocessExecution::new(session);
            execution.checkpoint()?;
            execution.preflight_svg_byte_count(svg.len())?;
            return Ok((svg, 0));
        }
        let result = self.run(
            Cow::Owned(svg),
            metadata,
            session,
            prepared_math_evidence,
            PipelineTerminalValidation::Immediate,
        )?;
        Ok((result.svg.into_owned(), result.native_math_fallback_count))
    }

    pub fn process_resvg_compatible(
        &self,
        svg: &str,
        session: &RenderSession,
    ) -> Result<ResvgCompatibleSvg> {
        let execution = SvgPostprocessExecution::new(session);
        let metadata = SvgPostprocessMetadata::from_svg_with_execution(svg, execution)?;
        self.process_resvg_compatible_with_metadata(svg, &metadata, session)
    }

    pub fn process_resvg_compatible_with_metadata(
        &self,
        svg: &str,
        metadata: &SvgPostprocessMetadata,
        session: &RenderSession,
    ) -> Result<ResvgCompatibleSvg> {
        #[cfg(not(feature = "parity-svg"))]
        {
            let _ = (svg, session);
            Err(missing_parity(metadata.diagram_type()))
        }
        #[cfg(feature = "parity-svg")]
        {
            require_parity(session, metadata.diagram_type())?;
            self.ensure_resvg_safe_contract()?;
            let result = self.run(
                Cow::Borrowed(svg),
                metadata,
                session,
                None,
                PipelineTerminalValidation::Immediate,
            )?;
            ResvgCompatibleSvg::seal(
                result.svg.into_owned(),
                result.terminal,
                metadata.family_id(),
                PreparedMathEvidenceLease::default(),
                true,
                result.native_math_fallback_count,
                self,
                session,
            )
        }
    }

    pub fn process_owned_resvg_compatible_with_metadata(
        &self,
        svg: String,
        metadata: &SvgPostprocessMetadata,
        session: &RenderSession,
    ) -> Result<ResvgCompatibleSvg> {
        #[cfg(not(feature = "parity-svg"))]
        {
            let _ = (svg, session);
            Err(missing_parity(metadata.diagram_type()))
        }
        #[cfg(feature = "parity-svg")]
        {
            require_parity(session, metadata.diagram_type())?;
            self.ensure_resvg_safe_contract()?;
            let result = self.run(
                Cow::Owned(svg),
                metadata,
                session,
                None,
                PipelineTerminalValidation::Immediate,
            )?;
            ResvgCompatibleSvg::seal(
                result.svg.into_owned(),
                result.terminal,
                metadata.family_id(),
                PreparedMathEvidenceLease::default(),
                true,
                result.native_math_fallback_count,
                self,
                session,
            )
        }
    }

    pub(crate) fn process_owned_resvg_compatible_with_metadata_and_evidence(
        &self,
        svg: String,
        metadata: &SvgPostprocessMetadata,
        session: &RenderSession,

        prepared_math_evidence: PreparedMathEvidenceLease,
        inherited_math_fallback_count: usize,
    ) -> Result<ResvgCompatibleSvg> {
        #[cfg(not(feature = "parity-svg"))]
        {
            let _ = (
                svg,
                session,
                prepared_math_evidence,
                inherited_math_fallback_count,
            );
            Err(missing_parity(metadata.diagram_type()))
        }
        #[cfg(feature = "parity-svg")]
        {
            require_parity(session, metadata.diagram_type())?;
            self.ensure_resvg_safe_contract()?;
            let result = self.run(
                Cow::Owned(svg),
                metadata,
                session,
                Some(&prepared_math_evidence),
                // The seal preserves math-receipt errors before terminal-resource errors.
                PipelineTerminalValidation::Deferred,
            )?;
            ResvgCompatibleSvg::seal(
                result.svg.into_owned(),
                result.terminal,
                metadata.family_id(),
                prepared_math_evidence,
                true,
                inherited_math_fallback_count + result.native_math_fallback_count,
                self,
                session,
            )
        }
    }

    #[cfg(feature = "parity-svg")]
    fn ensure_resvg_safe_contract(&self) -> Result<()> {
        if self.preset != SvgPipelinePreset::ResvgSafe {
            return Err(Error::svg_postprocess(
                "resvg-finalize",
                "ResvgCompatibleSvg requires the resvg-safe terminal preset",
            ));
        }
        Ok(())
    }
}

#[cfg(all(feature = "native-compact", debug_assertions))]
#[cfg(feature = "parity-svg")]
pub(crate) fn validate_native_compact_svg(svg: &str, session: &RenderSession) -> Result<()> {
    SvgPostprocessExecution::new(session)
        .validation()
        .validate_xml(svg)
        .map(|_| ())
}

/// Finalizes arbitrary SVG for resvg/raster consumption without a family capability.
pub fn finalize_resvg_svg(svg: &str, session: &RenderSession) -> Result<ResvgCompatibleSvg> {
    SvgPipeline::resvg_safe().process_resvg_compatible(svg, session)
}

#[cfg(all(test, feature = "svg-inline-contract"))]
#[test]
fn compact_browser_contract_rejects_external_resources_before_rebasing() {
    let session = crate::environment::RenderEnvironment::deterministic()
        .with_capability_policy(
            crate::RenderCapabilityPolicy::unrestricted()
                .with_denied(crate::RenderCapability::ParitySvg),
        )
        .begin_session()
        .unwrap();
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" id="chart"><image href="https://example.invalid/image.png"/></svg>"#;
    let metadata = SvgPostprocessMetadata::new();
    let strict = SvgPipeline::parity().with_browser_inline_contract("page");
    let off = SvgPipeline::parity().with_rebased_ids("page");
    assert!(
        strict
            .process_compact_inline(svg.into(), &metadata, &session)
            .is_err()
    );
    let output = off
        .process_compact_inline(svg.into(), &metadata, &session)
        .unwrap();
    assert!(output.contains(r#"id="page-chart""#));
    assert!(output.contains("https://example.invalid/image.png"));
}

#[cfg(test)]
#[cfg(feature = "parity-svg")]
mod tests;
