#[cfg(feature = "layout-shoal")]
mod shoal;

#[cfg(feature = "layout-shoal")]
pub(crate) use merman_render_graph::architecture::{ArchitectureGroupThemePlan, labels};
#[cfg(feature = "layout-shoal")]
pub(crate) use shoal::{ArchitectureShoalGeometry, ROUTE_CORNER_RADIUS, layout_architecture_shoal};
