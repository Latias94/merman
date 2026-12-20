#[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
use crate::common::BindingExportResourceOptions;
#[cfg(all(
    test,
    any(
        feature = "png",
        feature = "jpeg",
        feature = "pdf",
        feature = "outlined-svg"
    )
))]
use crate::common::BindingResourceLimitCause;
#[cfg(any(
    feature = "png",
    feature = "jpeg",
    feature = "pdf",
    feature = "outlined-svg"
))]
use crate::common::binding_export_resource_options;
#[cfg(test)]
use crate::common::binding_runtime_policy_from;
#[cfg(feature = "outlined-svg")]
use crate::common::unsupported_svg_output_profile;
use crate::common::{
    BindingError, BindingOptions, BindingStatus, binding_resource_policy, binding_site_config,
    classify_render_error, classify_render_error_for_target, css_declaration_value,
    finite_positive, internal_json_error, no_diagram_error, normalize_option,
};
use crate::{LayoutBackendOption, ValidatedArtifactContract};
use merman::SourcePresentationConfig;
use merman::svg::{
    LayoutOptions, MeasurementProfileId, RenderCapability, SvgGeneration, SvgOutputProfile,
    SvgPipeline, TextMeasurementPhase, TextMeasurementPolicy, TextMeasurementProfileIdentity,
};
use merman::{OperationControl, RenderOutput, RenderRequest, Renderer, SvgEnvironment, SvgRequest};
use std::sync::OnceLock;

use crate::svg_options::{SvgOutputProfileSelection, ValidatedSvgOverrides};

#[derive(Clone)]
pub(super) struct RenderRequestPlan {
    renderer: Renderer,
    site_layout: Option<LayoutBackendOption>,
    family_site_layouts: Vec<String>,
    background: Option<merman::theme::Color>,
    layout_backend: Option<LayoutBackendOption>,
    shoal_preference: ShoalPreference,
    layout_renderers: [OnceLock<Box<Renderer>>; LayoutBackendOption::ALL.len()],
    #[cfg(feature = "native-compact")]
    web_compact: Option<OnceLock<Box<WebCompactRenderers>>>,
    runtime_policy: merman::model::runtime::RuntimePolicy,
    svg: SvgRequest,
    #[cfg(feature = "draw-list")]
    expand_draw_list_markers: bool,
    parse_options: merman::ParseOptions,
    input_resources: merman::model::resources::InputResourcePolicy,
    resource_profile: merman::model::resources::ResourceProfile,
    render_resources: merman::svg::RenderResourcePolicy,
    #[cfg(feature = "native-fonts")]
    native_font_context: Option<merman::svg::export::NativeFontContext>,
    #[cfg(feature = "outlined-svg")]
    outlines: bool,
    #[cfg(feature = "outlined-svg")]
    outline_options: merman::svg::export::OutlinedSvgOptions,
    #[cfg(feature = "outlined-svg")]
    has_host_text_measurer: bool,
    #[cfg(all(
        feature = "outlined-svg",
        feature = "system-fonts",
        not(target_family = "wasm")
    ))]
    allow_system_fonts: bool,
    #[cfg(any(feature = "png", feature = "jpeg"))]
    raster_options: merman::svg::export::RasterOptions,
    #[cfg(feature = "pdf")]
    pdf_options: merman::svg::export::PdfOptions,
}

#[cfg(feature = "native-compact")]
#[derive(Clone)]
struct WebCompactRenderers {
    defaults: SourcePresentationConfig,
    renderers: [OnceLock<Box<Renderer>>; LayoutBackendOption::ALL.len() + 1],
}

#[cfg(feature = "native-compact")]
impl WebCompactRenderers {
    fn new() -> Self {
        let defaults = serde_json::json!({
            "theme": "default",
            "look": "classic",
            "htmlLabels": false,
            "flowchart": {"htmlLabels": false, "curve": "linear"},
        });
        Self {
            defaults: SourcePresentationConfig::from_value(defaults),
            renderers: Default::default(),
        }
    }

    fn renderer_for(&self, backend: Option<LayoutBackendOption>, renderer: &Renderer) -> &Renderer {
        let index = backend.map_or(LayoutBackendOption::ALL.len(), |backend| backend as usize);
        self.renderers[index].get_or_init(|| {
            let engine = renderer
                .presentation_engine()
                .clone()
                .with_site_config_defaults(self.defaults.clone());
            Box::new(renderer.clone().with_presentation_engine(engine))
        })
    }
}

#[derive(Clone)]
pub(super) struct RenderOperationConfig {
    environment: SvgEnvironment,
    runtime_policy: merman::model::runtime::RuntimePolicy,
    compatibility_policy: merman::CompatibilityPolicy,
    input_resources: merman::model::resources::InputResourcePolicy,
    render_resources: merman::svg::RenderResourcePolicy,
    lenient_parsing: bool,
    theme: Option<merman::theme::ThemeSelection>,
    background: Option<merman::theme::Color>,
    site_config: Option<merman::MermaidConfig>,
    family_site_layouts: Vec<String>,
    layout_backend: Option<LayoutBackendOption>,
    layout: LayoutOptions,
    svg: merman::svg::SvgRenderOptions,
    output_profile: SvgOutputProfileSelection,
    prefer_shoal_layout: bool,
    shoal_preference: ShoalPreference,
    pipeline: SvgPipeline,
    can_override_background: bool,
    #[cfg(feature = "draw-list")]
    expand_draw_list_markers: bool,
    outlines: bool,
    #[cfg(feature = "outlined-svg")]
    outline_options: merman::svg::export::OutlinedSvgOptions,
    #[cfg(any(feature = "png", feature = "jpeg"))]
    raster_options: merman::svg::export::RasterOptions,
    #[cfg(feature = "pdf")]
    pdf_options: merman::svg::export::PdfOptions,
}

#[derive(Clone, Copy)]
struct ShoalPreference {
    requested: Option<bool>,
    available: bool,
    default_prefer: bool,
}

impl ShoalPreference {
    fn resolve(self, backend: Option<LayoutBackendOption>) -> Result<bool, BindingError> {
        if backend.is_some() {
            return Ok(false);
        }
        match self.requested {
            Some(true) if !self.available => Err(BindingError::missing_capability(
                "layout-shoal",
                "layout.prefer_shoal requires the layout-shoal capability",
            )),
            Some(prefer) => Ok(prefer),
            None => Ok(self.default_prefer),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum RenderInput<'a> {
    Source(&'a str),
    Prepared(&'a merman::PreparedSource),
}

impl RenderRequestPlan {
    #[cfg(feature = "native-compact")]
    pub(super) fn with_web_compact_defaults(mut self) -> Self {
        self.web_compact = Some(OnceLock::new());
        self
    }

    fn renderer_for(&self, backend: Option<LayoutBackendOption>) -> &Renderer {
        let Some(backend) = backend else {
            return &self.renderer;
        };
        // Backend selection participates in parsing, so each backend owns a frozen site config.
        self.layout_renderers[backend as usize].get_or_init(|| {
            let mut config = merman::MermaidConfig::empty_object();
            config.set_value("layout", backend.config_value().into());
            let engine = self
                .renderer
                .presentation_engine()
                .clone()
                .with_site_config(SourcePresentationConfig::from_config(config));
            #[cfg(test)]
            super::RENDER_ENGINE_MATERIALIZATIONS.with(|count| count.set(count.get() + 1));
            Box::new(self.renderer.clone().with_presentation_engine(engine))
        })
    }

    pub(super) fn warmup(&self, artifact: &ValidatedArtifactContract) {
        for backend in LayoutBackendOption::ALL {
            if backend.is_available(artifact) {
                self.renderer_for(Some(backend));
            }
        }
    }

    pub(super) fn prepare_source(
        &self,
        source: &str,
        control: OperationControl,
    ) -> Result<merman::PreparedSource, BindingError> {
        self.prepare_source_with(self.renderer_for(self.layout_backend), source, control)
    }

    fn prepare_source_with(
        &self,
        renderer: &Renderer,
        source: &str,
        control: OperationControl,
    ) -> Result<merman::PreparedSource, BindingError> {
        let request = merman::PrepareSourceRequest::new(source, control)
            .with_parse_options(self.parse_options)
            .with_resource_policy(self.input_resources);
        renderer
            .prepare_source(request)
            .map_err(|error| classify_render_error(error, self.resource_profile))?
            .ok_or_else(no_diagram_error)
    }

    pub(super) fn runtime_policy(&self) -> merman::model::runtime::RuntimePolicy {
        self.runtime_policy.clone()
    }

    fn render_input(
        &self,
        input: RenderInput<'_>,
        target: merman::RenderTarget,
        control: OperationControl,
    ) -> Result<RenderOutput, BindingError> {
        let renderer = match input {
            RenderInput::Source(_) => self.renderer_for(self.layout_backend),
            RenderInput::Prepared(_) => &self.renderer,
        };
        self.render_input_with(renderer, input, target, control, self.layout_backend)
    }

    fn classify_failure(
        &self,
        error: merman::RenderError,
        input: RenderInput<'_>,
        backend: Option<LayoutBackendOption>,
        svg: bool,
    ) -> BindingError {
        // A document can replace site defaults. Only attribute a matching backend
        // when there is no possible front matter or directive override.
        let field = match (&error, input) {
            (
                merman::RenderError::Svg(merman::svg::RenderError::UnsupportedLayoutBackend {
                    backend: actual,
                    ..
                }),
                RenderInput::Source(source),
            ) if !source.contains("---")
                && !source.contains("%%")
                && !self
                    .family_site_layouts
                    .iter()
                    .any(|value| value == *actual)
                && backend
                    .or(self.site_layout)
                    .is_some_and(|value| value.config_value() == *actual) =>
            {
                Some(if backend.is_some() {
                    "layout.backend"
                } else {
                    "site_config.layout"
                })
            }
            _ => None,
        };
        classify_render_error_for_target(error, self.resource_profile, svg, field)
    }

    fn render_input_with(
        &self,
        renderer: &Renderer,
        input: RenderInput<'_>,
        target: merman::RenderTarget,
        control: OperationControl,
        backend: Option<LayoutBackendOption>,
    ) -> Result<RenderOutput, BindingError> {
        let is_svg_target = matches!(target, merman::RenderTarget::Svg(_));
        match input {
            RenderInput::Source(source) => renderer.render(self.request(source, target, control)),
            RenderInput::Prepared(prepared) => renderer.render_prepared_with_resource_policy(
                prepared,
                target,
                control,
                self.input_resources,
            ),
        }
        .map_err(|error| self.classify_failure(error, input, backend, is_svg_target))
    }

    pub(super) fn render_svg_output(
        &self,
        input: RenderInput<'_>,
        control: OperationControl,
        include_metadata: bool,
        overlay: Option<ValidatedSvgOverrides>,
    ) -> Result<crate::operation::BindingOperationOutput, BindingError> {
        let mut request = self.svg_request_with_background(
            overlay
                .as_ref()
                .and_then(|o| o.background)
                .unwrap_or(self.background),
        )?;
        let mut backend = self.layout_backend;
        if let Some(overlay) = overlay {
            if let Some(id) = overlay.diagram_id {
                request.options.diagram_id = id;
            }
            if overlay.layout.is_some() || overlay.prefer_shoal.is_some() {
                backend = overlay.layout.unwrap_or(backend);
                let mut preference = self.shoal_preference;
                if let Some(requested) = overlay.prefer_shoal {
                    preference.requested = requested;
                }
                request = request.with_prefer_shoal_layout(preference.resolve(backend)?);
            }
            if let Some(profile) = overlay.output_profile {
                request = profile.apply(request);
            }
        }
        let renderer = match input {
            RenderInput::Source(_) => self.renderer_for(backend),
            RenderInput::Prepared(_) => &self.renderer,
        };
        #[cfg(feature = "native-compact")]
        let renderer = match (&self.web_compact, input, request.output_profile) {
            (Some(compact), RenderInput::Source(_), SvgOutputProfile::NativeCompact) => compact
                .get_or_init(|| Box::new(WebCompactRenderers::new()))
                .renderer_for(backend, renderer),
            _ => renderer,
        };
        #[cfg(feature = "outlined-svg")]
        if self.outlines {
            if request.output_profile == SvgOutputProfile::NativeCompact {
                return Err(unsupported_svg_output_profile(
                    merman::svg::RenderError::UnsupportedSvgOutputProfile {
                        profile: request.output_profile,
                        reason: "the compact profile is available only for standalone SVG",
                    },
                ));
            }
            return self.render_outlined_svg_output(
                renderer,
                backend,
                input,
                request,
                control,
                include_metadata,
            );
        }
        if !include_metadata {
            let svg = match input {
                RenderInput::Source(source) => renderer
                    .render_svg_data(self.request(
                        source,
                        merman::RenderTarget::Svg(request),
                        control,
                    ))
                    .map_err(|error| self.classify_failure(error, input, backend, true))?
                    .ok_or_else(no_diagram_error)?,
                RenderInput::Prepared(prepared) => renderer
                    .render_prepared_svg_data(prepared, request, control)
                    .map_err(|error| self.classify_failure(error, input, backend, true))?,
            };
            return Ok(crate::operation::BindingOperationOutput::svg(svg, None));
        }
        let RenderOutput::Svg(svg) = self.render_input_with(
            renderer,
            input,
            merman::RenderTarget::Svg(request),
            control,
            backend,
        )?
        else {
            return Err(unexpected_render_output("svg"));
        };
        let output = svg.ok_or_else(no_diagram_error)?;
        let layout_adaptation = output.layout_adaptation();
        let output_profile = output.output_profile();
        let fallback_count = output.native_math_fallback_count();
        let theme_outcome =
            serde_json::to_value(output.theme_outcome()).map_err(internal_json_error)?;
        #[cfg(feature = "layout-shoal")]
        let shoal_layout_frame = match output.shoal_layout_frame() {
            Some(frame) => project_shoal_layout_frame(frame)?,
            None => None,
        };
        let output = crate::operation::BindingOperationOutput::svg(
            output.into_parts().0,
            Some(theme_outcome),
        )
        .with_layout_adaptation(layout_adaptation)
        .with_svg_profile(output_profile)
        .with_native_math_fallback(self.native_math_fallback_policy(), fallback_count);
        #[cfg(feature = "layout-shoal")]
        let output = output.with_shoal_layout_frame(shoal_layout_frame);
        Ok(output)
    }

    #[cfg(feature = "outlined-svg")]
    fn render_outlined_svg_output(
        &self,
        renderer: &Renderer,
        backend: Option<LayoutBackendOption>,
        input: RenderInput<'_>,
        #[allow(unused_mut)] mut svg: SvgRequest,
        control: OperationControl,
        include_metadata: bool,
    ) -> Result<crate::operation::BindingOperationOutput, BindingError> {
        use crate::operation::BindingOperationOutput;

        if self.has_host_text_measurer {
            return Err(BindingError::invalid_argument(
                "svg.outlines requires shared native text measurement and glyph outlining; remove the host text measurer",
            ));
        }
        let missing_fonts = || {
            BindingError::invalid_argument(
                "svg.outlines requires a font at render time; register font bytes with the engine or use an artifact that allows system font discovery",
            )
        };
        #[cfg(not(all(feature = "system-fonts", not(target_family = "wasm"))))]
        if self.native_font_context.is_none() {
            return Err(missing_fonts());
        }
        #[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
        let prepared;
        #[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
        let input = if self.native_font_context.is_none() {
            if !self.allow_system_fonts {
                return Err(missing_fonts());
            }
            let source = match input {
                RenderInput::Source(source) => {
                    prepared = self.prepare_source_with(renderer, source, control.clone())?;
                    &prepared
                }
                RenderInput::Prepared(source) => {
                    self.input_resources
                        .check_source_byte_count(source.source_bytes())
                        .and_then(|()| {
                            self.input_resources
                                .check_model_complexity(source.model_complexity())
                        })
                        .map_err(|error| {
                            BindingError::resource_limit(
                                error.phase.as_str(),
                                error.limit,
                                error.actual as u64,
                                error.max as u64,
                                error.profile.id(),
                                error.to_string(),
                            )
                        })?;
                    source
                }
            };
            let context = crate::services::outlined_svg_system_fonts(&control).map_err(|error| match error {
                merman::svg::export::NativeFontError::EmptyFontSet => BindingError::new(
                    BindingStatus::RenderError,
                    "svg.outlines requires a font at render time; install a system font or register font bytes with the engine",
                ),
                other => classify_render_error(other.into(), self.resource_profile),
            })?;
            svg.environment = svg
                .environment
                .with_native_font_context(context)
                .map_err(|error| classify_render_error(error.into(), self.resource_profile))?;
            RenderInput::Prepared(source)
        } else {
            input
        };
        let RenderOutput::OutlinedSvg(output) = self.render_input_with(
            renderer,
            input,
            merman::RenderTarget::OutlinedSvg(merman::OutlinedSvgRequest {
                svg,
                options: self.outline_options.clone(),
            }),
            control,
            backend,
        )?
        else {
            return Err(unexpected_render_output("outlined-svg"));
        };
        let output = output.ok_or_else(no_diagram_error)?;
        if !include_metadata {
            return Ok(BindingOperationOutput::svg(output.into_svg(), None));
        }
        let layout_adaptation = output.layout_adaptation();
        let fallback_count = output.native_math_fallback_count();
        let theme_outcome =
            serde_json::to_value(output.theme_outcome()).map_err(internal_json_error)?;
        #[cfg(feature = "layout-shoal")]
        let shoal_layout_frame = output
            .shoal_layout_frame()
            .map(project_shoal_layout_frame)
            .transpose()?
            .flatten();
        let output = BindingOperationOutput::svg(output.into_svg(), Some(theme_outcome))
            .with_layout_adaptation(layout_adaptation)
            .with_native_math_fallback(self.native_math_fallback_policy(), fallback_count);
        #[cfg(feature = "layout-shoal")]
        let output = output.with_shoal_layout_frame(shoal_layout_frame);
        Ok(output)
    }

    pub(super) fn layout_json(
        &self,
        input: RenderInput<'_>,
        control: OperationControl,
    ) -> Result<Vec<u8>, BindingError> {
        let output = self.render_input(
            input,
            merman::RenderTarget::LayoutSnapshot(self.svg_request()?),
            control.clone(),
        )?;
        let RenderOutput::LayoutJson(layout_json) = output else {
            return Err(unexpected_render_output("layout-json"));
        };
        let layout_json = layout_json.ok_or_else(no_diagram_error)?;
        let mut bytes = Vec::new();
        layout_json
            .write_json_controlled(&mut bytes, false, self.render_resources, &control)
            .map_err(|error| classify_render_error(error, self.resource_profile))?;
        Ok(bytes)
    }

    #[cfg(feature = "draw-list")]
    fn draw_list_request(&self) -> Result<merman::DrawListRequest, BindingError> {
        Ok(merman::DrawListRequest::from(self.svg_request()?)
            .with_expand_markers(self.expand_draw_list_markers))
    }

    #[cfg(feature = "draw-list")]
    pub(super) fn draw_list_binary(
        &self,
        input: RenderInput<'_>,
        control: OperationControl,
    ) -> Result<Vec<u8>, BindingError> {
        let request = self.draw_list_request()?;
        // The ergonomic source helper allows missing diagrams. Prepare once with the
        // binding's strict RenderRequest parse options and input policy instead.
        let parsed;
        let (renderer, prepared) = match input {
            RenderInput::Source(source) => {
                let renderer = self.renderer_for(self.layout_backend);
                parsed = self.prepare_source_with(renderer, source, control.clone())?;
                (renderer, &parsed)
            }
            RenderInput::Prepared(prepared) => (&self.renderer, prepared),
        };
        renderer
            .render_prepared_draw_list_binary(prepared, request, control)
            .map_err(|error| self.classify_failure(error, input, self.layout_backend, false))
    }

    #[cfg(feature = "draw-list")]
    pub(super) fn draw_list_json(
        &self,
        input: RenderInput<'_>,
        control: OperationControl,
    ) -> Result<Vec<u8>, BindingError> {
        let request = self.draw_list_request()?;
        let RenderOutput::DrawListJson(json) =
            self.render_input(input, merman::RenderTarget::DrawListJson(request), control)?
        else {
            return Err(unexpected_render_output("draw-list-json"));
        };
        Ok(json.ok_or_else(no_diagram_error)?.into_bytes())
    }

    pub(super) fn edge_geometry_json(
        &self,
        input: RenderInput<'_>,
        control: OperationControl,
    ) -> Result<Vec<u8>, BindingError> {
        let output = self.render_input(
            input,
            merman::RenderTarget::EdgeGeometryJson(self.svg_request()?),
            control.clone(),
        )?;
        let RenderOutput::EdgeGeometryJson(edge_geometry_json) = output else {
            return Err(unexpected_render_output("edge-geometry-json"));
        };
        let mut bytes = Vec::new();
        edge_geometry_json
            .ok_or_else(no_diagram_error)?
            .write_json_controlled(&mut bytes, self.render_resources, &control)
            .map_err(|error| classify_render_error(error.into(), self.resource_profile))?;
        Ok(bytes)
    }

    pub(super) fn svg_plan_json(
        &self,
        source: &str,
        control: OperationControl,
    ) -> Result<Vec<u8>, BindingError> {
        let output = self
            .renderer_for(self.layout_backend)
            .render(self.request(
                source,
                merman::RenderTarget::SvgPlan(self.svg_request()?),
                control,
            ))
            .map_err(|error| {
                self.classify_failure(
                    error,
                    RenderInput::Source(source),
                    self.layout_backend,
                    false,
                )
            })?;
        let RenderOutput::SvgPlan(plan) = output else {
            return Err(unexpected_render_output("svg-plan"));
        };
        let plan = plan.ok_or_else(no_diagram_error)?;

        crate::SvgPlanPayload::from_render_plan(&plan)?.to_json_bytes()
    }

    #[cfg(feature = "png")]
    pub(super) fn render_png_output(
        &self,
        source: &str,
        control: OperationControl,
        include_metadata: bool,
    ) -> Result<crate::operation::BindingOperationOutput, BindingError> {
        let output = self
            .renderer_for(self.layout_backend)
            .render(self.request(
                source,
                merman::RenderTarget::Png(merman::PngRequest {
                    svg: self.svg_request()?,
                    options: self.raster_options.clone(),
                }),
                control,
            ))
            .map_err(|error| classify_render_error(error, self.resource_profile))?;
        let RenderOutput::Png(output) = output else {
            return Err(unexpected_render_output("png"));
        };
        let output = output.ok_or_else(no_diagram_error)?;
        if !include_metadata {
            return Ok(crate::operation::BindingOperationOutput::plain(
                output.into_bytes(),
            ));
        }
        let plan = output.plan();
        let layout_adaptation = output.layout_adaptation();
        let fallback_count = output.native_math_fallback_count();
        let theme_outcome =
            serde_json::to_value(output.theme_outcome()).map_err(internal_json_error)?;
        Ok(crate::operation::BindingOperationOutput::raster(
            output.into_bytes(),
            plan,
            theme_outcome,
        )
        .with_layout_adaptation(layout_adaptation)
        .with_native_math_fallback(self.native_math_fallback_policy(), fallback_count))
    }

    #[cfg(feature = "jpeg")]
    pub(super) fn render_jpeg_output(
        &self,
        source: &str,
        control: OperationControl,
        include_metadata: bool,
    ) -> Result<crate::operation::BindingOperationOutput, BindingError> {
        let output = self
            .renderer_for(self.layout_backend)
            .render(self.request(
                source,
                merman::RenderTarget::Jpeg(merman::JpegRequest {
                    svg: self.svg_request()?,
                    options: self.raster_options.clone(),
                }),
                control,
            ))
            .map_err(|error| classify_render_error(error, self.resource_profile))?;
        let RenderOutput::Jpeg(output) = output else {
            return Err(unexpected_render_output("jpeg"));
        };
        let output = output.ok_or_else(no_diagram_error)?;
        if !include_metadata {
            return Ok(crate::operation::BindingOperationOutput::plain(
                output.into_bytes(),
            ));
        }
        let plan = output.plan();
        let layout_adaptation = output.layout_adaptation();
        let fallback_count = output.native_math_fallback_count();
        let theme_outcome =
            serde_json::to_value(output.theme_outcome()).map_err(internal_json_error)?;
        Ok(crate::operation::BindingOperationOutput::raster(
            output.into_bytes(),
            plan,
            theme_outcome,
        )
        .with_layout_adaptation(layout_adaptation)
        .with_native_math_fallback(self.native_math_fallback_policy(), fallback_count))
    }

    #[cfg(feature = "pdf")]
    pub(super) fn render_pdf_output(
        &self,
        source: &str,
        control: OperationControl,
        include_metadata: bool,
    ) -> Result<crate::operation::BindingOperationOutput, BindingError> {
        let output = self
            .renderer_for(self.layout_backend)
            .render(self.request(
                source,
                merman::RenderTarget::Pdf(merman::PdfRequest {
                    svg: self.svg_request()?,
                    options: self.pdf_options.clone(),
                }),
                control,
            ))
            .map_err(|error| classify_render_error(error, self.resource_profile))?;
        let RenderOutput::Pdf(output) = output else {
            return Err(unexpected_render_output("pdf"));
        };
        let output = output.ok_or_else(no_diagram_error)?;
        if !include_metadata {
            return Ok(crate::operation::BindingOperationOutput::plain(
                output.into_bytes(),
            ));
        }
        let plan = output.plan();
        let layout_adaptation = output.layout_adaptation();
        let fallback_count = output.native_math_fallback_count();
        let theme_outcome =
            serde_json::to_value(output.theme_outcome()).map_err(internal_json_error)?;
        Ok(
            crate::operation::BindingOperationOutput::pdf(output.into_bytes(), plan, theme_outcome)
                .with_layout_adaptation(layout_adaptation)
                .with_native_math_fallback(self.native_math_fallback_policy(), fallback_count),
        )
    }

    fn native_math_fallback_policy(&self) -> merman::svg::NativeMathFallbackPolicy {
        self.svg.pipeline.as_ref().map_or(
            merman::svg::NativeMathFallbackPolicy::Strict,
            SvgPipeline::native_math_fallback_policy,
        )
    }

    fn svg_request(&self) -> Result<SvgRequest, BindingError> {
        self.svg_request_with_background(self.background)
    }

    fn svg_request_with_background(
        &self,
        background: Option<merman::theme::Color>,
    ) -> Result<SvgRequest, BindingError> {
        let mut svg = self.svg.clone();
        if let Some(color) = background {
            svg = svg.with_background(color);
        }
        #[cfg(feature = "native-fonts")]
        if let Some(context) = &self.native_font_context {
            // Select reusable assets here; facade target admission owns the operation-local fork.
            svg.environment = svg
                .environment
                .with_native_font_context(context.clone())
                .map_err(|error| classify_render_error(error.into(), self.resource_profile))?;
            return Ok(svg);
        }
        Ok(svg)
    }

    fn request<'a>(
        &self,
        source: &'a str,
        target: merman::RenderTarget,
        control: OperationControl,
    ) -> RenderRequest<'a> {
        RenderRequest::new(source, target, control)
            .with_parse_options(self.parse_options)
            .with_resource_policy(self.input_resources)
    }
}

#[cfg(test)]
pub(super) fn pipeline_for_options(
    options: &BindingOptions,
) -> Result<merman::svg::SvgPipeline, BindingError> {
    Ok(compile_for_test(
        options,
        merman::model::runtime::RuntimePolicy::deterministic(),
    )?
    .pipeline)
}

#[cfg(test)]
fn compile_for_test(
    options: &BindingOptions,
    runtime_policy: merman::model::runtime::RuntimePolicy,
) -> Result<RenderOperationConfig, BindingError> {
    RenderOperationConfig::compile(
        options,
        runtime_policy,
        &crate::artifact_contract::DEFAULT_ARTIFACT_SNAPSHOT,
        options.theme.clone(),
    )
}

impl RenderOperationConfig {
    pub(super) fn can_override_background(&self) -> bool {
        self.can_override_background
    }

    pub(super) const fn outlines(&self) -> bool {
        self.outlines
    }

    pub(super) const fn is_mermaid_12(&self) -> bool {
        self.compatibility_policy.is_mermaid_12()
    }

    pub(super) fn compile(
        options: &BindingOptions,
        runtime_policy: merman::model::runtime::RuntimePolicy,
        artifact: &ValidatedArtifactContract,
        theme: Option<merman::theme::ThemeSelection>,
    ) -> Result<Self, BindingError> {
        let capability_policy = artifact.render_capability_policy();
        let render_resources = binding_resource_policy(options.analysis.resources.as_ref())?;
        let input_resources = *render_resources.input_policy();
        let mut environment = SvgEnvironment::deterministic()
            .with_capability_policy(capability_policy)
            .with_resource_policy(render_resources);
        if let Some(environment_json) = options.environment.as_ref() {
            if let Some(kind) = environment_json.text_measurement.as_deref() {
                environment = environment.with_text_measurement_policy(
                    match normalize_option(kind).as_str() {
                        "deterministic" => TextMeasurementPolicy::deterministic(),
                        other => {
                            return Err(BindingError::new(
                                BindingStatus::InvalidArgument,
                                format!("unsupported environment.text_measurement: {other}"),
                            ));
                        }
                    },
                );
            }
            if let Some(math_renderer) = environment_json.math_renderer.as_deref() {
                match normalize_option(math_renderer).as_str() {
                    "none" => {
                        environment = environment.without_math_renderer();
                    }
                    "ratex" => {
                        if !capability_policy.allows(RenderCapability::Math)
                            || !merman::svg::math_available()
                        {
                            return Err(BindingError::missing_capability(
                                "math",
                                "environment.math_renderer=ratex requires the artifact-owned math capability",
                            ));
                        }
                        environment = environment.with_compiled_math_renderer();
                    }
                    other => {
                        return Err(BindingError::new(
                            BindingStatus::InvalidArgument,
                            format!("unsupported environment.math_renderer: {other}"),
                        ));
                    }
                }
            }
        }

        let compatibility_policy = crate::common::binding_compatibility_policy(options)?;
        let lenient_parsing = options
            .parse
            .as_ref()
            .and_then(|parse| parse.suppress_errors)
            .unwrap_or(false);
        let mut output = merman::svg::SvgOutputPolicy::default();
        let site_config = binding_site_config(options)?;
        let family_site_layouts: Vec<String> = options
            .analysis
            .site_config
            .as_ref()
            .and_then(serde_json::Value::as_object)
            .map(|map| {
                map.values()
                    .filter_map(|value| value.as_object()?.get("layout")?.as_str())
                    .map(|value| {
                        LayoutBackendOption::from_id(value).map_or_else(
                            |_| value.trim().to_ascii_lowercase(),
                            |backend| backend.config_value().to_owned(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        let layout_backend = options
            .layout
            .as_ref()
            .and_then(|layout| layout.backend)
            .map(|backend| backend.validate(artifact))
            .transpose()?;
        let requested_profile = options
            .svg
            .as_ref()
            .and_then(|svg| svg.profile)
            .or_else(|| {
                artifact
                    .exposes_capability(crate::CapabilityKey::ParitySvg)
                    .then_some(SvgOutputProfileSelection::Parity)
            })
            .unwrap_or_default();
        if compatibility_policy.is_mermaid_12()
            && requested_profile == SvgOutputProfileSelection::Compact
        {
            return Err(BindingError::invalid_options_json(
                "compatibility `mermaid-12` cannot be combined with svg.profile `compact`",
            ));
        }
        let output_profile = if compatibility_policy.is_mermaid_12()
            && requested_profile == SvgOutputProfileSelection::Auto
        {
            SvgOutputProfileSelection::Parity.resolve(artifact)?
        } else {
            requested_profile.resolve(artifact)?
        };
        let shoal_available = LayoutBackendOption::Shoal.is_available(artifact);
        let shoal_preference = ShoalPreference {
            requested: options
                .layout
                .as_ref()
                .and_then(|layout| layout.prefer_shoal),
            available: shoal_available,
            default_prefer: shoal_available && !compatibility_policy.is_mermaid_12(),
        };
        let prefer_shoal_layout = shoal_preference.resolve(layout_backend)?;

        let mut layout = LayoutOptions::headless_svg_defaults();
        if let Some(layout_json) = options.layout.as_ref() {
            if let Some(adaptation) = layout_json.adaptation.as_deref() {
                layout.adaptation = match normalize_option(adaptation).as_str() {
                    "none" => merman::svg::LayoutAdaptation::None,
                    "fit-width" => merman::svg::LayoutAdaptation::FitWidth,
                    _ => {
                        return Err(BindingError::invalid_argument(format!(
                            "unsupported layout.adaptation: {adaptation}"
                        )));
                    }
                };
            }
            if let Some(width) = layout_json.container_width {
                layout.container_width = finite_positive(width, "layout.container_width")?;
            }
            if let Some(height) = layout_json.container_height {
                layout.container_height = finite_positive(height, "layout.container_height")?;
            }
            if let Some(width) = layout_json.screen_available_width {
                layout.screen_available_width =
                    Some(finite_positive(width, "layout.screen_available_width")?);
            }
            let has_previous_frame = layout_json.previous_shoal_frame.is_some();
            let capture_shoal_frame = layout_json
                .capture_shoal_frame
                .unwrap_or(has_previous_frame);
            if (has_previous_frame
                || capture_shoal_frame
                || layout_json.fold_wide_ranks == Some(true))
                && (!cfg!(feature = "layout-shoal")
                    || !capability_policy.allows(RenderCapability::LayoutShoal))
            {
                return Err(BindingError::missing_capability(
                    "layout-shoal",
                    "Shoal frame options and fold_wide_ranks require the layout-shoal capability",
                ));
            }
            #[cfg(feature = "layout-shoal")]
            {
                if let Some(fold) = layout_json.fold_wide_ranks {
                    layout = layout.with_fold_wide_ranks(fold);
                }
                if has_previous_frame || capture_shoal_frame {
                    let previous = layout_json
                        .previous_shoal_frame
                        .as_deref()
                        .map(parse_previous_shoal_frame)
                        .transpose()?;
                    layout = layout
                        .with_shoal_layout_frame(previous.map(std::sync::Arc::new))
                        .with_shoal_frame_capture(capture_shoal_frame);
                }
            }
        }

        let outlines = options
            .svg
            .as_ref()
            .and_then(|svg| svg.outlines)
            .unwrap_or(false);
        if outlines {
            if options.text_measurement_selector_explicit {
                return Err(BindingError::invalid_argument(
                    "svg.outlines requires native text measurement; omit environment.text_measurement",
                ));
            }
            if options
                .svg
                .as_ref()
                .and_then(|svg| svg.pipeline.as_deref())
                .is_some_and(|pipeline| normalize_option(pipeline) != "resvg-safe")
            {
                return Err(BindingError::invalid_argument(
                    "svg.outlines requires svg.pipeline to be resvg-safe when specified",
                ));
            }
            output.preset = merman::svg::SvgPipelinePreset::ResvgSafe;
        }
        let mut svg_options = merman::svg::SvgRenderOptions::default();
        let mut generation = None;
        if let Some(svg) = options.svg.as_ref() {
            svg_options.diagram_id.clone_from(&svg.diagram_id);
            if let Some(viewbox_padding) = svg.viewbox_padding {
                svg_options.viewbox_padding =
                    finite_nonnegative(viewbox_padding, "svg.viewbox_padding")?;
            }
            if let Some(raw_pipeline) = svg.pipeline.as_deref() {
                output.preset = match normalize_option(raw_pipeline).as_str() {
                    "parity" => merman::svg::SvgPipelinePreset::Parity,
                    "static" => {
                        generation = Some(SvgGeneration::Static);
                        merman::svg::SvgPipelinePreset::Parity
                    }
                    "readable" => merman::svg::SvgPipelinePreset::Readable,
                    "resvg-safe" => merman::svg::SvgPipelinePreset::ResvgSafe,
                    other => {
                        return Err(BindingError::new(
                            BindingStatus::InvalidArgument,
                            format!("unsupported svg.pipeline: {other}"),
                        ));
                    }
                };
            }
            if let Some(root_background_color) = svg.root_background_color.as_deref() {
                let color =
                    css_declaration_value(root_background_color, "svg.root_background_color")?;
                if options.background.is_none() {
                    output.root_background_color = Some(color);
                }
            }
            if let Some(drop_native_duplicate_fallbacks) = svg.drop_native_duplicate_fallbacks {
                output.drop_native_duplicate_fallbacks = drop_native_duplicate_fallbacks;
            }
            if let Some(policy) = svg.native_math_fallback {
                use crate::common::NativeMathFallbackJson;
                use merman::svg::NativeMathFallbackPolicy;
                output.native_math_fallback = match policy {
                    NativeMathFallbackJson::Drop => NativeMathFallbackPolicy::Drop,
                    NativeMathFallbackJson::Strict => NativeMathFallbackPolicy::Strict,
                    NativeMathFallbackJson::SourceText => {
                        NativeMathFallbackPolicy::FallbackToSourceText
                    }
                };
            }
        }
        #[cfg(feature = "outlined-svg")]
        let outline_matte = if outlines {
            let color = output.root_background_color.take();
            if color
                .as_deref()
                .is_some_and(|color| merman::svg::export::ExportRgbaColor::parse(color).is_none())
            {
                return Err(BindingError::invalid_argument(
                    "svg.root_background_color must be a solid CSS color when svg.outlines is enabled",
                ));
            }
            color
        } else {
            None
        };
        let pipeline = output.pipeline();
        let pipeline = if let Some(generation) = generation {
            pipeline.with_generation(generation)
        } else {
            pipeline
        };

        #[cfg(any(
            feature = "png",
            feature = "jpeg",
            feature = "pdf",
            feature = "outlined-svg"
        ))]
        let export_resources =
            binding_export_resource_options(options.analysis.resources.as_ref())?;
        #[cfg(any(feature = "png", feature = "jpeg"))]
        let raster_options = binding_raster_options(options, &export_resources)?;
        #[cfg(feature = "pdf")]
        let pdf_options = binding_pdf_options(options, &export_resources)?;

        Ok(Self {
            environment,
            runtime_policy,
            compatibility_policy,
            input_resources,
            render_resources,
            lenient_parsing,
            theme,
            background: options.background,
            site_config,
            family_site_layouts,
            layout_backend,
            layout,
            svg: svg_options,
            output_profile,
            prefer_shoal_layout,
            shoal_preference,
            // A solid background suppresses the root color pass at compile time.
            // Clearing it must also restore any previously hidden pass or matte.
            can_override_background: !outlines
                && options.svg.as_ref().is_none_or(|svg| {
                    svg.root_background_color.is_none()
                        && svg.pipeline.is_none()
                        && svg.drop_native_duplicate_fallbacks.is_none()
                        && svg.native_math_fallback.is_none()
                }),
            pipeline,
            #[cfg(feature = "draw-list")]
            expand_draw_list_markers: options.expand_draw_list_markers(),
            outlines,
            #[cfg(feature = "outlined-svg")]
            outline_options: merman::svg::export::OutlinedSvgOptions {
                matte: outline_matte,
                embedded_image_limit: export_resources.embedded_image_limit,
                conversion_limits: export_resources.conversion_limits,
                ..Default::default()
            },
            #[cfg(any(feature = "png", feature = "jpeg"))]
            raster_options,
            #[cfg(feature = "pdf")]
            pdf_options,
        })
    }

    pub(super) fn materialize(
        self,
        services: &crate::BindingEngineServices,
        _artifact: &crate::ValidatedArtifactContract,
    ) -> RenderRequestPlan {
        let mut environment = if let Some(registry) = services.icon_registry() {
            self.environment.with_icon_registry(registry)
        } else {
            self.environment
        };
        if let Some(measurer) = services.host_text_measurer() {
            let identity = TextMeasurementProfileIdentity::new(
                MeasurementProfileId::new("merman.binding-host").expect("static profile id"),
                concat!("merman-bindings-core@", env!("CARGO_PKG_VERSION")),
            )
            .expect("static profile identity");
            let policy =
                TextMeasurementPolicy::host_display(identity, measurer, TextMeasurementPhase::ALL);
            environment = environment.with_text_measurement_policy(policy);
        }
        let parse_options = if self.lenient_parsing {
            merman::ParseOptions::lenient()
        } else {
            merman::ParseOptions::strict()
        };
        let input_resources = self.input_resources;
        let resource_profile = input_resources.profile();
        let runtime_policy = self.runtime_policy;
        let mut engine = merman::MermaidEngine::new()
            .with_compatibility_policy(self.compatibility_policy)
            .with_runtime_policy(runtime_policy.clone());
        let site_layout = self
            .site_config
            .as_ref()
            .and_then(|config| config.get("layout"))
            .and_then(|value| value.as_str())
            .and_then(|id| LayoutBackendOption::from_id(id).ok());
        if let Some(site_config) = self.site_config {
            engine = engine.with_site_config(SourcePresentationConfig::from_config(site_config));
        }
        let svg = SvgRequest {
            environment,
            layout: self.layout,
            options: self.svg,
            debug: Default::default(),
            pipeline: Some(self.pipeline),
            output_profile: SvgOutputProfile::default(),
        };
        let mut svg = self
            .output_profile
            .apply(svg)
            .with_prefer_shoal_layout(self.prefer_shoal_layout);
        if let Some(theme) = self.theme {
            svg = svg.with_native_theme(theme);
        }
        RenderRequestPlan {
            site_layout,
            family_site_layouts: self.family_site_layouts,
            background: self.background,
            runtime_policy,
            renderer: Renderer::builder()
                .with_compatibility_policy(self.compatibility_policy)
                .with_prefer_shoal_layout(self.prefer_shoal_layout)
                .build()
                .expect("default renderer configuration is valid")
                .with_presentation_engine(engine)
                .with_parse_options(parse_options)
                .with_resource_policy(input_resources),
            layout_backend: self.layout_backend,
            shoal_preference: self.shoal_preference,
            layout_renderers: Default::default(),
            #[cfg(feature = "native-compact")]
            web_compact: None,
            svg,
            #[cfg(feature = "draw-list")]
            expand_draw_list_markers: self.expand_draw_list_markers,
            parse_options,
            input_resources,
            resource_profile,
            render_resources: self.render_resources,
            #[cfg(feature = "outlined-svg")]
            outlines: self.outlines,
            #[cfg(feature = "outlined-svg")]
            outline_options: self.outline_options,
            #[cfg(feature = "outlined-svg")]
            has_host_text_measurer: services.host_text_measurer().is_some(),
            #[cfg(all(
                feature = "outlined-svg",
                feature = "system-fonts",
                not(target_family = "wasm")
            ))]
            allow_system_fonts: _artifact.allows_outlined_svg_system_fonts(),
            #[cfg(feature = "native-fonts")]
            native_font_context: services.native_font_context(),
            #[cfg(any(feature = "png", feature = "jpeg"))]
            raster_options: self.raster_options,
            #[cfg(feature = "pdf")]
            pdf_options: self.pdf_options,
        }
    }
}

#[cfg(any(feature = "png", feature = "jpeg"))]
fn binding_raster_options(
    options: &BindingOptions,
    resources: &BindingExportResourceOptions,
) -> Result<merman::svg::export::RasterOptions, BindingError> {
    let mut compiled = merman::svg::export::RasterOptions {
        matte: options.export_matte.map(|color| color.to_string()),
        size_limit: resources.raster_size_limit,
        embedded_image_limit: resources.embedded_image_limit,
        conversion_limits: resources.conversion_limits,
        ..Default::default()
    };
    if let Some(raster) = options.raster.as_ref() {
        if let Some(scale) = raster.scale {
            compiled.scale = finite_positive_f32(scale, "raster.scale")?;
        }
        if let Some(matte) = raster.matte.as_deref() {
            let matte = css_declaration_value(matte, "raster.matte")?;
            if !merman::svg::export::is_valid_export_color(&matte) {
                return Err(BindingError::new(
                    BindingStatus::InvalidArgument,
                    "raster.matte is not supported by the native exporter",
                ));
            }
            if compiled.matte.is_none() {
                compiled.matte = Some(matte);
            }
        }
        if let Some(fit) = raster.fit_to.as_ref() {
            if fit.width.is_none() && fit.height.is_none() {
                return Err(BindingError::new(
                    BindingStatus::InvalidArgument,
                    "raster.fit_to must include width or height",
                ));
            }
            if fit.width == Some(0) || fit.height == Some(0) {
                return Err(BindingError::new(
                    BindingStatus::InvalidArgument,
                    "raster.fit_to width and height must be positive",
                ));
            }
            compiled.fit_to = Some(merman::svg::export::RasterFitBox::new(
                fit.width, fit.height,
            ));
        }
    }
    #[cfg(feature = "jpeg")]
    if let Some(quality) = options.jpeg.as_ref().and_then(|jpeg| jpeg.quality) {
        if !(1..=100).contains(&quality) {
            return Err(BindingError::new(
                BindingStatus::InvalidArgument,
                "jpeg.quality must be between 1 and 100",
            ));
        }
        compiled.jpeg_quality = quality;
    }
    Ok(compiled)
}

#[cfg(feature = "pdf")]
fn binding_pdf_options(
    options: &BindingOptions,
    resources: &BindingExportResourceOptions,
) -> Result<merman::svg::export::PdfOptions, BindingError> {
    let mut compiled = merman::svg::export::PdfOptions {
        page_paint: options.export_matte.map(|color| color.to_string()),
        embedded_image_limit: resources.embedded_image_limit,
        filter_image_limit: resources.pdf_filter_image_limit,
        conversion_limits: resources.conversion_limits,
        ..Default::default()
    };
    let Some(pdf) = options.pdf.as_ref() else {
        return Ok(compiled);
    };
    if let Some(page) = pdf.page_policy.as_ref() {
        compiled.page_policy = match page {
            crate::common::PdfPageOptionsJson::FitSvg => merman::svg::export::PdfPagePolicy::FitSvg,
            crate::common::PdfPageOptionsJson::Fixed {
                width_pt,
                height_pt,
            } => merman::svg::export::PdfPagePolicy::Fixed {
                width_pt: finite_positive_f32(*width_pt, "pdf.page_policy.width_pt")?,
                height_pt: finite_positive_f32(*height_pt, "pdf.page_policy.height_pt")?,
            },
            crate::common::PdfPageOptionsJson::FitCssWidth { max_width_px } => {
                merman::svg::export::PdfPagePolicy::FitCssWidth {
                    max_width_px: finite_positive_f32(
                        *max_width_px,
                        "pdf.page_policy.max_width_px",
                    )?,
                }
            }
        };
    }
    if let Some(filter_scale) = pdf.filter_scale {
        compiled.filter_scale = finite_positive_f32(filter_scale, "pdf.filter_scale")?;
    }
    if let Some(page_paint) = pdf.page_paint.as_deref() {
        let page_paint = css_declaration_value(page_paint, "pdf.page_paint")?;
        if !merman::svg::export::is_valid_export_color(&page_paint) {
            return Err(BindingError::new(
                BindingStatus::InvalidArgument,
                "pdf.page_paint is not supported by the native exporter",
            ));
        }
        if compiled.page_paint.is_none() {
            compiled.page_paint = Some(page_paint);
        }
    }
    Ok(compiled)
}

#[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
fn finite_positive_f32(value: f64, name: &'static str) -> Result<f32, BindingError> {
    let value = finite_positive(value, name)?;
    let narrowed = value as f32;
    if narrowed.is_finite() {
        Ok(narrowed)
    } else {
        Err(BindingError::new(
            BindingStatus::InvalidArgument,
            format!("{name} exceeds the f32 export boundary"),
        ))
    }
}

#[cfg(feature = "layout-shoal")]
const SHOAL_FRAME_ENVELOPE_HEADROOM_BYTES: usize = 4096;

#[cfg(feature = "layout-shoal")]
fn project_shoal_layout_frame(
    frame: &impl serde::Serialize,
) -> Result<Option<Box<serde_json::value::RawValue>>, BindingError> {
    let mut json = ShoalFrameJson(Vec::new());
    match serde_json::to_writer(&mut json, frame) {
        Ok(()) => serde_json::value::RawValue::from_string(
            String::from_utf8(json.0).map_err(|error| BindingError::internal(error.to_string()))?,
        )
        .map(Some)
        .map_err(internal_json_error),
        Err(error) if error.io_error_kind() == Some(std::io::ErrorKind::StorageFull) => Ok(None),
        Err(error) => Err(internal_json_error(error)),
    }
}

#[cfg(feature = "layout-shoal")]
struct ShoalFrameJson(Vec<u8>);

#[cfg(feature = "layout-shoal")]
impl std::io::Write for ShoalFrameJson {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        const FRAME_LIMIT: usize =
            crate::BINDING_OPTIONS_JSON_MAX_BYTES - SHOAL_FRAME_ENVELOPE_HEADROOM_BYTES;
        if bytes.len() > FRAME_LIMIT - self.0.len() {
            return Err(std::io::ErrorKind::StorageFull.into());
        }
        self.0
            .try_reserve(bytes.len())
            .map_err(|_| std::io::ErrorKind::OutOfMemory)?;
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(feature = "layout-shoal")]
fn parse_previous_shoal_frame(
    raw: &serde_json::value::RawValue,
) -> Result<merman::svg::ShoalLayoutFrame, BindingError> {
    if !raw.get().trim_start().starts_with('{') {
        return Err(BindingError::invalid_argument(
            "layout.previous_shoal_frame must be an object",
        ));
    }
    serde_json::from_str(raw.get()).map_err(|_| {
        BindingError::invalid_argument("layout.previous_shoal_frame is not a valid Shoal frame")
    })
}

fn finite_nonnegative(value: f64, name: &'static str) -> Result<f64, BindingError> {
    if value.is_finite() && value >= 0.0 {
        Ok(value)
    } else {
        Err(BindingError::new(
            BindingStatus::InvalidArgument,
            format!("{name} must be finite and non-negative"),
        ))
    }
}

fn unexpected_render_output(target: &str) -> BindingError {
    BindingError::internal(format!(
        "canonical renderer returned the wrong output variant for `{target}`"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_shoal_preference_on_an_artifact_without_shoal_requires_a_backend() {
        let default = ShoalPreference {
            requested: None,
            available: false,
            default_prefer: false,
        };
        assert!(!default.resolve(None).unwrap());
        let explicit = ShoalPreference {
            requested: Some(true),
            ..default
        };
        assert!(!explicit.resolve(Some(LayoutBackendOption::Dagre)).unwrap());
        assert_eq!(
            explicit.resolve(None).unwrap_err().capability_id(),
            Some("layout-shoal")
        );
    }

    #[cfg(all(
        feature = "layout-shoal",
        feature = "diagram-flowchart",
        feature = "layout-dagre"
    ))]
    #[test]
    fn shoal_preference_preserves_all_four_request_states() {
        for (json, prefer, backend) in [
            (b"{}".as_slice(), true, None),
            (
                br#"{"layout":{"prefer_shoal":true}}"#.as_slice(),
                true,
                None,
            ),
            (
                br#"{"layout":{"prefer_shoal":false}}"#.as_slice(),
                false,
                None,
            ),
            (
                br#"{"layout":{"backend":"dagre","prefer_shoal":true}}"#.as_slice(),
                false,
                Some(LayoutBackendOption::Dagre),
            ),
        ] {
            let options = crate::common::parse_options(json).unwrap();
            let config = compile_for_test(
                &options,
                merman::model::runtime::RuntimePolicy::deterministic(),
            )
            .unwrap();
            assert_eq!(config.prefer_shoal_layout, prefer);
            assert_eq!(config.layout_backend, backend);
            let result = crate::svg_plan_json(b"flowchart TD\nA --> B", json).unwrap();
            let plan: serde_json::Value = serde_json::from_slice(&result).unwrap();
            let expected = if prefer {
                "layout-shoal"
            } else if backend.is_none() && merman::svg::layout_elk_available() {
                "layout-elk"
            } else {
                "layout-dagre"
            };
            assert_eq!(
                plan["required_capability_ids"],
                serde_json::json!([expected])
            );
        }
    }

    #[cfg(all(
        feature = "layout-shoal",
        feature = "diagram-flowchart",
        feature = "layout-dagre",
        feature = "native-compact"
    ))]
    #[test]
    fn compatibility_option_controls_policy_shoal_default_and_compact_profile() {
        let v12_options =
            crate::common::parse_options(br#"{"compatibility":"mermaid-12"}"#).unwrap();
        let v12 = compile_for_test(
            &v12_options,
            merman::model::runtime::RuntimePolicy::deterministic(),
        )
        .unwrap();
        assert_eq!(
            v12.compatibility_policy,
            merman::CompatibilityPolicy::Mermaid12
        );
        assert!(!v12.prefer_shoal_layout);

        let v12_shoal_options = crate::common::parse_options(
            br#"{"compatibility":"mermaid12","layout":{"prefer_shoal":true}}"#,
        )
        .unwrap();
        let v12_shoal = compile_for_test(
            &v12_shoal_options,
            merman::model::runtime::RuntimePolicy::deterministic(),
        )
        .unwrap();
        assert!(v12_shoal.prefer_shoal_layout);

        let v12_compact = crate::common::parse_options(
            br#"{"compatibility":"mermaid-12","svg":{"profile":"compact"}}"#,
        )
        .unwrap();
        assert!(
            compile_for_test(
                &v12_compact,
                merman::model::runtime::RuntimePolicy::deterministic(),
            )
            .is_err()
        );

        let invalid = crate::common::parse_options(br#"{"compatibility":"mermaid-99"}"#).unwrap();
        assert!(
            compile_for_test(
                &invalid,
                merman::model::runtime::RuntimePolicy::deterministic(),
            )
            .is_err()
        );
    }

    #[cfg(all(
        feature = "layout-shoal",
        feature = "diagram-mindmap",
        feature = "diagram-flowchart"
    ))]
    #[test]
    fn shoal_only_web_preserves_mindmap_and_explicit_elk_intent() {
        let artifact = crate::ArtifactContractSpec::new(
            crate::TargetKey::Web,
            crate::BindingTransportKey::Web,
        )
        .with_operations(&[crate::OperationKey::Svg, crate::OperationKey::SvgPlanJson])
        .with_supplemental_capabilities(&[
            #[cfg(feature = "parity-svg")]
            crate::CapabilityKey::ParitySvg,
            crate::CapabilityKey::LayoutShoal,
        ])
        .materialize();
        let config = RenderOperationConfig::compile(
            &BindingOptions::default(),
            merman::model::runtime::RuntimePolicy::deterministic(),
            &artifact,
            None,
        )
        .unwrap();
        assert!(config.prefer_shoal_layout);
        assert!(config.site_config.is_none());
        let plan = config.materialize(&crate::BindingEngineServices::default(), &artifact);
        assert!(
            plan.render_input(
                RenderInput::Source("mindmap\n  root((Root))\n    Child"),
                merman::RenderTarget::Svg(plan.svg_request().unwrap()),
                OperationControl::new(),
            )
            .is_ok()
        );
        let error = plan
            .render_input(
                RenderInput::Source("flowchart-elk TD\nA --> B"),
                merman::RenderTarget::Svg(plan.svg_request().unwrap()),
                OperationControl::new(),
            )
            .unwrap_err();
        assert_eq!(error.capability_id(), Some("layout-elk"));
    }

    #[cfg(all(feature = "layout-shoal", feature = "diagram-flowchart"))]
    #[test]
    fn maximum_shoal_frame_replays_with_standard_options() {
        use crate::{BindingOperationRequest, execute_once};
        use serde_json::json;

        let frame = |id: &str| -> merman::svg::ShoalLayoutFrame {
            serde_json::from_value(json!({
                "family": "flowchart",
                "nodes": {(id): {"parent": null, "rank": 0, "cross_key": 0.0, "direction": "down"}}
            }))
            .unwrap()
        };
        let prefix = "界\"";
        let overhead = serde_json::to_vec(&frame(prefix)).unwrap().len();
        let max_frame_bytes =
            crate::BINDING_OPTIONS_JSON_MAX_BYTES - SHOAL_FRAME_ENVELOPE_HEADROOM_BYTES;
        let mut id = format!("{prefix}{}", "x".repeat(max_frame_bytes - overhead));
        let wire = project_shoal_layout_frame(&frame(&id)).unwrap().unwrap();
        assert_eq!(wire.get().len(), max_frame_bytes);
        let options = format!(
            r#"{{"layout":{{"previous_shoal_frame":{},"adaptation":"fit-width","container_width":320,"capture_shoal_frame":false}},"theme":{{"preset":"studio","appearance":"dark","precedence":"source"}}}}"#,
            wire.get(),
        );
        let source = b"---\nconfig:\n  layout: shoal\n---\nflowchart TD\nA --> B";
        let result = execute_once(
            BindingOperationRequest::new("svg", source).with_options_json(options.as_bytes()),
        )
        .unwrap();
        assert!(result.metadata().layout_adaptation().is_some());
        assert!(result.metadata().shoal_layout_frame().is_none());

        id.push('x');
        assert!(project_shoal_layout_frame(&frame(&id)).unwrap().is_none());
    }

    #[cfg(feature = "native-fonts")]
    #[test]
    fn native_font_errors_preserve_structured_operation_terminal_details() {
        use merman::model::{
            CancelReason, OperationCancelled, OperationLedgerError, OperationPhase,
            OperationResourceDomain, OperationResourceLimitExceeded, OperationResourceProvenance,
        };
        let profile = merman::model::resources::ResourceProfile::Interactive;
        let cancelled = classify_render_error(
            merman::svg::export::NativeFontError::Operation(OperationLedgerError::Cancelled(
                OperationCancelled {
                    phase: OperationPhase::Layout,
                    reason: CancelReason::Requested,
                },
            ))
            .into(),
            profile,
        );
        assert_eq!(cancelled.status(), BindingStatus::Cancelled);
        assert!(cancelled.cancellation_details().is_some());
        assert!(cancelled.resource_details().is_none());

        let limited = classify_render_error(
            merman::svg::export::NativeFontError::Operation(
                OperationResourceLimitExceeded {
                    id: "native_font_measurements",
                    phase: OperationPhase::Layout,
                    resource_phase: "native-font-measurement",
                    limit: 64,
                    consumed: 64,
                    requested: 1,
                    provenance: OperationResourceProvenance::new(
                        OperationResourceDomain::Render,
                        None,
                        [],
                    ),
                }
                .into(),
            )
            .into(),
            profile,
        );
        assert_eq!(limited.status(), BindingStatus::ResourceLimitExceeded);
        let details = limited.resource_details().expect("native resource details");
        assert_eq!(details.limit_id, "native_font_measurements");
        assert_eq!(details.phase, "native-font-measurement");
        assert_eq!(details.actual, 65);
        assert_eq!(details.max, 64);
        assert!(limited.cancellation_details().is_none());

        let font_limit = classify_render_error(
            merman::svg::export::NativeFontError::Limit {
                resource: "label-bytes",
                actual: 97,
                limit: 96,
            }
            .into(),
            profile,
        );
        assert_eq!(font_limit.status(), BindingStatus::ResourceLimitExceeded);
        let details = font_limit
            .resource_details()
            .expect("native font ceiling details");
        assert_eq!(details.limit_id, "native_font_label_bytes");
        assert_eq!(details.actual, 97);
        assert_eq!(details.max, 96);

        let measurement = classify_render_error(
            merman::svg::export::NativeFontError::Measurement(
                "unsupported native typography".into(),
            )
            .into(),
            profile,
        );
        assert_eq!(measurement.status(), BindingStatus::RenderError);
        assert!(
            measurement
                .message()
                .contains("unsupported native typography")
        );
    }

    #[test]
    fn theme_evaluation_limits_keep_resource_status_for_render_outputs() {
        let error = classify_render_error(
            merman::RenderError::Parse(
                merman::Error::ThemeEvaluationLimit(merman::ThemeEvaluationLimitExceeded {
                    limit: "THEME_COLOR_LIMIT",
                    requested: "65".to_string(),
                    max: 64,
                })
                .into(),
            ),
            merman::model::resources::ResourceProfile::Interactive,
        );

        assert_eq!(error.status(), BindingStatus::ResourceLimitExceeded);
        assert!(error.message().contains("THEME_COLOR_LIMIT"));
        assert_eq!(error.resource_details(), None);
    }

    #[test]
    fn graphical_parse_errors_are_terminal_safe_and_structured() {
        let span = merman::model::SourceSpan::new(2, 7);
        let diagnostic = merman::ParseDiagnostic::new("bad\u{7}input")
            .with_span(span, merman::ParseDiagnosticSpanKind::Exact)
            .with_code("merman.test\u{1b}");
        let error = classify_render_error(
            merman::RenderError::from(merman::Error::diagram_parse_diagnostic(
                "flow\u{1b}",
                diagnostic,
            )),
            merman::model::resources::ResourceProfile::Interactive,
        );

        assert_eq!(error.status(), BindingStatus::ParseError);
        assert!(!error.message().contains('\u{1b}'));
        assert!(!error.message().contains('\u{7}'));
        let details = error
            .diagnostic_details()
            .expect("graphical parse errors preserve structured details");
        assert_eq!(details.code, "merman.test\\u{1B}");
        assert_eq!(details.diagram_type.as_deref(), Some("flow\\u{1B}"));
        assert_eq!(
            details.span,
            Some(crate::common::BindingDiagnosticSpan::new(2, 7, "exact"))
        );
    }

    #[cfg(all(feature = "png", feature = "jpeg", feature = "pdf"))]
    #[test]
    fn export_options_compile_through_the_public_json_shape() {
        let options = crate::common::parse_options(
            br##"{
                "background": "transparent",
                "export_matte": "#123456",
                "raster": {
                    "scale": 1.5,
                    "matte": "#ffffff",
                    "fit_to": {"width": 640}
                },
                "jpeg": {"quality": 82},
                "pdf": {
                    "page_paint": "transparent",
                    "filter_scale": 2.5,
                    "page_policy": {"kind": "fixed", "width_pt": 612, "height_pt": 792}
                },
                "resources": {
                    "limits": {"max_pdf_filter_image_pixels": 1234}
                }
            }"##,
        )
        .expect("valid export options");
        let config = compile_for_test(
            &options,
            merman::model::runtime::RuntimePolicy::deterministic(),
        )
        .expect("export options compile");
        assert_eq!(config.background, Some(merman::theme::Color::TRANSPARENT));
        assert_eq!(config.raster_options.matte.as_deref(), Some("#123456"));
        assert_eq!(config.pdf_options.page_paint.as_deref(), Some("#123456"));
        assert_eq!(config.raster_options.scale, 1.5);
        assert_eq!(config.raster_options.jpeg_quality, 82);
        let fit = config.raster_options.fit_to.expect("fit box");
        assert_eq!(fit.width, Some(640));
        assert_eq!(fit.height, None);
        assert_eq!(
            config.pdf_options.page_policy,
            merman::svg::export::PdfPagePolicy::Fixed {
                width_pt: 612.0,
                height_pt: 792.0
            }
        );
        assert_eq!(
            config.pdf_options.filter_image_limit.max_total_pixels,
            Some(1234)
        );
        assert_eq!(config.pdf_options.filter_scale, 2.5);
    }

    #[cfg(feature = "svg-slim")]
    #[test]
    fn svg_viewbox_padding_compiles_through_the_public_json_shape() {
        let options = crate::common::parse_options(
            br#"{"svg":{"diagram_id":"docs-flow","viewBoxPadding":12.5}}"#,
        )
        .expect("valid SVG options");
        let config = compile_for_test(
            &options,
            merman::model::runtime::RuntimePolicy::deterministic(),
        )
        .expect("SVG options compile");

        assert_eq!(config.svg.diagram_id.as_deref(), Some("docs-flow"));
        assert_eq!(config.svg.viewbox_padding, 12.5);
    }

    #[cfg(feature = "svg-slim")]
    #[test]
    fn svg_viewbox_padding_rejects_negative_or_unrepresentable_values() {
        let error = crate::common::parse_options(br#"{"svg":{"viewbox_padding":-1}}"#)
            .and_then(|options| {
                compile_for_test(
                    &options,
                    merman::model::runtime::RuntimePolicy::deterministic(),
                )
            })
            .err()
            .expect("negative SVG padding");
        assert_eq!(error.status(), BindingStatus::InvalidArgument);
        assert!(error.message().contains("svg.viewbox_padding"), "{error:?}");

        let error = crate::common::parse_options(br#"{"svg":{"viewbox_padding":1e400}}"#)
            .expect_err("unrepresentable JSON number");
        assert_eq!(error.status(), BindingStatus::OptionsJsonError);
    }

    #[cfg(all(feature = "png", feature = "jpeg", feature = "pdf"))]
    #[test]
    fn export_options_reject_backend_colors_that_would_be_ignored() {
        let options = crate::common::parse_options(br#"{"raster":{"matte":"not-a-color"}}"#)
            .expect("JSON shape is valid");
        let error = compile_for_test(
            &options,
            merman::model::runtime::RuntimePolicy::deterministic(),
        )
        .err()
        .expect("unsupported backend color");
        assert_eq!(error.status(), BindingStatus::InvalidArgument);
        assert!(error.message().contains("raster.matte"));

        let error = crate::common::parse_options(br##"{"export_matte":"#12345678"}"##)
            .expect_err("export matte must be opaque");
        assert_eq!(error.status(), BindingStatus::OptionsJsonError);
        assert!(error.message().contains("export_matte must be opaque"));
    }

    #[cfg(all(feature = "png", feature = "jpeg", feature = "pdf"))]
    #[test]
    fn export_options_reject_invalid_numeric_and_shape_boundaries() {
        let cases: &[(&[u8], &str)] = &[
            (br#"{"raster":{"scale":0}}"#, "raster.scale"),
            (br#"{"raster":{"fit_to":{}}}"#, "raster.fit_to"),
            (br#"{"raster":{"fit_to":{"width":0}}}"#, "raster.fit_to"),
            (br#"{"jpeg":{"quality":0}}"#, "jpeg.quality"),
            (br#"{"jpeg":{"quality":101}}"#, "jpeg.quality"),
            (
                br#"{"pdf":{"page_policy":{"kind":"fixed","width_pt":0,"height_pt":10}}}"#,
                "pdf.page_policy.width_pt",
            ),
            (
                br#"{"pdf":{"page_policy":{"kind":"fixed","width_pt":10,"height_pt":0}}}"#,
                "pdf.page_policy.height_pt",
            ),
            (
                br#"{"pdf":{"page_policy":{"kind":"fit-css-width","max_width_px":0}}}"#,
                "pdf.page_policy.max_width_px",
            ),
            (br#"{"pdf":{"page_paint":"not-a-color"}}"#, "pdf.page_paint"),
        ];

        for &(options_json, expected_field) in cases {
            let options = crate::common::parse_options(options_json).expect("valid JSON shape");
            let error = compile_for_test(
                &options,
                merman::model::runtime::RuntimePolicy::deterministic(),
            )
            .err()
            .expect("invalid export option must fail before backend work");
            assert_eq!(error.status(), BindingStatus::InvalidArgument);
            assert!(
                error.message().contains(expected_field),
                "{expected_field}: {error:?}"
            );
        }
    }

    #[cfg(all(feature = "png", feature = "jpeg", feature = "pdf"))]
    #[test]
    fn export_resource_failures_keep_stable_structured_metadata() {
        let error = classify_render_error(
            merman::RenderError::Export(merman::svg::export::ExportError::EmbeddedImageLimit {
                limit_name: "max_bytes_per_image",
                actual: 5,
                max: 4,
            }),
            merman::model::resources::ResourceProfile::Constrained,
        );
        let details = error.resource_details().expect("resource details");
        assert_eq!(
            details.limit_id,
            merman::svg::export::MAX_EMBEDDED_IMAGE_BYTES_RESOURCE_LIMIT_ID
        );
        assert_eq!(details.phase, "embedded_image_decode");
        assert_eq!(details.actual, 5);
        assert_eq!(details.max, 4);
        assert_eq!(details.profile, "constrained");

        let error = classify_render_error(
            merman::RenderError::Export(merman::svg::export::ExportError::PdfFilterImageLimit {
                actual: 5,
                max: 4,
            }),
            merman::model::resources::ResourceProfile::Constrained,
        );
        let details = error.resource_details().expect("PDF resource details");
        assert_eq!(
            details.limit_id,
            merman::svg::export::MAX_PDF_FILTER_IMAGE_PIXELS_RESOURCE_LIMIT_ID
        );
        assert_eq!(details.phase, "pdf_filter_rasterization");
        assert_eq!(details.actual, 5);
        assert_eq!(details.max, 4);
        assert_eq!(details.profile, "constrained");
    }

    #[test]
    fn fixed_local_midnight_uses_fixed_local_offset() {
        let utc_options = crate::common::parse_options(
            br#"{ "fixed_today": "2026-06-10", "fixed_local_offset_minutes": 0 }"#,
        )
        .expect("UTC options");
        assert_eq!(
            binding_runtime_policy_from(
                &utc_options,
                merman::model::runtime::RuntimePolicy::deterministic()
            )
            .expect("valid UTC midnight")
            .begin_operation()
            .expect("UTC operation")
            .unix_millis(),
            1_781_049_600_000
        );
        let east_one_options = crate::common::parse_options(
            br#"{ "fixed_today": "2026-06-10", "fixed_local_offset_minutes": 60 }"#,
        )
        .expect("fixed-offset options");
        assert_eq!(
            binding_runtime_policy_from(
                &east_one_options,
                merman::model::runtime::RuntimePolicy::deterministic(),
            )
            .expect("valid fixed-offset midnight")
            .begin_operation()
            .expect("fixed-offset operation")
            .unix_millis(),
            1_781_046_000_000
        );
    }

    #[test]
    fn boundary_fixed_today_returns_invalid_argument_instead_of_panicking() {
        let options = crate::common::parse_options(
            br#"{
                "fixed_today": "-2147483648-01-01",
                "fixed_local_offset_minutes": 1439
            }"#,
        )
        .expect("binding options JSON");
        let error = binding_runtime_policy_from(
            &options,
            merman::model::runtime::RuntimePolicy::deterministic(),
        )
        .expect_err("boundary instant must be rejected");

        assert_eq!(error.status(), BindingStatus::InvalidArgument);
        assert!(error.message().contains("fixed_today"));
    }

    #[test]
    fn fixed_offset_only_preserves_the_selected_binding_clock() {
        let options = crate::common::parse_options(br#"{ "fixed_local_offset_minutes": 480 }"#)
            .expect("binding options");
        let policy = binding_runtime_policy_from(
            &options,
            merman::model::runtime::RuntimePolicy::deterministic()
                .with_fixed_unix_millis(86_400_000),
        )
        .expect("binding time policy");
        let context = policy.begin_operation().expect("operation context");

        assert_eq!(context.unix_millis(), 86_400_000);
        assert_eq!(context.local_time_zone().fixed_offset_minutes(), Some(480));
    }

    #[test]
    fn fixed_unix_millis_derives_the_local_day_from_the_precise_instant() {
        let options = crate::common::parse_options(
            br#"{"fixed_unix_millis":-1,"fixed_local_offset_minutes":480}"#,
        )
        .expect("binding options");
        let previous = merman::model::runtime::RuntimePolicy::deterministic()
            .try_with_fixed_today_at_local_midnight("2026-06-10".parse().unwrap())
            .unwrap();
        let policy = binding_runtime_policy_from(&options, previous).expect("host clock policy");
        let context = policy.begin_operation().expect("host clock context");

        assert_eq!(context.unix_millis(), -1);
        assert_eq!(context.today_local().to_string(), "1970-01-01");
        assert!(!context.today_is_fixed());
        assert_eq!(context, policy.begin_operation().unwrap());
    }

    #[test]
    fn fixed_unix_millis_accepts_the_inclusive_javascript_date_range() {
        for millis in [-8_640_000_000_000_000_i64, 0, 8_640_000_000_000_000] {
            let options = crate::common::parse_options(
                format!(r#"{{"fixed_unix_millis":{millis}}}"#).as_bytes(),
            )
            .expect("TimeClip endpoint is accepted");
            let policy = binding_runtime_policy_from(
                &options,
                merman::model::runtime::RuntimePolicy::deterministic(),
            )
            .unwrap();
            assert_eq!(policy.begin_operation().unwrap().unix_millis(), millis);
        }
    }

    #[test]
    fn fixed_today_freezes_the_binding_clock_across_operations() {
        let options = crate::common::parse_options(
            br#"{
                "fixed_today": "2026-06-10",
                "fixed_local_offset_minutes": 60
            }"#,
        )
        .expect("binding options");
        let policy = binding_runtime_policy_from(
            &options,
            merman::model::runtime::RuntimePolicy::deterministic(),
        )
        .expect("binding time policy");

        let first = policy.begin_operation().expect("first operation");
        let second = policy.begin_operation().expect("second operation");

        assert_eq!(first, second);
        assert_eq!(first.unix_millis(), 1_781_046_000_000);
        assert_eq!(first.local_time_zone().fixed_offset_minutes(), Some(60));
    }

    #[cfg(any(
        feature = "png",
        feature = "jpeg",
        feature = "pdf",
        feature = "outlined-svg"
    ))]
    #[test]
    fn export_operation_and_overflow_errors_preserve_binding_status_and_cause() {
        use merman::model::{
            CancelReason, OperationCancelled, OperationLedgerError, OperationPhase,
            OperationResourceDomain, OperationResourceLimitExceeded, OperationResourceProvenance,
            resources::ResourceProfile,
        };
        use merman::svg::export::ExportError;

        let profile = ResourceProfile::Constrained;

        let cancelled = classify_render_error(
            merman::RenderError::Export(ExportError::Cancelled(OperationCancelled {
                phase: OperationPhase::Export,
                reason: CancelReason::DeadlineExceeded,
            })),
            profile,
        );
        assert_eq!(cancelled.status(), BindingStatus::Cancelled);
        let cancel_details = cancelled
            .cancellation_details()
            .expect("export cancellation details");
        assert_eq!(cancel_details.phase, "export");
        assert_eq!(cancel_details.reason, "deadline_exceeded");
        assert!(cancelled.resource_details().is_none());

        let terminal_cancelled = classify_render_error(
            merman::RenderError::Export(ExportError::OperationResourceTerminal(
                OperationLedgerError::Cancelled(OperationCancelled {
                    phase: OperationPhase::Layout,
                    reason: CancelReason::Requested,
                }),
            )),
            profile,
        );
        assert_eq!(terminal_cancelled.status(), BindingStatus::Cancelled);
        let cancel_details = terminal_cancelled
            .cancellation_details()
            .expect("operation terminal cancellation details");
        assert_eq!(cancel_details.phase, "layout");
        assert_eq!(cancel_details.reason, "requested");
        assert!(terminal_cancelled.resource_details().is_none());

        let terminal_limit = classify_render_error(
            merman::RenderError::Export(ExportError::OperationResourceTerminal(
                OperationResourceLimitExceeded {
                    id: "max_encoded_output_bytes",
                    phase: OperationPhase::Export,
                    resource_phase: "encoded_output",
                    limit: 128,
                    consumed: 100,
                    requested: 29,
                    provenance: OperationResourceProvenance::new(
                        OperationResourceDomain::Export,
                        None,
                        [],
                    ),
                }
                .into(),
            )),
            profile,
        );
        assert_eq!(
            terminal_limit.status(),
            BindingStatus::ResourceLimitExceeded
        );
        let details = terminal_limit
            .resource_details()
            .expect("operation terminal resource details");
        assert_eq!(details.limit_id, "max_encoded_output_bytes");
        assert_eq!(details.phase, "encoded_output");
        assert_eq!(details.actual, 129);
        assert_eq!(details.max, 128);
        assert_eq!(details.profile, "constrained");
        assert_eq!(details.cause, BindingResourceLimitCause::Ceiling);

        let terminal_overflow = classify_render_error(
            merman::RenderError::Export(ExportError::OperationResourceTerminal(
                OperationLedgerError::ArithmeticOverflow {
                    id: "max_svg_bytes",
                    phase: OperationPhase::Postprocess,
                    resource_phase: "svg_postprocess",
                    actual: u64::MAX,
                    maximum: 17,
                    provenance: OperationResourceProvenance::new(
                        OperationResourceDomain::Render,
                        Some(profile),
                        [],
                    ),
                },
            )),
            profile,
        );
        assert_eq!(
            terminal_overflow.status(),
            BindingStatus::ResourceLimitExceeded
        );
        let details = terminal_overflow
            .resource_details()
            .expect("operation terminal overflow details");
        assert_eq!(details.limit_id, "max_svg_bytes");
        assert_eq!(details.phase, "svg_postprocess");
        assert_eq!(details.actual, u64::MAX);
        assert_eq!(details.max, 17);
        assert_eq!(details.profile, "constrained");
        assert_eq!(details.cause, BindingResourceLimitCause::ArithmeticOverflow);

        let direct_overflow = classify_render_error(
            merman::RenderError::Export(ExportError::ResourceArithmeticOverflow {
                limit_id: "max_export_bytes",
                phase: "export",
                actual: u64::MAX,
                max: 1024,
            }),
            profile,
        );
        assert_eq!(
            direct_overflow.status(),
            BindingStatus::ResourceLimitExceeded
        );
        let details = direct_overflow
            .resource_details()
            .expect("direct export overflow details");
        assert_eq!(details.limit_id, "max_export_bytes");
        assert_eq!(details.phase, "export");
        assert_eq!(details.actual, u64::MAX);
        assert_eq!(details.max, 1024);
        assert_eq!(details.profile, "constrained");
        assert_eq!(details.cause, BindingResourceLimitCause::ArithmeticOverflow);
    }

    #[cfg(all(
        feature = "native-fonts",
        feature = "png",
        feature = "jpeg",
        feature = "pdf"
    ))]
    #[test]
    fn export_native_font_context_operation_terminals_classify_cancellation_limit_and_overflow() {
        use merman::model::{
            OperationControl, OperationPhase, OperationResourceDomain,
            OperationResourceLimitExceeded, OperationResourceProvenance,
            resources::ResourceProfile,
        };
        use merman::svg::export::{
            NativeFontContext, NativeFontLimits, PdfOptions, RasterOptions, svg_to_jpeg_controlled,
            svg_to_pdf_controlled, svg_to_png_controlled,
        };

        let profile = ResourceProfile::Constrained;
        let session = merman::svg::RenderEnvironment::deterministic()
            .begin_session()
            .expect("deterministic render session");
        let svg = merman::svg::finalize_resvg_svg(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="24"><text x="4" y="16">Hello</text></svg>"#,
            &session,
        )
        .expect("sealed SVG");
        let font_bytes = include_bytes!("../../../merman-export/tests/fonts/Cousine-Regular.ttf");

        let new_context = |c_ctx: &OperationControl| {
            NativeFontContext::from_font_bytes(
                [font_bytes.to_vec()],
                NativeFontLimits::default(),
                c_ctx,
            )
            .expect("fixture native font context")
        };

        // 1) Cancelled font context + live request control across PNG, JPEG, and PDF exports.
        let c_ctx = OperationControl::new();
        let ctx = new_context(&c_ctx);
        c_ctx.cancel();
        let png_export = || {
            svg_to_png_controlled(
                &svg,
                &RasterOptions::default().with_font_context(ctx.clone()),
                OperationControl::new(),
            )
            .expect_err("cancelled font context must fail PNG export")
        };
        let jpeg_export = || {
            svg_to_jpeg_controlled(
                &svg,
                &RasterOptions::default().with_font_context(ctx.clone()),
                OperationControl::new(),
            )
            .expect_err("cancelled font context must fail JPEG export")
        };
        let pdf_export = || {
            svg_to_pdf_controlled(
                &svg,
                &PdfOptions::default().with_font_context(ctx.clone()),
                OperationControl::new(),
            )
            .expect_err("cancelled font context must fail PDF export")
        };
        for render_error in [
            merman::RenderError::from(png_export()),
            merman::RenderError::Export(png_export()),
            merman::RenderError::from(jpeg_export()),
            merman::RenderError::Export(jpeg_export()),
            merman::RenderError::from(pdf_export()),
            merman::RenderError::Export(pdf_export()),
        ] {
            let classified = classify_render_error(render_error, profile);
            assert_eq!(classified.status(), BindingStatus::Cancelled);
            let details = classified
                .cancellation_details()
                .expect("cancellation details");
            assert_eq!(details.phase, "layout");
            assert_eq!(details.reason, "requested");
            assert!(classified.resource_details().is_none());
        }

        // 2) Resource-limit terminated font context + live request control.
        let c_ctx = OperationControl::new();
        let ctx = new_context(&c_ctx);
        c_ctx.terminate_resource_limit(OperationResourceLimitExceeded {
            id: "native_font_measurements",
            phase: OperationPhase::Layout,
            resource_phase: "native-font-measurement",
            limit: 64,
            consumed: 60,
            requested: 5,
            provenance: OperationResourceProvenance::new(
                OperationResourceDomain::Render,
                Some(profile),
                [],
            ),
        });
        let png_export = || {
            svg_to_png_controlled(
                &svg,
                &RasterOptions::default().with_font_context(ctx.clone()),
                OperationControl::new(),
            )
            .expect_err("resource-limited font context must fail PNG export")
        };
        let jpeg_export = || {
            svg_to_jpeg_controlled(
                &svg,
                &RasterOptions::default().with_font_context(ctx.clone()),
                OperationControl::new(),
            )
            .expect_err("resource-limited font context must fail JPEG export")
        };
        let pdf_export = || {
            svg_to_pdf_controlled(
                &svg,
                &PdfOptions::default().with_font_context(ctx.clone()),
                OperationControl::new(),
            )
            .expect_err("resource-limited font context must fail PDF export")
        };
        for render_error in [
            merman::RenderError::from(png_export()),
            merman::RenderError::Export(png_export()),
            merman::RenderError::from(jpeg_export()),
            merman::RenderError::Export(jpeg_export()),
            merman::RenderError::from(pdf_export()),
            merman::RenderError::Export(pdf_export()),
        ] {
            let classified = classify_render_error(render_error, ResourceProfile::Interactive);
            assert_eq!(classified.status(), BindingStatus::ResourceLimitExceeded);
            let details = classified.resource_details().expect("resource details");
            assert_eq!(details.limit_id, "native_font_measurements");
            assert_eq!(details.phase, "native-font-measurement");
            assert_eq!(details.actual, 65);
            assert_eq!(details.max, 64);
            assert_eq!(details.profile, "constrained");
            assert_eq!(details.cause, BindingResourceLimitCause::Ceiling);
            assert!(classified.cancellation_details().is_none());
        }

        // 3) Arithmetic-overflow terminated font context + live request control.
        let c_ctx = OperationControl::new();
        let ctx = new_context(&c_ctx);
        c_ctx.terminate_resource_overflow(
            "max_svg_bytes",
            OperationPhase::Postprocess,
            "svg_postprocess",
            u64::MAX,
            17,
            OperationResourceProvenance::new(OperationResourceDomain::Render, Some(profile), []),
        );
        let png_export = || {
            svg_to_png_controlled(
                &svg,
                &RasterOptions::default().with_font_context(ctx.clone()),
                OperationControl::new(),
            )
            .expect_err("overflow-terminated font context must fail PNG export")
        };
        let jpeg_export = || {
            svg_to_jpeg_controlled(
                &svg,
                &RasterOptions::default().with_font_context(ctx.clone()),
                OperationControl::new(),
            )
            .expect_err("overflow-terminated font context must fail JPEG export")
        };
        let pdf_export = || {
            svg_to_pdf_controlled(
                &svg,
                &PdfOptions::default().with_font_context(ctx.clone()),
                OperationControl::new(),
            )
            .expect_err("overflow-terminated font context must fail PDF export")
        };
        for render_error in [
            merman::RenderError::from(png_export()),
            merman::RenderError::Export(png_export()),
            merman::RenderError::from(jpeg_export()),
            merman::RenderError::Export(jpeg_export()),
            merman::RenderError::from(pdf_export()),
            merman::RenderError::Export(pdf_export()),
        ] {
            let classified = classify_render_error(render_error, ResourceProfile::Interactive);
            assert_eq!(classified.status(), BindingStatus::ResourceLimitExceeded);
            let details = classified
                .resource_details()
                .expect("overflow resource details");
            assert_eq!(details.limit_id, "max_svg_bytes");
            assert_eq!(details.phase, "svg_postprocess");
            assert_eq!(details.actual, u64::MAX);
            assert_eq!(details.max, 17);
            assert_eq!(details.profile, "constrained");
            assert_eq!(details.cause, BindingResourceLimitCause::ArithmeticOverflow);
            assert!(classified.cancellation_details().is_none());
        }
    }

    #[test]
    fn resource_limit_classification_prefers_explicit_provenance_profile() {
        use merman::model::{
            OperationPhase, OperationResourceDomain, OperationResourceLimitExceeded,
            OperationResourceProvenance, resources::ResourceProfile,
        };

        let explicit_profile_error = classify_render_error(
            merman::svg::RenderError::OperationResourceTerminal(
                OperationResourceLimitExceeded {
                    id: "max_svg_bytes",
                    phase: OperationPhase::Postprocess,
                    resource_phase: "svg_postprocess",
                    limit: 128,
                    consumed: 120,
                    requested: 9,
                    provenance: OperationResourceProvenance::new(
                        OperationResourceDomain::Render,
                        Some(ResourceProfile::Constrained),
                        [],
                    ),
                }
                .into(),
            )
            .into(),
            ResourceProfile::Interactive,
        );
        let details = explicit_profile_error
            .resource_details()
            .expect("explicit provenance resource details");
        assert_eq!(details.profile, "constrained");

        let fallback_profile_error = classify_render_error(
            merman::svg::RenderError::OperationResourceTerminal(
                OperationResourceLimitExceeded {
                    id: "max_svg_bytes",
                    phase: OperationPhase::Postprocess,
                    resource_phase: "svg_postprocess",
                    limit: 128,
                    consumed: 120,
                    requested: 9,
                    provenance: OperationResourceProvenance::new(
                        OperationResourceDomain::Render,
                        None,
                        [],
                    ),
                }
                .into(),
            )
            .into(),
            ResourceProfile::Interactive,
        );
        let details = fallback_profile_error
            .resource_details()
            .expect("fallback provenance resource details");
        assert_eq!(details.profile, "interactive");
    }
}
