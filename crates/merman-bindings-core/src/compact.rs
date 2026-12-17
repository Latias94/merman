//! Typed Compact SVG entry point for build-only browser artifacts.

use crate::{
    BindingError, BindingOptionGroupKey, BindingRuntimePolicy, DirectSvgRequest,
    LayoutBackendOption, OperationControl, OperationPhase, SvgOutputProfileOption, common,
    svg_options::SvgOutputProfileSelection,
};
use merman::model::resources::ResourceProfile;
use merman::scene::{
    Color, LayoutAdaptation, RenderCapability, RenderCapabilityPolicy, RenderResourcePolicy,
};
use merman::{Renderer, SceneRequest, SvgEnvironment};
use serde::Deserialize;
use serde_json::{Map, Value};

/// Reusable Compact SVG renderer for transports that select the lean scene features.
/// The transport declares its layout capability at construction, even when Cargo unifies
/// dependency features from other artifact owners.
pub struct CompactSvgRenderer {
    renderer: Renderer,
    capability_policy: RenderCapabilityPolicy,
}

impl CompactSvgRenderer {
    pub fn new(allow_shoal: bool) -> Self {
        let mut capability_policy = RenderCapabilityPolicy::deny_all();
        if allow_shoal && cfg!(any(feature = "layout-shoal", feature = "layout-shoal-flat")) {
            capability_policy = capability_policy.with_allowed(RenderCapability::LayoutShoal);
        }
        Self {
            renderer: Renderer::new(),
            capability_policy,
        }
    }

    /// Renders the minimal typed transport request through the shared scene operation.
    pub fn render_direct_typed(
        &self,
        source: &[u8],
        options: DirectSvgRequest<'_>,
        control: OperationControl,
    ) -> Result<String, BindingError> {
        let control = options.control(control)?;
        control
            .checkpoint_at(OperationPhase::Admission)
            .map_err(BindingError::cancelled)?;
        options.validate_options_budget(options.output_profile.map(Into::into))?;
        if options.output_profile == Some(SvgOutputProfileOption::Parity) {
            return Err(parity_required());
        }
        let resources = RenderResourcePolicy::default();
        let mut request = self.request(options.layout, resources)?;
        request.options.diagram_id = options.diagram_id.map(str::to_owned);
        self.render(source, request, resources.profile(), control)
    }

    /// Accepts the supported subset of Options JSON for a Compact or Auto SVG request.
    /// Other compiled-output requirements retain structured capability errors for fallback.
    pub fn render_with_options(
        &self,
        source: &[u8],
        options_json: &[u8],
        control: OperationControl,
    ) -> Result<String, BindingError> {
        control
            .checkpoint_at(OperationPhase::Admission)
            .map_err(BindingError::cancelled)?;
        common::enforce_options_json_byte_budget(options_json)?;
        let options: CompactOptions = serde_json::from_slice(if options_json.is_empty() {
            b"{}"
        } else {
            options_json
        })
        .map_err(|error| {
            BindingError::invalid_options_json(format!("invalid options_json: {error}"))
        })?;
        if options.version != common::BINDING_OPTIONS_SCHEMA_VERSION {
            return Err(BindingError::invalid_options_json(format!(
                "unsupported options_json schema version {}; expected {}",
                options.version,
                common::BINDING_OPTIONS_SCHEMA_VERSION,
            )));
        }
        if options.runtime_policy == Some(BindingRuntimePolicy::Native) {
            return Err(BindingError::invalid_options_json(
                "runtime_policy `native` is not exposed by the lean browser renderer",
            ));
        }
        if common::parse_compatibility_policy(options.compatibility.as_deref())?.is_mermaid_12() {
            return Err(BindingError::missing_capability(
                "svg",
                "compatibility `mermaid-12` requires the complete SVG renderer",
            ));
        }
        if let Some(key) = options.other.keys().next() {
            if key == "site_config" {
                return Err(BindingError::missing_capability(
                    merman::SourceCapability::SourceConfig.id(),
                    "site_config requires the complete renderer",
                ));
            }
            if BindingOptionGroupKey::from_id(key).is_some()
                || matches!(key.as_str(), "analysis" | "merman")
            {
                return Err(BindingError::missing_capability(
                    "svg",
                    format!("options group `{key}` requires the complete SVG renderer"),
                ));
            }
            return Err(BindingError::invalid_options_json(format!(
                "unknown options_json field `{key}`",
            )));
        }
        let svg = options.svg.unwrap_or_default();
        if !matches!(
            svg.profile,
            Some(SvgOutputProfileSelection::Compact | SvgOutputProfileSelection::Auto)
        ) {
            return Err(parity_required());
        }
        if svg.outlines == Some(true) {
            return Err(BindingError::missing_capability(
                "outlined-svg",
                "svg.outlines requires the outlined-svg capability",
            ));
        }
        if svg.pipeline.is_some()
            || svg.drop_native_duplicate_fallbacks.is_some()
            || svg.native_math_fallback.is_some()
        {
            return Err(BindingError::missing_capability(
                "svg",
                "the requested SVG pipeline options require the complete SVG renderer",
            ));
        }

        let layout = options.layout.unwrap_or_default();
        let resources = compact_resources(options.resources.as_ref())?;
        let mut request = self.request(layout.backend, resources)?;
        if layout.backend.is_none() {
            match layout.prefer_shoal {
                Some(true) if !self.capability_policy.allows(RenderCapability::LayoutShoal) => {
                    return Err(BindingError::missing_capability(
                        "layout-shoal",
                        "layout.prefer_shoal requires the layout-shoal capability",
                    ));
                }
                Some(false) => {
                    request.environment = request.environment.with_prefer_shoal_layout(false);
                }
                _ => {}
            }
        }
        request.options.diagram_id = svg.diagram_id;
        if let Some(padding) = svg.viewbox_padding {
            if !padding.is_finite() || padding < 0.0 {
                return Err(BindingError::invalid_argument(
                    "svg.viewbox_padding must be finite and non-negative",
                ));
            }
            request.options.viewbox_padding = padding;
        }
        if let Some(width) = layout.container_width {
            request.layout.container_width =
                common::finite_positive(width, "layout.container_width")?;
        }
        if let Some(height) = layout.container_height {
            request.layout.container_height =
                common::finite_positive(height, "layout.container_height")?;
        }
        if let Some(width) = layout.screen_available_width {
            request.layout.screen_available_width = Some(common::finite_positive(
                width,
                "layout.screen_available_width",
            )?);
        }
        if let Some(adaptation) = layout.adaptation {
            request.layout.adaptation = match common::normalize_option(&adaptation).as_str() {
                "none" => LayoutAdaptation::None,
                "fit-width" => LayoutAdaptation::FitWidth,
                _ => {
                    return Err(BindingError::invalid_argument(format!(
                        "unsupported layout.adaptation: {adaptation}"
                    )));
                }
            };
        }
        if layout.fold_wide_ranks == Some(true)
            || layout.capture_shoal_frame == Some(true)
            || layout.previous_shoal_frame.is_some()
        {
            return Err(BindingError::missing_capability(
                "layout-shoal",
                "Shoal frame options and fold_wide_ranks require the complete Shoal renderer",
            ));
        }
        if let Some(environment) = options.environment {
            if let Some(measurement) = environment.text_measurement
                && common::normalize_option(&measurement) != "deterministic"
            {
                return Err(BindingError::invalid_argument(format!(
                    "unsupported environment.text_measurement: {measurement}"
                )));
            }
            if let Some(math) = environment.math_renderer {
                match common::normalize_option(&math).as_str() {
                    "none" => {}
                    "ratex" => {
                        return Err(BindingError::missing_capability(
                            "math",
                            "environment.math_renderer=ratex requires the math capability",
                        ));
                    }
                    _ => {
                        return Err(BindingError::invalid_argument(format!(
                            "unsupported environment.math_renderer: {math}"
                        )));
                    }
                }
            }
        }
        let root_background = svg
            .root_background_color
            .as_deref()
            .map(|value| common::css_declaration_value(value, "svg.root_background_color"))
            .transpose()?;
        if let Some(background) = options.background {
            let color = parse_color(&background).ok_or_else(|| {
                BindingError::invalid_options_json("invalid background: expected a solid CSS color")
            })?;
            request = request.with_background(color);
        } else if let Some(background) = root_background {
            let color = parse_color(&background).ok_or_else(|| {
                BindingError::missing_capability(
                    "css-styles",
                    "svg.root_background_color requires a solid color in the lean renderer",
                )
            })?;
            request = request.with_background(color);
        }
        self.render(source, request, resources.profile(), control)
    }

    fn request(
        &self,
        backend: Option<LayoutBackendOption>,
        resources: RenderResourcePolicy,
    ) -> Result<SceneRequest, BindingError> {
        if let Some(backend) = backend
            && (backend != LayoutBackendOption::Shoal
                || !self.capability_policy.allows(RenderCapability::LayoutShoal))
        {
            return Err(BindingError::missing_capability(
                backend.capability().id(),
                format!(
                    "layout.backend={} is unavailable in this lean artifact",
                    backend.config_value()
                ),
            ));
        }
        let environment = SvgEnvironment::deterministic()
            .with_capability_policy(self.capability_policy)
            .with_resource_policy(resources);
        Ok(SceneRequest::default().with_environment(environment))
    }

    fn render(
        &self,
        source: &[u8],
        request: SceneRequest,
        profile: ResourceProfile,
        control: OperationControl,
    ) -> Result<String, BindingError> {
        let source = common::source_text(source)?;
        self.renderer
            .render_compact_svg_with(source, request, control)
            .map_err(|error| common::classify_compact_render_error(error, profile))
    }
}

fn parity_required() -> BindingError {
    BindingError::missing_capability("svg", "Parity SVG requires the complete SVG renderer")
}

fn parse_color(value: &str) -> Option<Color> {
    let [red, green, blue, alpha] = merman::model::css_color::parse_rgba8(value)?;
    Some(Color::rgba(red, green, blue, alpha))
}

fn compact_resources(
    options: Option<&common::ResourceOptionsJson>,
) -> Result<RenderResourcePolicy, BindingError> {
    let profile = common::binding_resource_profile(options)?;
    let mut policy = RenderResourcePolicy::for_profile(profile);
    for (id, value) in options.into_iter().flat_map(|options| &options.limits) {
        if !crate::resource_contract::BindingResourceScope::Svg.accepts(id) {
            return Err(BindingError::invalid_argument(format!(
                "resource limit id `{id}` is not available for the SVG operation"
            )));
        }
        policy
            .apply_override(id, *value)
            .map_err(|error| BindingError::invalid_argument(error.to_string()))?;
    }
    Ok(policy)
}

#[derive(Deserialize)]
struct CompactOptions {
    #[serde(default = "options_schema_version")]
    version: u32,
    compatibility: Option<String>,
    runtime_policy: Option<BindingRuntimePolicy>,
    svg: Option<common::SvgOptionsJson>,
    layout: Option<common::LayoutOptionsJson>,
    environment: Option<common::RenderEnvironmentOptionsJson>,
    background: Option<String>,
    resources: Option<common::ResourceOptionsJson>,
    #[serde(flatten)]
    other: Map<String, Value>,
}

fn options_schema_version() -> u32 {
    common::BINDING_OPTIONS_SCHEMA_VERSION
}
