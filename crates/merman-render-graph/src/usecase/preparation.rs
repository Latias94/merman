//! Usecase provider admission and preparation.

#[cfg(feature = "layout-shoal")]
use super::UsecaseDiagramLayout;
use super::{UsecaseMeasured, UsecasePrepared, prepare_usecase_measurements, resolve_css};
use merman_model::{
    OperationPhase, families::usecase::UsecaseDiagramModel, presentation::PresentationConfig,
};
#[cfg(feature = "layout-layered")]
use merman_render_core::Error;
use merman_render_core::{
    Result,
    layout_backend::{GraphLayoutBackend, RootlessLayoutProviders},
    layout_work::OperationLayoutWorkControl,
    math::MathRenderer,
    resources::OperationWorkMeter,
    text::TextMeasurer,
};
use merman_theme_contract::v2::{Color, FamilyTheme};
use std::sync::Arc;

/// Operation inputs shared by the Usecase providers.
pub struct UsecasePreparation<'a> {
    pub model: &'a UsecaseDiagramModel,
    pub config: &'a PresentationConfig,
    pub native_theme: Option<&'a FamilyTheme>,
    pub canvas_background: Option<Color>,
    pub measurer: &'a dyn TextMeasurer,
    pub math_renderer: Option<&'a (dyn MathRenderer + Send + Sync)>,
    pub work_meter: Arc<OperationWorkMeter>,
}

impl UsecasePreparation<'_> {
    pub fn prepare_noncanonical(
        self,
        backend: GraphLayoutBackend,
        diagram_type: &str,
        providers: RootlessLayoutProviders<'_>,
    ) -> Result<UsecasePrepared> {
        self.work_meter.checkpoint(OperationPhase::Layout)?;
        #[cfg(feature = "layout-grid")]
        if backend == GraphLayoutBackend::Grid {
            return super::grid::prepare(
                self.model,
                self.config,
                self.native_theme,
                self.canvas_background,
                self.measurer,
                self.math_renderer,
                &self.work_meter,
            );
        }

        #[cfg(feature = "layout-layered")]
        let dagre_retry = if backend == GraphLayoutBackend::Layered {
            match super::layered::prepare(
                self.model,
                self.config,
                self.native_theme,
                self.canvas_background,
                self.measurer,
                self.math_renderer,
                &self.work_meter,
            ) {
                Ok(prepared) => return Ok(prepared),
                Err(super::layered::UsecaseLayeredError::Host(error)) => return Err(error),
                Err(error) if error.is_recoverable() => {
                    self.work_meter.checkpoint(OperationPhase::Layout)?;
                    if !cfg!(feature = "layout-dagre") || !providers.can_retry_dagre() {
                        return Err(GraphLayoutBackend::Dagre.unavailable_for("usecase"));
                    }
                    true
                }
                Err(error) => {
                    return Err(Error::InvalidModel {
                        message: error.to_string(),
                    });
                }
            }
        } else {
            false
        };
        #[cfg(feature = "layout-layered")]
        let backend = if dagre_retry {
            GraphLayoutBackend::Dagre
        } else {
            backend
        };

        let model = self.model;
        let config = self.config.as_value();
        let (work, measured) = self.measure_for(backend)?;
        match (backend, model, config, measured, work, providers) {
            #[cfg(feature = "layout-dagre")]
            (GraphLayoutBackend::Dagre, model, config, measured, mut work, providers)
                if providers.dagre =>
            {
                let prepared = super::prepare_dagre(model, config, measured, &mut work)?;
                #[cfg(feature = "layout-layered")]
                let prepared = {
                    let mut prepared = prepared;
                    if dagre_retry {
                        prepared.mark_layered_dagre_fallback();
                    }
                    prepared
                };
                Ok(prepared)
            }
            #[cfg(feature = "layout-elk")]
            (GraphLayoutBackend::Elk(algorithm), model, config, measured, mut work, providers)
                if providers.elk =>
            {
                super::elk::prepare(
                    model,
                    config,
                    measured,
                    &mut work,
                    algorithm.algorithm(),
                    merman_render_core::layout_backend::elk_operation_seed(
                        providers.operation_context,
                    ),
                )
            }
            (backend, _, _, _, _, _) => Err(backend.unavailable_for(diagram_type)),
        }
    }

    #[cfg(feature = "layout-shoal")]
    pub fn prepare_canonical<Labels, Routes>(
        self,
        solve: impl FnOnce(
            &UsecaseDiagramModel,
            &serde_json::Value,
            &UsecaseMeasured,
            &mut OperationLayoutWorkControl,
        ) -> Result<(UsecaseDiagramLayout, Labels, Routes)>,
    ) -> Result<(UsecasePrepared, Labels, Routes)> {
        self.work_meter.checkpoint(OperationPhase::Layout)?;
        let model = self.model;
        let config = self.config.as_value();
        let (mut work, measured) = self.measure_for(GraphLayoutBackend::Shoal)?;
        let (layout, labels, routes) = solve(model, config, &measured, &mut work)?;
        Ok((
            UsecasePrepared::new(measured, layout, Default::default(), false),
            labels,
            routes,
        ))
    }

    fn measure_for(
        self,
        backend: GraphLayoutBackend,
    ) -> Result<(OperationLayoutWorkControl, UsecaseMeasured)> {
        let mut work = OperationLayoutWorkControl::new(self.work_meter);
        let mut css = resolve_css(self.config, self.native_theme, self.canvas_background);
        css.source_css_cascade |= backend == GraphLayoutBackend::Shoal;
        let measured = prepare_usecase_measurements(
            self.model,
            self.config,
            css,
            self.measurer,
            self.math_renderer,
            &mut work,
        )?;
        backend.validate_rootless_graph()?;
        Ok((work, measured))
    }
}
