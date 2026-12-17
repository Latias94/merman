//! Supplies the operation services and prepared routes to the Structured Block writer.

use super::SvgExecution;
use crate::{
    DiagramFamilyId, Result,
    block::{BlockEdgeRoutes, BlockNodeBindings, BlockPreparedLabels, BlockTypographyThemePlan},
    model::BlockDiagramLayout,
};
use merman_model::families::block::BlockDiagramRenderModel;
use merman_render_core::root_svg::RootedSvg;
use merman_render_structured::block::{self, BlockSvgContext};

#[cfg(all(test, feature = "layout-shoal"))]
mod orthogonal_tests;

#[cfg(feature = "native-compact")]
#[allow(dead_code)]
pub(crate) fn with_native_compact_block_scene<T>(
    artifact: &crate::family::BlockFamilyArtifact<'_>,
    metadata: &merman_model::presentation::PresentationMetadata,
    options: &SvgExecution<'_>,
    visit: impl FnOnce(
        &merman_render_core::paint_scene::PaintScene<'_>,
        merman_render_core::paint_scene::SceneEdgeLayers<'_>,
        merman_render_core::svg_css::SvgId<'_>,
    ) -> Result<T>,
) -> Result<T> {
    let diagram_id = options.diagram_id_or("merman");
    let session = options.family.session();
    let config = &metadata.effective_config;
    if let Some(css) = config.get_str("themeCSS") {
        options
            .work_meter()
            .charge_emit_work(css.len().div_ceil(32))?;
        if !matches!(css.trim(), "" | "{ /* ERROR: Unbalanced CSS */ }")
            && !session.allows_trusted_theme_css()
        {
            return Err(crate::Error::UntrustedThemeCss);
        }
    }
    let edge_routes = artifact.edge_routes();
    block::with_block_compact_scene(
        artifact.pair().layout(),
        artifact.pair().semantic(),
        edge_routes.paint(),
        artifact.typography_theme(),
        artifact.prepared_labels(),
        config,
        &BlockSvgContext {
            diagram_id,
            viewport: options.root_viewport(DiagramFamilyId::BLOCK, diagram_id),
            work_meter: options.work_meter(),
            text_measurer: options.text_measurer(),
            operation: session.operation_context(),
            canvas_background: session.canvas_background(),
            shoal: edge_routes.is_shoal(),
        },
        |scene| visit(scene, Default::default(), diagram_id),
    )
}

pub(super) fn render_block_diagram_svg_model_with_theme(
    layout: &BlockDiagramLayout,
    model: &BlockDiagramRenderModel,
    node_bindings: &BlockNodeBindings,
    edge_routes: &BlockEdgeRoutes,
    typography_theme: &BlockTypographyThemePlan,
    prepared_labels: &BlockPreparedLabels,
    options: &SvgExecution<'_>,
) -> Result<RootedSvg> {
    let diagram_id = options.diagram_id_or("merman");
    let session = options.family.session();
    block::render_block_diagram_svg_model_with_route_paint(
        layout,
        model,
        node_bindings,
        edge_routes.paint(),
        typography_theme,
        prepared_labels,
        &BlockSvgContext {
            diagram_id,
            viewport: options.root_viewport(DiagramFamilyId::BLOCK, diagram_id),
            work_meter: options.work_meter(),
            text_measurer: options.text_measurer(),
            operation: session.operation_context(),
            canvas_background: session.canvas_background(),
            shoal: edge_routes.is_shoal(),
        },
    )
}
