//! Facade loader selection and shared backend hooks for Mindmap.

use merman_model::{
    families::mindmap::MindmapDiagramRenderModel, presentation::PresentationConfig,
};
use merman_render_core::text::html_label_layout::CreateTextLayoutPolicy;
pub(crate) use merman_render_graph::mindmap::MindmapPreparedArtifact;
use merman_render_graph::mindmap::{
    MindmapLayoutBackend, MindmapLayoutContext, prepare_mindmap_diagram_with_icons,
};

use crate::{LayoutExecution, Result, layout_backend::GraphLayoutBackend};

#[cfg(feature = "layout-shoal-flat")]
mod shoal;
#[cfg(test)]
mod tests;

pub(crate) fn prepare(
    model: &MindmapDiagramRenderModel,
    config: &PresentationConfig,
    execution: &LayoutExecution<'_>,
) -> Result<MindmapPreparedArtifact> {
    let selected = execution.layout_backend();
    let unavailable = || selected.unavailable_for("mindmap");
    #[cfg(feature = "layout-shoal-flat")]
    let run_shoal =
        |nodes: &mut [merman_render_core::LayoutNode],
         edge_indices: &[(usize, usize)],
         work: &mut merman_render_core::layout_work::OperationLayoutWorkControl| {
            shoal::layout(model, config, execution, nodes, edge_indices, work)
        };
    let backend = match selected {
        GraphLayoutBackend::TidyTree => MindmapLayoutBackend::TidyTree,
        #[cfg(feature = "layout-shoal-flat")]
        GraphLayoutBackend::Shoal => MindmapLayoutBackend::Shoal(&run_shoal),
        #[cfg(feature = "layout-grid")]
        GraphLayoutBackend::Grid => MindmapLayoutBackend::Grid,
        #[cfg(feature = "layout-layered")]
        GraphLayoutBackend::Layered => MindmapLayoutBackend::Layered {
            allow_dagre_retry: execution
                .family
                .session()
                .supports_capability(crate::RenderCapability::LayoutDagre),
        },
        GraphLayoutBackend::Swimlane => {
            #[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
            let outline_size = Some(merman_render_flow::swimlane::bpmn_outline_size as _);
            #[cfg(not(any(feature = "diagram-flowchart", feature = "diagram-swimlane")))]
            let outline_size = None;
            MindmapLayoutBackend::Swimlane(outline_size)
        }
        #[cfg(feature = "layout-dagre")]
        GraphLayoutBackend::Dagre => MindmapLayoutBackend::Dagre,
        #[cfg(feature = "layout-cytoscape")]
        GraphLayoutBackend::CoseBilkent => MindmapLayoutBackend::CoseBilkent,
        #[cfg(feature = "layout-elk")]
        GraphLayoutBackend::Elk(algorithm) => MindmapLayoutBackend::Elk {
            algorithm: algorithm.algorithm(),
            operation_seed: execution.elk_operation_seed(),
        },
        _ => MindmapLayoutBackend::Unavailable(&unavailable),
    };

    prepare_mindmap_diagram_with_icons(
        model,
        config,
        execution.native_family_theme(),
        MindmapLayoutContext {
            backend,
            text_measurer: execution.text_measurer(),
            math_renderer: execution.math_renderer(),
            // The HTML math fallback uses Mermaid's shared image sizing.
            create_text_layout: CreateTextLayoutPolicy::IntrinsicImages,
            work_meter: execution.family.session().work_meter(),
        },
        execution.family.session().icon_registry(),
    )
}
