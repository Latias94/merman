use merman_model::{OperationPhase, runtime::OperationContext};
use merman_render_core::{
    Result, resources::OperationWorkMeter, root_svg::RootViewportContext, svg_css::SvgId,
    text::TextMeasurer,
};

use merman_theme_contract::v2::Color;

#[cfg(feature = "native-compact")]
mod compact;
mod markers;
mod native;
mod palette;
mod render;
mod surface_ink;

#[cfg(feature = "native-compact")]
pub use compact::with_block_compact_scene;
#[doc(hidden)]
pub use render::render_block_diagram_svg_model_with_route_paint;
pub use render::render_block_diagram_svg_model_with_theme;

#[cfg(not(feature = "rough-svg"))]
fn missing_rough_svg() -> merman_render_core::Error {
    merman_render_core::Error::MissingCapability {
        capability: merman_render_core::RenderCapability::RoughSvg,
        diagram_type: "block".to_owned(),
    }
}

/// Borrowed operation services for the complete Block SVG writer.
/// The viewport and diagram ID share the caller's projection, and the layout, labels,
/// node bindings and optional routes belong to the same prepared Block occurrence order.
pub struct BlockSvgContext<'a> {
    pub diagram_id: SvgId<'a>,
    pub viewport: RootViewportContext<'a>,
    pub work_meter: &'a OperationWorkMeter,
    pub text_measurer: &'a dyn TextMeasurer,
    pub operation: &'a OperationContext,
    pub canvas_background: Option<Color>,
    pub shoal: bool,
}

impl BlockSvgContext<'_> {
    fn checkpoint_emit(&self) -> Result<()> {
        self.work_meter
            .checkpoint(OperationPhase::Emit)
            .map_err(Into::into)
    }
}
