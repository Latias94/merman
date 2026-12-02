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

        OperationLayoutWorkControl::scope(Arc::clone(&self.work_meter), |work| {
            let measured = self.measure_for(backend, work)?;
            match (backend, providers, measured) {
                #[cfg(feature = "layout-dagre")]
                (GraphLayoutBackend::Dagre, providers, measured) if providers.dagre => {
                    let prepared =
                        super::prepare_dagre(self.model, self.config.as_value(), measured, work)?;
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
                (GraphLayoutBackend::Elk(algorithm), providers, measured) if providers.elk => {
                    super::elk::prepare(
                        self.model,
                        self.config.as_value(),
                        measured,
                        work,
                        algorithm.algorithm(),
                        merman_render_core::layout_backend::elk_operation_seed(
                            providers.operation_context,
                        ),
                    )
                }
                (backend, _, _) => Err(backend.unavailable_for(diagram_type)),
            }
        })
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
        OperationLayoutWorkControl::scope(Arc::clone(&self.work_meter), |work| {
            let measured = self.measure_for(GraphLayoutBackend::Shoal, work)?;
            let (layout, labels, routes) = solve(model, config, &measured, work)?;
            Ok((
                UsecasePrepared::new(measured, layout, Default::default(), false),
                labels,
                routes,
            ))
        })
    }

    fn measure_for(
        &self,
        backend: GraphLayoutBackend,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<UsecaseMeasured> {
        let mut css = resolve_css(self.config, self.native_theme, self.canvas_background);
        css.source_css_cascade |= backend == GraphLayoutBackend::Shoal;
        let measured = prepare_usecase_measurements(
            self.model,
            self.config,
            css,
            self.measurer,
            self.math_renderer,
            work,
        )?;
        backend.validate_rootless_graph()?;
        Ok(measured)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::presentation_config;
    use merman_model::{
        OperationControl,
        families::usecase::{UsecaseNode, UsecaseNodeKind},
    };
    use merman_render_core::{
        Error,
        resources::{RenderResourcePolicy, ResourceLimitId},
        text::DeterministicTextMeasurer,
    };

    fn single_node_model() -> UsecaseDiagramModel {
        UsecaseDiagramModel {
            direction: "LR".into(),
            nodes: vec![UsecaseNode {
                id: "A".into(),
                label: "A".into(),
                kind: UsecaseNodeKind::UseCaseEllipse,
                parent_id: None,
                label_type: Default::default(),
                actor_type: Default::default(),
                icon: None,
                business: false,
                stereotype: None,
                classes: Vec::new(),
                styles: Vec::new(),
            }],
            boundaries: Vec::new(),
            relationships: Vec::new(),
            notes: Vec::new(),
            json_nodes: Vec::new(),
            class_defs: Vec::new(),
            title: None,
            acc_title: None,
            acc_description: None,
        }
    }

    #[cfg(feature = "layout-shoal")]
    #[test]
    fn usecase_prepare_canonical_propagates_trailing_buffered_work_and_cancellation() {
        let model = single_node_model();
        let config = presentation_config(serde_json::json!({"htmlLabels": true}));
        let measurer = DeterministicTextMeasurer::default();
        let policy = RenderResourcePolicy::unbounded_for_trusted_input();

        let probe = Arc::new(OperationWorkMeter::new(policy));
        UsecasePreparation {
            model: &model,
            config: &config,
            native_theme: None,
            canvas_background: None,
            measurer: &measurer,
            math_renderer: None,
            work_meter: Arc::clone(&probe),
        }
        .prepare_canonical(|_, _, _, work| {
            work.charge_adapter(1)?;
            Ok((
                UsecaseDiagramLayout {
                    nodes: Vec::new(),
                    edges: Vec::new(),
                    bounds: None,
                },
                (),
                (),
            ))
        })
        .unwrap();
        let exact = probe.used();
        assert!(exact > 0);

        // Trailing buffered 1-unit charge followed by cancellation must reject on scope finish.
        let control = OperationControl::new();
        let cancelled_meter = Arc::new(OperationWorkMeter::new_with_control(
            policy,
            control.clone(),
        ));
        let err = UsecasePreparation {
            model: &model,
            config: &config,
            native_theme: None,
            canvas_background: None,
            measurer: &measurer,
            math_renderer: None,
            work_meter: Arc::clone(&cancelled_meter),
        }
        .prepare_canonical(|_, _, _, work| {
            work.charge_adapter(1)?;
            control.cancel();
            Ok((
                UsecaseDiagramLayout {
                    nodes: Vec::new(),
                    edges: Vec::new(),
                    bounds: None,
                },
                (),
                (),
            ))
        })
        .unwrap_err();
        assert!(matches!(err, Error::Cancelled(_)));

        // Off-by-1 ceiling rejects trailing buffered work.
        let off_by_one = Arc::new(OperationWorkMeter::new(
            policy
                .with_limit(ResourceLimitId::MaxLayoutWorkUnits, exact - 1)
                .unwrap(),
        ));
        let err = UsecasePreparation {
            model: &model,
            config: &config,
            native_theme: None,
            canvas_background: None,
            measurer: &measurer,
            math_renderer: None,
            work_meter: Arc::clone(&off_by_one),
        }
        .prepare_canonical(|_, _, _, work| {
            work.charge_adapter(1)?;
            Ok((
                UsecaseDiagramLayout {
                    nodes: Vec::new(),
                    edges: Vec::new(),
                    bounds: None,
                },
                (),
                (),
            ))
        })
        .unwrap_err();
        assert!(matches!(
            err,
            Error::ResourceLimitExceeded(limit)
                if limit.limit == "max_layout_work_units" && limit.max == exact - 1
        ));
    }

    #[cfg(feature = "layout-dagre")]
    #[test]
    fn usecase_prepare_noncanonical_dagre_rejects_at_exact_off_by_one_ceiling() {
        let model = single_node_model();
        let config = presentation_config(serde_json::json!({"htmlLabels": true}));
        let measurer = DeterministicTextMeasurer::default();
        let policy = RenderResourcePolicy::unbounded_for_trusted_input();
        let providers = RootlessLayoutProviders {
            dagre: true,
            elk: false,
            allow_dagre_retry: false,
            operation_context: None,
        };

        let probe = Arc::new(OperationWorkMeter::new(policy));
        UsecasePreparation {
            model: &model,
            config: &config,
            native_theme: None,
            canvas_background: None,
            measurer: &measurer,
            math_renderer: None,
            work_meter: Arc::clone(&probe),
        }
        .prepare_noncanonical(GraphLayoutBackend::Dagre, "usecase", providers)
        .unwrap();
        let exact = probe.used();
        assert!(exact > 1);

        let exact_meter = Arc::new(OperationWorkMeter::new(
            policy
                .with_limit(ResourceLimitId::MaxLayoutWorkUnits, exact)
                .unwrap(),
        ));
        UsecasePreparation {
            model: &model,
            config: &config,
            native_theme: None,
            canvas_background: None,
            measurer: &measurer,
            math_renderer: None,
            work_meter: Arc::clone(&exact_meter),
        }
        .prepare_noncanonical(GraphLayoutBackend::Dagre, "usecase", providers)
        .unwrap();
        assert_eq!(exact_meter.used(), exact);

        let off_by_one = Arc::new(OperationWorkMeter::new(
            policy
                .with_limit(ResourceLimitId::MaxLayoutWorkUnits, exact - 1)
                .unwrap(),
        ));
        let err = UsecasePreparation {
            model: &model,
            config: &config,
            native_theme: None,
            canvas_background: None,
            measurer: &measurer,
            math_renderer: None,
            work_meter: Arc::clone(&off_by_one),
        }
        .prepare_noncanonical(GraphLayoutBackend::Dagre, "usecase", providers)
        .unwrap_err();
        assert!(matches!(
            err,
            Error::ResourceLimitExceeded(limit)
                if limit.limit == "max_layout_work_units" && limit.max == exact - 1
        ));
    }
}
