//! Selects a Usecase backend and pairs prepared graph data with its terminal routes.

#[cfg(feature = "layout-shoal-flat")]
use crate::graph_layout::canonical::CanonicalRoutes;
#[cfg(feature = "layout-shoal-flat")]
use crate::layout_backend::GraphLayoutBackend;
use crate::{LayoutExecution, Result};
use merman_model::{families::usecase::UsecaseDiagramModel, presentation::PresentationConfig};
use merman_render_graph::usecase::{UsecasePreparation, UsecasePrepared};

pub use merman_render_graph::usecase::UsecaseDiagramLayout;
#[cfg(feature = "layout-shoal-flat")]
pub(crate) use merman_render_graph::usecase::actor;
pub(crate) use merman_render_graph::usecase::requires_math;
#[cfg(feature = "layout-shoal-flat")]
use merman_render_graph::usecase::{UsecaseCanonicalSvg, UsecaseEdgePainter};

#[cfg(feature = "layout-shoal-flat")]
mod shoal;

#[derive(Debug)]
pub(crate) struct UsecasePreparedArtifact {
    pub(crate) prepared: UsecasePrepared,
    pub(crate) math_evidence: crate::math::PreparedMathEvidenceLease,
    #[cfg(feature = "layout-shoal-flat")]
    canonical: Option<UsecaseCanonicalArtifact>,
}

#[cfg(feature = "layout-shoal-flat")]
#[derive(Debug)]
struct UsecaseCanonicalArtifact {
    routes: Box<CanonicalRoutes>,
    labels: shoal::UsecaseCanonicalLayout,
}

impl UsecasePreparedArtifact {
    pub(crate) fn layout(&self) -> &UsecaseDiagramLayout {
        self.prepared.layout()
    }

    #[cfg(feature = "layout-shoal-flat")]
    pub(crate) fn canonical_routes(&self) -> Option<&CanonicalRoutes> {
        self.canonical
            .as_ref()
            .map(|canonical| canonical.routes.as_ref())
    }

    #[cfg(feature = "layout-shoal-flat")]
    pub(crate) fn canonical_svg<'a>(
        &'a self,
        paint_edges: &'a UsecaseEdgePainter<'a>,
    ) -> Option<UsecaseCanonicalSvg<'a>> {
        self.canonical
            .as_ref()
            .map(|canonical| UsecaseCanonicalSvg {
                titles: &canonical.labels.titles,
                boundary_order: &canonical.labels.boundary_order,
                panel_captions: &canonical.labels.panel_captions,
                paint_edges,
            })
    }
}

pub(crate) fn prepare_usecase_diagram(
    model: &UsecaseDiagramModel,
    effective_config: &PresentationConfig,
    execution: &LayoutExecution<'_>,
) -> Result<UsecasePreparedArtifact> {
    let backend = execution.layout_backend();
    let session = execution.family.session();
    let preparation = UsecasePreparation {
        model,
        config: effective_config,
        native_theme: execution.native_family_theme(),
        canvas_background: session.canvas_background(),
        measurer: execution.text_measurer(),
        math_renderer: execution.math_renderer(),
        work_meter: execution.work_meter(),
    };
    #[cfg(feature = "layout-shoal-flat")]
    if backend == GraphLayoutBackend::Shoal {
        let (prepared, labels, routes) =
            preparation.prepare_canonical(|model, config, measured, work| {
                shoal::layout(model, config, measured, Some(execution), work)
            })?;
        let math_evidence = prepared_math(&prepared, execution)?;
        return Ok(UsecasePreparedArtifact {
            prepared,
            math_evidence,
            canonical: Some(UsecaseCanonicalArtifact {
                routes: Box::new(routes),
                labels,
            }),
        });
    }

    let prepared = preparation.prepare_noncanonical(
        backend,
        execution.family_id().as_str(),
        crate::layout_backend::rootless_layout_providers(Some(session)),
    )?;
    let math_evidence = prepared_math(&prepared, execution)?;
    Ok(UsecasePreparedArtifact {
        prepared,
        math_evidence,
        #[cfg(feature = "layout-shoal-flat")]
        canonical: None,
    })
}

fn prepared_math(
    prepared: &UsecasePrepared,
    execution: &LayoutExecution<'_>,
) -> Result<crate::math::PreparedMathEvidenceLease> {
    if execution.math_renderer().is_some() {
        prepared.prepared_math_evidence(&execution.work_meter())
    } else {
        Ok(crate::math::PreparedMathEvidenceLease::default())
    }
}

#[cfg(all(test, feature = "layout-dagre"))]
mod tests;
