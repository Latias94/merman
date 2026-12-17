//! SVG renderers for Mermaid-parity diagrams.
//!
//! Public API is re-exported from the parity-focused renderer implementation.
//!
//! This module is named `parity` to reflect intent: upstream Mermaid is treated as the spec, and
//! SVG output is gated by DOM parity checks.

#![forbid(unsafe_code)]

#[cfg_attr(
    not(feature = "all-diagrams"),
    allow(
        dead_code,
        unused_imports,
        reason = "Shared rendering utilities have different callers in each diagram selection."
    )
)]
mod icon_registry;
#[cfg_attr(
    not(feature = "parity-svg"),
    allow(
        dead_code,
        unused_imports,
        reason = "Layout and compact output share a subset of the family adapters."
    )
)]
pub(crate) mod parity;
#[cfg(all(feature = "diagram-class", feature = "layout-shoal-flat"))]
pub(crate) use parity::class_canonical_marker;
#[cfg(all(feature = "diagram-er", feature = "layout-shoal-flat"))]
pub(crate) use parity::er_canonical_marker;
#[cfg(all(feature = "diagram-state", feature = "layout-shoal-flat"))]
pub(crate) use parity::state_canonical_marker;
pub(crate) mod pipeline;

#[cfg(feature = "native-compact")]
pub(crate) use crate::native_compact::{
    render_native_compact_family_artifact, with_native_compact_family_scene,
};
pub use icon_registry::{
    IconPack, IconRegistry, IconRegistryBuildError, IconRegistryBuildErrorKind,
    IconRegistryBuilder, IconRegistryResourceLimitDescriptor, IconRegistryResourceLimitId,
    icon_registry_resource_limit_descriptors,
};
#[cfg(feature = "parity-svg")]
pub use merman_render_core::svg_fallback::foreign_object_label_fallback_svg_text;
pub use merman_render_core::svg_output::SvgOutputProfile;
pub use merman_render_core::svg_xml::extract_svg_root_metadata;
pub(crate) use parity::edge_geometry_family_artifact;
#[cfg(all(
    feature = "diagram-architecture",
    any(feature = "layout-cytoscape", feature = "layout-shoal-flat")
))]
#[cfg(feature = "parity-svg")]
pub(crate) use parity::render_architecture_family_artifact;
#[cfg(feature = "parity-svg")]
pub(crate) use parity::render_builtin_family_artifact;
#[cfg(any(feature = "diagram-radar", feature = "diagram-treemap"))]
pub(crate) use parity::theme as render_theme;
pub use parity::*;
#[cfg(any(
    feature = "diagram-flowchart",
    feature = "diagram-swimlane",
    feature = "diagram-agentflow"
))]
pub(crate) use parity::{FlowchartEdgeStylePlan, FlowchartNodeLayoutView};
pub(crate) use pipeline::SvgPostprocessExecution;
pub use pipeline::{
    CssOverridePolicy, CssOverridePostprocessor, ForeignObjectFallbackPostprocessor,
    NativeMathFallbackPolicy, ResvgCompatibleSvg, RootBackgroundPostprocessor,
    SanitizeCssPostprocessor, SanitizeSvgAttributesPostprocessor, ScopedCssPostprocessor,
    StandaloneSvgArtifact, StandaloneSvgTerminalStatus, StripForeignObjectPostprocessor,
    SvgFinalizationReport, SvgGeneration, SvgOutputPolicy, SvgPipeline, SvgPipelinePreset,
    SvgPostprocessContext, SvgPostprocessMetadata, SvgPostprocessor, SvgReferencePlan,
    SvgResourceClosure, finalize_resvg_svg, rebase_svg_ids, validate_static_inline_svg,
    validate_static_inline_svg_admission,
};
