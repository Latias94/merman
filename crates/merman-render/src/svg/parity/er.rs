mod render;

#[cfg(feature = "layout-shoal-flat")]
pub(crate) use merman_render_graph::er::er_canonical_marker;
pub(super) use render::render_er_diagram_svg_model;
#[cfg(feature = "native-compact")]
pub(crate) use render::with_native_compact_scene;
