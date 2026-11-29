//! Provider preparation for measured Requirement diagrams.

use super::{RequirementCssBinding, RequirementPreparedArtifact, requirement_layout_work_units};
use merman_model::{MermaidConfig, families::requirement::RequirementDiagramModel};
#[cfg(any(feature = "layout-dagre", feature = "layout-elk"))]
use merman_render_core::layout_work::OperationLayoutWorkControl;
use merman_render_core::{
    Result,
    layout_backend::{GraphLayoutBackend, RootlessLayoutProviders},
    resources::OperationWorkMeter,
    text::TextMeasurer,
};
use std::sync::Arc;

pub struct RequirementLayoutRequest<'a> {
    pub model: &'a RequirementDiagramModel,
    pub config: &'a MermaidConfig,
    pub css_binding: &'a RequirementCssBinding,
    pub measurer: &'a dyn TextMeasurer,
    pub work_meter: &'a Arc<OperationWorkMeter>,
    pub providers: RootlessLayoutProviders<'a>,
}

/// Prepares the selected non-Shoal provider after model admission.
pub fn prepare_layout(
    backend: GraphLayoutBackend,
    request: RequirementLayoutRequest<'_>,
) -> Result<RequirementPreparedArtifact> {
    let model = request.model;
    let work_meter = request.work_meter;
    #[cfg(any(
        feature = "layout-dagre",
        feature = "layout-elk",
        feature = "layout-grid",
        feature = "layout-layered"
    ))]
    let settings = &request.css_binding.layout;

    #[cfg(feature = "layout-grid")]
    if backend == GraphLayoutBackend::Grid {
        return super::grid::layout(
            model,
            request.config,
            settings,
            request.measurer,
            work_meter,
        );
    }
    #[cfg(feature = "layout-layered")]
    if backend == GraphLayoutBackend::Layered {
        return super::layered::layout(
            model,
            request.config,
            settings,
            request.measurer,
            request.providers.can_retry_dagre(),
            work_meter,
        );
    }
    if backend == GraphLayoutBackend::Shoal {
        return Err(backend.unavailable_for("requirement"));
    }
    work_meter.charge(requirement_layout_work_units(model))?;
    backend.validate_rootless_graph()?;
    #[cfg(any(feature = "layout-dagre", feature = "layout-elk"))]
    {
        let providers = request.providers;
        if !(cfg!(feature = "layout-dagre") && providers.dagre
            || cfg!(feature = "layout-elk") && providers.elk)
        {
            return Err(backend.unavailable_for("requirement"));
        }
        let mut work = OperationLayoutWorkControl::new(Arc::clone(work_meter));
        let measured = super::measure_requirement(
            model,
            request.config,
            request.measurer,
            settings,
            work_meter,
        )?;
        match backend {
            #[cfg(feature = "layout-elk")]
            GraphLayoutBackend::Elk(algorithm) if providers.elk => super::elk::layout(
                &model.relationships,
                measured,
                request.config.as_value(),
                request.measurer,
                algorithm.algorithm(),
                merman_render_core::layout_backend::elk_operation_seed(providers.operation_context),
                &mut work,
            ),
            #[cfg(feature = "layout-dagre")]
            GraphLayoutBackend::Dagre if providers.dagre => super::dagre::layout(
                &model.relationships,
                measured,
                settings,
                request.measurer,
                &mut work,
            ),
            _ => Err(backend.unavailable_for("requirement")),
        }
    }
    #[cfg(not(any(feature = "layout-dagre", feature = "layout-elk")))]
    Err(backend.unavailable_for("requirement"))
}
