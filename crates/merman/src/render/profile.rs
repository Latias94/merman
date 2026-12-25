//! Request-local producer selection and compatible defaults for shared preparation.

#[cfg(feature = "svg")]
use super::SvgRequest;
use super::{PresentationArtifact, RenderError, RenderTarget, SvgEnvironment};
use merman_model::{
    OperationPhase,
    family::{DiagramFamilyId, find_variant},
    presentation::PresentationConfig,
};
use merman_render::RenderCapability;
#[cfg(feature = "svg")]
use merman_render::{Error, family, svg::SvgOutputProfile};
use serde_json::json;

#[cfg(feature = "svg")]
/// Requested SVG producer before diagram and capability admission.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum SvgProfilePreference {
    /// Try Compact for eligible diagrams and fall back to Parity.
    #[default]
    Auto,
    /// Require the Mermaid parity producer.
    Parity,
    /// Request the native compact producer.
    Compact,
}

#[cfg(feature = "svg")]
impl From<SvgOutputProfile> for SvgProfilePreference {
    fn from(profile: SvgOutputProfile) -> Self {
        match profile {
            SvgOutputProfile::MermaidV12Parity => Self::Parity,
            SvgOutputProfile::NativeCompact => Self::Compact,
        }
    }
}

#[cfg(feature = "svg")]
impl SvgRequest {
    /// Returns the requested preference, including Auto, before producer selection.
    pub fn profile_preference(&self) -> SvgProfilePreference {
        if self.output_profile == SvgOutputProfile::NativeCompact {
            SvgProfilePreference::Compact
        } else if self.environment.output_profile_selection == SvgProfilePreference::Auto {
            SvgProfilePreference::Auto
        } else {
            SvgProfilePreference::Parity
        }
    }

    #[cfg(all(
        feature = "native-compact",
        any(
            feature = "png",
            feature = "jpeg",
            feature = "pdf",
            feature = "outlined-svg"
        )
    ))]
    pub(super) fn prefers_compact(&self) -> bool {
        self.profile_preference() != SvgProfilePreference::Parity
    }
}

/// Projects layout defaults and rough-capability checks for native DrawList output without
/// requiring an SVG Parity producer under Mermaid 12.
#[cfg(feature = "native-compact")]
pub(super) fn admit_draw_list_request(
    semantic: &PresentationArtifact,
    request: &mut SvgRequest,
) -> Result<(), RenderError> {
    let metadata = semantic.metadata();
    if merman_render::requests_rough_rendering(
        metadata.effective_config.get_str("look"),
        metadata.effective_config.get_str("theme"),
        false,
    ) && (!cfg!(feature = "rough-svg")
        || !request
            .environment
            .capability_policy()
            .allows(RenderCapability::RoughSvg))
    {
        return Err(merman_render::missing_rough_svg_capability(&metadata.diagram_type).into());
    }
    crate::operation_runner::checkpoint(semantic.control(), OperationPhase::Layout)?;
    project_graphical_defaults(semantic, &mut request.environment, false)
}

/// Projects layout defaults for graphical preparation and admits SVG producers where applicable.
pub(super) fn admit_graphical_target(
    semantic: &PresentationArtifact,
    target: &mut RenderTarget,
) -> Result<(), RenderError> {
    #[cfg(feature = "svg")]
    {
        let standalone = matches!(target, RenderTarget::Svg(_));
        let document = matches!(target, RenderTarget::Document(_));
        let encoded = match target {
            #[cfg(feature = "png")]
            RenderTarget::Png(_) => true,
            #[cfg(feature = "jpeg")]
            RenderTarget::Jpeg(_) => true,
            #[cfg(feature = "pdf")]
            RenderTarget::Pdf(_) => true,
            #[cfg(feature = "outlined-svg")]
            RenderTarget::OutlinedSvg(_) => true,
            _ => false,
        };
        if let Some(request) = target.svg_request_mut() {
            let auto = if standalone || document || encoded {
                admit_svg_profile(semantic, request, standalone, document, encoded)?
            } else {
                false
            };
            return project_graphical_defaults(semantic, &mut request.environment, auto);
        }
    }
    match target {
        #[cfg(all(feature = "lean-draw-list", not(feature = "native-compact")))]
        RenderTarget::DrawListJson(request) | RenderTarget::DrawListBinary(request) => {
            project_graphical_defaults(semantic, &mut request.environment, false)
        }
        #[cfg(feature = "lean-compact-svg")]
        RenderTarget::CompactSvg(request) => {
            project_graphical_defaults(semantic, &mut request.environment, false)
        }
        _ => Ok(()),
    }
}

#[cfg(feature = "svg")]
fn admit_svg_profile(
    semantic: &PresentationArtifact,
    request: &mut SvgRequest,
    standalone: bool,
    document: bool,
    encoded: bool,
) -> Result<bool, RenderError> {
    let metadata = semantic.metadata();
    if merman_render::requests_rough_rendering(
        metadata.effective_config.get_str("look"),
        metadata.effective_config.get_str("theme"),
        false,
    ) && (!cfg!(feature = "rough-svg")
        || !request
            .environment
            .capability_policy()
            .allows(RenderCapability::RoughSvg))
    {
        return Err(merman_render::missing_rough_svg_capability(&metadata.diagram_type).into());
    }
    if metadata
        .effective_config
        .compatibility_policy()
        .is_mermaid_12()
    {
        request.environment.output_profile_selection = SvgProfilePreference::Parity;
        request.output_profile = SvgOutputProfile::MermaidV12Parity;
    }
    let selection = request.profile_preference();
    let phase = if document {
        OperationPhase::Export
    } else {
        OperationPhase::Layout
    };
    crate::operation_runner::checkpoint(semantic.control(), phase)?;
    if standalone && selection == SvgProfilePreference::Compact {
        if !cfg!(feature = "native-compact") {
            return Err(Error::UnsupportedSvgOutputProfile {
                profile: request.output_profile,
                reason: "the merman native-compact feature is disabled",
            }
            .into());
        }
        family::validate_svg_output_profile(
            request.output_profile,
            semantic.family_id(),
            request.pipeline.as_ref(),
        )?;
    } else if document && selection == SvgProfilePreference::Compact {
        return Err(Error::UnsupportedSvgOutputProfile {
            profile: request.output_profile,
            reason: "a retained document requires the parity SVG profile",
        }
        .into());
    }

    let mut auto = selection == SvgProfilePreference::Auto;
    if auto {
        let can_try = cfg!(feature = "native-compact")
            && (standalone
                || (encoded
                    && (request.pipeline.is_none()
                        || request.environment.export_pipeline_is_default)));
        auto = if can_try {
            match family::validate_auto_svg_output_profile(
                semantic.parsed(),
                if standalone {
                    request.pipeline.as_ref()
                } else {
                    None
                },
            ) {
                Ok(()) => true,
                Err(Error::UnsupportedSvgOutputProfile { .. }) => false,
                Err(error) => return Err(error.into()),
            }
        } else {
            false
        };
        if !auto {
            request.environment.output_profile_selection = SvgProfilePreference::Parity;
        }
    }
    if !auto
        && selection != SvgProfilePreference::Compact
        && (!cfg!(feature = "parity-svg")
            || !request
                .environment
                .capability_policy()
                .allows(RenderCapability::ParitySvg))
    {
        if family::parsed_render_requires_math(semantic.parsed())
            && (!cfg!(feature = "math")
                || !request
                    .environment
                    .capability_policy()
                    .allows(RenderCapability::Math))
        {
            return Err(Error::MissingCapability {
                capability: RenderCapability::Math,
                diagram_type: metadata.diagram_type.to_owned(),
            }
            .into());
        }
        return Err(Error::MissingCapability {
            capability: RenderCapability::ParitySvg,
            diagram_type: metadata.diagram_type.to_owned(),
        }
        .into());
    }
    Ok(auto)
}

pub(super) fn project_graphical_defaults(
    semantic: &PresentationArtifact,
    environment: &mut SvgEnvironment,
    #[cfg_attr(not(feature = "svg"), allow(unused_variables))] auto: bool,
) -> Result<(), RenderError> {
    let Some(family_id) = semantic.family_id() else {
        return Ok(());
    };
    let metadata = semantic.metadata();
    let frozen = &metadata.effective_config;
    let owns_layout = owns_layout(frozen, &metadata.diagram_type);
    let prefer_shoal = !owns_layout
        && environment
            .prefer_shoal_layout
            .unwrap_or(frozen.compatibility_policy().is_mermaid_13())
        && super::environment::default_prefer_shoal_layout()
        && environment
            .capability_policy()
            .allows(RenderCapability::LayoutShoal)
        && supports_shoal_layout(family_id, &metadata.diagram_type)
        && !matches!(
            family_id,
            DiagramFamilyId::MINDMAP | DiagramFamilyId::EVENT_MODELING
        );
    let layout = if prefer_shoal {
        Some("shoal")
    } else if !owns_layout
        && family_id == DiagramFamilyId::MINDMAP
        && frozen.compatibility_policy().is_mermaid_13()
    {
        Some("tidy-tree")
    } else {
        None
    };
    let layout = layout.filter(|layout| frozen.get_str("layout") != Some(layout));
    if !auto && layout.is_none() {
        return Ok(());
    }

    crate::operation_runner::checkpoint(semantic.control(), OperationPhase::Layout)?;
    let mut defaults = Vec::new();
    if let Some(layout) = layout {
        defaults.push(("layout", json!(layout)));
    }
    #[cfg(feature = "svg")]
    if auto {
        defaults.extend([("theme", json!("default")), ("look", json!("classic"))]);
        if family_id == DiagramFamilyId::SANKEY {
            defaults.push(("sankey.linkColor", json!("source")));
        }
        // Both label settings have influence on the classic renderer. Honor an authored
        // alias, while allowing an explicit false to supply the compatible companion default.
        if !frozen.explicit_config_owns_path("flowchart.htmlLabels")
            || frozen.get_bool("flowchart.htmlLabels") == Some(false)
        {
            defaults.push(("htmlLabels", json!(false)));
        }
        if matches!(
            family_id,
            DiagramFamilyId::FLOWCHART | DiagramFamilyId::AGENTFLOW | DiagramFamilyId::SWIMLANE
        ) && (!frozen.explicit_config_owns_path("htmlLabels")
            || frozen.get_bool("htmlLabels") == Some(false))
        {
            defaults.push(("flowchart.htmlLabels", json!(false)));
        }
        if matches!(
            family_id,
            DiagramFamilyId::FLOWCHART | DiagramFamilyId::AGENTFLOW
        ) {
            use family::GraphLayoutBackend;
            let backend = if prefer_shoal {
                GraphLayoutBackend::Shoal
            } else {
                family::resolve_layout_backend(family_id, &metadata.diagram_type, frozen)?
            };
            match backend {
                GraphLayoutBackend::Dagre => defaults.push(("flowchart.curve", json!("linear"))),
                GraphLayoutBackend::Elk(_) => defaults.extend([
                    ("flowchart.curve", json!("rounded")),
                    ("elk.lineHops", json!(false)),
                ]),
                GraphLayoutBackend::Shoal
                    if !matches!(
                        frozen.get_str("flowchart.curve"),
                        Some(
                            "basis"
                                | "rounded"
                                | "linear"
                                | "step"
                                | "stepBefore"
                                | "stepAfter"
                                | "cardinal"
                                | "monotoneX"
                                | "monotoneY"
                                | "bumpX"
                                | "bumpY"
                                | "catmullRom"
                                | "natural"
                        )
                    ) =>
                {
                    defaults.push(("flowchart.curve", json!("linear")));
                }
                _ => {}
            }
        }
    }
    #[cfg(feature = "svg")]
    let projected = merman_core::project_presentation_defaults(
        frozen,
        &metadata.diagram_type,
        &defaults,
        semantic.control(),
    )?;
    #[cfg(not(feature = "svg"))]
    let projected = {
        use merman_model::presentation::FrozenPresentationConfigParts;
        use merman_model::resources::{InputResourcePolicy, ResourceProfile};

        let mut config = frozen.as_config().clone();
        for (path, value) in defaults {
            config.set_value(path, value);
        }
        PresentationConfig::try_from_frozen_parts_controlled(
            FrozenPresentationConfigParts::new(config)
                .with_explicit_config_paths(frozen.shared_explicit_config_paths().clone())
                .with_compatibility_policy(frozen.compatibility_policy()),
            &InputResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput),
            semantic.control(),
        )?
        .map_err(|error| merman_render::Error::InvalidModel {
            message: error.to_string(),
        })?
    };
    #[cfg(feature = "svg")]
    let projected = preserve_compatibility_policy(projected, frozen, semantic.control())?;
    environment.projected_config = Some(projected);
    Ok(())
}

#[cfg(feature = "svg")]
fn preserve_compatibility_policy(
    projected: PresentationConfig,
    frozen: &PresentationConfig,
    control: &merman_model::OperationControl,
) -> Result<PresentationConfig, RenderError> {
    use merman_model::resources::{InputResourcePolicy, ResourceProfile};

    if projected.compatibility_policy() == frozen.compatibility_policy() {
        return Ok(projected);
    }
    Ok(PresentationConfig::try_from_frozen_parts_controlled(
        projected
            .frozen_parts()
            .with_compatibility_policy(frozen.compatibility_policy()),
        &InputResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput),
        control,
    )?
    .map_err(|error| Error::InvalidModel {
        message: error.to_string(),
    })?)
}

pub(super) fn owns_layout(config: &PresentationConfig, diagram_type: &str) -> bool {
    config.explicit_config_owns_path("layout")
        || find_variant(diagram_type)
            .and_then(|(family, _)| family.config)
            .is_some_and(|section| {
                config.explicit_config_owns_path(&format!("{}.layout", section.namespace))
            })
}

fn supports_shoal_layout(family_id: DiagramFamilyId, diagram_type: &str) -> bool {
    #[cfg(feature = "svg")]
    return family::supports_shoal_layout(family_id, diagram_type);

    #[cfg(not(feature = "svg"))]
    return family_id == DiagramFamilyId::FLOWCHART
        && matches!(diagram_type, "flowchart" | "flowchart-v2");
}

#[cfg(all(
    test,
    feature = "diagram-flowchart",
    feature = "layout-shoal",
    feature = "svg",
    not(feature = "native-compact")
))]
#[test]
fn auto_without_compact_requires_parity() {
    let result = crate::Renderer::new().render_svg("flowchart LR\nA --> B");
    if cfg!(feature = "parity-svg") {
        assert_eq!(
            result.unwrap().output_profile(),
            SvgOutputProfile::MermaidV12Parity
        );
    } else {
        assert!(matches!(
            result,
            Err(RenderError::Svg(Error::MissingCapability {
                capability: RenderCapability::ParitySvg,
                ..
            }))
        ));
    }
}
