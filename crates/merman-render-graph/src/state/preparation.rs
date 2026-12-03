//! Provider preparation and admission for State diagrams.

#[cfg(feature = "layout-layered")]
use super::layered::{self, StateLayeredError, StateLayeredPaint};
use super::{
    StateDiagramLayout, StateLabelSidecar, StateLabelSidecarBuilder, StateStylePlan,
    layout_input::state_layout_adapter_work,
};
#[cfg(feature = "layout-layered")]
use merman_model::OperationPhase;
use merman_model::{families::state::StateDiagramRenderModel, presentation::PresentationConfig};
#[cfg(feature = "layout-layered")]
use merman_render_core::Error;
#[cfg(feature = "layout-grid")]
use merman_render_core::graph_layout::mermaid_grid::GridPaint;
#[cfg(feature = "layout-elk")]
use merman_render_core::layout_backend::elk_operation_seed;
use merman_render_core::{
    Result,
    layout_backend::{GraphLayoutBackend, RootlessLayoutProviders},
    layout_work::OperationLayoutWorkControl,
    resources::OperationWorkMeter,
    text::TextMeasurer,
};
use merman_theme_contract::v2::{Color, FamilyTheme};
use std::sync::Arc;

/// State-owned route evidence. The facade can enable fewer providers than Graph.
#[derive(Debug)]
#[non_exhaustive]
pub enum StateRoutePlan {
    #[cfg(feature = "layout-dagre")]
    Dagre,
    #[cfg(feature = "layout-elk")]
    Elk,
    #[cfg(feature = "layout-grid")]
    Grid(GridPaint),
    #[cfg(feature = "layout-layered")]
    Layered(Arc<StateLayeredPaint>),
}

type PreparedState<Routes> = (
    StateDiagramLayout,
    Routes,
    StateLabelSidecar,
    StateStylePlan,
);

/// Operation inputs shared by the State providers.
pub struct StatePreparation<'a> {
    pub model: &'a StateDiagramRenderModel,
    pub config: &'a PresentationConfig,
    pub native_theme: Option<&'a FamilyTheme>,
    pub canvas_background: Option<Color>,
    pub measurer: &'a dyn TextMeasurer,
    pub work_meter: &'a Arc<OperationWorkMeter>,
}

impl StatePreparation<'_> {
    pub fn prepare_noncanonical(
        self,
        backend: GraphLayoutBackend,
        providers: RootlessLayoutProviders<'_>,
    ) -> Result<PreparedState<StateRoutePlan>> {
        #[cfg(feature = "layout-layered")]
        if backend == GraphLayoutBackend::Layered {
            return self.prepare_layered(providers);
        }
        self.prepare_non_layered(backend, providers)
    }

    #[cfg(feature = "layout-shoal")]
    pub fn prepare_canonical<Routes>(
        self,
        solve: impl FnOnce(
            &StateStylePlan,
            &StateLabelSidecarBuilder,
            &mut OperationLayoutWorkControl,
        ) -> Result<(StateDiagramLayout, Routes)>,
    ) -> Result<PreparedState<Routes>> {
        self.prepare_classic(GraphLayoutBackend::Shoal, solve)
    }

    #[cfg(feature = "layout-layered")]
    fn prepare_layered(
        &self,
        providers: RootlessLayoutProviders<'_>,
    ) -> Result<PreparedState<StateRoutePlan>> {
        let work = self.work_meter;
        let attempt = {
            let labels = StateLabelSidecarBuilder::default();
            let style = OperationLayoutWorkControl::scope(Arc::clone(work), |control| {
                self.admit(GraphLayoutBackend::Layered, control)?;
                control.with_direct_meter(|meter| {
                    self.resolve_style(GraphLayoutBackend::Layered, meter)
                })
            })?;
            layered::layout(
                self.model,
                self.config.as_config(),
                &style,
                self.measurer,
                &labels,
                work,
            )
            .map(|(layout, paint)| {
                (
                    layout,
                    StateRoutePlan::Layered(Arc::new(paint)),
                    labels.finish(),
                    style,
                )
            })
        };
        work.checkpoint(OperationPhase::Layout)?;
        match attempt {
            Ok(prepared) => Ok(prepared),
            Err(StateLayeredError::Host(error)) => Err(error),
            Err(error) if error.is_recoverable() => {
                let dagre = GraphLayoutBackend::Dagre;
                if !cfg!(feature = "layout-dagre") || !providers.can_retry_dagre() {
                    return Err(dagre.unavailable_for("stateDiagram"));
                }
                let (layout, _, labels, style) = self.prepare_non_layered(dagre, providers)?;
                work.checkpoint(OperationPhase::Layout)?;
                Ok((
                    layout,
                    StateRoutePlan::Layered(Arc::new(StateLayeredPaint::dagre_fallback())),
                    labels,
                    style,
                ))
            }
            Err(error) => Err(Error::InvalidModel {
                message: format!("State Layered layout failed: {error}"),
            }),
        }
    }

    fn prepare_non_layered(
        &self,
        backend: GraphLayoutBackend,
        providers: RootlessLayoutProviders<'_>,
    ) -> Result<PreparedState<StateRoutePlan>> {
        let available = match (backend, providers) {
            #[cfg(feature = "layout-grid")]
            (GraphLayoutBackend::Grid, _) => true,
            #[cfg(feature = "layout-dagre")]
            (GraphLayoutBackend::Dagre, providers) => providers.dagre,
            #[cfg(feature = "layout-elk")]
            (GraphLayoutBackend::Elk(_), providers) => providers.elk,
            _ => false,
        };
        if !available {
            return OperationLayoutWorkControl::scope(Arc::clone(self.work_meter), |work| {
                self.admit(backend, work)?;
                Err(backend.unavailable_for("stateDiagram"))
            });
        }
        self.prepare_classic(backend, |style, labels, work| {
            match (backend, providers, style, labels, work) {
                #[cfg(feature = "layout-grid")]
                (GraphLayoutBackend::Grid, _, style, labels, work) => {
                    work.with_direct_meter(|meter| {
                        super::grid::layout(
                            self.model,
                            self.config,
                            style,
                            self.measurer,
                            labels,
                            meter,
                        )
                        .map(|(layout, paint)| (layout, StateRoutePlan::Grid(paint)))
                    })
                }
                #[cfg(feature = "layout-dagre")]
                (GraphLayoutBackend::Dagre, providers, style, labels, work) if providers.dagre => {
                    super::dagre::layout(
                        self.model,
                        self.config,
                        style,
                        self.measurer,
                        Some(labels),
                        work,
                    )
                    .map(|layout| (layout, StateRoutePlan::Dagre))
                }
                #[cfg(feature = "layout-elk")]
                (GraphLayoutBackend::Elk(algorithm), providers, style, labels, work)
                    if providers.elk =>
                {
                    super::elk::layout(
                        self.model,
                        self.config,
                        algorithm.algorithm(),
                        style,
                        Some(labels),
                        self.measurer,
                        elk_operation_seed(providers.operation_context),
                        work,
                    )
                    .map(|layout| (layout, StateRoutePlan::Elk))
                }
                (backend, _, _, _, _) => Err(backend.unavailable_for("stateDiagram")),
            }
        })
    }

    fn prepare_classic<Routes>(
        &self,
        backend: GraphLayoutBackend,
        solve: impl FnOnce(
            &StateStylePlan,
            &StateLabelSidecarBuilder,
            &mut OperationLayoutWorkControl,
        ) -> Result<(StateDiagramLayout, Routes)>,
    ) -> Result<PreparedState<Routes>> {
        let labels = StateLabelSidecarBuilder::default();
        let (layout, routes, style) =
            OperationLayoutWorkControl::scope(Arc::clone(self.work_meter), |work| {
                self.admit(backend, work)?;
                let style = work.with_direct_meter(|meter| self.resolve_style(backend, meter))?;
                let (layout, routes) = solve(&style, &labels, work)?;
                Ok((layout, routes, style))
            })?;
        Ok((layout, routes, labels.finish(), style))
    }

    fn resolve_style(
        &self,
        backend: GraphLayoutBackend,
        work: &OperationWorkMeter,
    ) -> Result<StateStylePlan> {
        StateStylePlan::resolve_for_layout(
            self.model,
            self.config,
            backend,
            self.native_theme,
            self.canvas_background,
            Some(work),
        )
    }

    fn admit(
        &self,
        backend: GraphLayoutBackend,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<()> {
        let adapter_work = state_layout_adapter_work(self.model, work)?;
        work.charge_adapter(adapter_work)?;
        backend.validate_rootless_graph()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use merman_render_core::{
        Error, RenderCapability,
        layout_backend::ElkRootAlgorithm,
        resources::{RenderResourcePolicy, ResourceLimitId},
        text::DeterministicTextMeasurer,
    };

    #[test]
    fn state_provider_errors_follow_admission_and_respect_facade_availability() {
        const ADAPTER_WORK: usize = 16;
        let model = StateDiagramRenderModel {
            nodes: vec![
                serde_json::from_value(serde_json::json!({"id": "A", "shape": "rect"})).unwrap(),
            ],
            ..Default::default()
        };
        let config = PresentationConfig::default();
        let measurer = DeterministicTextMeasurer::default();
        let policy = RenderResourcePolicy::constrained();
        let providers = RootlessLayoutProviders {
            dagre: false,
            elk: false,
            allow_dagre_retry: false,
            operation_context: None,
        };
        let prepare = |backend, work_meter: &Arc<OperationWorkMeter>| {
            StatePreparation {
                model: &model,
                config: &config,
                native_theme: None,
                canvas_background: None,
                measurer: &measurer,
                work_meter,
            }
            .prepare_noncanonical(backend, providers)
        };

        for (backend, expected) in [
            (GraphLayoutBackend::Dagre, RenderCapability::LayoutDagre),
            (
                GraphLayoutBackend::Elk(ElkRootAlgorithm::Layered),
                RenderCapability::LayoutElk,
            ),
        ] {
            let work = Arc::new(OperationWorkMeter::new(policy));
            assert!(matches!(
                prepare(backend, &work),
                Err(Error::MissingCapability { capability, diagram_type })
                    if capability == expected && diagram_type == "stateDiagram"
            ));
            assert_eq!(work.used(), ADAPTER_WORK);
        }

        let rootless = GraphLayoutBackend::CoseBilkent;
        let work = Arc::new(OperationWorkMeter::new(policy));
        assert!(matches!(
            prepare(rootless, &work),
            Err(Error::InvalidModel { message })
                if message == "Root node is required for the cose-bilkent layout"
        ));
        assert_eq!(work.used(), ADAPTER_WORK);

        let cap = ADAPTER_WORK - 1;
        let work = Arc::new(OperationWorkMeter::new(
            policy
                .with_limit(ResourceLimitId::MaxLayoutWorkUnits, cap)
                .unwrap(),
        ));
        assert!(matches!(
            prepare(rootless, &work),
            Err(Error::ResourceLimitExceeded(error))
                if error.actual == ADAPTER_WORK && error.max == cap
        ));
        assert_eq!(work.used(), 0);
    }

    #[test]
    fn state_preparation_flushes_scoped_work_and_enforces_exact_off_by_one_budget() {
        let model = StateDiagramRenderModel {
            nodes: vec![
                serde_json::from_value(serde_json::json!({"id": "A", "shape": "rect"})).unwrap(),
                serde_json::from_value(serde_json::json!({"id": "B", "shape": "rect"})).unwrap(),
            ],
            edges: vec![
                serde_json::from_value(serde_json::json!({
                    "id": "e1",
                    "start": "A",
                    "end": "B",
                    "classes": "",
                    "label": ""
                }))
                .unwrap(),
            ],
            ..Default::default()
        };
        let config = PresentationConfig::default();
        let measurer = DeterministicTextMeasurer::default();
        let policy = RenderResourcePolicy::unbounded_for_trusted_input();

        #[cfg(feature = "layout-shoal")]
        {
            let empty_layout = || StateDiagramLayout {
                nodes: Vec::new(),
                edges: Vec::new(),
                clusters: Vec::new(),
                bounds: None,
                uses_elk_adapter_dom: false,
                elk_edge_paths: Default::default(),
            };

            let probe = Arc::new(OperationWorkMeter::new(policy));
            StatePreparation {
                model: &model,
                config: &config,
                native_theme: None,
                canvas_background: None,
                measurer: &measurer,
                work_meter: &probe,
            }
            .prepare_canonical(|_, _, work| {
                work.charge_adapter(1)?;
                Ok((empty_layout(), ()))
            })
            .unwrap();
            let exact = probe.used();
            assert!(exact > 1);

            let control = merman_model::OperationControl::new();
            let cancelled_meter = Arc::new(OperationWorkMeter::new_with_control(
                policy,
                control.clone(),
            ));
            let err = StatePreparation {
                model: &model,
                config: &config,
                native_theme: None,
                canvas_background: None,
                measurer: &measurer,
                work_meter: &cancelled_meter,
            }
            .prepare_canonical(|_, _, work| {
                work.charge_adapter(1)?;
                control.cancel();
                Ok((empty_layout(), ()))
            })
            .unwrap_err();
            assert!(matches!(err, Error::Cancelled(_)));

            let off_by_one = Arc::new(OperationWorkMeter::new(
                policy
                    .with_limit(ResourceLimitId::MaxLayoutWorkUnits, exact - 1)
                    .unwrap(),
            ));
            let err = StatePreparation {
                model: &model,
                config: &config,
                native_theme: None,
                canvas_background: None,
                measurer: &measurer,
                work_meter: &off_by_one,
            }
            .prepare_canonical(|_, _, work| {
                work.charge_adapter(1)?;
                Ok((empty_layout(), ()))
            })
            .unwrap_err();
            assert!(matches!(
                err,
                Error::ResourceLimitExceeded(limit)
                    if limit.limit == "max_layout_work_units" && limit.max == exact - 1
            ));
        }

        #[cfg(feature = "layout-grid")]
        {
            let providers = RootlessLayoutProviders {
                dagre: false,
                elk: false,
                allow_dagre_retry: false,
                operation_context: None,
            };
            let probe = Arc::new(OperationWorkMeter::new(policy));
            StatePreparation {
                model: &model,
                config: &config,
                native_theme: None,
                canvas_background: None,
                measurer: &measurer,
                work_meter: &probe,
            }
            .prepare_noncanonical(GraphLayoutBackend::Grid, providers)
            .unwrap();
            let exact = probe.used();
            assert!(exact > 1);

            let exact_meter = Arc::new(OperationWorkMeter::new(
                policy
                    .with_limit(ResourceLimitId::MaxLayoutWorkUnits, exact)
                    .unwrap(),
            ));
            StatePreparation {
                model: &model,
                config: &config,
                native_theme: None,
                canvas_background: None,
                measurer: &measurer,
                work_meter: &exact_meter,
            }
            .prepare_noncanonical(GraphLayoutBackend::Grid, providers)
            .unwrap();
            assert_eq!(exact_meter.used(), exact);

            let off_by_one = Arc::new(OperationWorkMeter::new(
                policy
                    .with_limit(ResourceLimitId::MaxLayoutWorkUnits, exact - 1)
                    .unwrap(),
            ));
            let err = StatePreparation {
                model: &model,
                config: &config,
                native_theme: None,
                canvas_background: None,
                measurer: &measurer,
                work_meter: &off_by_one,
            }
            .prepare_noncanonical(GraphLayoutBackend::Grid, providers)
            .unwrap_err();
            assert!(matches!(
                err,
                Error::ResourceLimitExceeded(limit)
                    if limit.limit == "max_layout_work_units" && limit.max == exact - 1
            ));
        }
    }
}
