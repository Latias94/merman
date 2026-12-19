use crate::CapabilityKey;
#[cfg(feature = "svg-slim")]
use crate::ValidatedArtifactContract;
use crate::{BindingError, OperationControl};
#[cfg(feature = "svg-slim")]
use merman::svg::SvgOutputProfile;
use serde::{Deserialize, Serialize};
#[cfg(any(
    not(all(target_arch = "wasm32", target_os = "unknown")),
    feature = "operation-deadlines"
))]
use std::time::Duration;

#[cfg(feature = "svg-slim")]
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
    #[cfg(feature = "svg-slim")]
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

/// Wire selection; the two-value public enum remains an explicit producer choice.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum SvgOutputProfileSelection {
    Parity,
    Compact,
    #[default]
    Auto,
}

impl From<SvgOutputProfileOption> for SvgOutputProfileSelection {
    fn from(profile: SvgOutputProfileOption) -> Self {
        match profile {
            SvgOutputProfileOption::Parity => Self::Parity,
            SvgOutputProfileOption::Compact => Self::Compact,
        }
    }
}

impl SvgOutputProfileSelection {
    #[cfg(feature = "svg-slim")]
    pub(crate) fn from_id(id: &str) -> Result<Self, BindingError> {
        match id {
            "parity" => Ok(Self::Parity),
            "compact" => Ok(Self::Compact),
            "auto" => Ok(Self::Auto),
            _ => Err(BindingError::invalid_options_json(format!(
                "unknown svg.profile `{id}`"
            ))),
        }
    }

    const fn id(self) -> &'static str {
        match self {
            Self::Parity => "parity",
            Self::Compact => "compact",
            Self::Auto => "auto",
        }
    }

    #[cfg(feature = "svg-slim")]
    pub(crate) fn resolve(
        self,
        artifact: &ValidatedArtifactContract,
    ) -> Result<Self, BindingError> {
        match self {
            Self::Compact => {
                SvgOutputProfileOption::Compact.resolve(artifact)?;
                Ok(self)
            }
            Self::Auto if !artifact.supports_native_compact_svg() => Ok(Self::Parity),
            _ => Ok(self),
        }
    }

    #[cfg(feature = "svg-slim")]
    pub(super) fn apply(self, request: merman::SvgRequest) -> merman::SvgRequest {
        match self {
            Self::Auto => request.with_auto_output_profile(),
            Self::Parity => request.with_output_profile(SvgOutputProfile::MermaidV12Parity),
            Self::Compact => request.with_output_profile(SvgOutputProfile::NativeCompact),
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

    /// Parses a layout backend ID from the binding options vocabulary.
    pub fn from_id(id: &str) -> Result<Self, BindingError> {
        if id == "cytoscape" {
            return Ok(Self::Cytoscape);
        }
        Self::ALL
            .into_iter()
            .find(|backend| backend.config_value() == id)
            .ok_or_else(|| {
                BindingError::invalid_options_json(format!("unknown layout backend `{id}`"))
            })
    }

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

    pub(crate) const fn capability(self) -> CapabilityKey {
        match self {
            Self::Dagre => CapabilityKey::LayoutDagre,
            Self::Elk => CapabilityKey::LayoutElk,
            Self::Cytoscape => CapabilityKey::LayoutCytoscape,
            Self::Shoal => CapabilityKey::LayoutShoal,
            Self::Grid => CapabilityKey::LayoutGrid,
            Self::Layered => CapabilityKey::LayoutLayered,
        }
    }

    #[cfg(feature = "svg-slim")]
    pub(super) fn is_available(self, artifact: &ValidatedArtifactContract) -> bool {
        artifact.exposes_capability(self.capability())
    }

    #[cfg(feature = "svg-slim")]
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
        #[cfg(any(
            not(all(target_arch = "wasm32", target_os = "unknown")),
            feature = "operation-deadlines"
        ))]
        {
            Ok(parent
                .child()
                .with_deadline(Duration::from_millis(u64::from(timeout))))
        }
        #[cfg(all(
            target_arch = "wasm32",
            target_os = "unknown",
            not(feature = "operation-deadlines")
        ))]
        {
            let _ = timeout;
            Err(BindingError::invalid_options_json(
                "timeout_ms is unavailable in this artifact".to_owned(),
            ))
        }
    }

    pub(crate) fn validate_options_budget(
        self,
        profile: Option<SvgOutputProfileSelection>,
    ) -> Result<(), BindingError> {
        // The only unbounded field is diagram_id. A JSON byte can expand to at most six bytes.
        let id_bytes = self.diagram_id.map_or(0, str::len);
        if id_bytes.saturating_mul(6).saturating_add(128) <= crate::BINDING_OPTIONS_JSON_MAX_BYTES {
            return Ok(());
        }

        // Count the exact size of the equivalent compact options without serializing a document.
        let mut len = r#"{"svg":{}}"#.len();
        if let Some(id) = self.diagram_id {
            len += r#""diagram_id":"""#.len();
            for byte in id.bytes() {
                let escaped_len = match byte {
                    b'"' | b'\\' | b'\x08' | b'\x0c' | b'\n' | b'\r' | b'\t' => 2,
                    0..=31 => 6,
                    _ => 1,
                };
                len = len.saturating_add(escaped_len);
            }
        }
        if let Some(profile) = profile {
            let id = profile.id();
            len = len.saturating_add(
                usize::from(self.diagram_id.is_some()) + r#""profile":"""#.len() + id.len(),
            );
        }
        if let Some(backend) = self.layout {
            len = len
                .saturating_add(r#","layout":{"backend":""}"#.len() + backend.config_value().len());
        }
        crate::common::enforce_options_json_byte_len(len)
    }
}

#[cfg(feature = "svg-slim")]
#[derive(Debug, Default)]
pub(crate) struct SvgOverrides {
    // The outer option records presence. JSON null clears an inherited value.
    pub(crate) diagram_id: Option<Option<String>>,
    pub(crate) layout: Option<Option<LayoutBackendOption>>,
    pub(crate) prefer_shoal: Option<Option<bool>>,
    pub(crate) background: Option<Option<merman::theme::Color>>,
    pub(crate) profile: Option<SvgOutputProfileSelection>,
}

#[cfg(feature = "svg-slim")]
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
            prefer_shoal: self.prefer_shoal,
            background: self.background,
            output_profile: self
                .profile
                .map(|profile| profile.resolve(artifact))
                .transpose()?,
        })
    }
}

/// The SVG overlay shared by the JSON and typed request paths after option admission.
#[cfg(feature = "svg-slim")]
pub(crate) struct ValidatedSvgOverrides {
    pub(super) diagram_id: Option<Option<String>>,
    pub(super) layout: Option<Option<LayoutBackendOption>>,
    pub(super) prefer_shoal: Option<Option<bool>>,
    pub(super) background: Option<Option<merman::theme::Color>>,
    pub(super) output_profile: Option<SvgOutputProfileSelection>,
}
