#[cfg(feature = "layout-shoal")]
mod shoal;

#[cfg(feature = "layout-shoal")]
pub(crate) use merman_render_graph::architecture::{ArchitectureGroupThemePlan, labels};
#[cfg(feature = "layout-shoal")]
pub(crate) use shoal::{ArchitectureShoalGeometry, layout_architecture_shoal};
