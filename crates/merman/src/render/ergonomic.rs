use merman_model::{MermaidConfig, config::CompatibilityPolicy};

#[cfg(feature = "jpeg")]
use super::JpegRequest;
#[cfg(feature = "png")]
use super::PngRequest;
#[cfg(any(feature = "png", feature = "jpeg"))]
use super::RasterOutput;
#[cfg(any(
    feature = "svg",
    feature = "ascii",
    feature = "lean-draw-list",
    feature = "lean-compact-svg"
))]
use super::RenderRequest;
use super::Renderer;
#[cfg(any(
    feature = "svg",
    feature = "lean-draw-list",
    feature = "lean-compact-svg"
))]
use super::SvgEnvironment;
#[cfg(any(
    feature = "svg",
    feature = "lean-draw-list",
    feature = "lean-compact-svg"
))]
use super::environment::default_prefer_shoal_layout;
#[cfg(feature = "svg")]
use super::profile::SvgOutputProfileSelection;
#[cfg(feature = "ascii")]
use super::{AsciiOutput, AsciiRequest};
#[cfg(any(feature = "svg", feature = "ascii"))]
use super::{OperationControl, RenderError, RenderOutput, RenderTarget};
#[cfg(feature = "outlined-svg")]
use super::{OutlinedSvgOutput, OutlinedSvgRequest};
#[cfg(feature = "pdf")]
use super::{PdfOutput, PdfRequest};
#[cfg(feature = "svg")]
use super::{SvgOutput, SvgRequest};
#[cfg(feature = "ascii")]
use crate::ascii::{
    AsciiRenderOptions, AsciiResourceLimitId, AsciiResourcePolicy, AsciiViewportPolicy,
};
#[cfg(feature = "svg")]
use crate::svg::{SvgOutputProfile, SvgPipeline};
#[cfg(any(feature = "svg", feature = "ascii"))]
use crate::theme::{Appearance, BuiltinPreset, ThemeSelection};
#[cfg(any(
    feature = "svg",
    feature = "ascii",
    feature = "lean-draw-list",
    feature = "lean-compact-svg"
))]
use merman_model::resources::{InputResourceLimitId, InputResourcePolicy, ResourceProfile};
#[cfg(any(
    feature = "svg",
    feature = "lean-draw-list",
    feature = "lean-compact-svg"
))]
use merman_render::{
    RenderResourceLimitId, RenderResourcePolicy, ResourceLimitId,
    environment::TextMeasurementPolicy,
};
#[cfg(any(
    feature = "svg",
    feature = "lean-draw-list",
    feature = "lean-compact-svg"
))]
use std::panic::AssertUnwindSafe;
#[cfg(any(
    feature = "svg",
    feature = "ascii",
    feature = "lean-draw-list",
    feature = "lean-compact-svg"
))]
use std::sync::Arc;

/// A default layout selection for families that accept a configurable backend.
///
/// The family still determines which backends it supports. Selection and capability admission
/// use the same rules as the Mermaid site config, including source overrides.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum LayoutBackend {
    /// Mermaid's classic Dagre layered layout.
    Dagre,
    /// Eclipse Layout Kernel (`elk`) hierarchical layout (requires `layout-elk`).
    Elk,
    /// Cytoscape CoSE-Bilkent force-directed layout (requires `layout-cytoscape`).
    Cytoscape,
    /// Merman's native Shoal layered/orthogonal/grid layout (requires `layout-shoal`).
    Shoal,
    /// Mermaid Grid for supported graph families with `layout-grid` enabled.
    Grid,
    /// Mermaid Layered for supported graph families with `layout-layered` enabled.
    Layered,
}

impl LayoutBackend {
    const fn config_value(self) -> &'static str {
        match self {
            Self::Dagre => "dagre",
            Self::Elk => "elk",
            Self::Cytoscape => "cose-bilkent",
            Self::Shoal => "shoal",
            Self::Grid => "grid",
            Self::Layered => "layered",
        }
    }
}

/// Invalid defaults for the zero-configuration rendering methods.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum RendererBuilderError {
    #[error("unbounded input limits must be selected on an explicit render operation")]
    UnboundedInputPolicy,
    #[cfg(any(
        feature = "svg",
        feature = "lean-draw-list",
        feature = "lean-compact-svg"
    ))]
    #[error("unbounded graphical limits must be selected on an explicit render operation")]
    UnboundedRenderPolicy,
    #[cfg(feature = "ascii")]
    #[error("unbounded ASCII limits must be selected on an explicit render operation")]
    UnboundedAsciiPolicy,
}

#[cfg(feature = "ascii")]
fn ascii_policy_is_unbounded(policy: AsciiResourcePolicy) -> bool {
    policy.profile() == ResourceProfile::UnboundedForTrustedInput
        || AsciiResourceLimitId::ALL
            .into_iter()
            .any(|id| matches!(policy.value(id), None | Some(usize::MAX)))
}

#[cfg(any(
    feature = "svg",
    feature = "ascii",
    feature = "lean-draw-list",
    feature = "lean-compact-svg"
))]
fn input_policy_is_unbounded(policy: InputResourcePolicy) -> bool {
    policy.profile() == ResourceProfile::UnboundedForTrustedInput
        || InputResourceLimitId::ALL
            .into_iter()
            .any(|id| matches!(policy.value(id), None | Some(usize::MAX)))
}

/// Configures site defaults and the zero-configuration methods on [`Renderer`].
///
/// Site configuration and the default layout apply to the renderer's parser and presentation
/// engine. All typed helpers apply the configured input policy. The one-argument methods also use
/// the configured target defaults. To keep the target defaults with `*_with`, start from the
/// renderer's default request for that target. [`Renderer::render`] supports a per-operation
/// input policy and takes target settings from the request.
#[derive(Debug)]
#[must_use]
pub struct RendererBuilder {
    site_config: Option<MermaidConfig>,
    compatibility_policy: CompatibilityPolicy,
    default_layout: Option<LayoutBackend>,
    #[cfg(any(
        feature = "svg",
        feature = "ascii",
        feature = "lean-draw-list",
        feature = "lean-compact-svg"
    ))]
    input_resources: Option<InputResourcePolicy>,
    #[cfg(any(feature = "svg", feature = "ascii"))]
    theme: Option<ThemeSelection>,
    #[cfg(any(
        feature = "svg",
        feature = "lean-draw-list",
        feature = "lean-compact-svg"
    ))]
    svg_environment: Option<SvgEnvironment>,
    #[cfg(feature = "svg")]
    svg_pipeline: Option<SvgPipeline>,
    #[cfg(any(
        feature = "svg",
        feature = "lean-draw-list",
        feature = "lean-compact-svg"
    ))]
    background: Option<merman_render::theme::Color>,
    #[cfg(feature = "svg")]
    svg_output_profile: SvgOutputProfileSelection,
    #[cfg(any(
        feature = "svg",
        feature = "lean-draw-list",
        feature = "lean-compact-svg"
    ))]
    prefer_shoal_layout: bool,
    #[cfg(any(
        feature = "svg",
        feature = "lean-draw-list",
        feature = "lean-compact-svg"
    ))]
    render_resources: Option<RenderResourcePolicy>,
    #[cfg(any(
        feature = "svg",
        feature = "lean-draw-list",
        feature = "lean-compact-svg"
    ))]
    text_measurement: Option<TextMeasurementPolicy>,
    #[cfg(feature = "ascii")]
    ascii_options: Option<AsciiRenderOptions>,
    #[cfg(feature = "ascii")]
    ascii_viewport: Option<AsciiViewportPolicy>,
    #[cfg(feature = "ascii")]
    ascii_resources: Option<AsciiResourcePolicy>,
}

#[cfg_attr(
    not(any(
        feature = "svg",
        feature = "lean-draw-list",
        feature = "lean-compact-svg"
    )),
    allow(
        clippy::derivable_impls,
        reason = "Graphical builds compute the default layout preference."
    )
)]
impl Default for RendererBuilder {
    fn default() -> Self {
        Self {
            site_config: None,
            compatibility_policy: CompatibilityPolicy::default(),
            default_layout: None,
            #[cfg(any(
                feature = "svg",
                feature = "ascii",
                feature = "lean-draw-list",
                feature = "lean-compact-svg"
            ))]
            input_resources: None,
            #[cfg(any(feature = "svg", feature = "ascii"))]
            theme: None,
            #[cfg(any(
                feature = "svg",
                feature = "lean-draw-list",
                feature = "lean-compact-svg"
            ))]
            svg_environment: None,
            #[cfg(feature = "svg")]
            svg_pipeline: None,
            #[cfg(any(
                feature = "svg",
                feature = "lean-draw-list",
                feature = "lean-compact-svg"
            ))]
            background: None,
            #[cfg(feature = "svg")]
            svg_output_profile: SvgOutputProfileSelection::default(),
            #[cfg(any(
                feature = "svg",
                feature = "lean-draw-list",
                feature = "lean-compact-svg"
            ))]
            prefer_shoal_layout: default_prefer_shoal_layout(),
            #[cfg(any(
                feature = "svg",
                feature = "lean-draw-list",
                feature = "lean-compact-svg"
            ))]
            render_resources: None,
            #[cfg(any(
                feature = "svg",
                feature = "lean-draw-list",
                feature = "lean-compact-svg"
            ))]
            text_measurement: None,
            #[cfg(feature = "ascii")]
            ascii_options: None,
            #[cfg(feature = "ascii")]
            ascii_viewport: None,
            #[cfg(feature = "ascii")]
            ascii_resources: None,
        }
    }
}

#[cfg(any(
    feature = "svg",
    feature = "ascii",
    feature = "lean-draw-list",
    feature = "lean-compact-svg"
))]
#[derive(Debug)]
pub(super) struct ErgonomicDefaults {
    input_resources: Option<InputResourcePolicy>,
    #[cfg(any(
        feature = "svg",
        feature = "lean-draw-list",
        feature = "lean-compact-svg"
    ))]
    svg_environment: Option<Box<AssertUnwindSafe<SvgEnvironment>>>,
    #[cfg(feature = "svg")]
    svg_pipeline: Option<AssertUnwindSafe<SvgPipeline>>,
    #[cfg(feature = "svg")]
    svg_output_profile: SvgOutputProfileSelection,
    #[cfg(any(
        feature = "svg",
        feature = "lean-draw-list",
        feature = "lean-compact-svg"
    ))]
    prefer_shoal_layout: bool,
    #[cfg(feature = "ascii")]
    ascii: Option<Box<AsciiRequest>>,
}

#[cfg(any(
    feature = "svg",
    feature = "ascii",
    feature = "lean-draw-list",
    feature = "lean-compact-svg"
))]
impl ErgonomicDefaults {
    fn into_shared(self) -> Option<Arc<Self>> {
        let configured = self.input_resources.is_some();
        #[cfg(any(
            feature = "svg",
            feature = "lean-draw-list",
            feature = "lean-compact-svg"
        ))]
        let configured = configured
            || self.svg_environment.is_some()
            || self.prefer_shoal_layout != default_prefer_shoal_layout();
        #[cfg(feature = "svg")]
        let configured = configured
            || self.svg_pipeline.is_some()
            || self.svg_output_profile != SvgOutputProfileSelection::default();
        #[cfg(feature = "ascii")]
        let configured = configured || self.ascii.is_some();
        configured.then(|| Arc::new(self))
    }
}

impl RendererBuilder {
    /// Sets the host site configuration used by both parsing paths.
    pub fn with_site_config(mut self, config: MermaidConfig) -> Self {
        self.site_config = Some(config);
        self
    }

    /// Sets the input semantic compatibility policy (ADR-0107 Layer 0) for this renderer.
    pub fn with_compatibility_policy(mut self, policy: CompatibilityPolicy) -> Self {
        self.compatibility_policy = policy;
        self
    }

    /// Sets the root `layout` in the host site config, independent of setter order.
    ///
    /// A family-specific site setting or an allowed source setting can still override it.
    pub fn with_default_layout(mut self, backend: LayoutBackend) -> Self {
        self.default_layout = Some(backend);
        self
    }

    /// Sets input admission for all typed render helpers, including `*_with`.
    /// This policy takes precedence over the default graphical target environment.
    /// Typed helpers also enforce stricter ceilings from [`Renderer::with_resource_policy`].
    /// Graphical `*_with` methods additionally enforce the supplied target's input ceilings.
    #[cfg(any(
        feature = "svg",
        feature = "ascii",
        feature = "lean-draw-list",
        feature = "lean-compact-svg"
    ))]
    pub fn with_input_resource_policy(mut self, policy: InputResourcePolicy) -> Self {
        self.input_resources = Some(policy);
        self
    }

    /// Selects a native theme for graphical and colored terminal output, including precompiled
    /// themes passed through [`ThemeSelection::compiled`].
    #[cfg(any(feature = "svg", feature = "ascii"))]
    pub fn with_native_theme(mut self, theme: ThemeSelection) -> Self {
        self.theme = Some(theme);
        self
    }

    /// Selects a built-in native theme and its default or explicit appearance.
    #[cfg(any(feature = "svg", feature = "ascii"))]
    pub fn with_theme_preset(self, preset: BuiltinPreset, appearance: Option<Appearance>) -> Self {
        self.with_native_theme(ThemeSelection::preset(preset, appearance))
    }

    /// Supplies reusable host services for the one-argument graphical methods.
    ///
    /// Target defaults are cloned into each operation. Hosts remain responsible for the
    /// panic recovery of their own callbacks and shared state.
    #[cfg(any(
        feature = "svg",
        feature = "lean-draw-list",
        feature = "lean-compact-svg"
    ))]
    pub fn with_svg_environment(mut self, environment: SvgEnvironment) -> Self {
        self.svg_environment = Some(environment);
        self
    }

    /// Sets the default pipeline for SVG and SVG-backed exports.
    /// Native exports still apply resvg-safe finalization.
    #[cfg(feature = "svg")]
    pub fn with_svg_pipeline(mut self, pipeline: SvgPipeline) -> Self {
        self.svg_pipeline = Some(pipeline);
        self
    }

    /// Installs reusable fonts for measurement and painting in the current SVG environment.
    /// Set a custom environment first when using both methods. An explicit builder text
    /// measurement policy takes precedence over the environment's measurement policy.
    #[cfg(feature = "native-fonts")]
    pub fn with_native_font_context(
        mut self,
        context: merman_export::NativeFontContext,
    ) -> Result<Self, RenderError> {
        let environment = self.svg_environment.take().unwrap_or_default();
        self.svg_environment = Some(environment.with_native_font_context(context)?);
        Ok(self)
    }

    /// Sets the shared graphical canvas color. A supplied target request controls its own canvas.
    #[cfg(any(
        feature = "svg",
        feature = "lean-draw-list",
        feature = "lean-compact-svg"
    ))]
    pub fn with_background(mut self, color: merman_render::theme::Color) -> Self {
        self.background = Some(color);
        self
    }

    /// Selects the profile used by [`Renderer::render_svg`] and its default request.
    ///
    /// Outlined SVG, PNG, JPEG, and PDF helpers use the same producer preference.
    #[cfg(feature = "svg")]
    pub fn with_output_profile(mut self, profile: SvgOutputProfile) -> Self {
        self.svg_output_profile = profile.into();
        self
    }

    /// Controls whether supported families use Shoal in the renderer's default requests.
    /// Explicit site and source layouts still take precedence.
    #[cfg(any(
        feature = "svg",
        feature = "lean-draw-list",
        feature = "lean-compact-svg"
    ))]
    pub fn with_prefer_shoal_layout(mut self, prefer: bool) -> Self {
        self.prefer_shoal_layout = prefer;
        self
    }

    /// Selects automatic SVG and export producers, preferring the Shoal layout when supported.
    /// Explicit site, source, and target settings continue to take precedence.
    #[cfg(feature = "svg")]
    pub fn fast_defaults(mut self) -> Self {
        self.svg_output_profile = SvgOutputProfileSelection::Auto;
        self.prefer_shoal_layout = true;
        self
    }

    /// Overrides the SVG environment's resource profile and limits.
    ///
    /// Its input policy also supplies graphical input limits unless overridden separately.
    #[cfg(any(
        feature = "svg",
        feature = "lean-draw-list",
        feature = "lean-compact-svg"
    ))]
    pub fn with_render_resource_policy(mut self, policy: RenderResourcePolicy) -> Self {
        self.render_resources = Some(policy);
        self
    }

    /// Overrides the SVG environment's text measurement with an explicit host or built-in policy.
    #[cfg(any(
        feature = "svg",
        feature = "lean-draw-list",
        feature = "lean-compact-svg"
    ))]
    pub fn with_text_measurement_policy(mut self, policy: TextMeasurementPolicy) -> Self {
        self.text_measurement = Some(policy);
        self
    }

    /// Overrides the SVG environment's text measurement with a simplified single-line host
    /// measurer adapted across all render phases.
    #[cfg(any(
        feature = "svg",
        feature = "lean-draw-list",
        feature = "lean-compact-svg"
    ))]
    pub fn with_line_text_measurer(
        self,
        measurer: impl merman_render::environment::LineTextMeasurer + 'static,
    ) -> Self {
        self.with_text_measurement_policy(TextMeasurementPolicy::line_measurer(measurer))
    }

    /// Overrides the SVG environment's text measurement with a single-line width callback
    /// `Fn(&str, &TextStyle) -> Option<f64>`.
    #[cfg(any(
        feature = "svg",
        feature = "lean-draw-list",
        feature = "lean-compact-svg"
    ))]
    pub fn with_line_width_measurer(
        self,
        measure_width: impl Fn(&str, &merman_render::text::TextStyle) -> Option<f64>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        self.with_text_measurement_policy(TextMeasurementPolicy::line_width_fn(measure_width))
    }

    /// Sets terminal options for the one-argument ASCII method, including color mode.
    #[cfg(feature = "ascii")]
    pub fn with_ascii_options(mut self, options: AsciiRenderOptions) -> Self {
        self.ascii_options = Some(options);
        self
    }

    /// Sets the terminal viewport policy for the one-argument ASCII method.
    #[cfg(feature = "ascii")]
    pub fn with_ascii_viewport(mut self, viewport: AsciiViewportPolicy) -> Self {
        self.ascii_viewport = Some(viewport);
        self
    }

    /// Overrides the ASCII resource profile and limits for the one-argument ASCII method.
    #[cfg(feature = "ascii")]
    pub fn with_ascii_resource_policy(mut self, policy: AsciiResourcePolicy) -> Self {
        self.ascii_resources = Some(policy);
        self
    }

    /// Builds one reusable renderer without initializing its presentation engine.
    ///
    /// Defaults require a bounded profile and effective ceilings below `usize::MAX`. Use an
    /// explicit render request for unbounded trusted input. Preset and layout admission still
    /// occur when rendering.
    pub fn build(mut self) -> Result<Renderer, RendererBuilderError> {
        #[cfg(any(
            feature = "svg",
            feature = "ascii",
            feature = "lean-draw-list",
            feature = "lean-compact-svg"
        ))]
        if self.input_resources.is_some_and(input_policy_is_unbounded) {
            return Err(RendererBuilderError::UnboundedInputPolicy);
        }

        #[cfg(any(
            feature = "svg",
            feature = "lean-draw-list",
            feature = "lean-compact-svg"
        ))]
        let svg_environment = if self.svg_environment.is_some()
            || self.render_resources.is_some()
            || self.text_measurement.is_some()
            || self.background.is_some()
            || self.input_resources.is_some()
            || {
                #[cfg(feature = "svg")]
                {
                    self.theme.is_some()
                }
                #[cfg(not(feature = "svg"))]
                {
                    false
                }
            } {
            let mut environment = self.svg_environment.unwrap_or_default();
            if let Some(policy) = self.render_resources {
                environment = environment.with_resource_policy(policy);
            }
            let render_policy = *environment.resource_policy();
            if render_policy.profile() == ResourceProfile::UnboundedForTrustedInput
                || RenderResourceLimitId::ALL.into_iter().any(|id| {
                    matches!(
                        render_policy.value(ResourceLimitId::Render(id)),
                        None | Some(usize::MAX)
                    )
                })
            {
                return Err(RendererBuilderError::UnboundedRenderPolicy);
            }
            if let Some(policy) = self.input_resources {
                environment = environment.with_input_resource_policy(policy);
            }
            if input_policy_is_unbounded(*environment.resource_policy().input_policy()) {
                return Err(RendererBuilderError::UnboundedInputPolicy);
            }
            if let Some(policy) = self.text_measurement {
                environment = environment.with_text_measurement_policy(policy);
            }
            #[cfg(feature = "svg")]
            if let Some(theme) = &self.theme {
                environment.native_theme = Some(theme.clone());
            }
            if let Some(color) = self.background {
                environment.background = Some(color);
            }
            Some(Box::new(AssertUnwindSafe(environment)))
        } else {
            None
        };

        #[cfg(feature = "ascii")]
        if self.ascii_resources.is_some_and(ascii_policy_is_unbounded) {
            return Err(RendererBuilderError::UnboundedAsciiPolicy);
        }

        #[cfg(feature = "ascii")]
        let ascii = if self.ascii_options.is_some()
            || self.ascii_viewport.is_some()
            || self.ascii_resources.is_some()
            || self.theme.is_some()
        {
            Some(Box::new(AsciiRequest {
                options: self.ascii_options.unwrap_or_default(),
                resources: self.ascii_resources.unwrap_or_default(),
                viewport: self.ascii_viewport.unwrap_or_default(),
                native_theme: self.theme,
            }))
        } else {
            None
        };

        if let Some(backend) = self.default_layout {
            self.site_config
                .get_or_insert_with(MermaidConfig::empty_object)
                .set_value("layout", backend.config_value().into());
        }
        let mut renderer = Renderer::new();
        renderer.parser = renderer
            .parser
            .with_compatibility_policy(self.compatibility_policy);
        if let Some(config) = self.site_config {
            renderer.parser = renderer.parser.with_site_config(config);
        }
        #[cfg(any(
            feature = "svg",
            feature = "ascii",
            feature = "lean-draw-list",
            feature = "lean-compact-svg"
        ))]
        {
            renderer.ergonomic_defaults = ErgonomicDefaults {
                input_resources: self.input_resources,
                #[cfg(any(
                    feature = "svg",
                    feature = "lean-draw-list",
                    feature = "lean-compact-svg"
                ))]
                svg_environment,
                #[cfg(feature = "svg")]
                svg_pipeline: self.svg_pipeline.map(AssertUnwindSafe),
                #[cfg(feature = "svg")]
                svg_output_profile: self.svg_output_profile,
                #[cfg(any(
                    feature = "svg",
                    feature = "lean-draw-list",
                    feature = "lean-compact-svg"
                ))]
                prefer_shoal_layout: self.prefer_shoal_layout,
                #[cfg(feature = "ascii")]
                ascii,
            }
            .into_shared();
        }
        Ok(renderer)
    }
}

#[cfg(any(feature = "svg", feature = "ascii"))]
macro_rules! require_output {
    ($result:expr, $variant:ident, $target:literal) => {
        match $result? {
            RenderOutput::$variant(output) => output.ok_or(RenderError::NoDiagram),
            _ => Err(RenderError::UnsupportedTarget($target)),
        }
    };
}

impl Renderer {
    /// Starts configuring a renderer. The default policies are bounded.
    pub fn builder() -> RendererBuilder {
        RendererBuilder::default()
    }

    /// Creates a bounded renderer with automatic compact SVG and direct export selection.
    /// Supported families prefer Shoal when it is compiled into this artifact.
    #[cfg(feature = "svg")]
    pub fn fast() -> Self {
        Self::builder()
            .fast_defaults()
            .build()
            .expect("fast defaults are bounded")
    }

    /// Restores Mermaid 12 input semantics, disables the Shoal preference, and requests
    /// `MermaidV12Parity` SVG. Enable `parity-svg` and `layout-mermaid-legacy` for full
    /// Mermaid 12.4.1 replay.
    #[cfg(feature = "svg")]
    pub fn parity_v12() -> Self {
        Self::builder()
            .with_compatibility_policy(CompatibilityPolicy::Mermaid12)
            .with_prefer_shoal_layout(false)
            .with_output_profile(SvgOutputProfile::MermaidV12Parity)
            .build()
            .expect("parity defaults are bounded")
    }

    #[cfg(any(feature = "svg", feature = "ascii"))]
    fn render_typed_target(&self, request: RenderRequest<'_>) -> Result<RenderOutput, RenderError> {
        self.render(self.with_ergonomic_input_defaults(request))
    }

    #[cfg(any(
        feature = "svg",
        feature = "ascii",
        feature = "lean-draw-list",
        feature = "lean-compact-svg"
    ))]
    pub(super) fn with_ergonomic_input_defaults<'a>(
        &self,
        mut request: RenderRequest<'a>,
    ) -> RenderRequest<'a> {
        if request.resources.is_none() {
            let policy = match (self.configured_input_policy(), self.resources_explicit) {
                (Some(configured), true) => Some(configured.meet(&self.resources)),
                (None, true) => Some(self.resources),
                (configured, false) => configured,
            };
            #[cfg(any(
                feature = "svg",
                feature = "lean-draw-list",
                feature = "lean-compact-svg"
            ))]
            let policy = match (policy, request.target.svg_input_resource_policy()) {
                (Some(policy), Some(target)) => Some(policy.meet(&target)),
                (policy, _) => policy,
            };
            request.resources = policy;
        }
        request.allow_missing_diagram = true;
        request
    }

    #[cfg(any(
        feature = "svg",
        feature = "ascii",
        feature = "lean-draw-list",
        feature = "lean-compact-svg"
    ))]
    fn configured_input_policy(&self) -> Option<InputResourcePolicy> {
        self.ergonomic_defaults
            .as_deref()
            .and_then(|defaults| defaults.input_resources)
    }

    #[cfg(any(feature = "svg", feature = "ascii"))]
    fn render_default_target(
        &self,
        source: &str,
        target: RenderTarget,
    ) -> Result<RenderOutput, RenderError> {
        let mut request = RenderRequest::new(source, target, OperationControl::new());
        if self.configured_input_policy().is_none() && input_policy_is_unbounded(self.resources) {
            #[cfg(any(
                feature = "svg",
                feature = "lean-draw-list",
                feature = "lean-compact-svg"
            ))]
            let bounded = request
                .target
                .svg_input_resource_policy()
                .unwrap_or_default();
            #[cfg(not(any(
                feature = "svg",
                feature = "lean-draw-list",
                feature = "lean-compact-svg"
            )))]
            let bounded = InputResourcePolicy::default();
            request.resources = Some(bounded.meet(&self.resources));
        }
        self.render_typed_target(request)
    }

    #[cfg(feature = "svg")]
    fn default_graphical_request(&self) -> SvgRequest {
        let defaults = self.ergonomic_defaults.as_deref();
        let mut request = SvgRequest::for_environment(self.scene_environment());
        request.pipeline = defaults
            .and_then(|defaults| defaults.svg_pipeline.as_ref())
            .map(|pipeline| pipeline.0.clone());
        match defaults
            .map(|defaults| defaults.svg_output_profile)
            .unwrap_or_default()
        {
            SvgOutputProfileSelection::Auto => request.with_auto_output_profile(),
            SvgOutputProfileSelection::Parity => {
                request.with_output_profile(SvgOutputProfile::MermaidV12Parity)
            }
            SvgOutputProfileSelection::Compact => {
                request.with_output_profile(SvgOutputProfile::NativeCompact)
            }
        }
    }

    /// Copies the graphical environment configured on the renderer builder.
    #[cfg(feature = "native-compact")]
    pub fn default_draw_list_request(&self) -> super::DrawListRequest {
        self.default_graphical_request().into()
    }

    #[cfg(all(feature = "lean-draw-list", not(feature = "native-compact")))]
    pub fn default_draw_list_request(&self) -> super::DrawListRequest {
        super::DrawListRequest {
            environment: self.scene_environment(),
            layout: merman_render::LayoutOptions::default(),
        }
    }

    #[cfg(any(
        feature = "svg",
        feature = "lean-draw-list",
        feature = "lean-compact-svg"
    ))]
    pub(super) fn scene_environment(&self) -> SvgEnvironment {
        let defaults = self.ergonomic_defaults.as_deref();
        let mut environment = defaults
            .and_then(|defaults| defaults.svg_environment.as_deref())
            .map(|environment| environment.0.clone())
            .unwrap_or_default();
        if let Some(defaults) = defaults {
            environment.prefer_shoal_layout = defaults.prefer_shoal_layout;
        }
        environment
    }

    /// Copies the SVG target used by [`Self::render_svg`], including the configured environment,
    /// pipeline, and output profile. Override individual settings before calling
    /// [`Self::render_svg_with`]. Keep Auto for PNG, JPEG and PDF so admitted scenes use
    /// `DirectPaint` without `parity-svg`. Explicit `MermaidV12Parity` requires `parity-svg`.
    /// Add `layout-mermaid-legacy` for full Mermaid 12 replay.
    #[cfg(feature = "svg")]
    pub fn default_svg_request(&self) -> SvgRequest {
        self.default_graphical_request()
    }

    /// Renders SVG with bounded defaults. Missing diagrams return [`RenderError::NoDiagram`].
    #[cfg(feature = "svg")]
    pub fn render_svg(&self, source: &str) -> Result<SvgOutput, RenderError> {
        let target = RenderTarget::Svg(self.default_svg_request());
        require_output!(self.render_default_target(source, target), Svg, "svg")
    }

    /// Renders SVG using the supplied target request and operation control.
    /// Use [`Self::default_svg_request`] to keep the builder's target defaults.
    #[cfg(feature = "svg")]
    pub fn render_svg_with(
        &self,
        source: &str,
        request: SvgRequest,
        control: OperationControl,
    ) -> Result<SvgOutput, RenderError> {
        require_output!(
            self.render_typed_target(RenderRequest::svg(source, control, request)),
            Svg,
            "svg"
        )
    }

    /// Copies the graphical environment and pipeline into an outlined SVG request.
    #[cfg(feature = "outlined-svg")]
    pub fn default_outlined_svg_request(&self) -> OutlinedSvgRequest {
        OutlinedSvgRequest::default().with_svg(self.default_graphical_request())
    }

    /// Renders font-independent outlined SVG with bounded defaults.
    /// Diagrams with text need fonts at render time.
    #[cfg(feature = "outlined-svg")]
    pub fn render_outlined_svg(&self, source: &str) -> Result<OutlinedSvgOutput, RenderError> {
        let target = RenderTarget::OutlinedSvg(self.default_outlined_svg_request());
        require_output!(
            self.render_default_target(source, target),
            OutlinedSvg,
            "outlined-svg"
        )
    }

    /// Renders outlined SVG using the supplied request and operation control.
    /// Use [`Self::default_outlined_svg_request`] to keep the builder's target defaults.
    #[cfg(feature = "outlined-svg")]
    pub fn render_outlined_svg_with(
        &self,
        source: &str,
        request: OutlinedSvgRequest,
        control: OperationControl,
    ) -> Result<OutlinedSvgOutput, RenderError> {
        require_output!(
            self.render_typed_target(RenderRequest::outlined_svg(source, control, request)),
            OutlinedSvg,
            "outlined-svg"
        )
    }

    /// Copies the ASCII target used by [`Self::render_ascii`], including the configured terminal
    /// options and theme. For explicit operation-level input budgets, use [`RenderRequest`].
    #[cfg(feature = "ascii")]
    pub fn default_ascii_request(&self) -> AsciiRequest {
        self.ergonomic_defaults
            .as_deref()
            .and_then(|defaults| defaults.ascii.as_deref())
            .cloned()
            .unwrap_or_default()
    }

    /// Renders terminal text and its report with bounded defaults.
    #[cfg(feature = "ascii")]
    pub fn render_ascii(&self, source: &str) -> Result<AsciiOutput, RenderError> {
        let request = self.default_ascii_request();
        require_output!(
            self.render_default_target(source, RenderTarget::Ascii(request)),
            Ascii,
            "ascii"
        )
    }

    /// Renders terminal text using the supplied target request and operation control.
    /// The builder's input policy still applies. Use [`Self::default_ascii_request`] to keep
    /// its target defaults, or [`RenderRequest::with_resource_policy`] for a per-call input policy.
    #[cfg(feature = "ascii")]
    pub fn render_ascii_with(
        &self,
        source: &str,
        request: AsciiRequest,
        control: OperationControl,
    ) -> Result<AsciiOutput, RenderError> {
        require_output!(
            self.render_typed_target(RenderRequest::ascii(source, control, request)),
            Ascii,
            "ascii"
        )
    }

    /// Renders PNG with bounded graphical and raster export defaults.
    #[cfg(feature = "png")]
    pub fn render_png(&self, source: &str) -> Result<RasterOutput, RenderError> {
        let target = RenderTarget::Png(PngRequest {
            svg: self.default_graphical_request(),
            options: Default::default(),
        });
        require_output!(self.render_default_target(source, target), Png, "png")
    }

    /// Renders PNG using the supplied target request and operation control.
    #[cfg(feature = "png")]
    pub fn render_png_with(
        &self,
        source: &str,
        request: PngRequest,
        control: OperationControl,
    ) -> Result<RasterOutput, RenderError> {
        require_output!(
            self.render_typed_target(RenderRequest::png(source, control, request)),
            Png,
            "png"
        )
    }

    /// Renders JPEG with bounded graphical and raster export defaults.
    #[cfg(feature = "jpeg")]
    pub fn render_jpeg(&self, source: &str) -> Result<RasterOutput, RenderError> {
        let target = RenderTarget::Jpeg(JpegRequest {
            svg: self.default_graphical_request(),
            options: Default::default(),
        });
        require_output!(self.render_default_target(source, target), Jpeg, "jpeg")
    }

    /// Renders JPEG using the supplied target request and operation control.
    #[cfg(feature = "jpeg")]
    pub fn render_jpeg_with(
        &self,
        source: &str,
        request: JpegRequest,
        control: OperationControl,
    ) -> Result<RasterOutput, RenderError> {
        require_output!(
            self.render_typed_target(RenderRequest::jpeg(source, control, request)),
            Jpeg,
            "jpeg"
        )
    }

    /// Renders vector PDF with bounded graphical and PDF export defaults.
    #[cfg(feature = "pdf")]
    pub fn render_pdf(&self, source: &str) -> Result<PdfOutput, RenderError> {
        let target = RenderTarget::Pdf(PdfRequest {
            svg: self.default_graphical_request(),
            options: Default::default(),
        });
        require_output!(self.render_default_target(source, target), Pdf, "pdf")
    }

    /// Renders PDF using the supplied target request and operation control.
    #[cfg(feature = "pdf")]
    pub fn render_pdf_with(
        &self,
        source: &str,
        request: PdfRequest,
        control: OperationControl,
    ) -> Result<PdfOutput, RenderError> {
        require_output!(
            self.render_typed_target(RenderRequest::pdf(source, control, request)),
            Pdf,
            "pdf"
        )
    }
}
