use merman_model::{OperationControl, resources::InputResourcePolicy};
use merman_render::{
    RenderCapabilityPolicy,
    environment::{RenderEnvironment as BackendRenderEnvironment, TextMeasurementPolicy},
    resources::RenderResourcePolicy,
    theme::ThemePortabilityRequirement,
};

use super::RenderError;
#[cfg(feature = "svg")]
use super::profile::SvgOutputProfileSelection;

pub(super) const fn default_prefer_shoal_layout() -> bool {
    cfg!(any(feature = "layout-shoal", feature = "layout-shoal-flat"))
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
pub(super) enum NativeFontMeasurementState {
    Default,
    Explicit,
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
pub(super) fn resolve_native_font_context(
    measuring: Option<&merman_export::NativeFontContext>,
    painting: Option<&merman_export::NativeFontContext>,
    measurement: NativeFontMeasurementState,
) -> Result<Option<merman_export::NativeFontContext>, RenderError> {
    let context = match (measuring, painting) {
        (Some(measuring), Some(painting)) if measuring != painting => {
            return Err(merman_export::NativeFontError::Measurement(
                "native font contexts for measurement and painting conflict; share the same context"
                    .to_owned(),
            )
            .into());
        }
        (Some(measuring), _) => Some(measuring),
        (None, Some(painting)) => match measurement {
            NativeFontMeasurementState::Default => Some(painting),
            NativeFontMeasurementState::Explicit => {
                return Err(merman_export::NativeFontError::Measurement(
                    "native painting font context conflicts with an explicit text measurement policy"
                        .to_owned(),
                )
                .into());
            }
        },
        (None, None) => None,
    };
    Ok(context.cloned())
}

/// SVG-only host services and rendering limits.
///
/// Operation time, timezone, randomness, cancellation, and deadlines deliberately do not live
/// here. [`Renderer`](super::Renderer) owns those operation-wide concerns and injects the already
/// captured context into the private SVG session. This keeps `SvgRequest` from becoming a second
/// operation owner.
#[derive(Debug, Clone)]
pub struct SvgEnvironment {
    backend: BackendRenderEnvironment,
    #[cfg(feature = "svg")]
    pub(super) output_profile_selection: SvgOutputProfileSelection,
    pub(super) prefer_shoal_layout: bool,
    #[cfg(feature = "svg")]
    pub(super) export_pipeline_is_default: bool,
    pub(super) projected_config: Option<merman_model::presentation::PresentationConfig>,
    #[cfg(feature = "svg")]
    pub(super) native_theme: Option<crate::theme::ThemeSelection>,
    pub(super) background: Option<merman_render::theme::Color>,
    #[cfg(any(feature = "native-compact", feature = "lean-draw-list"))]
    pub(super) draw_list_options: crate::draw_list::DrawListOptions,
    #[cfg(feature = "native-compact")]
    pub(super) draw_list_math_fallback: crate::svg::NativeMathFallbackPolicy,
    #[cfg(any(
        feature = "png",
        feature = "jpeg",
        feature = "pdf",
        feature = "outlined-svg"
    ))]
    export_backdrop: Option<crate::theme::Color>,
    #[cfg(feature = "native-fonts")]
    pub(super) native_render_config: Option<merman_render::theme::NativeRenderConfig>,
    #[cfg(feature = "native-fonts")]
    // The caller-selected context is retained for measurement/painting identity checks. The
    // active context is forked per render operation so counters and sticky failures do not leak.
    pub(super) native_fonts: Option<merman_export::NativeFontContext>,
    #[cfg(feature = "native-fonts")]
    // Keep the original Arc identity for later measurement/painting compatibility checks.
    pub(super) selected_native_fonts: Option<merman_export::NativeFontContext>,
    #[cfg(feature = "native-fonts")]
    pub(super) allow_native_font_fallback: bool,
    #[cfg(feature = "native-fonts")]
    pub(super) native_font_fallback_reason: Option<String>,
    #[cfg(all(
        feature = "native-fonts",
        any(
            feature = "png",
            feature = "jpeg",
            feature = "pdf",
            feature = "outlined-svg"
        )
    ))]
    pub(super) text_measurement_is_default: bool,
}

impl SvgEnvironment {
    /// Creates the deterministic default SVG service set.
    pub fn deterministic() -> Self {
        Self {
            #[cfg(feature = "svg")]
            output_profile_selection: SvgOutputProfileSelection::default(),
            prefer_shoal_layout: default_prefer_shoal_layout(),
            #[cfg(feature = "svg")]
            export_pipeline_is_default: false,
            projected_config: None,
            #[cfg(feature = "svg")]
            native_theme: None,
            background: None,
            #[cfg(any(feature = "native-compact", feature = "lean-draw-list"))]
            draw_list_options: crate::draw_list::DrawListOptions::default(),
            #[cfg(feature = "native-compact")]
            draw_list_math_fallback: crate::svg::NativeMathFallbackPolicy::default(),
            #[cfg(any(
                feature = "png",
                feature = "jpeg",
                feature = "pdf",
                feature = "outlined-svg"
            ))]
            export_backdrop: None,
            #[cfg(feature = "native-fonts")]
            native_render_config: None,
            #[cfg(feature = "native-fonts")]
            native_fonts: None,
            #[cfg(feature = "native-fonts")]
            selected_native_fonts: None,
            #[cfg(feature = "native-fonts")]
            allow_native_font_fallback: false,
            #[cfg(feature = "native-fonts")]
            native_font_fallback_reason: None,
            #[cfg(all(
                feature = "native-fonts",
                any(
                    feature = "png",
                    feature = "jpeg",
                    feature = "pdf",
                    feature = "outlined-svg"
                )
            ))]
            text_measurement_is_default: true,
            backend: BackendRenderEnvironment::deterministic(),
        }
        .with_capability_policy(RenderCapabilityPolicy::unrestricted())
    }

    /// Supplies the destination paint for labels rendered before a separate export step.
    #[doc(hidden)]
    #[cfg(any(
        feature = "png",
        feature = "jpeg",
        feature = "pdf",
        feature = "outlined-svg"
    ))]
    pub fn set_export_backdrop(
        &mut self,
        paint: Option<&str>,
        default: Option<merman_export::ExportRgbaColor>,
    ) {
        if self.native_theme.is_some() {
            let color = match paint {
                Some(paint) => merman_export::ExportRgbaColor::parse(paint),
                None => default,
            };
            self.export_backdrop = color
                .filter(|color| color.is_opaque())
                .map(|color| crate::theme::Color::rgb(color.red(), color.green(), color.blue()));
        }
    }

    /// Replaces the active text measurement policy, clearing any previously attached native font context.
    pub fn with_text_measurement_policy(mut self, policy: TextMeasurementPolicy) -> Self {
        #[cfg(feature = "native-fonts")]
        {
            self.native_fonts = None;
            self.selected_native_fonts = None;
            self.allow_native_font_fallback = false;
            self.native_font_fallback_reason = None;
            #[cfg(any(
                feature = "png",
                feature = "jpeg",
                feature = "pdf",
                feature = "outlined-svg"
            ))]
            {
                self.text_measurement_is_default = false;
            }
        }
        self.backend = self.backend.with_text_measurement_policy(policy);
        self
    }

    /// Configures a simplified single-line host text measurer across all render phases, falling
    /// back to deterministic measurement when a line measurement is declined.
    pub fn with_line_text_measurer(
        self,
        measurer: impl merman_render::environment::LineTextMeasurer + 'static,
    ) -> Self {
        self.with_text_measurement_policy(TextMeasurementPolicy::line_measurer(measurer))
    }

    /// Configures a single-line width callback `Fn(&str, &TextStyle) -> Option<f64>` across all
    /// render phases, deriving vertical extents proportionally from `TextStyle::font_size`.
    pub fn with_line_width_measurer(
        self,
        measure_width: impl Fn(&str, &merman_render::text::TextStyle) -> Option<f64>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        self.with_text_measurement_policy(TextMeasurementPolicy::line_width_fn(measure_width))
    }

    /// Selects reusable font assets for measurement and painting in subsequent operations.
    #[cfg(feature = "native-fonts")]
    pub fn with_native_font_context(
        self,
        context: merman_export::NativeFontContext,
    ) -> Result<Self, merman_export::NativeFontError> {
        use merman_render::environment::{
            MeasurementProfileId, TextMeasurementPhase, TextMeasurementProfileIdentity,
        };
        let id = MeasurementProfileId::new("native-fonts")
            .map_err(|error| merman_export::NativeFontError::Measurement(error.to_string()))?;
        let identity = TextMeasurementProfileIdentity::new(id, context.identity())
            .map_err(|error| merman_export::NativeFontError::Measurement(error.to_string()))?;
        let policy = TextMeasurementPolicy::host_display(
            identity,
            std::sync::Arc::new(context.clone()),
            TextMeasurementPhase::ALL,
        );
        let mut environment = self.with_text_measurement_policy(policy);
        environment.native_fonts = Some(context.clone());
        environment.selected_native_fonts = Some(context);
        Ok(environment)
    }

    /// Lets a host opt into deterministic measurement when automatic native measurement
    /// encounters unsupported typography. The selected context still paints encoded output.
    #[doc(hidden)]
    #[cfg(feature = "native-fonts")]
    pub fn with_automatic_native_font_measurement(mut self, post_layout_css: bool) -> Self {
        self.allow_native_font_fallback = true;
        if post_layout_css {
            self.fall_back_to_deterministic_measurement(
                "the CSS file applies styles after layout".to_owned(),
            );
        }
        self
    }

    #[cfg(feature = "native-fonts")]
    pub(super) fn fall_back_to_deterministic_measurement(&mut self, reason: String) {
        self.backend = self
            .backend
            .clone()
            .with_text_measurement_policy(TextMeasurementPolicy::deterministic());
        self.native_render_config = None;
        self.native_font_fallback_reason = Some(reason);
    }

    #[cfg(feature = "native-fonts")]
    pub(super) fn with_active_native_font_context(
        mut self,
        context: merman_export::NativeFontContext,
    ) -> Self {
        use merman_render::environment::{
            MeasurementProfileId, TextMeasurementPhase, TextMeasurementProfileIdentity,
        };
        let id = MeasurementProfileId::new("native-fonts")
            .expect("native font profile id is fixed and valid");
        let identity = TextMeasurementProfileIdentity::new(id, context.identity())
            .expect("native font context identity is valid");
        let policy = TextMeasurementPolicy::host_display(
            identity,
            std::sync::Arc::new(context.clone()),
            TextMeasurementPhase::ALL,
        );
        if self.native_font_fallback_reason.is_none() {
            self.backend = self.backend.with_text_measurement_policy(policy);
        }
        self.native_fonts = Some(context);
        self
    }

    #[cfg(feature = "native-fonts")]
    pub(super) fn selected_native_font_context(&self) -> Option<&merman_export::NativeFontContext> {
        self.selected_native_fonts.as_ref()
    }

    #[cfg(feature = "native-fonts")]
    pub(super) fn check_native_fonts(&self) -> Result<(), RenderError> {
        if let Some(context) = &self.native_fonts {
            context.check()?;
        }
        Ok(())
    }

    #[cfg(feature = "native-fonts")]
    pub(super) fn check_native_font_discovery(&self) -> Result<(), RenderError> {
        if let Some(context) = &self.native_fonts
            && let Err(error) = context.check()
            && error.kind() == merman_export::NativeFontErrorKind::DiscoveryLimit
        {
            return Err(error.into());
        }
        Ok(())
    }

    pub fn with_capability_policy(mut self, mut policy: RenderCapabilityPolicy) -> Self {
        use merman_render::RenderCapability;

        // Apply the facade's own selection even when dependencies unify renderer features.
        for (capability, available) in [
            (RenderCapability::ParitySvg, cfg!(feature = "parity-svg")),
            (RenderCapability::RoughSvg, cfg!(feature = "rough-svg")),
            (
                RenderCapability::LayoutShoal,
                cfg!(any(feature = "layout-shoal", feature = "layout-shoal-flat"))
                    && merman_render::layout_shoal_available(),
            ),
            (
                RenderCapability::LayoutGrid,
                cfg!(feature = "layout-grid") && merman_render::layout_grid_available(),
            ),
            (
                RenderCapability::LayoutLayered,
                cfg!(feature = "layout-layered") && merman_render::layout_layered_available(),
            ),
        ] {
            if !available {
                policy = policy.with_denied(capability);
            }
        }
        self.backend = self.backend.with_capability_policy(policy);
        self
    }

    #[cfg(any(
        feature = "svg",
        feature = "lean-draw-list",
        feature = "lean-compact-svg"
    ))]
    pub(super) const fn capability_policy(&self) -> RenderCapabilityPolicy {
        self.backend.capability_policy()
    }

    #[cfg(feature = "svg")]
    pub fn with_compiled_math_renderer(mut self) -> Self {
        self.backend = self.backend.with_compiled_math_renderer();
        self
    }

    #[cfg(feature = "svg")]
    pub fn without_math_renderer(mut self) -> Self {
        self.backend = self.backend.without_math_renderer();
        self
    }

    #[cfg(feature = "svg")]
    pub fn with_icon_registry(mut self, registry: merman_render::svg::IconRegistry) -> Self {
        self.backend = self.backend.with_icon_registry(registry);
        self
    }

    /// Controls whether supported graphical families prefer Shoal when no layout is authored.
    pub fn with_prefer_shoal_layout(mut self, prefer: bool) -> Self {
        self.prefer_shoal_layout = prefer;
        self
    }

    pub fn with_resource_policy(mut self, policy: RenderResourcePolicy) -> Self {
        self.backend = self.backend.with_resource_policy(policy);
        self
    }

    pub(super) fn resource_policy(&self) -> &RenderResourcePolicy {
        self.backend.resource_policy()
    }

    pub(super) fn with_input_resource_policy(self, input: InputResourcePolicy) -> Self {
        let policy = self.resource_policy().with_input_policy(input);
        self.with_resource_policy(policy)
    }

    /// Reuses bounded row storage across independent Shoal layered layouts, including width fitting.
    /// Keep this environment alive and clone it into each request that should reuse storage.
    #[cfg(any(feature = "layout-shoal", feature = "layout-shoal-flat"))]
    pub fn with_shoal_scratch_reuse(mut self) -> Self {
        self.backend = self.backend.with_shoal_scratch_reuse();
        self
    }

    /// Allows document-provided Mermaid `themeCSS` from a trusted source. Defaults to false.
    pub fn with_trusted_theme_css(mut self, allow: bool) -> Self {
        self.backend = self.backend.with_trusted_theme_css(allow);
        self
    }

    pub fn with_theme_portability_requirement(
        mut self,
        requirement: ThemePortabilityRequirement,
    ) -> Self {
        self.backend = self.backend.with_theme_portability_requirement(requirement);
        self
    }

    /// Returns the portability requirement that will be captured by the next session.
    pub fn theme_portability_requirement(&self) -> ThemePortabilityRequirement {
        self.backend.theme_portability_requirement()
    }

    /// Returns the configured text-measurement routes without creating an operation session.
    pub fn text_measurement_routes(&self) -> [merman_render::environment::TextMeasurementRoute; 4] {
        self.backend.text_measurement_routes()
    }

    pub(super) fn begin_session_in_context(
        &self,
        metadata: &merman_model::presentation::PresentationMetadata,
        context: merman_model::runtime::OperationContext,
        control: OperationControl,
    ) -> Result<merman_render::environment::RenderSession, RenderError> {
        #[cfg(feature = "svg")]
        let session = if let Some(selection) = &self.native_theme {
            let native = selection.resolve_svg(metadata)?;
            match native {
                Some(native) => {
                    #[cfg(feature = "native-fonts")]
                    let native = native.with_render_config(self.native_render_config.clone());
                    #[cfg(any(
                        feature = "png",
                        feature = "jpeg",
                        feature = "pdf",
                        feature = "outlined-svg"
                    ))]
                    let native = match self.export_backdrop {
                        Some(backdrop) => native.with_export_backdrop(backdrop),
                        None => native,
                    };
                    self.backend
                        .begin_session_with_native_theme_in_context(native, context, control)
                }
                None => self.backend.begin_session_in_context(context, control),
            }
        } else {
            self.backend.begin_session_in_context(context, control)
        }?;
        #[cfg(not(feature = "svg"))]
        let session = {
            let _ = metadata;
            self.backend.begin_session_in_context(context, control)?
        };
        Ok(match self.background {
            Some(color) => session.with_canvas_background(color),
            None => session,
        })
    }
}

impl Default for SvgEnvironment {
    fn default() -> Self {
        Self::deterministic()
    }
}
