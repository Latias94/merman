//! Retained canonical parsing for render-capable transports.

use super::BindingEngine;
use crate::operation::{BindingOperationOutput, operation_result};
use crate::render::{RenderOperationConfig, RenderOutputMode};
use crate::{
    BindingEngineServices, BindingError, BindingOperationKind, BindingOperationResult,
    OperationControl, OperationPhase, common,
};
use std::sync::Arc;

/// An immutable parsed source and its output defaults, bound to the preparing artifact.
///
/// Each output can select a theme and set resources, measurement, layout and SVG options.
/// Parse configuration and runtime policy are fixed during preparation.
pub struct BindingPreparedSource {
    source: merman::PreparedSource,
    artifact: Arc<crate::ValidatedArtifactContract>,
    runtime_policy_id: &'static str,
    runtime_policy: merman::model::runtime::RuntimePolicy,
    base_options: common::BaseBindingOptions,
    base_theme: Option<merman::theme::ThemeSelection>,
    defaults: RenderOperationConfig,
    default_options: common::BindingOptions,
}

impl BindingEngine {
    /// Parses source once without publishing a handle for rejected or empty input.
    pub fn prepare_source(
        &self,
        source: &[u8],
        control: OperationControl,
    ) -> Result<BindingPreparedSource, BindingError> {
        self.admit_operation(BindingOperationKind::from_id("svg")?)?;
        let control = control.child();
        control
            .checkpoint_at(OperationPhase::Admission)
            .map_err(BindingError::cancelled)?;
        let render = self.render_engine();
        let source = render.prepare_source(source, control.clone())?;
        let (options, base_options) = self
            .base_options
            .prepared_output_defaults(&self.artifact_contract)?;
        let runtime_policy = render.runtime_policy();
        let defaults = RenderOperationConfig::compile(
            &options,
            runtime_policy.clone(),
            &self.artifact_contract,
            self.base_theme.clone(),
        )?;
        control
            .checkpoint_at(OperationPhase::Postprocess)
            .map_err(BindingError::cancelled)?;
        Ok(BindingPreparedSource {
            source,
            artifact: Arc::clone(&self.artifact_contract),
            runtime_policy_id: self.runtime_policy_id,
            runtime_policy,
            base_options,
            base_theme: self.base_theme.clone(),
            defaults,
            default_options: options,
        })
    }
}

impl BindingPreparedSource {
    pub fn render_svg(
        &self,
        options: &[u8],
        control: OperationControl,
        services: &BindingEngineServices,
    ) -> Result<Vec<u8>, BindingError> {
        self.output("svg", options, control, services, RenderOutputMode::Data)
            .map(|output| output.into_data())
    }

    pub fn render_svg_result(
        &self,
        options: &[u8],
        control: OperationControl,
        services: &BindingEngineServices,
    ) -> Result<BindingOperationResult, BindingError> {
        operation_result(
            BindingOperationKind::from_id("svg")?,
            self.runtime_policy_id,
            self.output(
                "svg",
                options,
                control,
                services,
                RenderOutputMode::WithMetadata,
            )?,
        )
    }

    pub fn layout_json(
        &self,
        options: &[u8],
        control: OperationControl,
        services: &BindingEngineServices,
    ) -> Result<Vec<u8>, BindingError> {
        self.output(
            "layout-json",
            options,
            control,
            services,
            RenderOutputMode::Data,
        )
        .map(|output| output.into_data())
    }

    pub fn draw_list_json(
        &self,
        options: &[u8],
        control: OperationControl,
        services: &BindingEngineServices,
    ) -> Result<Vec<u8>, BindingError> {
        self.output(
            "draw-list-json",
            options,
            control,
            services,
            RenderOutputMode::Data,
        )
        .map(|output| output.into_data())
    }

    #[cfg(feature = "draw-list")]
    pub fn draw_list_binary(
        &self,
        options: &[u8],
        control: OperationControl,
        services: &BindingEngineServices,
    ) -> Result<Vec<u8>, BindingError> {
        self.output(
            "draw-list-json",
            options,
            control,
            services,
            RenderOutputMode::DrawListBinary,
        )
        .map(BindingOperationOutput::into_data)
    }

    pub fn edge_geometry_json(
        &self,
        options: &[u8],
        control: OperationControl,
        services: &BindingEngineServices,
    ) -> Result<Vec<u8>, BindingError> {
        self.output(
            "edge-geometry-json",
            options,
            control,
            services,
            RenderOutputMode::Data,
        )
        .map(|output| output.into_data())
    }

    fn output(
        &self,
        id: &str,
        options: &[u8],
        control: OperationControl,
        services: &BindingEngineServices,
        mode: RenderOutputMode,
    ) -> Result<BindingOperationOutput, BindingError> {
        let operation = BindingOperationKind::from_id(id)?;
        self.artifact.admit_operation(operation)?;
        let control = control.child();
        control
            .checkpoint_at(OperationPhase::Admission)
            .map_err(BindingError::cancelled)?;
        self.artifact.validate_engine_services(services)?;
        let overlay = common::parse_request_overlay_for_artifact(
            common::BindingRequestOptions::Raw(options),
            operation.resource_scope(),
            &self.artifact,
            operation.key() == crate::OperationKey::Svg && self.defaults.outlines(),
        )?;
        overlay.validate_prepared_output()?;
        let config = self.output_config(overlay, services)?;
        config.validate_svg_outlines(operation.key(), &self.artifact)?;
        let output = config
            .materialize(services, &self.artifact)
            .render_prepared_output(&self.source, operation.key(), control.clone(), mode)?;
        control
            .checkpoint_at(OperationPhase::Postprocess)
            .map_err(BindingError::cancelled)?;
        Ok(output)
    }

    fn output_config(
        &self,
        overlay: common::BindingRequestOverlay,
        services: &BindingEngineServices,
    ) -> Result<RenderOperationConfig, BindingError> {
        Ok(match overlay {
            common::BindingRequestOverlay::Unchanged => {
                // Validate the selector against each request's services without recompiling defaults.
                services.validate_options(&self.default_options)?;
                self.defaults.clone()
            }
            overlay => {
                let theme = overlay.select_theme(self.base_theme.as_ref());
                let options = self.base_options.apply_overlay(overlay, &self.artifact)?;
                services.validate_options(&options)?;
                RenderOperationConfig::compile(
                    &options,
                    self.runtime_policy.clone(),
                    &self.artifact,
                    theme,
                )?
            }
        })
    }

    /// Binds a transport handle to one immutable set of host services.
    #[doc(hidden)]
    pub fn bind_services(
        self,
        services: BindingEngineServices,
    ) -> Result<BoundPreparedSource, BindingError> {
        self.artifact.validate_engine_services(&services)?;
        services.validate_options(&self.default_options)?;
        let renderer = self.defaults.clone().materialize(&services, &self.artifact);
        Ok(BoundPreparedSource {
            prepared: self,
            services,
            renderer,
        })
    }
}

/// Transport-local renderer. Unbound callers can still vary services per request.
#[doc(hidden)]
pub struct BoundPreparedSource {
    prepared: BindingPreparedSource,
    services: BindingEngineServices,
    renderer: crate::render::CachedRenderEngine,
}

impl BoundPreparedSource {
    pub fn render_svg_text(
        &self,
        options: &[u8],
        control: OperationControl,
    ) -> Result<String, BindingError> {
        let prepared = &self.prepared;
        let control = control.child();
        control
            .checkpoint_at(OperationPhase::Admission)
            .map_err(BindingError::cancelled)?;
        let operation = BindingOperationKind::from_id("svg")?;
        let mut overlay = common::parse_request_overlay_for_artifact(
            common::BindingRequestOptions::Raw(options),
            operation.resource_scope(),
            &prepared.artifact,
            prepared.defaults.outlines(),
        )?;
        overlay.validate_prepared_output()?;
        if matches!(overlay, common::BindingRequestOverlay::Unchanged) {
            return self.render(None, control);
        }
        if let Some(changes) = overlay.take_svg_overrides(&prepared.defaults) {
            return self.render(Some(changes), control);
        }
        let config = prepared.output_config(overlay, &self.services)?;
        config.validate_svg_outlines(operation.key(), &prepared.artifact)?;
        let svg = config
            .materialize(&self.services, &prepared.artifact)
            .render_prepared_svg(&prepared.source, control.clone(), None)?;
        control
            .checkpoint_at(OperationPhase::Postprocess)
            .map_err(BindingError::cancelled)?;
        Ok(svg)
    }

    pub fn render_svg_typed(
        &self,
        diagram_id: Option<&str>,
        profile: Option<&str>,
        control: OperationControl,
    ) -> Result<String, BindingError> {
        let control = control.child();
        control
            .checkpoint_at(OperationPhase::Admission)
            .map_err(BindingError::cancelled)?;
        let profile = profile
            .map(crate::svg_options::SvgOutputProfileSelection::from_id)
            .transpose()?;
        crate::DirectSvgRequest {
            diagram_id,
            ..Default::default()
        }
        .validate_options_budget(profile)?;
        if diagram_id.is_some() || profile.is_some() {
            common::require_option_group(
                &self.prepared.artifact,
                crate::BindingOptionGroupKey::Svg,
            )?;
        }
        self.render(
            Some(crate::svg_options::SvgOverrides {
                diagram_id: diagram_id.map(|id| Some(id.to_owned())),
                profile,
                ..Default::default()
            }),
            control,
        )
    }

    pub fn draw_list_json_text(
        &self,
        options: &[u8],
        control: OperationControl,
    ) -> Result<String, BindingError> {
        let bytes = self
            .prepared
            .draw_list_json(options, control, &self.services)?;
        String::from_utf8(bytes).map_err(|error| {
            BindingError::internal(format!("DrawList JSON output was not valid UTF-8: {error}"))
        })
    }

    #[cfg(feature = "draw-list")]
    pub fn draw_list_binary(
        &self,
        options: &[u8],
        control: OperationControl,
    ) -> Result<Vec<u8>, BindingError> {
        self.prepared
            .draw_list_binary(options, control, &self.services)
    }

    fn render(
        &self,
        changes: Option<crate::svg_options::SvgOverrides>,
        control: OperationControl,
    ) -> Result<String, BindingError> {
        let prepared = &self.prepared;
        let changes = changes
            .map(|changes| {
                prepared
                    .defaults
                    .validate_overrides(changes, &prepared.artifact)
            })
            .transpose()?;
        prepared
            .defaults
            .validate_svg_outlines(crate::OperationKey::Svg, &prepared.artifact)?;
        let svg = self
            .renderer
            .render_prepared_svg(&prepared.source, control.clone(), changes)?;
        control
            .checkpoint_at(OperationPhase::Postprocess)
            .map_err(BindingError::cancelled)?;
        Ok(svg)
    }
}
