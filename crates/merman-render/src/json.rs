//! JSON/YAML diagram layout types remain available through [`crate::model`].

pub(crate) use merman_render_structured::json::prepare_json_diagram;
#[cfg(feature = "parity-svg")]
pub(crate) use merman_render_structured::json::render_json_svg;
