//! Layout admission, provider dispatch, and terminal plans for Class diagrams.

use super::{
    ClassDiagramLayout, ClassDiagramModel, ClassNodeVisualPlan, ClassPreparedLabels,
    ClassRelationThemePlan, ClassRenderConfig, ClassTextThemePlan, class_layout_work_units,
};
use merman_model::{OperationPhase, family::DiagramFamilyId, presentation::PresentationConfig};
#[cfg(feature = "layout-elk")]
use merman_render_core::layout_backend::elk_operation_seed;
use merman_render_core::{
    Result,
    layout_backend::{GraphLayoutBackend, RootlessLayoutProviders},
    layout_work::OperationLayoutWorkControl,
    math::{MathRenderer, PreparedMathEvidenceLease},
    resources::OperationWorkMeter,
    text::{TextMeasurer, html_label_layout::CreateTextLayoutPolicy},
};
use merman_theme_contract::v2::{Color, FamilyTheme};
use std::sync::Arc;

/// Non-Shoal paint dispatch selected alongside the Class layout.
#[derive(Debug, Clone, Copy)]
pub enum ClassRoutePlan {
    Parity,
    Elk,
    #[cfg(feature = "layout-grid")]
    Grid(merman_render_core::graph_layout::mermaid_grid::GridPaint),
}

#[derive(Debug)]
pub struct ClassRenderPlan {
    pub(super) labels: ClassPreparedLabels,
    pub(super) relation_theme: ClassRelationThemePlan,
    pub(super) typography_theme: ClassTextThemePlan,
    pub(super) node_visual_plan: ClassNodeVisualPlan,
    pub(super) render_config: ClassRenderConfig,
    pub(super) math_evidence: PreparedMathEvidenceLease,
}

impl ClassRenderPlan {
    pub fn hand_drawn_seed(&self) -> Option<f64> {
        self.render_config.hand_drawn_seed()
    }

    #[doc(hidden)]
    pub fn math_evidence(&self) -> PreparedMathEvidenceLease {
        self.math_evidence.clone()
    }
}

type PreparedClass<Routes> = (ClassDiagramLayout, Routes, ClassRenderPlan);

/// Operation inputs shared by all Class providers.
pub struct ClassPreparation<'a> {
    pub model: &'a ClassDiagramModel,
    pub config: &'a PresentationConfig,
    pub native_theme: Option<&'a FamilyTheme>,
    pub canvas_background: Option<Color>,
    pub measurer: &'a dyn TextMeasurer,
    pub math_renderer: Option<&'a (dyn MathRenderer + Send + Sync)>,
    pub interface_text_layout: CreateTextLayoutPolicy,
    pub work_meter: &'a Arc<OperationWorkMeter>,
}

impl ClassPreparation<'_> {
    pub fn prepare_noncanonical(
        self,
        backend: GraphLayoutBackend,
        providers: RootlessLayoutProviders<'_>,
    ) -> Result<PreparedClass<ClassRoutePlan>> {
        self.prepare(backend, |render, _, work| {
            match (backend, providers, render, work) {
                #[cfg(feature = "layout-dagre")]
                (GraphLayoutBackend::Dagre, providers, render, work) if providers.dagre => self
                    .layout_dagre(render, work)
                    .map(|(layout, labels)| (layout, labels, ClassRoutePlan::Parity)),
                #[cfg(feature = "layout-elk")]
                (GraphLayoutBackend::Elk(algorithm), providers, render, work) if providers.elk => {
                    super::elk_layout::layout(
                        self.model,
                        self.config,
                        self.measurer,
                        self.math_renderer,
                        elk_operation_seed(providers.operation_context),
                        algorithm.algorithm(),
                        render,
                        self.interface_text_layout,
                        work,
                    )
                    .map(|(layout, labels)| (layout, labels, ClassRoutePlan::Elk))
                }
                #[cfg(feature = "layout-grid")]
                (GraphLayoutBackend::Grid, _, render, work) => super::grid::layout(
                    self.model,
                    self.config,
                    self.measurer,
                    self.math_renderer,
                    render,
                    self.interface_text_layout,
                    work,
                    self.work_meter,
                )
                .map(|(layout, labels, paint)| (layout, labels, ClassRoutePlan::Grid(paint))),
                #[cfg(feature = "layout-layered")]
                (GraphLayoutBackend::Layered, providers, render, work) => self
                    .layout_layered(providers, render, work)
                    .map(|(layout, labels)| (layout, labels, ClassRoutePlan::Parity)),
                _ => Err(backend.unavailable_for(DiagramFamilyId::CLASS.as_str())),
            }
        })
    }

    #[cfg(feature = "layout-shoal")]
    pub fn prepare_canonical<Routes>(
        self,
        solve: impl FnOnce(
            &ClassRenderConfig,
            &ClassNodeVisualPlan,
            &mut OperationLayoutWorkControl,
        ) -> Result<(ClassDiagramLayout, ClassPreparedLabels, Routes)>,
    ) -> Result<PreparedClass<Routes>> {
        self.prepare(GraphLayoutBackend::Shoal, solve)
    }

    fn prepare<Routes>(
        &self,
        backend: GraphLayoutBackend,
        solve: impl FnOnce(
            &ClassRenderConfig,
            &ClassNodeVisualPlan,
            &mut OperationLayoutWorkControl,
        ) -> Result<(ClassDiagramLayout, ClassPreparedLabels, Routes)>,
    ) -> Result<PreparedClass<Routes>> {
        let relation_theme =
            ClassRelationThemePlan::resolve(self.native_theme, self.config, self.canvas_background);
        let typography_theme = ClassTextThemePlan::resolve(self.native_theme, self.config);
        let mut render_config = ClassRenderConfig::resolve(self.config, &typography_theme);
        render_config.uses_native_rendering = backend == GraphLayoutBackend::Shoal;
        if let Some(native) = self.native_theme {
            render_config = render_config.with_native_style(native, self.config);
        }
        #[cfg(feature = "layout-shoal")]
        {
            render_config.relation_stroke_width =
                f64::from(relation_theme.relation_width().canonical_width());
        }

        self.work_meter
            .preflight_class_complexity(self.model, OperationPhase::Layout)?;
        let (layout, labels, routes, node_visual_plan) =
            OperationLayoutWorkControl::scope(Arc::clone(self.work_meter), |work| {
                let preparation_work = class_layout_work_units(self.model, work)?;
                work.charge_adapter(preparation_work)?;
                backend.validate_rootless_graph()?;
                let node_visual_plan = work.with_direct_meter(|meter| {
                    ClassNodeVisualPlan::resolve_with_css_cascade(
                        self.model,
                        meter,
                        render_config.uses_native_rendering,
                    )
                })?;
                let (layout, labels, routes) = solve(&render_config, &node_visual_plan, work)?;
                Ok((layout, labels, routes, node_visual_plan))
            })?;
        let math_evidence = labels.prepared_math_evidence(&layout, self.work_meter)?;
        Ok((
            layout,
            routes,
            ClassRenderPlan {
                labels,
                relation_theme,
                typography_theme,
                node_visual_plan,
                render_config,
                math_evidence,
            },
        ))
    }

    #[cfg(feature = "layout-dagre")]
    fn layout_dagre(
        &self,
        render: &ClassRenderConfig,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<(ClassDiagramLayout, ClassPreparedLabels)> {
        super::dagre::layout(
            self.model,
            self.config,
            self.measurer,
            self.math_renderer,
            render,
            self.interface_text_layout,
            work,
        )
    }

    #[cfg(feature = "layout-layered")]
    fn layout_layered(
        &self,
        providers: RootlessLayoutProviders<'_>,
        render: &ClassRenderConfig,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<(ClassDiagramLayout, ClassPreparedLabels)> {
        if let Some(prepared) = super::layered::layout(
            self.model,
            self.config,
            self.measurer,
            self.math_renderer,
            render,
            self.interface_text_layout,
            work,
            self.work_meter,
        )? {
            return Ok(prepared);
        }

        work.checkpoint()?;
        match providers.can_retry_dagre() {
            #[cfg(feature = "layout-dagre")]
            true => {
                work.charge_adapter(class_layout_work_units(self.model, work)?)?;
                let (layout, mut labels) = self.layout_dagre(render, work)?;
                labels.mark_layered_dagre_fallback();
                Ok((layout, labels))
            }
            _ => Err(GraphLayoutBackend::Dagre.unavailable_for(&self.model.model().diagram_type)),
        }
    }
}
