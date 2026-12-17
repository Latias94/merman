//! Railroad renderer integration.

#[cfg(feature = "parity-svg")]
pub(crate) use merman_render_structured::railroad::render_prepared_railroad_svg;
pub(crate) use merman_render_structured::railroad::{
    PreparedRailroadRender, prepare_railroad_diagram_with_work_meter,
    prepare_railroad_render_with_work_meter,
};
