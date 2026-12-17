use crate::config::SiteConfigState;
use crate::config::presentation::{SiteAppearance, SourcePresentationConfig};
use crate::{
    CompatibilityPolicy, DetectorRegistry, Error, MermaidConfig, MermaidThemeId, OperationControl,
    OperationControlResult, ParsedDiagramRender, RenderDiagramRegistry, Result, theme, time,
};
#[cfg(all(feature = "compat-json", feature = "editor-facts"))]
use crate::{
    DiagramParseOutcome, DiagramParseSnapshot, DiagramSnapshotCapture, EditorSemanticFacts,
    ParsedEditorFacts, family,
};
#[cfg(feature = "compat-json")]
use crate::{DiagramRegistry, ParsedDiagram};
use merman_model::presentation::PresentationMetadata;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

#[path = "parse_pipeline.rs"]
pub(crate) mod parse_pipeline;

type ResolvedSiteConfig =
    std::result::Result<SourcePresentationConfig, theme::ThemeResolutionError>;
type ResolvedSiteAppearance =
    std::result::Result<Arc<SiteAppearance>, Arc<theme::ThemeResolutionError>>;
type SiteAppearanceCache = BTreeMap<(&'static str, MermaidThemeId), ResolvedSiteAppearance>;

#[derive(Clone, Debug)]
struct SiteConfigInitialization {
    site_config: SourcePresentationConfig,
    default_effective_config: ResolvedSiteAppearance,
    materialized_appearances: Arc<Mutex<SiteAppearanceCache>>,
}

impl SiteConfigInitialization {
    fn new(state: &SiteConfigState, policy: CompatibilityPolicy) -> Self {
        let mut site_config = crate::config::compatibility::presentation_site_defaults(policy);
        site_config.merge_site_config(state);
        let default_effective_config = build_default_effective_config(&site_config);
        Self {
            site_config,
            default_effective_config,
            materialized_appearances: Arc::default(),
        }
    }

    fn pinned_defaults() -> Self {
        static DEFAULTS: OnceLock<SiteConfigInitialization> = OnceLock::new();
        DEFAULTS
            .get_or_init(|| {
                let site_config = crate::config::compatibility::presentation_site_defaults(
                    CompatibilityPolicy::default(),
                );
                let default_effective_config = build_default_effective_config(&site_config);
                Self {
                    site_config,
                    default_effective_config,
                    materialized_appearances: Arc::default(),
                }
            })
            .clone()
    }

    fn lock_appearances(&self) -> MutexGuard<'_, SiteAppearanceCache> {
        self.materialized_appearances
            .lock()
            .unwrap_or_else(|poisoned| {
                let appearances = poisoned.into_inner();
                self.materialized_appearances.clear_poison();
                appearances
            })
    }

    fn materialize_appearance(
        &self,
        section: &'static str,
        theme: MermaidThemeId,
        materialize: impl FnOnce() -> OperationControlResult<ResolvedSiteConfig>,
    ) -> OperationControlResult<ResolvedSiteConfig> {
        let key = (section, theme);
        let capacity = merman_model::family::diagram_family_selectors().len();
        let (cached, has_room) = {
            let appearances = self.lock_appearances();
            (appearances.get(&key).cloned(), appearances.len() < capacity)
        };
        let appearance = match cached {
            Some(appearance) => appearance,
            None if !has_room => return materialize(),
            None => {
                let candidate = materialize()?
                    .map(|config| Arc::new(SiteAppearance::new(config)))
                    .map_err(Arc::new);
                let winner = {
                    let mut appearances = self.lock_appearances();
                    let winner = appearances.get(&key).cloned();
                    if winner.is_none() && appearances.len() < capacity {
                        appearances.insert(key, candidate.clone());
                    }
                    winner
                };
                winner.unwrap_or(candidate)
            }
        };
        Ok(appearance
            .map(|appearance| appearance.fork())
            .map_err(Arc::unwrap_or_clone))
    }
}

fn build_default_effective_config(
    site_config: &SourcePresentationConfig,
) -> ResolvedSiteAppearance {
    let mut effective_config = site_config.clone().with_shared_sections();
    theme::apply_theme_defaults(&mut effective_config).map_err(Arc::new)?;
    Ok(Arc::new(SiteAppearance::from_initialized(effective_config)))
}

pub use crate::ParseOptions;

/// Source-phase metadata used by grammar, DB construction, and custom source callbacks.
///
/// This value retains source construction state and must never enter a shared model artifact.
/// Completed metadata is produced by the controlled freeze boundary after source postprocessing.
#[derive(Debug, Clone)]
pub struct SourcePresentationMetadata {
    pub diagram_type: String,
    pub config: MermaidConfig,
    pub effective_config: SourcePresentationConfig,
    pub title: Option<String>,
}

impl SourcePresentationMetadata {
    /// Borrows only immutable values consumed by a family compatibility projector.
    #[cfg(feature = "compat-json")]
    pub(crate) fn compat_json_metadata(
        &self,
    ) -> merman_model::presentation::compat::CompatJsonMetadata<'_> {
        merman_model::presentation::compat::CompatJsonMetadata {
            diagram_type: &self.diagram_type,
            config: self.effective_config.as_config(),
            authored_config: &self.config,
            title: self.title.as_deref(),
        }
    }

    pub(crate) fn freeze_controlled(
        self,
        control: &OperationControl,
    ) -> OperationControlResult<Result<PresentationMetadata>> {
        use crate::config::presentation::{
            presentation_config_error, source_config_construction_policy,
        };
        let effective_config = match self
            .effective_config
            .into_presentation_config_controlled(&source_config_construction_policy(), control)?
        {
            Ok(config) => config,
            Err(error) => return Ok(Err(presentation_config_error(error))),
        };
        control.checkpoint()?;
        Ok(Ok(PresentationMetadata {
            diagram_type: self.diagram_type,
            config: self.config,
            effective_config,
            title: self.title,
        }))
    }
}

/// Headless Mermaid parser engine.
///
/// An engine owns detector/parser registries and a site-level Mermaid configuration. It is cheap
/// to clone when callers need per-request option variants.
#[derive(Debug, Clone)]
pub struct MermaidEngine {
    registry: DetectorRegistry,
    #[cfg(feature = "compat-json")]
    diagram_registry: DiagramRegistry,
    render_diagram_registry: RenderDiagramRegistry,
    initialization: SiteConfigInitialization,
    site: SiteConfigState,
    compatibility_policy: CompatibilityPolicy,
    runtime_policy: merman_model::runtime::RuntimePolicy,
}

impl Default for MermaidEngine {
    fn default() -> Self {
        Self {
            registry: DetectorRegistry::pinned_mermaid_baseline(),
            #[cfg(feature = "compat-json")]
            diagram_registry: DiagramRegistry::pinned_mermaid_baseline(),
            render_diagram_registry: RenderDiagramRegistry::pinned_mermaid_baseline(),
            initialization: SiteConfigInitialization::pinned_defaults(),
            site: SiteConfigState::default(),
            compatibility_policy: CompatibilityPolicy::default(),
            runtime_policy: merman_model::runtime::RuntimePolicy::deterministic(),
        }
    }
}

impl MermaidEngine {
    /// Creates an engine using the pinned Mermaid baseline registries and default site config.
    pub fn new() -> Self {
        Self::default()
    }

    /// Selects the input contract used for future preprocess, parse, and freeze operations.
    pub fn with_compatibility_policy(mut self, policy: CompatibilityPolicy) -> Self {
        if self.compatibility_policy != policy {
            self.compatibility_policy = policy;
            self.registry.set_compatibility_policy(policy);
            self.initialization = SiteConfigInitialization::new(&self.site, policy);
        }
        self
    }

    pub const fn compatibility_policy(&self) -> CompatibilityPolicy {
        self.compatibility_policy
    }

    /// Creates an engine backed by all native system adapters.
    pub fn try_native() -> std::result::Result<Self, merman_model::runtime::RuntimePolicyError> {
        Ok(Self::new().with_runtime_policy(merman_model::runtime::RuntimePolicy::try_native()?))
    }

    pub(crate) fn default_effective_config(&self) -> Result<SourcePresentationConfig> {
        self.initialization
            .default_effective_config
            .as_ref()
            .map(SiteAppearance::fork)
            .map_err(|error| Error::from(error.as_ref().clone()))
    }

    /// Overrides the "today" value used by diagrams that depend on local time (e.g. Gantt).
    ///
    /// This exists primarily to make fixture snapshots deterministic. The default runtime policy
    /// uses the Unix epoch; native callers must explicitly select [`MermaidEngine::try_native`].
    pub fn with_fixed_today(mut self, today: Option<time::CivilDate>) -> Self {
        self.runtime_policy = self.runtime_policy.with_fixed_today(today);
        self
    }

    /// Selects a fixed local UTC offset for diagrams with local-time semantics.
    pub fn try_with_fixed_local_offset_minutes(
        mut self,
        offset_minutes: i32,
    ) -> std::result::Result<Self, merman_model::runtime::RuntimePolicyError> {
        self.runtime_policy = self
            .runtime_policy
            .try_with_fixed_local_offset_minutes(offset_minutes)?;
        Ok(self)
    }

    /// Installs an already-resolved local timezone without consulting ambient process state.
    pub fn with_local_time_zone(mut self, time_zone: time::LocalTimeZone) -> Self {
        self.runtime_policy = self.runtime_policy.with_local_time_zone(time_zone);
        self
    }

    /// Replaces the complete runtime policy used to begin future operations.
    pub fn with_runtime_policy(mut self, policy: merman_model::runtime::RuntimePolicy) -> Self {
        self.runtime_policy = policy;
        self
    }

    /// Replays a previously frozen runtime context without consulting system state.
    pub fn with_operation_context(self, context: merman_model::runtime::OperationContext) -> Self {
        self.with_runtime_policy(
            merman_model::runtime::RuntimePolicy::from_operation_context(context),
        )
    }

    pub fn runtime_policy(&self) -> &merman_model::runtime::RuntimePolicy {
        &self.runtime_policy
    }

    pub fn begin_operation(
        &self,
    ) -> std::result::Result<
        merman_model::runtime::OperationContext,
        merman_model::runtime::RuntimePolicyError,
    > {
        self.runtime_policy.begin_operation()
    }

    /// Returns the fixed local timezone offset configured for this engine.
    pub fn fixed_local_offset_minutes(&self) -> Option<i32> {
        self.runtime_policy.fixed_local_offset_minutes()
    }

    pub fn local_time_zone(&self) -> &time::LocalTimeZone {
        self.runtime_policy.local_time_zone()
    }

    /// Applies site-level Mermaid config defaults.
    /// Explicit `secure` arrays add locks to the hardened defaults and earlier host layers.
    pub fn with_site_config(mut self, site_config: SourcePresentationConfig) -> Self {
        if self.site.append(site_config.into_config()) {
            self.initialization =
                SiteConfigInitialization::new(&self.site, self.compatibility_policy);
        }
        self
    }

    /// Supplies target defaults beneath explicit site and source configuration.
    /// The engine retains its existing source configuration locks.
    #[doc(hidden)]
    pub fn with_site_config_defaults(mut self, defaults: SourcePresentationConfig) -> Self {
        if self.site.prepend_defaults(defaults.into_config()) {
            self.initialization =
                SiteConfigInitialization::new(&self.site, self.compatibility_policy);
        }
        self
    }

    /// Replaces the complete site-config environment while preserving custom registries.
    ///
    /// `None` restores the pinned Mermaid defaults. An explicit config is merged onto those
    /// defaults without inheriting values from the engine's previous site config.
    pub fn with_exact_site_config(mut self, site_config: Option<SourcePresentationConfig>) -> Self {
        self.site = SiteConfigState::exact(site_config.map(SourcePresentationConfig::into_config));
        self.initialization = SiteConfigInitialization::new(&self.site, self.compatibility_policy);
        self
    }

    /// Selects the pinned Mermaid security policy for trusted fixture replay only.
    #[cfg(feature = "compat-json")]
    #[doc(hidden)]
    pub fn with_upstream_compat_site_config(
        mut self,
        site_config: SourcePresentationConfig,
    ) -> Self {
        self.site = SiteConfigState::upstream_compat(site_config.into_config());
        self.initialization = SiteConfigInitialization::new(&self.site, self.compatibility_policy);
        self
    }

    /// Returns the detector registry used for automatic diagram type detection.
    pub fn registry(&self) -> &DetectorRegistry {
        &self.registry
    }

    /// Returns a mutable detector registry for custom diagram detection.
    pub fn registry_mut(&mut self) -> &mut DetectorRegistry {
        &mut self.registry
    }

    fn operation_detector_registry(&self) -> std::borrow::Cow<'_, DetectorRegistry> {
        if self.registry.compatibility_policy() == self.compatibility_policy {
            std::borrow::Cow::Borrowed(&self.registry)
        } else {
            let mut registry = self.registry.clone();
            registry.set_compatibility_policy(self.compatibility_policy);
            std::borrow::Cow::Owned(registry)
        }
    }

    /// Returns the semantic JSON parser registry.
    #[cfg(feature = "compat-json")]
    pub fn diagram_registry(&self) -> &DiagramRegistry {
        &self.diagram_registry
    }

    /// Returns a mutable semantic JSON parser registry for custom diagram adapters.
    #[cfg(feature = "compat-json")]
    pub fn diagram_registry_mut(&mut self) -> &mut DiagramRegistry {
        &mut self.diagram_registry
    }

    /// Returns the typed render-model parser registry.
    pub fn render_diagram_registry(&self) -> &RenderDiagramRegistry {
        &self.render_diagram_registry
    }

    /// Returns a mutable typed render-model parser registry.
    pub fn render_diagram_registry_mut(&mut self) -> &mut RenderDiagramRegistry {
        &mut self.render_diagram_registry
    }

    /// Synchronous variant of [`MermaidEngine::parse_metadata`].
    ///
    /// This is useful for UI render pipelines that are synchronous (e.g. immediate-mode UI),
    /// where introducing an async executor would be awkward. The parsing work is CPU-bound and
    /// does not perform I/O.
    pub fn parse_metadata_sync(&self, text: &str) -> Result<PresentationMetadata> {
        parse_pipeline::ParsePipeline::detect(self, text, ParseOptions::strict()).metadata()
    }

    /// Parses metadata for an already-known diagram type (skips type detection).
    ///
    /// This is intended for integrations that already know the diagram type, e.g. Markdown fences
    /// like ````mermaid` / ` ```flowchart` / ` ```sequenceDiagram`.
    ///
    /// ## Example (Markdown fence)
    ///
    /// ```no_run
    /// use merman_core::MermaidEngine;
    ///
    /// let engine = MermaidEngine::new();
    ///
    /// // Your markdown parser provides the fence info string (e.g. "flowchart", "sequenceDiagram").
    /// let fence = "sequenceDiagram";
    /// let diagram = r#"sequenceDiagram
    ///   Alice->>Bob: Hello
    /// "#;
    ///
    /// // Map fence info strings to merman's internal diagram ids.
    /// let diagram_type = match fence {
    ///     "sequenceDiagram" => "sequence",
    ///     "flowchart" | "graph" => "flowchart-v2",
    ///     "stateDiagram" | "stateDiagram-v2" => "stateDiagram",
    ///     other => other,
    /// };
    ///
    /// let meta = engine
    ///     .parse_metadata_with_type_sync(diagram_type, diagram)?;
    /// # Ok::<(), merman_core::Error>(())
    /// ```
    pub fn parse_metadata_with_type_sync(
        &self,
        diagram_type: &str,
        text: &str,
    ) -> Result<PresentationMetadata> {
        parse_pipeline::ParsePipeline::known_type(self, diagram_type, text, ParseOptions::strict())
            .metadata()
    }

    /// Parses editor-facing semantic facts when a family has a parser-backed implementation.
    ///
    /// Returned spans are byte offsets in the `text` supplied to this method.
    #[cfg(feature = "compat-json")]
    #[cfg(feature = "editor-facts")]
    pub fn parse_editor_semantic_facts_with_type_sync(
        &self,
        diagram_type: &str,
        text: &str,
    ) -> Result<Option<EditorSemanticFacts>> {
        let Some(snapshot) = self.parse_diagram_snapshot_with_type_sync(diagram_type, text)? else {
            return Ok(None);
        };
        let (_, outcome, editor_facts) = snapshot.into_parts();
        if let DiagramParseOutcome::Failed(error @ Error::OperationResourceTerminal(_)) = outcome {
            return Err(error);
        }
        match editor_facts {
            ParsedEditorFacts::Available(facts) => Ok(Some(facts)),
            ParsedEditorFacts::Unavailable => match outcome {
                DiagramParseOutcome::Failed(error @ Error::UnsupportedDiagram { .. })
                    if family::is_builtin_diagram_type(diagram_type) =>
                {
                    Err(error)
                }
                _ => Ok(None),
            },
        }
    }

    /// Async facade for [`MermaidEngine::parse_metadata_sync`].
    ///
    /// The work is CPU-bound and executes synchronously; this method exists for callers that
    /// prefer an async-shaped API.
    pub async fn parse_metadata(&self, text: &str) -> Result<PresentationMetadata> {
        self.parse_metadata_sync(text)
    }

    /// Async facade for [`MermaidEngine::parse_metadata_with_type_sync`].
    ///
    /// The work is CPU-bound and executes synchronously.
    pub async fn parse_metadata_with_type(
        &self,
        diagram_type: &str,
        text: &str,
    ) -> Result<PresentationMetadata> {
        self.parse_metadata_with_type_sync(diagram_type, text)
    }

    /// Synchronous variant of [`MermaidEngine::parse_diagram`].
    ///
    /// Note: callers that want “always returns a diagram” behavior can set
    /// [`ParseOptions::suppress_errors`] to `true` to get an `error` diagram on parse failures.
    #[cfg(feature = "compat-json")]
    pub fn parse_diagram_sync(
        &self,
        text: &str,
        options: ParseOptions,
    ) -> Result<Option<ParsedDiagram>> {
        parse_pipeline::ParsePipeline::detect(self, text, options)
            .parse_json(parse_pipeline::ParseTiming::Json)
    }

    /// Captures semantic JSON or its original error, parser-owned typed warning facts, and
    /// parser-backed editor facts in one operation.
    ///
    /// This is intended for editor integrations that need both diagnostics/facts and the
    /// Mermaid-compatible model. Once preprocessing and detection succeed, family parse errors and
    /// panics are retained inside the snapshot alongside metadata and recovery facts. Successful
    /// snapshots expose warnings through the `warning_facts` field of
    /// [`DiagramParseOutcome::Parsed`]; consumers should not decode the compatibility model's
    /// `warningFacts` field. Consumers must project a retained failure state directly rather than
    /// parsing the source again.
    /// Error suppression is deliberately absent from this API; suppression remains limited to
    /// model-producing JSON and render facades.
    #[cfg(feature = "compat-json")]
    #[cfg(feature = "editor-facts")]
    pub fn parse_diagram_snapshot_sync(&self, text: &str) -> Result<Option<DiagramParseSnapshot>> {
        let control = OperationControl::new();
        self.parse_diagram_snapshot_controlled_sync(text, &control)
            .map_err(Error::from)?
    }

    /// Captures an editor-facing parse operation with cooperative cancellation.
    ///
    /// Cancellation is returned through the outer [`OperationControlResult`] and is never converted
    /// into a Mermaid parse error, failed snapshot, or recovery diagnostic.
    #[cfg(feature = "compat-json")]
    #[cfg(feature = "editor-facts")]
    pub fn parse_diagram_snapshot_controlled_sync(
        &self,
        text: &str,
        control: &OperationControl,
    ) -> OperationControlResult<Result<Option<DiagramParseSnapshot>>> {
        parse_pipeline::ParsePipeline::detect(self, text, ParseOptions::strict())
            .parse_editor_snapshot_controlled(parse_pipeline::ParseTiming::Json, control)
    }

    /// Captures an editor parse operation while retaining preprocessing source-configuration
    /// evidence on non-cancellation failures and on panics after preprocessing completes.
    /// Cooperative cancellation remains the outer error channel and never yields a partial
    /// capture.
    #[cfg(feature = "compat-json")]
    #[cfg(feature = "editor-facts")]
    pub fn capture_diagram_snapshot_controlled_sync(
        &self,
        text: &str,
        control: &OperationControl,
    ) -> OperationControlResult<DiagramSnapshotCapture> {
        parse_pipeline::ParsePipeline::detect(self, text, ParseOptions::strict())
            .capture_editor_snapshot_controlled(parse_pipeline::ParseTiming::Json, control)
    }

    /// Captures one editor-facing parse operation when the diagram type is already known.
    ///
    /// This has the same closed snapshot contract, including parser-owned typed warning facts, as
    /// [`MermaidEngine::parse_diagram_snapshot_sync`], but skips automatic detection. Family parse
    /// failures and panics remain inside the returned snapshot.
    #[cfg(feature = "compat-json")]
    #[cfg(feature = "editor-facts")]
    pub fn parse_diagram_snapshot_with_type_sync(
        &self,
        diagram_type: &str,
        text: &str,
    ) -> Result<Option<DiagramParseSnapshot>> {
        parse_pipeline::ParsePipeline::known_type(self, diagram_type, text, ParseOptions::strict())
            .parse_editor_snapshot(parse_pipeline::ParseTiming::Json)
    }

    /// Async facade for [`MermaidEngine::parse_diagram_sync`].
    ///
    /// The work is CPU-bound and executes synchronously.
    #[cfg(feature = "compat-json")]
    pub async fn parse_diagram(
        &self,
        text: &str,
        options: ParseOptions,
    ) -> Result<Option<ParsedDiagram>> {
        self.parse_diagram_sync(text, options)
    }

    /// Parses a diagram into a typed semantic model optimized for headless layout + SVG rendering.
    ///
    /// Returns family-owned typed structs that the renderer can consume directly, avoiding a
    /// compatibility JSON projection. Explicit custom render adapters retain their named payload.
    pub fn parse_diagram_for_render_model_sync(
        &self,
        text: &str,
        options: ParseOptions,
    ) -> Result<Option<ParsedDiagramRender>> {
        parse_pipeline::ParsePipeline::detect(self, text, options).parse_render_model()
    }

    /// Controlled variant of [`Self::parse_diagram_for_render_model_sync`].
    ///
    /// The caller owns the cloneable operation control and may cancel it from another thread or
    /// task. Cancellation is returned through the outer result and is never folded into a parse
    /// error or a partial render model.
    pub fn parse_diagram_for_render_model_controlled_sync(
        &self,
        text: &str,
        options: ParseOptions,
        operation: &OperationControl,
    ) -> OperationControlResult<Result<Option<ParsedDiagramRender>>> {
        parse_pipeline::ParsePipeline::detect(self, text, options)
            .parse_render_model_controlled(operation)
    }

    /// Parses a typed render model inside a caller-owned runtime context and operation.
    ///
    /// Higher-level render facades use this composition seam to keep runtime values and
    /// cancellation state identical across parsing and target-specific layout/output stages.
    /// Unlike [`Self::parse_diagram_for_render_model_controlled_sync`], this method does not
    /// begin a replacement runtime operation.
    #[doc(hidden)]
    pub fn parse_diagram_for_render_model_controlled_in_context_sync(
        &self,
        text: &str,
        options: ParseOptions,
        operation: &OperationControl,
        operation_context: &merman_model::runtime::OperationContext,
    ) -> OperationControlResult<Result<Option<ParsedDiagramRender>>> {
        parse_pipeline::ParsePipeline::detect(self, text, options)
            .parse_render_model_controlled_in_context(operation, operation_context)
    }

    /// Like the in-context render parser, but returns `None` on top-level detection failure
    /// even in strict mode. Errors from a detected family's parser retain their original type.
    #[doc(hidden)]
    pub fn parse_detected_render_model_in_context_sync(
        &self,
        text: &str,
        options: ParseOptions,
        operation: &OperationControl,
        operation_context: &merman_model::runtime::OperationContext,
    ) -> OperationControlResult<Result<Option<ParsedDiagramRender>>> {
        parse_pipeline::ParsePipeline::detect(self, text, options)
            .allow_missing_diagram()
            .parse_render_model_controlled_in_context(operation, operation_context)
    }

    /// Async facade for [`MermaidEngine::parse_diagram_for_render_model_sync`].
    ///
    /// The work is CPU-bound and executes synchronously.
    pub async fn parse_diagram_for_render_model(
        &self,
        text: &str,
        options: ParseOptions,
    ) -> Result<Option<ParsedDiagramRender>> {
        self.parse_diagram_for_render_model_sync(text, options)
    }

    /// Parses a diagram into a typed semantic render model when the diagram type is already known
    /// (skips type detection).
    ///
    /// This is the preferred entrypoint for Markdown renderers and editors that already know the
    /// diagram type from the code fence info string. It avoids the detection pass and can reduce a
    /// small fixed overhead in tight render loops.
    pub fn parse_diagram_for_render_model_with_type_sync(
        &self,
        diagram_type: &str,
        text: &str,
        options: ParseOptions,
    ) -> Result<Option<ParsedDiagramRender>> {
        parse_pipeline::ParsePipeline::known_type(self, diagram_type, text, options)
            .parse_render_model()
    }

    /// Controlled known-type variant of [`Self::parse_diagram_for_render_model_with_type_sync`].
    pub fn parse_diagram_for_render_model_with_type_controlled_sync(
        &self,
        diagram_type: &str,
        text: &str,
        options: ParseOptions,
        operation: &OperationControl,
    ) -> OperationControlResult<Result<Option<ParsedDiagramRender>>> {
        parse_pipeline::ParsePipeline::known_type(self, diagram_type, text, options)
            .parse_render_model_controlled(operation)
    }

    /// Known-type composition seam for a caller-owned runtime context and operation.
    #[doc(hidden)]
    pub fn parse_diagram_for_render_model_with_type_controlled_in_context_sync(
        &self,
        diagram_type: &str,
        text: &str,
        options: ParseOptions,
        operation: &OperationControl,
        operation_context: &merman_model::runtime::OperationContext,
    ) -> OperationControlResult<Result<Option<ParsedDiagramRender>>> {
        parse_pipeline::ParsePipeline::known_type(self, diagram_type, text, options)
            .parse_render_model_controlled_in_context(operation, operation_context)
    }

    /// Async facade for [`MermaidEngine::parse_diagram_for_render_model_with_type_sync`].
    ///
    /// The work is CPU-bound and executes synchronously.
    pub async fn parse_diagram_for_render_model_with_type(
        &self,
        diagram_type: &str,
        text: &str,
        options: ParseOptions,
    ) -> Result<Option<ParsedDiagramRender>> {
        self.parse_diagram_for_render_model_with_type_sync(diagram_type, text, options)
    }

    /// Parses a diagram when the diagram type is already known (skips type detection).
    ///
    /// This is the preferred entrypoint for Markdown renderers and editors that already know the
    /// diagram type from the code fence info string. It avoids the detection pass and can reduce a
    /// small fixed overhead in tight render loops.
    ///
    /// ## Example
    ///
    /// ```no_run
    /// use merman_core::{MermaidEngine, ParseOptions};
    ///
    /// let engine = MermaidEngine::new();
    /// let input = "flowchart TD; A-->B;";
    ///
    /// let parsed = engine
    ///     .parse_diagram_with_type_sync("flowchart-v2", input, ParseOptions::strict())?
    ///     .expect("diagram detected");
    ///
    /// assert_eq!(parsed.meta.diagram_type, "flowchart-v2");
    /// # Ok::<(), merman_core::Error>(())
    /// ```
    #[cfg(feature = "compat-json")]
    pub fn parse_diagram_with_type_sync(
        &self,
        diagram_type: &str,
        text: &str,
        options: ParseOptions,
    ) -> Result<Option<ParsedDiagram>> {
        parse_pipeline::ParsePipeline::known_type(self, diagram_type, text, options)
            .parse_json(parse_pipeline::ParseTiming::None)
    }

    /// Async facade for [`MermaidEngine::parse_diagram_with_type_sync`].
    ///
    /// The work is CPU-bound and executes synchronously.
    #[cfg(feature = "compat-json")]
    pub async fn parse_diagram_with_type(
        &self,
        diagram_type: &str,
        text: &str,
        options: ParseOptions,
    ) -> Result<Option<ParsedDiagram>> {
        self.parse_diagram_with_type_sync(diagram_type, text, options)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn site_appearance_cache_rechecks_winner_and_remaining_capacity() {
        let selectors = merman_model::family::diagram_family_selectors();
        let theme_id = MermaidThemeId::Dark;
        let materialize = || {
            Ok(SourcePresentationConfig::from_value(
                serde_json::json!({"theme": "dark"}),
            ))
        };

        for competing_section in ["flowchart", "sequence"] {
            let initialization = SiteConfigInitialization::new(
                &SiteConfigState::default(),
                CompatibilityPolicy::default(),
            );
            let cache = &initialization.materialized_appearances;
            let seed = Arc::new(SiteAppearance::new(SourcePresentationConfig::empty_object()));
            cache.lock().unwrap().extend(
                selectors
                    .iter()
                    .take(selectors.len() - 1)
                    .map(|selector| ((selector.feature, theme_id), Ok(Arc::clone(&seed)))),
            );

            let mut competing = None;
            let resolved = initialization
                .materialize_appearance("flowchart", theme_id, || {
                    assert!(cache.try_lock().is_ok());
                    competing = Some(
                        initialization
                            .materialize_appearance(competing_section, theme_id, || {
                                Ok(materialize())
                            })
                            .unwrap()
                            .unwrap(),
                    );
                    Ok(materialize())
                })
                .unwrap()
                .unwrap();
            let competing = competing.unwrap();
            assert_eq!(resolved, competing);
            assert_eq!(
                resolved
                    .as_config()
                    .shares_storage_with(competing.as_config()),
                competing_section == "flowchart",
            );
            let entries = cache.lock().unwrap();
            assert_eq!(entries.len(), selectors.len());
            assert!(entries.contains_key(&(competing_section, theme_id)));
        }
    }

    #[cfg(panic = "unwind")]
    #[test]
    fn site_appearance_cache_resumes_memoization_after_poison() {
        let initialization = SiteConfigInitialization::new(
            &SiteConfigState::default(),
            CompatibilityPolicy::default(),
        );
        let cache = &initialization.materialized_appearances;
        let poison = || {
            let unwind = std::panic::catch_unwind(|| {
                let _guard = cache.try_lock().unwrap();
                panic!("poison site appearance cache");
            });
            assert!(unwind.is_err());
            assert!(cache.is_poisoned());
        };
        let theme_id = MermaidThemeId::Dark;
        let error = theme::ThemeResolutionError::EvaluationLimit(
            merman_model::presentation::ThemeEvaluationLimitExceeded {
                limit: "THEME_COLOR_LIMIT",
                requested: "65".to_owned(),
                max: 64,
            },
        );
        let cold = initialization
            .materialize_appearance("flowchart", theme_id, || Ok(Err(error.clone())))
            .unwrap()
            .unwrap_err();
        poison();
        let warm = initialization
            .materialize_appearance("flowchart", theme_id, || panic!("cached error was lost"))
            .unwrap()
            .unwrap_err();
        assert_eq!(cold, error);
        assert_eq!(warm, error);
        assert!(!cache.is_poisoned());

        let cold = initialization
            .materialize_appearance("sequence", theme_id, || {
                poison();
                Ok(Ok(SourcePresentationConfig::from_value(
                    serde_json::json!({"theme": "dark"}),
                )))
            })
            .unwrap()
            .unwrap();
        assert!(!cache.is_poisoned());
        let warm = initialization
            .materialize_appearance("sequence", theme_id, || panic!("recovered write was lost"))
            .unwrap()
            .unwrap();
        assert!(cold.as_config().shares_storage_with(warm.as_config()));
    }
}
