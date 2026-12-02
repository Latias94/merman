//! Source-to-layout lifecycle for Flow Swimlane diagrams.

use super::{
    SwimlaneLayoutParts,
    config::SwimlaneConfig,
    prepare::{
        DefaultLaneIdPolicy, FlowSwimlanePreparation, measure_zero_width_lane_titles,
        prepare_working_layout,
    },
    solve_legacy_flow,
    working::WorkingLayout,
};
use crate::{
    hierarchy::swimlane::FlowSwimlaneHierarchy,
    layout_config::{FlowchartConfigView, density_scales},
    projection::{
        FlowchartEdgeKey, FlowchartEdgeOwners, FlowchartEdgeTransportPlan, FlowchartRenderModelRef,
        ProjectedFlowchartEdge,
    },
    style::FlowchartEdgeStylePlan,
    svg_label::FlowchartSvgLabelSidecarBuilder,
};
use merman_model::{
    families::flowchart::{FlowEdgeVisibility, FlowchartModel, FlowchartRenderContext},
    presentation::PresentationConfig,
};
use merman_render_core::{
    Error, Result,
    graph_layout::ResolvedMetric,
    math::MathRenderer,
    resources::OperationWorkMeter,
    swimlane::{admit_layout_work, project_layout, source_layout_work_units},
    text::TextMeasurer,
};
#[cfg(feature = "layout-shoal")]
use merman_theme_contract::v2::EdgeStyle;
use std::{collections::HashMap, sync::Arc};

pub struct FlowSwimlaneLayoutRequest<'a> {
    pub model: &'a FlowchartModel,
    pub render_context: &'a FlowchartRenderContext,
    pub effective_config: &'a PresentationConfig,
    pub work_meter: Arc<OperationWorkMeter>,
    pub measurer: &'a dyn TextMeasurer,
    pub math_renderer: Option<&'a (dyn MathRenderer + Send + Sync)>,
    pub svg_label_sidecar: Option<&'a FlowchartSvgLabelSidecarBuilder>,
    pub edge_style_plan: &'a FlowchartEdgeStylePlan,
}

pub struct FlowSwimlaneLayout {
    pub parts: SwimlaneLayoutParts,
    pub edge_owners: FlowchartEdgeOwners,
}

pub fn layout_flow_swimlane(request: FlowSwimlaneLayoutRequest<'_>) -> Result<FlowSwimlaneLayout> {
    let mut prepared = PreparedFlowSwimlane::new(&request, SourceRouting::Legacy)?;
    solve_legacy_flow(&mut prepared.working, prepared.config, request.work_meter)?;
    measure_zero_width_lane_titles(
        &mut prepared.working,
        request.model,
        request.render_context,
        request.effective_config,
        request.measurer,
        request.svg_label_sidecar,
    );
    prepared.project()
}

#[cfg(feature = "layout-shoal")]
pub struct CanonicalFlowSwimlaneInput<'layout, 'source> {
    pub working: &'layout mut WorkingLayout,
    pub render_model: FlowchartRenderModelRef<'source>,
    pub visible_edges: &'layout [(FlowchartEdgeKey, ProjectedFlowchartEdge<'source>)],
    /// Invisible relationships that participate only in rank and ordering.
    pub rank_edges: &'layout [(FlowchartEdgeKey, ProjectedFlowchartEdge<'source>)],
    pub spacing: [ResolvedMetric; 2],
    pub default_curve: &'source str,
}

#[cfg(feature = "layout-shoal")]
pub fn layout_canonical_flow_swimlane<'source, Routes>(
    request: FlowSwimlaneLayoutRequest<'source>,
    theme: &crate::theme::FlowchartPreparedTheme,
    solve: impl FnOnce(CanonicalFlowSwimlaneInput<'_, 'source>) -> Result<Routes>,
) -> Result<(FlowSwimlaneLayout, Routes)> {
    let edge_style = theme.native.as_ref().map(|native| native.form.edge_style);
    let mut prepared = PreparedFlowSwimlane::new(&request, SourceRouting::Canonical(edge_style))?;
    request.work_meter.charge(prepared.visible_edges.len())?;
    for (key, _) in &prepared.visible_edges {
        crate::style::bind_swimlane_edge_path_sources(
            request.edge_style_plan,
            *key,
            &theme.compatibility,
            &request.work_meter,
        )?;
    }
    let routes = solve(CanonicalFlowSwimlaneInput {
        working: &mut prepared.working,
        render_model: prepared.render_model,
        visible_edges: &prepared.visible_edges,
        rank_edges: &prepared.rank_edges,
        spacing: prepared.spacing,
        default_curve: prepared.default_curve,
    })?;
    Ok((prepared.project()?, routes))
}

#[derive(Clone, Copy)]
enum SourceRouting {
    Legacy,
    #[cfg(feature = "layout-shoal")]
    Canonical(Option<EdgeStyle>),
}

struct PreparedFlowSwimlane<'a> {
    working: WorkingLayout,
    hierarchy: FlowSwimlaneHierarchy,
    config: SwimlaneConfig,
    #[cfg(feature = "layout-shoal")]
    spacing: [ResolvedMetric; 2],
    #[cfg(feature = "layout-shoal")]
    render_model: FlowchartRenderModelRef<'a>,
    visible_edges: Vec<(FlowchartEdgeKey, ProjectedFlowchartEdge<'a>)>,
    #[cfg(feature = "layout-shoal")]
    rank_edges: Vec<(FlowchartEdgeKey, ProjectedFlowchartEdge<'a>)>,
    transport_plan: FlowchartEdgeTransportPlan<'a>,
    default_curve: &'a str,
    canonical: bool,
}

impl<'a> PreparedFlowSwimlane<'a> {
    fn new(request: &FlowSwimlaneLayoutRequest<'a>, routing: SourceRouting) -> Result<Self> {
        let model = request.model;
        let work_meter = &request.work_meter;
        let effective_config = request.effective_config;
        let source_nodes = model.nodes.len().saturating_add(model.subgraphs.len());
        let source_work = source_layout_work_units(source_nodes, model.edges.len());
        work_meter.preflight(source_work)?;

        let canonical = match routing {
            SourceRouting::Legacy => false,
            #[cfg(feature = "layout-shoal")]
            SourceRouting::Canonical(_) => true,
        };
        let config_view = FlowchartConfigView::new(effective_config.as_value());
        let render_model = FlowchartRenderModelRef::new(model, request.render_context);
        let render_model = if canonical {
            render_model.with_shoal_svg_text(
                config_view.node_html_labels(),
                config_view.effective_html_labels(),
            )
        } else {
            render_model
        };
        let (visible_edges, rank_edges): (Vec<_>, Vec<_>) =
            render_model.projected_edges().partition(|(_, edge)| {
                !canonical || edge.semantic.visibility != FlowEdgeVisibility::Invisible
            });
        if canonical {
            work_meter.charge(source_work)?;
        } else {
            admit_layout_work(work_meter, source_work, visible_edges.len())?;
        }
        let transport_plan = FlowchartEdgeTransportPlan::for_keyed_edges(
            visible_edges
                .iter()
                .map(|(key, edge)| (*key, edge.semantic)),
        );
        let spacing_scale = request
            .svg_label_sidecar
            .and_then(|labels| labels.native_density())
            .map_or(1.0, |density| density_scales(density).1);
        let (mut config, [node_explicit, rank_explicit]) =
            SwimlaneConfig::from_config_with_spacing_provenance(effective_config);
        let spacing = [
            ResolvedMetric::new(config.node_gap, node_explicit),
            ResolvedMetric::new(config.layer_gap, rank_explicit),
        ]
        .map(|metric| metric.scaled(spacing_scale));
        config.node_gap = spacing[0].value;
        config.layer_gap = spacing[1].value;
        let config_curve = config_view.render_curve();
        let source_curve = model
            .edge_defaults
            .as_ref()
            .and_then(|defaults| defaults.interpolate.as_deref())
            .filter(|curve| !curve.is_empty());
        let default_curve = source_curve.or(config_curve).unwrap_or("basis");
        #[cfg(feature = "layout-shoal")]
        let default_curve = match routing {
            SourceRouting::Legacy => default_curve,
            SourceRouting::Canonical(edge_style) => edge_style
                .and_then(|style| crate::theme::default_curve(style, model, effective_config))
                .unwrap_or_else(|| {
                    if default_curve == "basis"
                        && source_curve.is_none()
                        && !effective_config.explicit_config_owns_path("flowchart.curve")
                    {
                        "rounded"
                    } else {
                        default_curve
                    }
                }),
        };
        let mut hierarchy = FlowSwimlaneHierarchy::prepare(render_model, work_meter)?;
        let working = prepare_working_layout(
            &render_model,
            &mut hierarchy,
            (&visible_edges, &transport_plan),
            &rank_edges,
            FlowSwimlanePreparation {
                effective_config,
                work_meter,
                measurer: request.measurer,
                math_renderer: request.math_renderer,
                svg_label_sidecar: request.svg_label_sidecar,
                edge_style_plan: request.edge_style_plan,
                canonical,
                default_lane_id_policy: if canonical {
                    DefaultLaneIdPolicy::ReserveCollision
                } else {
                    DefaultLaneIdPolicy::Legacy
                },
            },
        )?;
        Ok(Self {
            working,
            hierarchy,
            config,
            #[cfg(feature = "layout-shoal")]
            spacing,
            #[cfg(feature = "layout-shoal")]
            render_model,
            visible_edges,
            #[cfg(feature = "layout-shoal")]
            rank_edges,
            transport_plan,
            default_curve,
            canonical,
        })
    }

    fn project(self) -> Result<FlowSwimlaneLayout> {
        if self.working.original_edges.len() != self.visible_edges.len() {
            return Err(Error::InvalidModel {
                message: format!(
                    "Swimlane edge-owner count {} does not match visible edge count {}",
                    self.working.original_edges.len(),
                    self.visible_edges.len()
                ),
            });
        }

        let mut curve_by_id = HashMap::with_capacity(self.visible_edges.len());
        for ((key, source), edge) in self.visible_edges.iter().zip(&self.working.original_edges) {
            let Some(transport_id) = self.transport_plan.id(*key).filter(|&id| {
                id == edge.id.as_str()
                    && edge.reference_id == edge.id
                    && edge.from == source.from
                    && edge.to == source.to
            }) else {
                return Err(Error::InvalidModel {
                    message: format!(
                        "Swimlane working edge `{}` does not match semantic owner {}",
                        edge.id,
                        key.semantic_index()
                    ),
                });
            };
            let curve = source
                .semantic
                .interpolate
                .as_deref()
                .filter(|curve| !curve.is_empty())
                .unwrap_or(self.default_curve);
            curve_by_id.insert(transport_id, curve);
        }
        let mut parts = project_layout(self.working, &curve_by_id);
        let (_, _, _, edges, _) = &mut parts;
        for (edge, (_, source)) in edges.iter_mut().zip(&self.visible_edges) {
            // Canonical painting retains the explicitly selected basis curve.
            if self.canonical && curve_by_id.get(edge.id.as_str()) == Some(&"basis") {
                edge.curve = "basis".to_owned();
            }
            if edge.id != source.semantic.id {
                edge.id.clone_from(&source.semantic.id);
            }
        }
        let edge_owners =
            FlowchartEdgeOwners::new(self.visible_edges.iter().map(|(key, _)| *key).collect())
                .with_swimlane_hierarchy(self.hierarchy);
        Ok(FlowSwimlaneLayout { parts, edge_owners })
    }
}
