use super::BlockTypographyThemePlan;
use crate::model::BlockDiagramLayout;
use crate::resources::OperationWorkMeter;
use merman_model::families::block::BlockDiagramRenderModel;
use merman_render_structured::block::BlockSvgRoutes;
use std::sync::Arc;

#[derive(Debug, Default)]
pub(crate) struct BlockEdgeRoutes {
    #[cfg(feature = "layout-shoal")]
    orthogonal: Option<Vec<Option<BlockOrthogonalRoute>>>,
    #[cfg(feature = "layout-shoal")]
    shafts: Vec<Vec<kurbo::PathSeg>>,
}

#[cfg(feature = "layout-shoal")]
pub(crate) use merman_render_structured::block::BlockOrthogonalRoute;

impl BlockEdgeRoutes {
    pub(crate) fn prepare(
        model: &BlockDiagramRenderModel,
        layout: &mut BlockDiagramLayout,
        typography: &BlockTypographyThemePlan,
        #[cfg(feature = "layout-shoal")] backend: crate::layout_backend::GraphLayoutBackend,
        work: &Arc<OperationWorkMeter>,
    ) -> crate::Result<Self> {
        #[cfg(feature = "layout-shoal")]
        if backend == crate::layout_backend::GraphLayoutBackend::Shoal {
            let needs_shafts = typography.native().is_some()
                || model.edges.iter().any(|edge| !edge.label.trim().is_empty())
                || !model.class_defs.is_empty()
                || model.blocks_flat.iter().any(|node| {
                    node.block_type == "composite"
                        && (!node.styles.is_empty() || !node.classes.is_empty())
                });
            let mut shafts = Vec::new();
            let orthogonal = super::orthogonal::prepare_with_shafts(
                model,
                layout,
                typography,
                work,
                needs_shafts.then_some(&mut shafts),
            )?;
            return Ok(Self {
                orthogonal: Some(orthogonal),
                shafts,
            });
        }
        #[cfg(not(feature = "layout-shoal"))]
        let _ = (model, layout, typography, work);
        Ok(Self::default())
    }

    pub(crate) fn paint(&self) -> BlockSvgRoutes<'_> {
        #[cfg(feature = "layout-shoal")]
        {
            BlockSvgRoutes::new(self.orthogonal.as_deref().unwrap_or_default())
                .with_shafts(&self.shafts)
        }
        #[cfg(not(feature = "layout-shoal"))]
        {
            BlockSvgRoutes::empty()
        }
    }

    pub(crate) fn is_shoal(&self) -> bool {
        #[cfg(feature = "layout-shoal")]
        {
            self.orthogonal.is_some()
        }
        #[cfg(not(feature = "layout-shoal"))]
        {
            false
        }
    }
}
