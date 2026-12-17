//! Typed layout and terminal rendering for Mermaid Architecture diagrams.

mod model;

pub use model::{
    ArchitectureCompoundBounds, ArchitectureCytoscapeServiceBounds,
    ArchitectureCytoscapeServiceLabelMetrics, ArchitectureDiagramLayout,
};

#[cfg(any(feature = "layout-cytoscape", feature = "layout-shoal"))]
mod renderer;

#[cfg(all(feature = "native-compact", feature = "layout-shoal"))]
pub use renderer::with_native_compact_scene;

#[cfg(feature = "layout-shoal")]
pub use renderer::{
    ArchitectureCanonicalEdge, ArchitectureCanonicalGroup, ArchitectureCanonicalSvg,
    ArchitecturePlacedText, labels, metrics,
};
#[cfg(any(feature = "layout-cytoscape", feature = "layout-shoal"))]
pub use renderer::{
    ArchitectureCssBinding, ArchitectureGroupThemePlan, ArchitectureNativeStyle,
    ArchitecturePreparedArtifact, ArchitectureSvgContext, ArchitectureTypographyThemePlan,
    render_architecture_diagram_svg_typed_with_config,
};
