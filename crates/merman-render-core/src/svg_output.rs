//! Shared SVG output profile and operation-bounded writing services.

use std::fmt;

/// Selects a producer for renderer-owned standalone SVG.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SvgOutputProfile {
    /// Retains the Mermaid v12 DOM and styling contract.
    #[default]
    MermaidV12Parity,
    /// Emits typed SVG primitives for supported diagrams without Mermaid compatibility markup.
    NativeCompact,
}

impl SvgOutputProfile {
    pub const fn id(self) -> &'static str {
        match self {
            Self::MermaidV12Parity => "mermaid-v12-parity",
            Self::NativeCompact => "native-compact",
        }
    }
}

impl fmt::Display for SvgOutputProfile {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.id())
    }
}

#[cfg(feature = "svg-sink")]
mod sink;
#[cfg(feature = "svg-sink")]
pub use sink::*;
#[cfg(all(
    feature = "svg-sink",
    any(feature = "scene-svg-writer", feature = "svg-output"),
    any(
        feature = "lean-paint-scene",
        feature = "route-paint",
        feature = "svg-edge-parity"
    )
))]
#[doc(hidden)]
pub mod cutout;
#[cfg(feature = "svg-sink")]
#[doc(hidden)]
pub mod timing;

/// Writer-owned terminal fill for a single fallback background occurrence.
#[cfg(feature = "svg-output")]
pub const FALLBACK_BACKGROUND_FILL_DATA_ATTR: &str = "data-merman-fallback-background-fill";
/// Stable occurrence identity paired with [`FALLBACK_BACKGROUND_FILL_DATA_ATTR`].
#[cfg(feature = "svg-output")]
pub const FALLBACK_OCCURRENCE_DATA_ATTR: &str = "data-merman-fallback-occurrence";

#[cfg(any(feature = "scene-svg-writer", feature = "root-svg"))]
pub(crate) const SVG_TYPOGRAPHY_DEFAULTS: &str =
    "letter-spacing:normal;word-spacing:normal;text-transform:none;direction:ltr;";
