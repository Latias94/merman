//! Treemap renderer integration.

#[cfg(feature = "parity-svg")]
pub(crate) use merman_render_charts::treemap::render_treemap_diagram_svg;
pub(crate) use merman_render_charts::treemap::{TreemapStyle, prepare_treemap_diagram};
