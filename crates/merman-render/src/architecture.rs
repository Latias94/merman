#[cfg(feature = "layout-shoal-flat")]
mod shoal;

#[cfg(feature = "layout-shoal-flat")]
pub(crate) use merman_render_graph::architecture::{ArchitectureGroupThemePlan, labels};
#[cfg(feature = "layout-shoal-flat")]
pub(crate) use shoal::{ArchitectureShoalGeometry, ROUTE_CORNER_RADIUS, layout_architecture_shoal};
