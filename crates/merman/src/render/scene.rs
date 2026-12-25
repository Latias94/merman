//! Compact scene targets using the operation-owned presentation artifact.

use super::*;
#[cfg(all(feature = "lean-draw-list", not(feature = "native-compact")))]
use {merman_model::OperationPhase, merman_render::resources::OperationWorkMeter};

pub(super) fn compact_site_defaults() -> merman_core::presentation::SourcePresentationConfig {
    merman_core::presentation::SourcePresentationConfig::from_value(serde_json::json!({
        "theme": "default",
        "look": "classic",
        "htmlLabels": false,
        "flowchart": { "htmlLabels": false, "curve": "linear" }
    }))
}

/// Options and host services for typed Compact SVG output.
#[cfg(feature = "lean-compact-svg")]
#[derive(Debug, Clone, Default)]
pub struct SceneRequest {
    pub environment: SvgEnvironment,
    pub layout: LayoutOptions,
    pub options: SvgRenderOptions,
}

#[cfg(feature = "lean-compact-svg")]
impl SceneRequest {
    pub fn with_environment(mut self, environment: SvgEnvironment) -> Self {
        self.environment = environment;
        self
    }

    pub fn with_layout(mut self, layout: LayoutOptions) -> Self {
        self.layout = layout;
        self
    }

    pub fn with_options(mut self, options: SvgRenderOptions) -> Self {
        self.options = options;
        self
    }

    pub fn with_text_measurement_policy(
        mut self,
        policy: merman_render::environment::TextMeasurementPolicy,
    ) -> Self {
        self.environment = self.environment.with_text_measurement_policy(policy);
        self
    }

    pub fn with_resource_policy(mut self, policy: merman_render::RenderResourcePolicy) -> Self {
        self.environment = self.environment.with_resource_policy(policy);
        self
    }

    pub fn with_diagram_id(mut self, diagram_id: impl Into<String>) -> Self {
        self.options.diagram_id = Some(diagram_id.into());
        self
    }

    pub fn with_background(mut self, background: merman_render::theme::Color) -> Self {
        self.environment.background = Some(background);
        self
    }
}

#[cfg(feature = "lean-compact-svg")]
impl RenderRequest<'_> {
    pub fn compact_svg<'a>(
        source: &'a str,
        control: OperationControl,
        request: SceneRequest,
    ) -> RenderRequest<'a> {
        RenderRequest::new(source, RenderTarget::CompactSvg(request), control)
    }
}

#[cfg(feature = "lean-compact-svg")]
impl Renderer {
    /// Copies the bounded host services configured on this renderer.
    pub fn default_compact_svg_request(&self) -> SceneRequest {
        SceneRequest::default().with_environment(self.scene_environment())
    }

    /// Renders a classic, plain-text Flowchart or Sequence as typed Compact SVG.
    pub fn render_compact_svg(&self, source: &str) -> Result<String, RenderError> {
        self.render_compact_svg_with(
            source,
            self.default_compact_svg_request(),
            OperationControl::new(),
        )
    }

    /// Renders Compact SVG with explicit layout, measurement, limits, and cancellation.
    pub fn render_compact_svg_with(
        &self,
        source: &str,
        request: SceneRequest,
        control: OperationControl,
    ) -> Result<String, RenderError> {
        let request = self
            .with_ergonomic_input_defaults(RenderRequest::compact_svg(source, control, request));
        match self.render(request)? {
            RenderOutput::CompactSvg(svg) => svg.ok_or(RenderError::NoDiagram),
            _ => Err(RenderError::UnsupportedTarget("compact-svg")),
        }
    }
}

#[cfg(feature = "lean-compact-svg")]
pub(super) fn render_lean_compact_svg_target(
    semantic: PresentationArtifact,
    request: SceneRequest,
) -> Result<String, RenderError> {
    let (parsed, operation) = semantic.into_parts();
    let input = parsed.projected_diagram(
        request.environment.projected_config.as_ref(),
        &operation.control,
    )?;
    let diagram = input.parsed();
    admit_lean_layout(diagram)?;
    let session = request.environment.begin_session_in_context(
        diagram.metadata(),
        operation.context,
        operation.control,
    )?;
    Ok(merman_render::render_lean_compact_svg(
        diagram,
        &request.layout,
        &request.options,
        session,
    )?)
}

#[cfg(all(feature = "lean-draw-list", not(feature = "native-compact")))]
fn emit_lean_draw_list_target<T>(
    semantic: PresentationArtifact,
    request: DrawListRequest,
    emit: impl FnOnce(
        &merman_model::presentation::PresentationDiagram,
        &LayoutOptions,
        &merman_render::SvgRenderOptions,
        &merman_render::draw_list::DrawListOptions,
        merman_render::environment::RenderSession,
    ) -> merman_render::Result<T>,
) -> Result<(T, std::sync::Arc<OperationWorkMeter>), RenderError> {
    let (parsed, operation) = semantic.into_parts();
    let input = parsed.projected_diagram(
        request.environment.projected_config.as_ref(),
        &operation.control,
    )?;
    let diagram = input.parsed();
    admit_lean_layout(diagram)?;
    let session = request.environment.begin_session_in_context(
        diagram.metadata(),
        operation.context,
        operation.control,
    )?;
    let meter = session.work_meter().clone();
    let emitted = emit(
        diagram,
        &request.layout,
        &merman_render::SvgRenderOptions::default(),
        &request.environment.draw_list_options,
        session,
    )?;
    meter
        .checkpoint(OperationPhase::Emit)
        .map_err(merman_render::Error::from)?;
    Ok((emitted, meter))
}

#[cfg(all(feature = "lean-draw-list", not(feature = "native-compact")))]
pub(super) fn render_draw_list_target<T>(
    semantic: PresentationArtifact,
    request: DrawListRequest,
    project: impl FnOnce(DrawList, &OperationWorkMeter) -> Result<T, RenderError>,
) -> Result<T, RenderError> {
    let (draw_list, meter) =
        emit_lean_draw_list_target(semantic, request, merman_render::render_lean_draw_list)?;
    project(draw_list, &meter)
}

#[cfg(all(feature = "lean-draw-list", not(feature = "native-compact")))]
pub(super) fn render_draw_list_binary_target(
    semantic: PresentationArtifact,
    request: DrawListRequest,
) -> Result<Vec<u8>, RenderError> {
    let (bytes, _) = emit_lean_draw_list_target(
        semantic,
        request,
        merman_render::render_lean_draw_list_binary,
    )?;
    Ok(bytes)
}

#[cfg(any(feature = "lean-compact-svg", not(feature = "native-compact")))]
fn admit_lean_layout(
    parsed: &merman_model::presentation::PresentationDiagram,
) -> Result<(), RenderError> {
    let metadata = parsed.metadata();
    let config = &metadata.effective_config;
    if !config.compatibility_policy().is_mermaid_13() {
        return Ok(());
    }
    let requested = if metadata.diagram_type == "flowchart-elk" {
        "elk"
    } else if profile::owns_layout(config, &metadata.diagram_type) {
        config.get_str("layout").unwrap_or_default()
    } else {
        return Ok(());
    };
    let backend = match requested {
        "shoal" if parsed.family_id() == Some(merman_model::family::DiagramFamilyId::FLOWCHART) => {
            return Ok(());
        }
        "dagre" => "dagre",
        "cose-bilkent" => "cose-bilkent",
        "grid" => "grid",
        "layered" => "layered",
        "tala" => "tala",
        "shoal" => "shoal",
        "elk" | "flowchart-elk" => "elk",
        name if name.starts_with("elk.") => "elk",
        _ => return Ok(()),
    };
    Err(merman_render::Error::UnsupportedLayoutBackend {
        backend,
        diagram_type: metadata.diagram_type.clone(),
    }
    .into())
}
