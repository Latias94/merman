use std::{collections::HashSet, sync::Arc};

#[cfg(feature = "layout-layered")]
use merman_model::OperationPhase;
use merman_model::{families::er::ErDiagramModel, presentation::PresentationConfig};
#[cfg(feature = "layout-elk")]
use merman_render_core::layout_backend::elk_operation_seed;
use merman_render_core::{
    Error, Result,
    config::{FontFamilyPolicy, ResolvedRootConfig},
    layout_backend::{GraphLayoutBackend, RootlessLayoutProviders},
    layout_work::OperationLayoutWorkControl,
    resources::OperationWorkMeter,
    text::TextMeasurer,
};
use merman_theme_contract::v2::{Color, FamilyTheme};

#[cfg(feature = "layout-layered")]
use super::layered::{self, ErLayeredError, ErLayeredLabels, ErLayeredPaint};
use super::{
    ErConfigView, ErDiagramLayout, ErEntityThemePlan, ErLayoutSettings, ErNativeStyle,
    ErPreparedLabels, ErRoutePlan,
};

type PreparedEr<Routes> = (ErDiagramLayout, Routes, ErEntityThemePlan);

/// Operation inputs shared by the ER providers.
pub struct ErPreparation<'a> {
    pub model: &'a ErDiagramModel,
    pub config: &'a PresentationConfig,
    pub native_theme: Option<&'a FamilyTheme>,
    pub canvas_background: Option<Color>,
    pub measurer: &'a dyn TextMeasurer,
    pub work_meter: &'a Arc<OperationWorkMeter>,
}

impl ErPreparation<'_> {
    pub fn prepare_noncanonical(
        self,
        backend: GraphLayoutBackend,
        providers: RootlessLayoutProviders<'_>,
    ) -> Result<PreparedEr<ErRoutePlan>> {
        self.prepare(backend, |settings| {
            #[cfg(feature = "layout-layered")]
            if backend == GraphLayoutBackend::Layered {
                return self.prepare_layered(providers, settings);
            }
            self.prepare_non_layered(backend, providers, settings)
        })
    }

    #[cfg(feature = "layout-shoal")]
    pub fn prepare_canonical<Routes>(
        self,
        solve: impl FnOnce(
            &ErLayoutSettings,
            Arc<ErPreparedLabels>,
            &mut OperationLayoutWorkControl,
        ) -> Result<(ErDiagramLayout, Routes)>,
    ) -> Result<PreparedEr<Routes>> {
        let backend = GraphLayoutBackend::Shoal;
        self.prepare(backend, |settings| {
            OperationLayoutWorkControl::scope(Arc::clone(self.work_meter), |work| {
                self.admit(work)?;
                let labels =
                    work.with_direct_meter(|meter| self.prepare_labels(backend, &settings, meter))?;
                solve(&settings, labels, work)
            })
        })
    }

    fn prepare<Routes>(
        &self,
        backend: GraphLayoutBackend,
        solve: impl FnOnce(ErLayoutSettings) -> Result<(ErDiagramLayout, Routes)>,
    ) -> Result<PreparedEr<Routes>> {
        let root = ResolvedRootConfig::from_presentation(self.config);
        let native = self
            .native_theme
            .map(|theme| ErNativeStyle::resolve(theme, self.config, self.canvas_background));
        let font_family = root.font_family_css(FontFamilyPolicy::ThemeThenRoot);
        let config = ErConfigView::with_root(self.config, &root);
        let relationship_html_labels =
            config.relationship_html_labels(backend == GraphLayoutBackend::Swimlane);
        let settings = config.layout_settings_with_native_style(
            &self.model.direction,
            Some(font_family),
            native.as_ref(),
            relationship_html_labels,
        );
        let (layout, routes) = solve(settings)?;
        let entity_theme = ErEntityThemePlan::resolve(
            self.config,
            self.native_theme.zip(native),
            relationship_html_labels,
            self.model,
            layout.svg_layout(),
            self.work_meter,
        )?;
        Ok((layout, routes, entity_theme))
    }

    #[cfg(feature = "layout-layered")]
    fn prepare_layered(
        &self,
        providers: RootlessLayoutProviders<'_>,
        settings: ErLayoutSettings,
    ) -> Result<(ErDiagramLayout, ErRoutePlan)> {
        OperationLayoutWorkControl::scope(Arc::clone(self.work_meter), |work| self.admit(work))?;
        let config = self.config.as_config();
        let attempt = (|| {
            let labels = ErLayeredLabels::prepare_with_cascade(
                self.model,
                config,
                self.measurer,
                &settings,
                self.native_theme.is_some(),
                self.work_meter,
            )?;
            let layout = layered::layout(self.model, config, &settings, &labels, self.work_meter)?;
            Ok::<_, ErLayeredError>((
                ErDiagramLayout {
                    nodes: layout.nodes,
                    edges: layout.edges,
                    render_edges: Vec::new(),
                    swimlane: None,
                    clusters: layout.clusters,
                    bounds: layout.bounds,
                    prepared_labels: labels.into_labels(),
                },
                ErRoutePlan::Layered(Arc::new(layout.paint)),
            ))
        })();
        self.work_meter.checkpoint(OperationPhase::Layout)?;
        match attempt {
            Ok(prepared) => Ok(prepared),
            Err(ErLayeredError::Host(error)) => Err(error),
            Err(error) if error.is_recoverable() => {
                let dagre = GraphLayoutBackend::Dagre;
                if !cfg!(feature = "layout-dagre") || !providers.can_retry_dagre() {
                    return Err(dagre.unavailable_for("er"));
                }
                let (layout, _) = self.prepare_non_layered(dagre, providers, settings)?;
                Ok((
                    layout,
                    ErRoutePlan::Layered(Arc::new(ErLayeredPaint::dagre_fallback())),
                ))
            }
            Err(error) => Err(Error::InvalidModel {
                message: format!("ER Layered layout failed: {error}"),
            }),
        }
    }

    fn prepare_non_layered(
        &self,
        backend: GraphLayoutBackend,
        providers: RootlessLayoutProviders<'_>,
        settings: ErLayoutSettings,
    ) -> Result<(ErDiagramLayout, ErRoutePlan)> {
        OperationLayoutWorkControl::scope(Arc::clone(self.work_meter), |work| {
            self.admit(work)?;
            let prepared_labels =
                work.with_direct_meter(|meter| self.prepare_labels(backend, &settings, meter))?;
            let config = self.config.as_config();
            match (backend, providers) {
                #[cfg(feature = "layout-grid")]
                (GraphLayoutBackend::Grid, _) => work.with_direct_meter(|meter| {
                    let layout = super::grid::layout(
                        self.model,
                        config,
                        self.measurer,
                        &settings,
                        &prepared_labels,
                        meter,
                    )?;
                    Ok((
                        ErDiagramLayout {
                            nodes: layout.nodes,
                            edges: layout.edges,
                            render_edges: Vec::new(),
                            swimlane: None,
                            clusters: layout.clusters,
                            bounds: layout.bounds,
                            prepared_labels,
                        },
                        ErRoutePlan::Grid(layout.paint),
                    ))
                }),
                #[cfg(feature = "layout-dagre")]
                (GraphLayoutBackend::Dagre, providers) if providers.dagre => {
                    let layout = super::dagre::layout(
                        self.model,
                        self.measurer,
                        settings,
                        &prepared_labels,
                        work,
                    )?;
                    Ok((
                        ErDiagramLayout {
                            nodes: layout.nodes,
                            edges: layout.edges,
                            render_edges: layout.render_edges,
                            swimlane: None,
                            clusters: layout.clusters,
                            bounds: layout.bounds,
                            prepared_labels,
                        },
                        ErRoutePlan::Dagre,
                    ))
                }
                (GraphLayoutBackend::Swimlane, _) => work.with_direct_meter(|meter| {
                    super::swimlane_layout::layout(
                        self.model,
                        config,
                        self.measurer,
                        &settings,
                        prepared_labels,
                        Arc::clone(meter),
                    )
                    .map(|layout| (layout, ErRoutePlan::Swimlane))
                }),
                #[cfg(feature = "layout-elk")]
                (GraphLayoutBackend::Elk(algorithm), providers) if providers.elk => {
                    let layout = super::elk::layout(
                        self.model,
                        config,
                        algorithm.algorithm(),
                        self.measurer,
                        settings,
                        &prepared_labels,
                        elk_operation_seed(providers.operation_context),
                        work,
                    )?;
                    Ok((
                        ErDiagramLayout {
                            nodes: layout.nodes,
                            // ELK's canonical edges already form the SVG-facing projection.
                            render_edges: Vec::new(),
                            swimlane: None,
                            edges: layout.edges,
                            clusters: layout.clusters,
                            bounds: layout.bounds,
                            prepared_labels,
                        },
                        ErRoutePlan::Elk,
                    ))
                }
                (backend, _) => Err(backend.unavailable_for("er")),
            }
        })
    }

    fn prepare_labels(
        &self,
        backend: GraphLayoutBackend,
        settings: &ErLayoutSettings,
        work_meter: &Arc<OperationWorkMeter>,
    ) -> Result<Arc<ErPreparedLabels>> {
        validate_er_relationship_endpoints(self.model)?;
        let config = self.config.as_config();
        let css_cascade = backend == GraphLayoutBackend::Shoal || self.native_theme.is_some();
        #[cfg(feature = "layout-grid")]
        if backend == GraphLayoutBackend::Grid {
            return ErPreparedLabels::prepare_for_grid_with_cascade(
                self.model,
                self.measurer,
                (settings, css_cascade),
                config,
                work_meter,
            )
            .map(Arc::new);
        }
        let labels = Arc::new(ErPreparedLabels::prepare_for_layout_with_cascade(
            self.model,
            self.measurer,
            (settings, css_cascade),
            config,
            backend == GraphLayoutBackend::Swimlane,
            work_meter,
        )?);
        backend.validate_rootless_graph()?;
        Ok(labels)
    }

    fn admit(&self, work: &mut OperationLayoutWorkControl) -> Result<()> {
        let adapter_work = er_layout_adapter_work(self.model, work)?;
        work.charge_adapter(adapter_work)
    }
}

fn validate_er_relationship_endpoints(model: &ErDiagramModel) -> Result<()> {
    let mut node_ids: HashSet<&str> = model
        .entities
        .values()
        .map(|entity| entity.id.as_str())
        .collect();
    node_ids.extend(model.subgraphs.iter().map(|subgraph| subgraph.id.as_str()));
    for relationship in &model.relationships {
        // The render model indexes entities by source name, while relationships store the
        // renderer-facing generated `entity-*` ids.  Validate against the entity values rather
        // than the map keys; checking the keys would reject every ordinary parsed relationship
        // before Dagre/ELK gets a chance to lay it out.
        if !node_ids.contains(relationship.entity_a.as_str())
            || !node_ids.contains(relationship.entity_b.as_str())
        {
            return Err(Error::InvalidModel {
                message: format!(
                    "relationship references missing ER nodes: {} -> {}",
                    relationship.entity_a, relationship.entity_b
                ),
            });
        }
    }
    Ok(())
}

fn er_layout_adapter_work(
    model: &ErDiagramModel,
    work_control: &OperationLayoutWorkControl,
) -> Result<usize> {
    let attribute_count = model.entities.values().try_fold(0usize, |count, entity| {
        work_control.checked_add(count, entity.attributes.len())
    })?;
    let entity_work = work_control.checked_mul(model.entities.len(), 12)?;
    let attribute_work = work_control.checked_mul(attribute_count, 6)?;
    let relationship_work = work_control.checked_mul(model.relationships.len(), 10)?;
    let class_work = work_control.checked_mul(model.classes.len(), 3)?;
    let subgraph_membership = model.subgraphs.iter().try_fold(0usize, |total, subgraph| {
        work_control.checked_add(total, subgraph.nodes.len())
    })?;
    let subgraph_work = work_control.checked_add(
        work_control.checked_mul(model.subgraphs.len(), 12)?,
        subgraph_membership,
    )?;
    work_control.checked_add(
        work_control.checked_add(entity_work, attribute_work)?,
        work_control.checked_add(
            work_control.checked_add(relationship_work, class_work)?,
            subgraph_work,
        )?,
    )
}

#[cfg(all(test, feature = "layout-layered", feature = "layout-dagre"))]
mod tests {
    use super::*;
    use merman_model::{
        MermaidConfig, OperationControl,
        families::er::{ErEntity, ErRelationship, ErSubgraph},
        resources::InputResourcePolicy,
    };
    use merman_render_core::{
        RenderCapability,
        resources::{RenderResourcePolicy, ResourceLimitId},
        text::DeterministicTextMeasurer,
    };

    #[test]
    fn er_layered_retry_releases_first_labels_and_charges_both_attempts() {
        let mut model = ErDiagramModel {
            direction: "TB".to_owned(),
            subgraphs: vec![ErSubgraph {
                id: "Accounts".to_owned(),
                title: "Accounts department".to_owned(),
                label_type: "string".to_owned(),
                nodes: vec!["A".to_owned()],
                ..Default::default()
            }],
            relationships: vec![ErRelationship {
                entity_a: "A".to_owned(),
                entity_b: "B".to_owned(),
                role_a: "owns".to_owned(),
                ..Default::default()
            }],
            ..Default::default()
        };
        for id in ["A", "B"] {
            model.entities.insert(
                id.to_owned(),
                ErEntity {
                    id: id.to_owned(),
                    label: id.to_owned(),
                    ..Default::default()
                },
            );
        }
        let config = PresentationConfig::from_config_controlled(
            MermaidConfig::from_value(serde_json::json!({
                "htmlLabels": false,
                "flowchart": {"subGraphTitleMargin": {"top": 1.7e308, "bottom": 1.7e308}},
            })),
            &InputResourcePolicy::default(),
            &OperationControl::new(),
        )
        .unwrap()
        .unwrap();
        let measurer = DeterministicTextMeasurer::default();
        let execute = |backend, meter: &Arc<OperationWorkMeter>, allow_dagre_retry| {
            ErPreparation {
                model: &model,
                config: &config,
                native_theme: None,
                canvas_background: None,
                measurer: &measurer,
                work_meter: meter,
            }
            .prepare_noncanonical(
                backend,
                RootlessLayoutProviders {
                    dagre: true,
                    elk: false,
                    allow_dagre_retry,
                    operation_context: None,
                },
            )
        };
        let policy = RenderResourcePolicy::unbounded_for_trusted_input();
        let first = Arc::new(OperationWorkMeter::new(policy));
        assert!(matches!(
            execute(GraphLayoutBackend::Layered, &first, false),
            Err(Error::MissingCapability {
                capability: RenderCapability::LayoutDagre,
                ..
            })
        ));
        assert!(first.prepared_text_retained_bytes_peak() > 0);
        assert_eq!(first.prepared_text_retained_bytes(), 0);

        let dagre = Arc::new(OperationWorkMeter::new(policy));
        let direct = execute(GraphLayoutBackend::Dagre, &dagre, false).unwrap();
        let retry_work = first.used() + dagre.used();
        let caps = |limit| {
            Arc::new(OperationWorkMeter::new(
                policy
                    .with_limit(ResourceLimitId::MaxLayoutWorkUnits, limit)
                    .unwrap(),
            ))
        };
        let retry = caps(retry_work);
        let output = execute(GraphLayoutBackend::Layered, &retry, true).unwrap();
        assert!(matches!(
            &output.1,
            ErRoutePlan::Layered(paint) if paint.routes().is_none()
        ));
        assert_eq!(retry.used(), retry_work);
        assert_eq!(
            retry.prepared_text_retained_bytes(),
            dagre.prepared_text_retained_bytes()
        );
        assert_eq!(
            serde_json::to_value(&output.0).unwrap(),
            serde_json::to_value(&direct.0).unwrap()
        );
        drop(output);
        assert_eq!(retry.prepared_text_retained_bytes(), 0);

        let denied = caps(retry_work - 1);
        assert!(
            matches!(execute(GraphLayoutBackend::Layered, &denied, true), Err(Error::ResourceLimitExceeded(error)) if error.limit == "max_layout_work_units")
        );
        assert_eq!(denied.prepared_text_retained_bytes(), 0);
    }

    #[cfg(feature = "layout-shoal")]
    #[test]
    fn er_prepare_canonical_propagates_trailing_buffered_work_and_cancellation() {
        let mut model = ErDiagramModel {
            direction: "TB".to_owned(),
            ..Default::default()
        };
        model.entities.insert(
            "A".to_owned(),
            ErEntity {
                id: "entity-A-0".to_owned(),
                label: "A".to_owned(),
                ..Default::default()
            },
        );
        let config = PresentationConfig::default();
        let measurer = DeterministicTextMeasurer::default();
        let policy = RenderResourcePolicy::unbounded_for_trusted_input();

        let empty_layout = |prepared_labels: Arc<ErPreparedLabels>| ErDiagramLayout {
            nodes: Vec::new(),
            edges: Vec::new(),
            render_edges: Vec::new(),
            swimlane: None,
            clusters: Vec::new(),
            bounds: None,
            prepared_labels,
        };

        let probe = Arc::new(OperationWorkMeter::new(policy));
        ErPreparation {
            model: &model,
            config: &config,
            native_theme: None,
            canvas_background: None,
            measurer: &measurer,
            work_meter: &probe,
        }
        .prepare_canonical(|_, labels, work| {
            work.charge_adapter(1)?;
            Ok((empty_layout(labels), ()))
        })
        .unwrap();
        let exact = probe.used();
        assert!(exact > 1);

        // Trailing buffered 1-unit charge followed by cancellation must reject before returning
        // to post-solve theme resolution.
        let control = OperationControl::new();
        let cancelled = Arc::new(OperationWorkMeter::new_with_control(
            policy,
            control.clone(),
        ));
        let err = ErPreparation {
            model: &model,
            config: &config,
            native_theme: None,
            canvas_background: None,
            measurer: &measurer,
            work_meter: &cancelled,
        }
        .prepare_canonical(|_, labels, work| {
            work.charge_adapter(1)?;
            control.cancel();
            Ok((empty_layout(labels), ()))
        })
        .unwrap_err();
        assert!(matches!(err, Error::Cancelled(_)));

        let exact_meter = Arc::new(OperationWorkMeter::new(
            policy
                .with_limit(ResourceLimitId::MaxLayoutWorkUnits, exact)
                .unwrap(),
        ));
        ErPreparation {
            model: &model,
            config: &config,
            native_theme: None,
            canvas_background: None,
            measurer: &measurer,
            work_meter: &exact_meter,
        }
        .prepare_canonical(|_, labels, work| {
            work.charge_adapter(1)?;
            Ok((empty_layout(labels), ()))
        })
        .unwrap();
        assert_eq!(exact_meter.used(), exact);

        let off_by_one = Arc::new(OperationWorkMeter::new(
            policy
                .with_limit(ResourceLimitId::MaxLayoutWorkUnits, exact - 1)
                .unwrap(),
        ));
        let err = ErPreparation {
            model: &model,
            config: &config,
            native_theme: None,
            canvas_background: None,
            measurer: &measurer,
            work_meter: &off_by_one,
        }
        .prepare_canonical(|_, labels, work| {
            work.charge_adapter(1)?;
            Ok((empty_layout(labels), ()))
        })
        .unwrap_err();
        assert!(matches!(
            err,
            Error::ResourceLimitExceeded(limit)
                if limit.limit == "max_layout_work_units" && limit.max == exact - 1
        ));
    }
}
