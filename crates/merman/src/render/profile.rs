//! Request-local producer selection and compatible defaults for shared preparation.

use super::{PresentationArtifact, RenderError, RenderTarget, SvgRequest};
use merman_model::{OperationPhase, family::DiagramFamilyId};
use merman_render::{Error, RenderCapability, family, svg::SvgOutputProfile};
use serde_json::json;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum SvgOutputProfileSelection {
    #[default]
    Parity,
    Compact,
    Auto,
}

impl From<SvgOutputProfile> for SvgOutputProfileSelection {
    fn from(profile: SvgOutputProfile) -> Self {
        match profile {
            SvgOutputProfile::MermaidV12Parity => Self::Parity,
            SvgOutputProfile::NativeCompact => Self::Compact,
        }
    }
}

impl SvgRequest {
    pub(super) fn profile_selection(&self) -> SvgOutputProfileSelection {
        // The public field remains authoritative for existing struct literals and setters.
        if self.output_profile == SvgOutputProfile::NativeCompact {
            SvgOutputProfileSelection::Compact
        } else if self.environment.output_profile_selection == SvgOutputProfileSelection::Auto {
            SvgOutputProfileSelection::Auto
        } else {
            SvgOutputProfileSelection::Parity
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
        self.profile_selection() != SvgOutputProfileSelection::Parity
    }
}

/// Resolves the early producer admission before opening the family session. Late admission runs
/// on its prepared artifact, with the same configuration for both possible producers.
pub(super) fn admit_profile(
    semantic: &PresentationArtifact,
    target: &mut RenderTarget,
) -> Result<(), RenderError> {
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
    if !(standalone || document || encoded) {
        return Ok(());
    }
    let request = target.svg_request_mut().expect("graphical target");
    let selection = request.profile_selection();
    if selection == SvgOutputProfileSelection::Parity && !request.environment.prefer_shoal_layout {
        return Ok(());
    }
    let phase = if document {
        OperationPhase::Export
    } else {
        OperationPhase::Layout
    };
    crate::operation_runner::checkpoint(semantic.control(), phase)?;
    if standalone && selection == SvgOutputProfileSelection::Compact {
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
    } else if document && selection == SvgOutputProfileSelection::Compact {
        return Err(Error::UnsupportedSvgOutputProfile {
            profile: request.output_profile,
            reason: "a retained document requires the parity SVG profile",
        }
        .into());
    }

    let mut auto = selection == SvgOutputProfileSelection::Auto;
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
            request.environment.output_profile_selection = SvgOutputProfileSelection::Parity;
        }
    }
    let Some(family_id) = semantic.family_id() else {
        return Ok(());
    };
    let metadata = semantic.metadata();
    let frozen = &metadata.effective_config;
    let prefer_shoal = request.environment.prefer_shoal_layout
        && cfg!(any(feature = "layout-shoal", feature = "layout-shoal-flat"))
        && request
            .environment
            .capability_policy()
            .allows(RenderCapability::LayoutShoal)
        && !frozen.explicit_config_owns_path("layout")
        && family::supports_shoal_layout(family_id, &metadata.diagram_type);
    if !auto && !prefer_shoal {
        return Ok(());
    }

    let mut defaults = Vec::new();
    if prefer_shoal {
        defaults.push(("layout", json!("shoal")));
    }
    if auto {
        defaults.extend([("theme", json!("default")), ("look", json!("classic"))]);
        // Both label settings have influence on the classic renderer. Honor an authored
        // alias, while allowing an explicit false to supply the compatible companion default.
        if !frozen.explicit_config_owns_path("flowchart.htmlLabels")
            || frozen.get_bool("flowchart.htmlLabels") == Some(false)
        {
            defaults.push(("htmlLabels", json!(false)));
        }
        if matches!(
            family_id,
            DiagramFamilyId::FLOWCHART | DiagramFamilyId::AGENTFLOW
        ) {
            if !frozen.explicit_config_owns_path("htmlLabels")
                || frozen.get_bool("htmlLabels") == Some(false)
            {
                defaults.push(("flowchart.htmlLabels", json!(false)));
            }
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
                        Some("basis" | "rounded" | "linear")
                    ) =>
                {
                    defaults.push(("flowchart.curve", json!("linear")));
                }
                _ => {}
            }
        }
    }
    request.environment.projected_config = Some(merman_core::project_presentation_defaults(
        frozen,
        &metadata.diagram_type,
        &defaults,
        semantic.control(),
    )?);
    Ok(())
}
