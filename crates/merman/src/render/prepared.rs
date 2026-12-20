#[cfg(feature = "lean-presentation")]
use merman_model::presentation::{PresentationDiagram, PresentationMetadata};
use std::sync::Arc;

use super::{OperationControl, RenderError, RenderOutput, RenderRequest, RenderTarget, Renderer};
use crate::operation_runner::{Operation, PresentationArtifact};
use merman_core::{ParseOptions, ParsedDiagramRender};
use merman_model::resources::{InputResourcePolicy, ModelComplexity};
use merman_model::runtime::OperationContext;

/// A successfully parsed source with frozen semantics, configuration and parse-time runtime facts.
///
/// Cloning shares immutable canonical data. Cancellation and output ledgers are never retained.
/// Parse-affecting changes require a new preparation; completed outputs own their public data.
///
/// ```compile_fail
/// let prepared = merman::PreparedSource::from_json(serde_json::json!({"type": "info"}));
/// ```
#[derive(Debug, Clone)]
pub struct PreparedSource {
    state: Arc<PreparedSourceState>,
}

#[derive(Debug)]
pub(crate) struct PreparedSourceState {
    parsed: ParsedDiagramRender,
    parse_context: OperationContext,
    parse_options: ParseOptions,
    source_bytes: usize,
    complexity: ModelComplexity,
}

impl PreparedSourceState {
    pub(crate) fn new(
        parsed: ParsedDiagramRender,
        parse_context: OperationContext,
        parse_options: ParseOptions,
        source_bytes: usize,
        complexity: ModelComplexity,
    ) -> Self {
        Self {
            parsed,
            parse_context,
            parse_options,
            source_bytes,
            complexity,
        }
    }

    pub(crate) fn metadata(&self) -> &PresentationMetadata {
        self.parsed.metadata()
    }

    pub(crate) fn semantic_kind(&self) -> &'static str {
        self.parsed.model().kind()
    }

    pub(crate) fn family_id(&self) -> Option<merman_model::family::DiagramFamilyId> {
        self.parsed.family_id()
    }

    pub(crate) fn model_complexity(&self) -> ModelComplexity {
        self.complexity
    }

    pub(crate) fn parsed(&self) -> &PresentationDiagram {
        self.parsed.presentation()
    }
}

#[derive(Debug)]
pub(crate) enum OperationPreparedSource {
    Fresh(Box<PreparedSourceState>),
    Retained(PreparedSource),
}

#[cfg(any(
    feature = "svg",
    feature = "lean-draw-list",
    feature = "lean-compact-svg"
))]
pub(super) enum GraphicalInput {
    Unmodified(OperationPreparedSource),
    Projected(Box<PresentationDiagram>),
}

#[cfg(any(
    feature = "svg",
    feature = "lean-draw-list",
    feature = "lean-compact-svg"
))]
impl GraphicalInput {
    pub(super) fn parsed(&self) -> &PresentationDiagram {
        match self {
            Self::Unmodified(source) => source.parsed(),
            Self::Projected(diagram) => diagram,
        }
    }
}

impl OperationPreparedSource {
    pub(crate) fn retain(self) -> PreparedSource {
        match self {
            Self::Fresh(state) => PreparedSource {
                state: Arc::new(*state),
            },
            Self::Retained(source) => source,
        }
    }

    #[cfg(any(
        feature = "svg",
        feature = "lean-draw-list",
        feature = "lean-compact-svg"
    ))]
    pub(super) fn projected_diagram(
        self,
        config: Option<&merman_model::presentation::PresentationConfig>,
        control: &OperationControl,
    ) -> Result<GraphicalInput, RenderError> {
        use merman_model::resources::ResourceProfile;

        let Some(config) = config else {
            return Ok(GraphicalInput::Unmodified(self));
        };
        let (mut metadata, model, context) = match self {
            Self::Fresh(state) => state.parsed.into_presentation().into_parts(),
            Self::Retained(source) => {
                let parsed = source.state.parsed();
                (
                    parsed.metadata().clone(),
                    parsed.model().clone(),
                    parsed.render_context().clone(),
                )
            }
        };
        metadata.effective_config = config.clone();
        let projected = PresentationDiagram::try_from_frozen(
            metadata,
            model,
            context,
            &InputResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput),
            control,
        )?
        .map_err(|error| merman_render::Error::InvalidModel {
            message: error.to_string(),
        })?;
        Ok(GraphicalInput::Projected(Box::new(projected)))
    }
}

impl std::ops::Deref for OperationPreparedSource {
    type Target = PreparedSourceState;

    fn deref(&self) -> &Self::Target {
        match self {
            Self::Fresh(state) => state,
            Self::Retained(source) => &source.state,
        }
    }
}

impl PreparedSource {
    pub fn metadata(&self) -> &PresentationMetadata {
        self.state.metadata()
    }
    pub fn semantic_kind(&self) -> &'static str {
        self.state.semantic_kind()
    }
    pub fn family_id(&self) -> Option<merman_model::family::DiagramFamilyId> {
        self.state.family_id()
    }
    /// Returns the real operation context used to produce the frozen semantic facts.
    pub fn parse_context(&self) -> &OperationContext {
        &self.state.parse_context
    }
    pub fn parse_options(&self) -> ParseOptions {
        self.state.parse_options
    }
    pub fn source_bytes(&self) -> usize {
        self.state.source_bytes
    }
    pub fn model_complexity(&self) -> ModelComplexity {
        self.state.model_complexity()
    }
}

/// Parse-affecting settings for one immutable source preparation.
#[derive(Debug, Clone)]
pub struct PrepareSourceRequest<'a> {
    source: &'a str,
    control: OperationControl,
    parse_options: Option<ParseOptions>,
    resources: Option<InputResourcePolicy>,
}

impl<'a> PrepareSourceRequest<'a> {
    pub fn new(source: &'a str, control: OperationControl) -> Self {
        Self {
            source,
            control,
            parse_options: None,
            resources: None,
        }
    }
    pub fn with_parse_options(mut self, options: ParseOptions) -> Self {
        self.parse_options = Some(options);
        self
    }
    pub fn with_resource_policy(mut self, resources: InputResourcePolicy) -> Self {
        self.resources = Some(resources);
        self
    }
}

impl Renderer {
    /// Parses once using current engine defaults and any explicit preparation overrides.
    pub fn prepare_source(
        &self,
        request: PrepareSourceRequest<'_>,
    ) -> Result<Option<PreparedSource>, RenderError> {
        let request = RenderRequest {
            source: request.source,
            target: RenderTarget::Presentation,
            control: request.control,
            parse_options: request.parse_options,
            resources: request.resources,
            allow_missing_diagram: false,
        };
        let (semantic, _) = self.parse_presentation_request(request)?;
        Ok(semantic.map(PresentationArtifact::into_prepared_source))
    }

    /// Renders frozen semantics under a fresh operation, using this renderer's current policy.
    ///
    /// The target's graphical input defaults apply unless this renderer has an explicit policy.
    /// The renderer's parse defaults and configuration cannot mutate an existing snapshot.
    pub fn render_prepared(
        &self,
        prepared: &PreparedSource,
        target: RenderTarget,
        control: OperationControl,
    ) -> Result<RenderOutput, RenderError> {
        let resources = if self.resources_explicit {
            self.resources
        } else {
            target.svg_input_resource_policy().unwrap_or(self.resources)
        };
        self.render_prepared_with_resource_policy(prepared, target, control, resources)
    }

    /// Renders a prepared source to SVG bytes without constructing unrequested output metadata.
    #[cfg(feature = "svg")]
    pub fn render_prepared_svg_data(
        &self,
        prepared: &PreparedSource,
        request: super::SvgRequest,
        control: OperationControl,
    ) -> Result<String, RenderError> {
        let target = RenderTarget::Svg(request);
        let resources = if self.resources_explicit {
            self.resources
        } else {
            target.svg_input_resource_policy().unwrap_or(self.resources)
        };
        let semantic = Operation::resume_prepared(
            self.presentation_engine().runtime_policy(),
            prepared,
            control,
            resources,
        )?;
        let RenderTarget::Svg(request) = semantic.admit_target(target)? else {
            unreachable!("prepared SVG retains its admitted target");
        };
        super::render_svg_data_target(semantic, request)
    }

    /// Renders frozen semantics to DrawListBin v1 under the request's layout JSON byte limit.
    #[cfg(any(feature = "native-compact", feature = "lean-draw-list"))]
    pub fn render_prepared_draw_list_binary(
        &self,
        prepared: &PreparedSource,
        request: super::DrawListRequest,
        control: OperationControl,
    ) -> Result<Vec<u8>, RenderError> {
        let target = RenderTarget::DrawListJson(request);
        let resources = if self.resources_explicit {
            self.resources
        } else {
            target.svg_input_resource_policy().unwrap_or(self.resources)
        };
        let semantic = Operation::resume_prepared(
            self.presentation_engine().runtime_policy(),
            prepared,
            control,
            resources,
        )?;
        let RenderTarget::DrawListJson(request) = semantic.admit_target(target)? else {
            unreachable!("prepared DrawList retains its admitted target");
        };
        let project = super::project_draw_list_binary(request.expand_markers());
        super::render_draw_list_target(semantic, request.with_expand_markers(false), project)
    }

    /// Renders frozen semantics to DrawList JSON under the request's output byte limit.
    #[cfg(any(feature = "native-compact", feature = "lean-draw-list"))]
    pub fn render_prepared_draw_list_json(
        &self,
        prepared: &PreparedSource,
        request: super::DrawListRequest,
        control: OperationControl,
    ) -> Result<String, RenderError> {
        match self.render_prepared(prepared, RenderTarget::DrawListJson(request), control)? {
            RenderOutput::DrawListJson(Some(json)) => Ok(json),
            RenderOutput::DrawListJson(None) => Err(RenderError::NoDiagram),
            _ => unreachable!("a prepared DrawList JSON target returns DrawList JSON"),
        }
    }

    /// Overrides source/model admission for this output without changing its frozen parse facts.
    pub fn render_prepared_with_resource_policy(
        &self,
        prepared: &PreparedSource,
        target: RenderTarget,
        control: OperationControl,
        resources: InputResourcePolicy,
    ) -> Result<RenderOutput, RenderError> {
        Operation::resume_prepared(
            self.presentation_engine().runtime_policy(),
            prepared,
            control,
            resources,
        )?
        .render(target)
    }
}
