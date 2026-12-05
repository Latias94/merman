//! Connects Class preparation to the render session and the Shoal bridge.

#[cfg(feature = "layout-shoal-flat")]
use crate::graph_layout::canonical::CanonicalRoutes;
#[cfg(feature = "layout-shoal-flat")]
use crate::layout_backend::GraphLayoutBackend;
use crate::{
    LayoutExecution, Result, layout_backend::rootless_layout_providers, model::ClassDiagramLayout,
};
use merman_model::presentation::PresentationConfig;
use merman_render_core::text::html_label_layout::CreateTextLayoutPolicy;
#[cfg(all(test, feature = "layout-shoal"))]
use merman_render_graph::class::ClassTextThemePlan;
pub(crate) use merman_render_graph::class::class_requires_math;
use merman_render_graph::class::{
    ClassDiagramModel, ClassPreparation, ClassRenderPlan, ClassRoutePlan,
};
#[cfg(feature = "layout-shoal-flat")]
use merman_render_graph::class::{ClassPreparedLabels, ClassRenderConfig, class_namespace_label};

#[cfg(feature = "layout-dagre")]
mod dagre;
#[cfg(feature = "layout-shoal-flat")]
mod measured;
#[cfg(feature = "layout-shoal-flat")]
mod shoal;

// Mermaid measures the interface rect after its shared label helper configures loaded images.
const INTERFACE_TEXT_LAYOUT: CreateTextLayoutPolicy = CreateTextLayoutPolicy::IntrinsicImages;

#[doc(hidden)]
#[cfg(feature = "layout-dagre")]
pub use dagre::debug_build_class_diagram_dagre_graph;

#[derive(Debug)]
pub(crate) enum ClassRoutes {
    Prepared(ClassRoutePlan),
    #[cfg(feature = "layout-shoal-flat")]
    Canonical(Box<CanonicalRoutes>),
}

#[cfg(feature = "layout-shoal-flat")]
impl ClassRoutes {
    pub(crate) fn placement(&self) -> Option<&crate::layout_frame::GraphPlacement> {
        match self {
            Self::Prepared(_) => None,
            Self::Canonical(routes) => Some(&routes.placement),
        }
    }
}

pub(crate) fn prepare_class_diagram(
    model: &ClassDiagramModel,
    config: &PresentationConfig,
    execution: &LayoutExecution<'_>,
) -> Result<(ClassDiagramLayout, ClassRoutes, ClassRenderPlan)> {
    let backend = execution.layout_backend();
    let session = execution.family.session();
    let preparation = ClassPreparation {
        model,
        config,
        native_theme: execution.native_family_theme(),
        canvas_background: session.canvas_background(),
        measurer: execution.text_measurer(),
        math_renderer: execution.math_renderer(),
        interface_text_layout: INTERFACE_TEXT_LAYOUT,
        work_meter: session.work_meter(),
    };
    #[cfg(feature = "layout-shoal-flat")]
    if backend == GraphLayoutBackend::Shoal {
        return preparation
            .prepare_canonical(|render, visual, work| {
                shoal::layout(model, config, execution, render, visual, work)
            })
            .map(|(layout, routes, plan)| {
                (layout, ClassRoutes::Canonical(Box::new(routes)), plan)
            });
    }
    preparation
        .prepare_noncanonical(backend, rootless_layout_providers(Some(session)))
        .map(|(layout, routes, plan)| (layout, ClassRoutes::Prepared(routes), plan))
}

#[cfg(all(test, feature = "layout-dagre"))]
mod native_theme;
#[cfg(all(test, feature = "layout-dagre"))]
mod tests;
