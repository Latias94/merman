//! Renderer-side backend admission and Requirement provider bridges.

#[cfg(feature = "layout-shoal-flat")]
use crate::graph_layout::canonical::CanonicalRoutes;
use crate::layout_backend::GraphLayoutBackend;
#[cfg(test)]
use crate::resources::RenderResourcePolicy;
use crate::resources::{ModelComplexity, OperationWorkMeter};
use crate::{Result, text::TextMeasurer};
use merman_model::families::requirement::RequirementDiagramModel;
use merman_render_graph::requirement as graph;
#[cfg(test)]
use serde_json::Value;

pub(crate) use graph::RequirementPaintThemePlan;

#[cfg(all(test, feature = "layout-dagre"))]
mod native_theme;
#[cfg(feature = "layout-shoal-flat")]
mod shoal;

#[derive(Debug)]
pub(crate) struct RequirementPreparedArtifact {
    pub(crate) prepared: graph::RequirementPreparedArtifact,
    #[cfg(feature = "layout-shoal-flat")]
    canonical_routes: Option<Box<CanonicalRoutes>>,
}

impl RequirementPreparedArtifact {
    pub(crate) fn layout(&self) -> &crate::model::RequirementDiagramLayout {
        self.prepared.layout()
    }

    #[cfg(feature = "layout-shoal-flat")]
    pub(crate) fn canonical_routes(&self) -> Option<&CanonicalRoutes> {
        self.canonical_routes.as_deref()
    }
}

/// Lays out a Requirement model under the resource policy owned by the render operation.
#[cfg(test)]
pub(crate) fn layout_requirement_diagram_typed_with_resource_policy(
    model: &RequirementDiagramModel,
    effective_config: &Value,
    text_measurer: &dyn TextMeasurer,
    resource_limits: RenderResourcePolicy,
) -> Result<RequirementPreparedArtifact> {
    let work_meter = std::sync::Arc::new(OperationWorkMeter::new(resource_limits));
    let binding = graph::RequirementCssBinding::resolve(effective_config, None, None);
    let config = merman_model::MermaidConfig::from_value(effective_config.clone());
    layout_requirement_diagram_typed_with_work_meter_and_typography(
        model,
        &config,
        crate::layout_backend::resolve(
            crate::DiagramFamilyId::REQUIREMENT,
            "requirement",
            effective_config,
        )?,
        text_measurer,
        &binding,
        &work_meter,
        None,
    )
}

/// Lays out a Requirement model with renderer-owned inherited typography.
pub(crate) fn layout_requirement_diagram_typed_with_work_meter_and_typography(
    model: &RequirementDiagramModel,
    config: &merman_model::MermaidConfig,
    backend: GraphLayoutBackend,
    text_measurer: &dyn TextMeasurer,
    css_binding: &graph::RequirementCssBinding,
    work_meter: &std::sync::Arc<OperationWorkMeter>,
    execution: Option<&crate::LayoutExecution<'_>>,
) -> Result<RequirementPreparedArtifact> {
    work_meter
        .policy()
        .check_model_complexity(ModelComplexity::from_requirement(model))?;
    #[cfg(feature = "layout-shoal-flat")]
    if backend == GraphLayoutBackend::Shoal {
        return shoal::layout(
            model,
            config,
            text_measurer,
            css_binding,
            work_meter,
            execution,
        );
    }

    let request = graph::RequirementLayoutRequest {
        model,
        config,
        css_binding,
        measurer: text_measurer,
        work_meter,
        providers: crate::layout_backend::rootless_layout_providers(
            execution.map(|execution| execution.family.session()),
        ),
    };
    Ok(RequirementPreparedArtifact {
        prepared: graph::prepare_layout(backend, request)?,
        #[cfg(feature = "layout-shoal-flat")]
        canonical_routes: None,
    })
}
