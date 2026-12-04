use crate::{BindingError, CapabilityKey, OperationControl, ValidatedArtifactContract};
use merman::svg::SvgOutputProfile;
use serde::{Deserialize, Serialize};
use std::time::Duration;

pub(crate) const NATIVE_COMPACT_CAPABILITY_ID: &str = "native-compact";

/// SVG producer selection in Options JSON v4 and the typed SVG request.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum SvgOutputProfileOption {
    #[default]
    Parity,
    Compact,
}

impl SvgOutputProfileOption {
    pub(crate) fn resolve(
        self,
        artifact: &ValidatedArtifactContract,
    ) -> Result<SvgOutputProfile, BindingError> {
        match self {
            Self::Parity => Ok(SvgOutputProfile::MermaidV12Parity),
            Self::Compact => {
                if !artifact.supports_native_compact_svg() {
                    return Err(BindingError::missing_capability(
                        NATIVE_COMPACT_CAPABILITY_ID,
                        "svg.profile=compact requires an artifact with native-compact SVG support",
                    ));
                }
                #[cfg(feature = "native-compact")]
                {
                    Ok(SvgOutputProfile::NativeCompact)
                }
                #[cfg(not(feature = "native-compact"))]
                unreachable!("compact SVG admission requires native-compact");
            }
        }
    }
}

/// A request-local site layout default, also accepted as `layout.backend` in Options JSON v4.
/// Mermaid source configuration can still select the effective backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum LayoutBackendOption {
    Dagre,
    Elk,
    #[serde(rename = "cose-bilkent", alias = "cytoscape")]
    Cytoscape,
    Shoal,
    Grid,
    Layered,
}

impl LayoutBackendOption {
    pub(super) const ALL: [Self; 6] = [
        Self::Dagre,
        Self::Elk,
        Self::Cytoscape,
        Self::Shoal,
        Self::Grid,
        Self::Layered,
    ];

    pub(super) const fn config_value(self) -> &'static str {
        match self {
            Self::Dagre => "dagre",
            Self::Elk => "elk",
            Self::Cytoscape => "cose-bilkent",
            Self::Shoal => "shoal",
            Self::Grid => "grid",
            Self::Layered => "layered",
        }
    }

    const fn capability(self) -> CapabilityKey {
        match self {
            Self::Dagre => CapabilityKey::LayoutDagre,
            Self::Elk => CapabilityKey::LayoutElk,
            Self::Cytoscape => CapabilityKey::LayoutCytoscape,
            Self::Shoal => CapabilityKey::LayoutShoal,
            Self::Grid => CapabilityKey::LayoutGrid,
            Self::Layered => CapabilityKey::LayoutLayered,
        }
    }

    pub(super) fn is_available(self, artifact: &ValidatedArtifactContract) -> bool {
        artifact.exposes_capability(self.capability())
    }

    pub(super) fn validate(
        self,
        artifact: &ValidatedArtifactContract,
    ) -> Result<Self, BindingError> {
        if !self.is_available(artifact) {
            return Err(BindingError::missing_capability(
                self.capability().id(),
                format!(
                    "layout.backend={} requires the {} capability",
                    self.config_value(),
                    self.capability().id()
                ),
            ));
        }
        Ok(self)
    }
}

/// Per-call inputs for data-only SVG rendering on a reusable engine.
/// Omitted options inherit the engine's defaults. A timeout of zero expires immediately.
#[derive(Debug, Clone, Copy, Default)]
pub struct DirectSvgRequest<'a> {
    pub diagram_id: Option<&'a str>,
    pub timeout_ms: Option<u64>,
    pub layout: Option<LayoutBackendOption>,
    pub output_profile: Option<SvgOutputProfileOption>,
}

impl DirectSvgRequest<'_> {
    pub(crate) fn control(
        self,
        parent: OperationControl,
    ) -> Result<OperationControl, BindingError> {
        let Some(timeout) = self.timeout_ms else {
            return Ok(parent);
        };
        let timeout = u32::try_from(timeout).map_err(|_| {
            BindingError::invalid_options_json(format!(
                "timeout_ms must be an integer from 0 through {} milliseconds",
                u32::MAX
            ))
        })?;
        Ok(parent
            .child()
            .with_deadline(Duration::from_millis(u64::from(timeout))))
    }

    pub(crate) fn validate_options_budget(self) -> Result<(), BindingError> {
        // The only unbounded field is diagram_id. A JSON byte can expand to at most six bytes.
        let id_bytes = self.diagram_id.map_or(0, str::len);
        if id_bytes.saturating_mul(6).saturating_add(128) <= crate::BINDING_OPTIONS_JSON_MAX_BYTES {
            return Ok(());
        }

        #[derive(Serialize)]
        struct Options<'a> {
            #[serde(skip_serializing_if = "Option::is_none")]
            svg: Option<Svg<'a>>,
            #[serde(skip_serializing_if = "Option::is_none")]
            layout: Option<Layout>,
        }
        #[derive(Serialize)]
        struct Svg<'a> {
            #[serde(skip_serializing_if = "Option::is_none")]
            diagram_id: Option<&'a str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            profile: Option<SvgOutputProfileOption>,
        }
        #[derive(Serialize)]
        struct Layout {
            backend: LayoutBackendOption,
        }
        crate::common::enforce_compact_options_budget(&Options {
            svg: Some(Svg {
                diagram_id: self.diagram_id,
                profile: self.output_profile,
            }),
            layout: self.layout.map(|backend| Layout { backend }),
        })
    }
}

#[derive(Debug, Default)]
pub(crate) struct SvgOverrides {
    // The outer option records presence. JSON null clears an inherited value.
    pub(crate) diagram_id: Option<Option<String>>,
    pub(crate) layout: Option<Option<LayoutBackendOption>>,
    pub(crate) profile: Option<SvgOutputProfileOption>,
}

impl SvgOverrides {
    pub(crate) fn validate(
        self,
        artifact: &ValidatedArtifactContract,
    ) -> Result<ValidatedSvgOverrides, BindingError> {
        if let Some(Some(backend)) = self.layout {
            backend.validate(artifact)?;
        }
        Ok(ValidatedSvgOverrides {
            diagram_id: self.diagram_id,
            layout: self.layout,
            output_profile: self
                .profile
                .map(|profile| profile.resolve(artifact))
                .transpose()?,
        })
    }
}

/// The SVG overlay shared by the JSON and typed request paths after option admission.
pub(crate) struct ValidatedSvgOverrides {
    pub(super) diagram_id: Option<Option<String>>,
    pub(super) layout: Option<Option<LayoutBackendOption>>,
    pub(super) output_profile: Option<SvgOutputProfile>,
}
