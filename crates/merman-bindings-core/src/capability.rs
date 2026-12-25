//! Descriptor-owned capability vocabulary shared by every binding contract.
//!
//! The generated source is included exactly once so operation, artifact, and metadata APIs use
//! the same nominal Rust key types.

use crate::key_set::KeySet;

#[allow(
    dead_code,
    reason = "Generated descriptor tables expose the full binding surface across feature slices."
)]
mod generated_surface {
    include!("generated/capability_surface.rs");
}
pub use generated_surface::*;

/// Adds the Mermaid layout engines selected by the artifact owner's Cargo features.
///
/// Expand this at the owner so dependency feature unification cannot supply either gate.
#[doc(hidden)]
#[macro_export]
macro_rules! mermaid_layout_capabilities {
    ($($(#[$attribute:meta])* $capability:path),* $(,)?) => {
        &[
            $($(#[$attribute])* $capability,)*
            #[cfg(all(
                feature = "layout-grid",
                any(
                    feature = "diagram-flowchart",
                    feature = "diagram-agentflow",
                    feature = "diagram-swimlane",
                    feature = "diagram-class",
                    feature = "diagram-er",
                    feature = "diagram-mindmap",
                    feature = "diagram-requirement",
                    feature = "diagram-state",
                    feature = "diagram-usecase"
                )
            ))]
            $crate::CapabilityKey::LayoutGrid,
            #[cfg(all(
                feature = "layout-layered",
                any(
                    feature = "diagram-flowchart",
                    feature = "diagram-agentflow",
                    feature = "diagram-swimlane",
                    feature = "diagram-class",
                    feature = "diagram-er",
                    feature = "diagram-mindmap",
                    feature = "diagram-requirement",
                    feature = "diagram-state",
                    feature = "diagram-usecase"
                )
            ))]
            $crate::CapabilityKey::LayoutLayered,
        ]
    };
}

#[cfg(feature = "svg-slim")]
const fn compiled_mermaid_layout_capability_bits() -> u64 {
    let selected: &[CapabilityKey] = crate::mermaid_layout_capabilities![];
    let mut bits = 0;
    let mut index = 0;
    while index < selected.len() {
        let capability = selected[index];
        let available = match capability {
            CapabilityKey::LayoutGrid => merman::svg::layout_grid_available(),
            CapabilityKey::LayoutLayered => merman::svg::layout_layered_available(),
            _ => false,
        };
        if available {
            bits |= capability.compact_bit();
        }
        index += 1;
    }
    bits
}

#[cfg(feature = "svg-slim")]
const COMPILED_SVG_CAPABILITY_BITS: u64 = CapabilityKey::Svg.compact_bit()
    | if cfg!(feature = "parity-svg") {
        CapabilityKey::ParitySvg.compact_bit()
    } else {
        0
    }
    | if cfg!(feature = "rough-svg") {
        CapabilityKey::RoughSvg.compact_bit()
    } else {
        0
    }
    | compiled_mermaid_layout_capability_bits()
    | if merman::svg::layout_cytoscape_available() {
        CapabilityKey::LayoutCytoscape.compact_bit()
    } else {
        0
    }
    | if merman::svg::layout_dagre_available() {
        CapabilityKey::LayoutDagre.compact_bit()
    } else {
        0
    }
    | if merman::svg::layout_elk_available() {
        CapabilityKey::LayoutElk.compact_bit()
    } else {
        0
    }
    | if merman::svg::layout_shoal_available() {
        CapabilityKey::LayoutShoal.compact_bit()
    } else {
        0
    }
    | if merman::svg::math_available() {
        CapabilityKey::Math.compact_bit()
    } else {
        0
    };

#[cfg(not(feature = "svg-slim"))]
const COMPILED_SVG_CAPABILITY_BITS: u64 = 0;

#[cfg(feature = "outlined-svg")]
const COMPILED_OUTLINED_SVG_BIT: u64 = CapabilityKey::OutlinedSvg.compact_bit();
#[cfg(not(feature = "outlined-svg"))]
const COMPILED_OUTLINED_SVG_BIT: u64 = 0;

const COMPILED_CAPABILITY_BITS: u64 = COMPILED_SVG_CAPABILITY_BITS
    | COMPILED_OUTLINED_SVG_BIT
    | if cfg!(feature = "draw-list") {
        CapabilityKey::DrawList.compact_bit()
    } else {
        0
    }
    | if cfg!(feature = "native-fonts") {
        CapabilityKey::NativeFonts.compact_bit()
    } else {
        0
    }
    | if cfg!(feature = "analysis") {
        CapabilityKey::Analysis.compact_bit()
    } else {
        0
    }
    | if cfg!(feature = "fixes") {
        CapabilityKey::Fixes.compact_bit()
    } else {
        0
    }
    | if cfg!(feature = "ascii") {
        CapabilityKey::Ascii.compact_bit()
    } else {
        0
    }
    | if cfg!(feature = "png") {
        CapabilityKey::Png.compact_bit()
    } else {
        0
    }
    | if cfg!(feature = "jpeg") {
        CapabilityKey::Jpeg.compact_bit()
    } else {
        0
    }
    | if cfg!(feature = "pdf") {
        CapabilityKey::Pdf.compact_bit()
    } else {
        0
    }
    | if cfg!(feature = "native-runtime") {
        CapabilityKey::SystemClock.compact_bit()
            | CapabilityKey::SystemRandom.compact_bit()
            | CapabilityKey::SystemTimezone.compact_bit()
    } else {
        0
    };

pub(crate) const fn compiled_capability_keys() -> KeySet<CapabilityKey> {
    KeySet::from_bits(COMPILED_CAPABILITY_BITS)
}

pub(crate) fn operation_is_compiled(key: OperationKey) -> bool {
    let compiled = compiled_capability_keys();
    let spec = key.spec();
    spec.capability
        .is_none_or(|capability| compiled.contains(capability))
        && spec
            .compiled_prerequisites
            .iter()
            .all(|capability| compiled.contains(*capability))
}

/// One capability implemented by a transport crate rather than binding-core itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum TransportCompiledExtensionKey {
    Editor,
}

impl TransportCompiledExtensionKey {
    #[must_use]
    pub const fn capability(self) -> CapabilityKey {
        match self {
            Self::Editor => CapabilityKey::Editor,
        }
    }
}

#[cfg(all(
    test,
    feature = "svg-slim",
    feature = "layout-cytoscape",
    feature = "layout-dagre",
    feature = "layout-elk",
    feature = "math"
))]
mod feature_unification_probe_tests {
    #[test]
    fn ambient_render_backends_are_really_compiled() {
        assert!(merman::svg::layout_cytoscape_available());
        assert!(merman::svg::layout_dagre_available());
        assert!(merman::svg::layout_elk_available());
        assert!(merman::svg::math_available());
    }
}
