mod edge_geometry;
#[cfg(feature = "layout-shoal-flat")]
mod orthogonal;

pub use merman_render_structured::block::{
    BlockAllocatedBounds, BlockRectangleKind, BlockShapeBoundary, BlockShapeGeometry,
};

pub(crate) use edge_geometry::BlockEdgeRoutes;
#[cfg(feature = "layout-shoal-flat")]
pub(crate) use merman_render_structured::block::prepare_shoal_block_layout;
pub(crate) use merman_render_structured::block::{
    BlockNodeBindings, BlockPreparedLabels, BlockTypographyThemePlan, prepare_block_layout,
};
#[cfg(feature = "layout-shoal-flat")]
use merman_render_structured::block::{
    block_label_is_effectively_empty, decode_block_label_html, resolve_block_node_sources,
};
