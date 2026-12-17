mod render;
#[cfg(feature = "native-compact")]
#[allow(unused_imports)]
pub(crate) use render::with_native_compact_scene;

pub(super) use render::render_requirement_diagram_svg_model;
