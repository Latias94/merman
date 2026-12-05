//! Bind renderer contours to the layout adapter.

#[cfg(any(
    feature = "layout-shoal-flat",
    feature = "diagram-agentflow",
    feature = "diagram-flowchart",
    feature = "diagram-swimlane"
))]
pub(crate) use merman_render_core::graph_layout::contour::ShapePortProfile;
#[cfg(all(feature = "diagram-c4", feature = "layout-shoal-flat"))]
#[path = "../c4/contour.rs"]
mod c4;
#[cfg(all(feature = "diagram-c4", feature = "layout-shoal-flat"))]
pub(crate) use c4::{c4_shape, c4_shape_for_ports};
#[cfg(all(feature = "diagram-usecase", feature = "layout-shoal-flat"))]
mod usecase;
#[cfg(all(feature = "diagram-usecase", feature = "layout-shoal-flat"))]
pub(crate) use usecase::usecase_actor;

#[cfg(feature = "layout-shoal-flat")]
pub(crate) use merman_render_core::graph_layout::shoal::contour_hint as shoal_contour;
