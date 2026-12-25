use super::*;

#[cfg(any(
    feature = "diagram-flowchart",
    feature = "diagram-swimlane",
    feature = "diagram-agentflow"
))]
use merman_render_flow::preparation::{FlowchartLayoutInputs, FlowchartPreparation};

#[cfg(any(
    feature = "diagram-kanban",
    feature = "diagram-sequence",
    feature = "diagram-usecase"
))]
#[inline(never)]
fn prepare_pair<S, L>(
    semantic: &S,
    layout: impl FnOnce(&S) -> Result<L>,
) -> Result<Box<FamilyPair<&S, L>>> {
    let layout = layout(semantic)?;
    Ok(Box::new(FamilyPair::new(semantic, layout)))
}

#[cfg(any(
    feature = "diagram-flowchart",
    feature = "diagram-swimlane",
    feature = "diagram-agentflow"
))]
enum FlowchartLayoutFailure {
    Render(Error),
    #[cfg(feature = "layout-layered")]
    Layered(merman_render_flow::layered::FlowLayeredError),
}

#[cfg(any(
    feature = "diagram-flowchart",
    feature = "diagram-swimlane",
    feature = "diagram-agentflow"
))]
impl From<Error> for FlowchartLayoutFailure {
    fn from(error: Error) -> Self {
        Self::Render(error)
    }
}

#[cfg(any(
    feature = "diagram-flowchart",
    feature = "diagram-swimlane",
    feature = "diagram-agentflow"
))]
impl From<FlowchartLayoutFailure> for Error {
    fn from(error: FlowchartLayoutFailure) -> Self {
        match error {
            FlowchartLayoutFailure::Render(error) => error,
            #[cfg(feature = "layout-layered")]
            FlowchartLayoutFailure::Layered(
                merman_render_flow::layered::FlowLayeredError::Host(error),
            ) => error,
            #[cfg(feature = "layout-layered")]
            FlowchartLayoutFailure::Layered(error) => Self::InvalidModel {
                message: error.to_string(),
            },
        }
    }
}

#[cfg(any(
    feature = "diagram-flowchart",
    feature = "diagram-swimlane",
    feature = "diagram-agentflow"
))]
#[allow(
    clippy::too_many_arguments,
    reason = "Family preparation forwards the operation-owned environment, layout, and diagnostics."
)]
fn prepare_flowchart_artifact<'parsed, L>(
    semantic: std::borrow::Cow<'parsed, diagrams::flowchart::render_graph::RenderGraph>,
    render_context: std::borrow::Cow<'parsed, diagrams::flowchart::FlowchartRenderContext>,
    execution: &LayoutExecution<'_>,
    effective_config: &merman_model::presentation::PresentationConfig,
    swimlane: bool,
    preparation: FamilyPreparation,
    layout_view: impl for<'a> Fn(&'a L) -> crate::svg::FlowchartNodeLayoutView<'a>,
    layout: impl Fn(FlowchartLayoutInputs<'_>, bool) -> std::result::Result<L, FlowchartLayoutFailure>,
) -> Result<Box<FlowchartFamilyArtifact<'parsed, L>>> {
    let session = execution.family.session();
    let prepare_svg_labels = match preparation {
        FamilyPreparation::Layout | FamilyPreparation::Render => true,
        #[cfg(all(test, feature = "all-diagrams"))]
        FamilyPreparation::RenderWithoutFlowchartSvgLabels => false,
    };
    let (layout, paint) = FlowchartPreparation {
        model: &semantic,
        render_context: &render_context,
        effective_config,
        native_theme: execution.native_family_theme(),
        canvas_background: session.canvas_background(),
        math_backend: execution.math_backend(),
        compact_math: session.compact_math_policy(),
        measurer: execution.text_measurer(),
        work_meter: session.work_meter(),
        grid: execution.layout_backend() == GraphLayoutBackend::Grid,
        swimlane,
        prepare_svg_labels,
        prepare_node_paint: preparation != FamilyPreparation::Layout,
    }
    .prepare(layout_view, layout, |_error| {
        #[cfg(feature = "layout-layered")]
        if let FlowchartLayoutFailure::Layered(error) = _error
            && error.is_recoverable()
        {
            session.checkpoint(OperationPhase::Layout)?;
            if !session.supports_capability(crate::RenderCapability::LayoutDagre) {
                return Err(
                    GraphLayoutBackend::Dagre.unavailable_for(execution.family_id().as_str())
                );
            }
            return Ok(true);
        }
        Ok(false)
    })?;
    Ok(Box::new(FlowchartFamilyArtifact {
        pair: FamilyPair::new(semantic, layout),
        render_context,
        paint,
    }))
}

#[cfg(any(
    feature = "diagram-flowchart",
    feature = "diagram-swimlane",
    feature = "diagram-agentflow"
))]
fn prepare_projected_flowchart<'parsed>(
    model: std::borrow::Cow<'parsed, diagrams::flowchart::render_graph::RenderGraph>,
    render_context: std::borrow::Cow<'parsed, diagrams::flowchart::FlowchartRenderContext>,
    metadata: &PresentationMetadata,
    execution: &LayoutExecution<'_>,
    preparation: FamilyPreparation,
) -> Result<Box<FlowchartFamilyArtifact<'parsed, crate::model::FlowchartLayout>>> {
    let config = &metadata.effective_config;
    let mut artifact = prepare_flowchart_artifact(
        model,
        render_context,
        execution,
        config,
        false,
        preparation,
        crate::model::FlowchartLayout::node_layout_view,
        |inputs, _dagre_fallback| {
            #[cfg(feature = "layout-shoal-flat")]
            if execution.layout_backend() == GraphLayoutBackend::Shoal {
                return crate::flowchart::shoal::layout_with_title(
                    inputs.model,
                    inputs.render_context,
                    inputs.class_defs,
                    config,
                    execution,
                    inputs.labels,
                    inputs.edge_style_plan,
                    inputs.theme,
                    metadata.title.as_deref(),
                    preparation != FamilyPreparation::Layout,
                )
                .map_err(FlowchartLayoutFailure::Render);
            }
            #[cfg(all(feature = "layout-layered", feature = "layout-dagre"))]
            if _dagre_fallback {
                let mut layout = crate::flowchart::dagre::layout(
                    inputs.model,
                    inputs.render_context,
                    inputs.class_defs,
                    config,
                    execution.text_measurer(),
                    execution.math_renderer(),
                    inputs.labels,
                    inputs.edge_style_plan,
                    execution.work_meter(),
                )?;
                layout.route_contract = crate::graph_layout::RouteContract::LayeredDagreFallback;
                return Ok(layout);
            }
            #[cfg(feature = "layout-layered")]
            if execution.layout_backend() == GraphLayoutBackend::Layered {
                return crate::flowchart::layered_layout(
                    inputs.model,
                    inputs.render_context,
                    inputs.class_defs,
                    config,
                    execution,
                    inputs.labels,
                    inputs.edge_style_plan,
                )
                .map_err(FlowchartLayoutFailure::Layered);
            }
            crate::layout_flowchart_typed_with_render_labels_by_engine(
                inputs.model,
                inputs.render_context,
                inputs.class_defs,
                config,
                execution,
                inputs.labels,
                inputs.edge_style_plan,
                #[cfg(feature = "layout-shoal-flat")]
                inputs.theme,
                preparation != FamilyPreparation::Layout,
            )
            .map_err(FlowchartLayoutFailure::Render)
        },
    )?;
    artifact.pair.layout.shape_geometries = artifact.paint.take_shape_geometries();
    Ok(artifact)
}

#[inline(never)]
#[cfg(feature = "diagram-mindmap")]
fn prepare_mindmap_family<'parsed>(
    model: &'parsed diagrams::mindmap::MindmapDiagramRenderModel,
    meta: &PresentationMetadata,
    execution: &LayoutExecution<'_>,
) -> Result<BuiltinFamilyArtifact<'parsed>> {
    let prepared = crate::mindmap::prepare(model, &meta.effective_config, execution)?;
    Ok(BuiltinFamilyArtifact::Mindmap(Box::new(FamilyPair::new(
        model, prepared,
    ))))
}

#[inline(never)]
#[cfg(feature = "diagram-sankey")]
fn prepare_sankey_family<'parsed>(
    model: &'parsed diagrams::sankey::SankeyDiagramModel,
    meta: &PresentationMetadata,
    execution: &LayoutExecution<'_>,
) -> Result<BuiltinFamilyArtifact<'parsed>> {
    let (layout, style) = merman_render_charts::sankey::prepare_sankey_diagram(
        model,
        &meta.effective_config,
        execution.native_family_theme(),
        execution.family.session().canvas_background(),
        execution.family.session().work_meter(),
    )?;
    Ok(BuiltinFamilyArtifact::Sankey(Box::new(
        SankeyFamilyArtifact {
            pair: FamilyPair::new(model, layout),
            style,
        },
    )))
}

#[inline(never)]
#[cfg(feature = "diagram-block")]
fn prepare_block_family<'parsed>(
    model: &'parsed diagrams::block::BlockDiagramRenderModel,
    meta: &PresentationMetadata,
    execution: &LayoutExecution<'_>,
) -> Result<BuiltinFamilyArtifact<'parsed>> {
    let native = execution
        .native_family_theme()
        .map(|theme| (theme, execution.family.session().canvas_background()));
    let work_meter = execution.work_meter();
    let prepare_grid = || {
        #[cfg(feature = "layout-shoal-flat")]
        if execution.layout_backend() == GraphLayoutBackend::Shoal {
            return crate::block::prepare_shoal_block_layout(
                model,
                &meta.effective_config,
                native,
                execution.text_measurer(),
                &work_meter,
                merman_layout_shoal::Spacing::default().edge,
            );
        }
        crate::block::prepare_block_layout(
            model,
            &meta.effective_config,
            native,
            execution.text_measurer(),
            &work_meter,
        )
    };
    let (mut layout, prepared_labels, typography_theme) = prepare_grid()?;
    let edge_routes = crate::block::BlockEdgeRoutes::prepare(
        model,
        &mut layout,
        &typography_theme,
        #[cfg(feature = "layout-shoal-flat")]
        execution.layout_backend(),
        &work_meter,
    )?;
    let node_bindings =
        crate::block::BlockNodeBindings::prepare(model, &layout, execution.work_meter_ref())?;
    Ok(BuiltinFamilyArtifact::Block(Box::new(
        BlockFamilyArtifact {
            pair: FamilyPair::new(model, layout),
            prepared_labels,
            node_bindings,
            edge_routes,
            typography_theme,
        },
    )))
}

#[inline(never)]
#[cfg(feature = "diagram-railroad")]
fn prepare_railroad_family<'parsed>(
    model: &'parsed diagrams::railroad::RailroadDiagramModel,
    diagram_type: &str,
    meta: &PresentationMetadata,
    execution: &LayoutExecution<'_>,
    preparation: FamilyPreparation,
) -> Result<BuiltinFamilyArtifact<'parsed>> {
    let prepared = if matches!(preparation, FamilyPreparation::Layout) {
        let (layout, _) = crate::railroad::prepare_railroad_diagram_with_work_meter(
            model,
            diagram_type,
            &meta.effective_config,
            execution.native_family_theme(),
            execution.text_measurer(),
            execution.work_meter_ref(),
        )?;
        RailroadPrepared::Layout(layout)
    } else {
        RailroadPrepared::Render(Box::new(
            crate::railroad::prepare_railroad_render_with_work_meter(
                model,
                diagram_type,
                &meta.effective_config,
                execution.native_family_theme(),
                execution.text_measurer(),
                execution.work_meter_ref(),
            )?,
        ))
    };
    Ok(BuiltinFamilyArtifact::Railroad(Box::new(
        RailroadFamilyArtifact {
            pair: FamilyPair::new(model, prepared),
        },
    )))
}

#[inline(never)]
fn prepare_error_family<'parsed>(
    model: &'parsed diagrams::error::ErrorDiagramModel,
    meta: &PresentationMetadata,
    execution: &LayoutExecution<'_>,
) -> Result<BuiltinFamilyArtifact<'parsed>> {
    let (layout, typography_theme) = crate::error::prepare_error_diagram(
        &meta.effective_config,
        execution.text_measurer(),
        model.error_message.as_deref(),
    );
    Ok(BuiltinFamilyArtifact::Error(Box::new(
        ErrorFamilyArtifact {
            pair: FamilyPair::new(model, layout),
            typography_theme,
        },
    )))
}

#[inline(never)]
#[cfg(feature = "diagram-info")]
fn prepare_info_family<'parsed>(
    model: &'parsed diagrams::info::InfoDiagramModel,
    meta: &PresentationMetadata,
    execution: &LayoutExecution<'_>,
) -> Result<BuiltinFamilyArtifact<'parsed>> {
    let (layout, typography_theme) = crate::info::prepare_info_diagram(
        &meta.effective_config,
        execution.native_family_theme(),
        execution.text_measurer(),
    );
    Ok(BuiltinFamilyArtifact::Info(Box::new(InfoFamilyArtifact {
        pair: FamilyPair::new(model, layout),
        typography_theme,
    })))
}

#[inline(never)]
#[cfg(feature = "diagram-cynefin")]
fn prepare_cynefin_family<'parsed>(
    model: &'parsed diagrams::cynefin::CynefinDiagramModel,
    meta: &PresentationMetadata,
    execution: &LayoutExecution<'_>,
) -> Result<BuiltinFamilyArtifact<'parsed>> {
    let (layout, style) = merman_render_structured::cynefin::prepare_cynefin_diagram(
        model,
        &meta.effective_config,
        execution.native_family_theme(),
        execution.text_measurer(),
    )?;
    Ok(BuiltinFamilyArtifact::Cynefin(Box::new(
        CynefinFamilyArtifact {
            pair: FamilyPair::new(model, layout),
            style,
        },
    )))
}

#[inline(never)]
#[cfg(feature = "diagram-wardley")]
fn prepare_wardley_family<'parsed>(
    model: &'parsed diagrams::wardley::WardleyDiagramModel,
    meta: &PresentationMetadata,
    execution: &LayoutExecution<'_>,
) -> Result<BuiltinFamilyArtifact<'parsed>> {
    let (layout, style) = crate::wardley::prepare_wardley_diagram(
        model,
        meta.title.as_deref(),
        &meta.effective_config,
        execution.native_family_theme(),
        execution.text_measurer(),
    )?;
    Ok(BuiltinFamilyArtifact::Wardley(Box::new(
        WardleyFamilyArtifact {
            pair: FamilyPair::new(model, layout),
            style,
        },
    )))
}

#[inline(never)]
#[cfg(feature = "diagram-state")]
fn prepare_state_family<'parsed>(
    model: &'parsed diagrams::state::StateDiagramRenderModel,
    meta: &PresentationMetadata,
    execution: &LayoutExecution<'_>,
) -> Result<BuiltinFamilyArtifact<'parsed>> {
    let model = if execution.layout_backend() == GraphLayoutBackend::Shoal
        && model.has_deferred_shoal_pseudostates()
    {
        let mut upgraded = model.clone();
        upgraded.apply_shoal_pseudostates();
        std::borrow::Cow::Owned(upgraded)
    } else {
        std::borrow::Cow::Borrowed(model)
    };
    let (layout, routes, label_sidecar, style) =
        crate::state::prepare_state_diagram(model.as_ref(), &meta.effective_config, execution)?;
    Ok(BuiltinFamilyArtifact::State(Box::new(
        StateFamilyArtifact {
            pair: FamilyPair::new(model, layout),
            label_sidecar,
            routes,
            style,
        },
    )))
}

#[inline(never)]
#[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
fn prepare_flowchart_family<'parsed>(
    model: &'parsed diagrams::flowchart::render_graph::RenderGraph,
    render_context: std::borrow::Cow<'parsed, diagrams::flowchart::FlowchartRenderContext>,
    meta: &PresentationMetadata,
    execution: &LayoutExecution<'_>,
    preparation: FamilyPreparation,
) -> Result<BuiltinFamilyArtifact<'parsed>> {
    let prepare_flow_layout = |render_context| {
        prepare_projected_flowchart(
            std::borrow::Cow::Borrowed(model),
            render_context,
            meta,
            execution,
            preparation,
        )
    };
    match execution.family_id() {
        #[cfg(all(
            feature = "diagram-swimlane",
            any(feature = "layout-grid", feature = "layout-layered")
        ))]
        DiagramFamilyId::SWIMLANE
            if matches!(
                execution.layout_backend(),
                GraphLayoutBackend::Grid | GraphLayoutBackend::Layered
            ) =>
        {
            prepare_flow_layout(render_context).map(BuiltinFamilyArtifact::SwimlaneFlowchart)
        }
        DiagramFamilyId::SWIMLANE => {
            Ok(BuiltinFamilyArtifact::Swimlane(prepare_flowchart_artifact(
                std::borrow::Cow::Borrowed(model),
                render_context,
                execution,
                &meta.effective_config,
                true,
                preparation,
                crate::model::SwimlaneLayout::node_layout_view,
                |inputs, _| {
                    crate::swimlane::layout_swimlane_typed_with_work_meter_and_svg_label_sidecar(
                        inputs.model,
                        inputs.render_context,
                        &meta.effective_config,
                        execution,
                        inputs.labels,
                        inputs.edge_style_plan,
                        #[cfg(feature = "layout-shoal-flat")]
                        (inputs.theme, meta.title.as_deref()),
                    )
                    .map_err(FlowchartLayoutFailure::Render)
                },
            )?))
        }
        DiagramFamilyId::FLOWCHART => {
            prepare_flow_layout(render_context).map(BuiltinFamilyArtifact::Flowchart)
        }
        planned_family => Err(Error::InvalidModel {
            message: format!(
                "planned render family {planned_family} cannot consume a Flowchart model"
            ),
        }),
    }
}

#[cfg(any(feature = "layout-cytoscape", feature = "layout-shoal-flat"))]
#[inline(never)]
#[cfg(feature = "diagram-architecture")]
fn prepare_architecture_family<'parsed>(
    model: &'parsed diagrams::architecture::ArchitectureDiagramModel,
    meta: &PresentationMetadata,
    execution: &LayoutExecution<'_>,
) -> Result<BuiltinFamilyArtifact<'parsed>> {
    use merman_render_graph::architecture::ArchitecturePreparedArtifact;

    let config = &meta.effective_config;
    let native = execution.native_family_theme();
    let backend = execution.layout_backend();
    #[cfg(feature = "layout-shoal-flat")]
    if backend == GraphLayoutBackend::Shoal {
        let (prepared, geometry) =
            ArchitecturePreparedArtifact::prepare_canonical(config, native, |theme| {
                crate::architecture::layout_architecture_shoal(model, config, theme, execution)
            })?;
        return Ok(BuiltinFamilyArtifact::Architecture(Box::new(
            ArchitectureFamilyArtifact {
                pair: FamilyPair::new(model, prepared),
                shoal: Some(geometry),
            },
        )));
    }
    #[cfg(feature = "layout-cytoscape")]
    if backend == GraphLayoutBackend::CoseBilkent {
        let prepared = ArchitecturePreparedArtifact::prepare_fcose(
            model,
            config,
            native,
            execution.text_measurer(),
            execution.operation_seed(),
            execution.work_meter_ref(),
        )?;
        return Ok(BuiltinFamilyArtifact::Architecture(Box::new(
            ArchitectureFamilyArtifact {
                pair: FamilyPair::new(model, prepared),
                #[cfg(feature = "layout-shoal-flat")]
                shoal: None,
            },
        )));
    }
    Err(backend.unavailable_for(&meta.diagram_type))
}

#[inline(never)]
#[cfg(feature = "diagram-c4")]
fn prepare_c4_family<'parsed>(
    model: &'parsed diagrams::c4::C4DiagramModel,
    #[cfg(feature = "layout-shoal-flat")] authored_rows: Option<
        merman_model::families::c4::C4RowPreferences,
    >,
    meta: &PresentationMetadata,
    execution: &LayoutExecution<'_>,
) -> Result<BuiltinFamilyArtifact<'parsed>> {
    let preparation = merman_render_graph::c4::C4Preparation {
        model,
        config: &meta.effective_config,
        native_theme: execution.native_family_theme(),
        measurer: execution.text_measurer(),
        container: crate::geom::Size::new(execution.container_width, execution.container_height),
        screen_available_width: execution.screen_available_width,
        work_meter: execution.work_meter_ref(),
    };
    #[cfg(feature = "layout-shoal-flat")]
    let (prepared, shoal) = if execution.layout_backend() == GraphLayoutBackend::Shoal {
        let (prepared, geometry) =
            preparation.prepare_canonical(|config, typography, cluster| {
                crate::c4::layout_c4_shoal(
                    model,
                    authored_rows,
                    config,
                    typography,
                    cluster,
                    execution,
                )
            })?;
        (prepared, Some(geometry))
    } else {
        (preparation.prepare_grid()?, None)
    };
    #[cfg(not(feature = "layout-shoal-flat"))]
    let prepared = preparation.prepare_grid()?;
    Ok(BuiltinFamilyArtifact::C4(Box::new(C4FamilyArtifact {
        pair: FamilyPair::new(model, prepared),
        #[cfg(feature = "layout-shoal-flat")]
        shoal,
    })))
}

#[inline(never)]
#[cfg(feature = "diagram-gantt")]
fn prepare_gantt_family<'parsed>(
    model: &'parsed diagrams::gantt::GanttDiagramRenderModel,
    meta: &PresentationMetadata,
    execution: &LayoutExecution<'_>,
) -> Result<BuiltinFamilyArtifact<'parsed>> {
    let (layout, style, task_source_indices) = crate::gantt::prepare_gantt_diagram(
        model,
        meta.title.as_deref(),
        &meta.effective_config,
        execution.native_family_theme(),
        crate::gantt::GanttLayoutContext {
            text_measurer: execution.text_measurer(),
            container_width: execution.container_width,
            local_time_zone: execution.local_time_zone(),
            work_meter: execution.work_meter_ref(),
        },
    )?;
    Ok(BuiltinFamilyArtifact::Gantt(Box::new(
        GanttFamilyArtifact {
            pair: FamilyPair::new(model, layout),
            style: style
                .with_canvas_background(execution.family.session().canvas_background())
                .with_export_backdrop(execution.family.session().export_backdrop()),
            task_source_indices,
        },
    )))
}

#[inline(never)]
#[cfg(feature = "diagram-pie")]
fn prepare_pie_family<'parsed>(
    model: &'parsed diagrams::pie::PieDiagramModel,
    meta: &PresentationMetadata,
    execution: &LayoutExecution<'_>,
) -> Result<BuiltinFamilyArtifact<'parsed>> {
    let (layout, appearance) = crate::pie::prepare_pie_diagram(
        model,
        meta.title.as_deref(),
        &meta.effective_config,
        execution.native_family_theme(),
        execution.text_measurer(),
    )?;
    Ok(BuiltinFamilyArtifact::Pie(Box::new(PieFamilyArtifact {
        pair: FamilyPair::new(model, layout),
        appearance,
    })))
}

#[inline(never)]
#[cfg(feature = "diagram-timeline")]
fn prepare_timeline_family<'parsed>(
    model: &'parsed diagrams::timeline::TimelineDiagramModel,
    meta: &PresentationMetadata,
    execution: &LayoutExecution<'_>,
) -> Result<BuiltinFamilyArtifact<'parsed>> {
    let (layout, style) = crate::timeline::prepare_timeline_diagram(
        model,
        &meta.effective_config,
        execution.native_family_theme(),
        execution.text_measurer(),
        execution.work_meter_ref(),
    )?;
    Ok(BuiltinFamilyArtifact::Timeline(Box::new(
        TimelineFamilyArtifact {
            pair: FamilyPair::new(model, layout),
            style,
        },
    )))
}

#[inline(never)]
#[cfg(feature = "diagram-journey")]
fn prepare_journey_family<'parsed>(
    model: &'parsed diagrams::journey::JourneyDiagramModel,
    meta: &PresentationMetadata,
    execution: &LayoutExecution<'_>,
) -> Result<BuiltinFamilyArtifact<'parsed>> {
    let (layout, style) = crate::journey::prepare_journey_diagram(
        model,
        meta.title.as_deref(),
        &meta.effective_config,
        execution.native_family_theme(),
        execution.text_measurer(),
    )?;
    Ok(BuiltinFamilyArtifact::Journey(Box::new(
        JourneyFamilyArtifact {
            pair: FamilyPair::new(model, layout),
            style: style.with_export_backdrop(
                execution.family.session().canvas_background(),
                execution.family.session().export_backdrop(),
            ),
        },
    )))
}

#[inline(never)]
#[cfg(feature = "diagram-radar")]
fn prepare_radar_family<'parsed>(
    model: &'parsed diagrams::radar::RadarDiagramModel,
    meta: &PresentationMetadata,
    execution: &LayoutExecution<'_>,
) -> Result<BuiltinFamilyArtifact<'parsed>> {
    let native = execution.native_family_theme();
    let fallback_c_scale = std::array::from_fn(crate::svg::render_theme::default_c_scale);
    let (layout, style) = crate::radar::prepare_radar_diagram_with_text_measurer(
        model,
        &meta.effective_config,
        native,
        &fallback_c_scale,
        execution.text_measurer(),
        execution.work_meter_ref(),
    )?;
    Ok(BuiltinFamilyArtifact::Radar(Box::new(
        RadarFamilyArtifact {
            pair: FamilyPair::new(model, layout),
            style,
        },
    )))
}

#[inline(never)]
#[cfg(feature = "diagram-treemap")]
fn prepare_treemap_family<'parsed>(
    model: &'parsed diagrams::treemap::TreemapDiagramRenderModel,
    meta: &PresentationMetadata,
    execution: &LayoutExecution<'_>,
) -> Result<BuiltinFamilyArtifact<'parsed>> {
    let fallback_c_scale = std::array::from_fn(crate::svg::render_theme::default_c_scale);
    let (layout, style) = crate::treemap::prepare_treemap_diagram(
        model,
        meta.title.as_deref(),
        &meta.effective_config,
        execution.native_family_theme(),
        execution.family.session().canvas_background(),
        &fallback_c_scale,
        execution.family.session().work_meter(),
    )?;
    Ok(BuiltinFamilyArtifact::Treemap(Box::new(
        TreemapFamilyArtifact {
            pair: FamilyPair::new(model, layout),
            style,
        },
    )))
}

#[inline(never)]
#[cfg(feature = "diagram-er")]
fn prepare_er_family<'parsed>(
    model: &'parsed diagrams::er::ErDiagramModel,
    #[cfg(feature = "layout-shoal-flat")] topology: Option<&diagrams::er::ErRenderTopology>,
    meta: &PresentationMetadata,
    execution: &LayoutExecution<'_>,
) -> Result<BuiltinFamilyArtifact<'parsed>> {
    #[cfg(feature = "layout-shoal-flat")]
    let render_model = if execution.layout_backend() == GraphLayoutBackend::Shoal {
        crate::layout_work::OperationLayoutWorkControl::scope(execution.work_meter(), |work| {
            crate::er::topology::project(model, topology, work)
        })?
    } else {
        None
    };
    #[cfg(feature = "layout-shoal-flat")]
    let input = render_model.as_ref().unwrap_or(model);
    #[cfg(not(feature = "layout-shoal-flat"))]
    let input = model;
    let (layout, routes, entity_theme) =
        crate::er::prepare_er_diagram(input, &meta.effective_config, execution)?;
    Ok(BuiltinFamilyArtifact::Er(Box::new(ErFamilyArtifact {
        pair: FamilyPair::new(model, layout),
        #[cfg(feature = "layout-shoal-flat")]
        render_model,
        entity_theme,
        routes,
    })))
}

#[inline(never)]
#[cfg(feature = "diagram-quadrant-chart")]
fn prepare_quadrant_chart_family<'parsed>(
    model: &'parsed diagrams::quadrant_chart::QuadrantChartDiagramModel,
    meta: &PresentationMetadata,
    execution: &LayoutExecution<'_>,
) -> Result<BuiltinFamilyArtifact<'parsed>> {
    let (layout, point_theme) = if let Some(measurer) = custom_layout_measurer(execution) {
        merman_render_charts::quadrantchart::prepare_quadrantchart_diagram_with_measurer(
            model,
            meta.title.as_deref(),
            &meta.effective_config,
            execution.native_family_theme(),
            execution.work_meter_ref(),
            Some(measurer),
        )?
    } else {
        crate::quadrantchart::prepare_quadrantchart_diagram(
            model,
            meta.title.as_deref(),
            &meta.effective_config,
            execution.native_family_theme(),
            execution.work_meter_ref(),
        )?
    };
    Ok(BuiltinFamilyArtifact::QuadrantChart(Box::new(
        QuadrantChartFamilyArtifact {
            pair: FamilyPair::new(model, layout),
            point_theme,
        },
    )))
}

#[inline(never)]
#[cfg(feature = "diagram-xychart")]
fn prepare_xy_chart_family<'parsed>(
    model: &'parsed diagrams::xy_chart::XyChartDiagramRenderModel,
    meta: &PresentationMetadata,
    execution: &LayoutExecution<'_>,
) -> Result<BuiltinFamilyArtifact<'parsed>> {
    let (layout, style) = merman_render_charts::xychart::prepare_xychart_diagram(
        model,
        meta.title.as_deref(),
        &meta.effective_config,
        execution.native_family_theme(),
        execution.family.session().canvas_background().is_some(),
        execution.text_measurer(),
    )?;
    Ok(BuiltinFamilyArtifact::XyChart(Box::new(
        XyChartFamilyArtifact {
            pair: FamilyPair::new(model, layout),
            style,
        },
    )))
}

#[inline(never)]
#[cfg(feature = "diagram-git-graph")]
fn prepare_gitgraph_family<'parsed>(
    model: &'parsed diagrams::git_graph::GitGraphDiagramModel,
    meta: &PresentationMetadata,
    execution: &LayoutExecution<'_>,
) -> Result<BuiltinFamilyArtifact<'parsed>> {
    let (layout, typography_theme) =
        merman_render_graph::gitgraph::prepare_gitgraph_diagram_with_work_meter(
            model,
            &meta.effective_config,
            execution.native_family_theme(),
            execution.text_measurer(),
            execution.work_meter_ref(),
        )?;
    Ok(BuiltinFamilyArtifact::GitGraph(Box::new(
        GitGraphFamilyArtifact {
            pair: FamilyPair::new(model, layout),
            typography_theme,
        },
    )))
}

#[inline(never)]
#[cfg(feature = "diagram-json")]
fn prepare_json_family<'parsed>(
    model: &'parsed diagrams::json::JsonDiagramModel,
    meta: &PresentationMetadata,
    execution: &LayoutExecution<'_>,
) -> Result<BuiltinFamilyArtifact<'parsed>> {
    let layout = crate::json::prepare_json_diagram(
        model,
        &meta.effective_config,
        meta.title.as_deref(),
        &execution.work_meter(),
        execution.text_measurer(),
    )?;
    Ok(BuiltinFamilyArtifact::Json(Box::new(FamilyPair::new(
        model, layout,
    ))))
}

#[inline(never)]
#[cfg(feature = "diagram-tree-view")]
fn prepare_tree_view_family<'parsed>(
    model: &'parsed diagrams::tree_view::TreeViewDiagramModel,
    meta: &PresentationMetadata,
    execution: &LayoutExecution<'_>,
) -> Result<BuiltinFamilyArtifact<'parsed>> {
    let (layout, theme) = crate::tree_view::prepare_tree_view_diagram(
        model,
        &meta.effective_config,
        execution.native_family_theme(),
        execution.text_measurer(),
    )?;
    Ok(BuiltinFamilyArtifact::TreeView(Box::new(
        TreeViewFamilyArtifact {
            pair: FamilyPair::new(model, layout),
            theme,
        },
    )))
}

// Keep these families' large theme/layout temporaries out of the heterogeneous router frame.
// Constrained-stack Architecture preparation otherwise inherits the largest unused match arm.
#[inline(never)]
#[cfg(feature = "diagram-packet")]
fn prepare_packet_family<'parsed>(
    model: &'parsed diagrams::packet::PacketDiagramModel,
    meta: &PresentationMetadata,
    execution: &LayoutExecution<'_>,
) -> Result<BuiltinFamilyArtifact<'parsed>> {
    let native = execution.native_family_theme();
    let style = crate::packet::PacketStyle::resolve(native, &meta.effective_config);
    let width = execution
        .family
        .fit_width()
        .map(|width| (width - 2.0 * native_canvas_padding(execution.family.session())).max(1.0));
    let measurer =
        custom_layout_measurer(execution).or_else(|| width.map(|_| execution.text_measurer()));
    let layout = if width.is_some() || measurer.is_some() {
        merman_render_structured::packet::prepare_packet_diagram(
            model,
            meta.title.as_deref(),
            &meta.effective_config,
            &style,
            measurer,
            width,
            execution.work_meter_ref(),
        )?
    } else {
        crate::packet::layout_packet_diagram_typed_controlled(
            model,
            meta.title.as_deref(),
            &meta.effective_config,
            execution.work_meter_ref().control(),
        )?
    };
    Ok(BuiltinFamilyArtifact::Packet(Box::new(
        PacketFamilyArtifact {
            pair: FamilyPair::new(model, layout),
            style,
        },
    )))
}

#[cfg(any(feature = "diagram-packet", feature = "diagram-quadrant-chart"))]
fn custom_layout_measurer<'a>(
    execution: &'a LayoutExecution<'_>,
) -> Option<&'a dyn crate::text::TextMeasurer> {
    #[cfg(feature = "native-compact")]
    if execution.family.session().prefers_native_compact_layout() {
        use crate::environment::{TextMeasurementPhase, TextMeasurementPolicy};
        // Retain Mermaid's fixed-metric geometry for Parity SVG and the default measurement profile.
        let route = execution
            .family
            .session()
            .text_measurement_route(TextMeasurementPhase::Layout);
        let default = TextMeasurementPolicy::deterministic().route(TextMeasurementPhase::Layout);
        return (route != default).then(|| execution.text_measurer());
    }
    #[cfg(not(feature = "native-compact"))]
    let _ = execution;
    None
}

#[inline(never)]
#[cfg(feature = "diagram-requirement")]
fn prepare_requirement_family<'parsed>(
    model: &'parsed diagrams::requirement::RequirementDiagramModel,
    meta: &PresentationMetadata,
    execution: &LayoutExecution<'_>,
) -> Result<BuiltinFamilyArtifact<'parsed>> {
    let native = execution
        .native_family_theme()
        .map(|theme| (theme, execution.family.session().canvas_background()));
    let paint_theme = crate::requirement::RequirementPaintThemePlan::resolve(
        native,
        &meta.effective_config,
        model,
        execution.work_meter_ref(),
    )?;
    let layout =
        crate::requirement::layout_requirement_diagram_typed_with_work_meter_and_typography(
            model,
            meta.effective_config.as_config(),
            execution.layout_backend(),
            execution.text_measurer(),
            paint_theme.css(),
            &execution.work_meter(),
            Some(execution),
        )?;
    Ok(BuiltinFamilyArtifact::Requirement(Box::new(
        RequirementFamilyArtifact {
            pair: FamilyPair::new(model, layout),
            paint_theme,
        },
    )))
}

#[inline(never)]
#[cfg(feature = "diagram-class")]
fn prepare_class_family<'parsed>(
    model: &'parsed ClassDiagram,
    meta: &PresentationMetadata,
    execution: &LayoutExecution<'_>,
) -> Result<BuiltinFamilyArtifact<'parsed>> {
    let (layout, routes, render_plan) =
        crate::class::prepare_class_diagram(model, &meta.effective_config, execution)?;
    Ok(BuiltinFamilyArtifact::Class(Box::new(
        ClassFamilyArtifact {
            pair: FamilyPair::new(model, layout),
            routes,
            render_plan,
        },
    )))
}

#[inline(never)]
#[cfg(feature = "diagram-venn")]
fn prepare_venn_family<'parsed>(
    model: &'parsed diagrams::venn::VennDiagramModel,
    meta: &PresentationMetadata,
    execution: &LayoutExecution<'_>,
) -> Result<BuiltinFamilyArtifact<'parsed>> {
    let (layout, style) = merman_render_charts::venn::prepare_venn_diagram(
        model,
        meta.title.as_deref(),
        &meta.effective_config,
        execution.native_family_theme(),
        execution.family.session().canvas_background(),
        execution.family.session().export_backdrop(),
        execution.work_meter_ref(),
    )?;
    Ok(BuiltinFamilyArtifact::Venn(Box::new(VennFamilyArtifact {
        pair: FamilyPair::new(model, layout),
        style,
    })))
}

#[inline(never)]
#[cfg(feature = "diagram-zenuml")]
fn prepare_zenuml_family<'parsed>(
    model: &'parsed diagrams::zenuml::ZenumlDiagramModel,
    meta: &PresentationMetadata,
    execution: &LayoutExecution<'_>,
) -> Result<BuiltinFamilyArtifact<'parsed>> {
    let (layout, style) = crate::zenuml::prepare_zenuml_diagram(
        model,
        &meta.effective_config,
        meta.title.as_deref(),
        execution.native_family_theme(),
        execution.family.session().canvas_background(),
        execution.text_measurer(),
        execution.work_meter_ref(),
    )?;
    Ok(BuiltinFamilyArtifact::Zenuml(Box::new(
        ZenumlFamilyArtifact {
            pair: FamilyPair::new(model, layout),
            style,
        },
    )))
}

#[inline(never)]
#[cfg(feature = "diagram-event-modeling")]
fn prepare_eventmodeling_family<'parsed>(
    model: &'parsed diagrams::event_modeling::EventModelingDiagramModel,
    meta: &PresentationMetadata,
    execution: &LayoutExecution<'_>,
) -> Result<BuiltinFamilyArtifact<'parsed>> {
    #[cfg_attr(not(feature = "layout-shoal-flat"), allow(unused_mut))]
    let shoal_active = {
        #[cfg(feature = "layout-shoal-flat")]
        {
            execution.layout_backend() == GraphLayoutBackend::Shoal
        }
        #[cfg(not(feature = "layout-shoal-flat"))]
        {
            false
        }
    };
    let fit_width_max_width = (shoal_active
        && execution.adaptation == crate::LayoutAdaptation::FitWidth
        && execution.container_width.is_finite()
        && execution.container_width > 0.0)
        .then(|| (execution.container_width - 2.0 * execution.canvas_padding().max(0.0)).max(1.0));
    let layout_options = crate::eventmodeling::EventModelingLayoutOptions {
        prevent_same_lane_overlap: shoal_active,
        fit_width_max_width,
    };
    #[cfg_attr(not(feature = "layout-shoal-flat"), allow(unused_mut))]
    let (mut layout, prepared) = crate::eventmodeling::prepare_eventmodeling_diagram_with_options(
        model,
        &meta.effective_config,
        execution.native_family_theme(),
        execution.text_measurer(),
        &execution.work_meter(),
        layout_options,
    )?;
    #[cfg(feature = "layout-shoal-flat")]
    if shoal_active {
        crate::eventmodeling::route_eventmodeling_relations(
            &mut layout,
            &prepared,
            &execution.work_meter(),
        )?;
    }
    Ok(BuiltinFamilyArtifact::EventModeling(Box::new(
        EventModelingFamilyArtifact {
            pair: FamilyPair::new(model, layout),
            prepared,
        },
    )))
}

#[inline(never)]
#[cfg(feature = "diagram-ishikawa")]
fn prepare_ishikawa_family<'parsed>(
    model: &'parsed diagrams::ishikawa::IshikawaDiagramModel,
    meta: &PresentationMetadata,
    execution: &LayoutExecution<'_>,
) -> Result<BuiltinFamilyArtifact<'parsed>> {
    let (layout, text_theme) = merman_render_structured::ishikawa::prepare_ishikawa_diagram(
        model,
        &meta.effective_config,
        execution.native_family_theme(),
        execution.text_measurer(),
    )?;
    Ok(BuiltinFamilyArtifact::Ishikawa(Box::new(
        IshikawaFamilyArtifact {
            pair: FamilyPair::new(model, layout),
            text_theme,
        },
    )))
}

#[inline(never)]
#[cfg(feature = "diagram-class")]
pub(super) fn prepare_class_render<'parsed>(
    parsed: &'parsed PresentationDiagram,
    options: &LayoutOptions,
    context: FamilyRenderContext,
) -> Result<FamilyRenderArtifact<'parsed>> {
    let meta = context.render_metadata(parsed.metadata());
    let model = parsed.model();
    let RenderSemanticModel::Class(model) = model else {
        unreachable!("Class render dispatch requires a Class semantic model")
    };
    let execution =
        LayoutExecution::new(options, context.execution(), Some(&meta.effective_config));
    let family = prepare_class_family(model, meta, &execution)?;
    FamilyRenderArtifact::new(parsed, family, context)
}

#[inline(never)]
#[cfg(all(
    feature = "diagram-architecture",
    any(feature = "layout-cytoscape", feature = "layout-shoal-flat")
))]
pub(super) fn prepare_architecture_render<'parsed>(
    parsed: &'parsed PresentationDiagram,
    options: &LayoutOptions,
    context: FamilyRenderContext,
) -> Result<FamilyRenderArtifact<'parsed>> {
    let meta = context.render_metadata(parsed.metadata());
    let model = parsed.model();
    let RenderSemanticModel::Architecture(model) = model else {
        unreachable!("Architecture render dispatch requires an Architecture semantic model")
    };
    let execution =
        LayoutExecution::new(options, context.execution(), Some(&meta.effective_config));
    let family = prepare_architecture_family(model, meta, &execution)?;
    FamilyRenderArtifact::new(parsed, family, context)
}

#[inline(never)]
pub(super) fn prepare_non_class_render<'parsed>(
    parsed: &'parsed PresentationDiagram,
    options: &LayoutOptions,
    context: FamilyRenderContext,
    #[allow(
        unused_variables,
        reason = "Only Flowchart-derived families use the preparation mode."
    )]
    preparation: FamilyPreparation,
) -> Result<FamilyRenderArtifact<'parsed>> {
    let meta = context.render_metadata(parsed.metadata());

    let diagram_type = meta.diagram_type.as_str();
    let execution =
        LayoutExecution::new(options, context.execution(), Some(&meta.effective_config));
    #[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
    if let Some(model) = parsed.render_graph() {
        let family = prepare_flowchart_family(
            model,
            crate::flowchart::presentation_context(parsed, model),
            meta,
            &execution,
            preparation,
        )?;
        return FamilyRenderArtifact::new(parsed, family, context);
    }
    let family = match parsed.model() {
        RenderSemanticModel::Error(model) => prepare_error_family(model, meta, &execution)?,
        #[cfg(feature = "diagram-mindmap")]
        RenderSemanticModel::Mindmap(model) => prepare_mindmap_family(model, meta, &execution)?,
        #[cfg(feature = "diagram-state")]
        RenderSemanticModel::State(model) => prepare_state_family(model, meta, &execution)?,
        #[cfg(feature = "diagram-sequence")]
        RenderSemanticModel::Sequence(model) => {
            use merman_render_sequence::preparation::prepare_sequence_diagram_with_math_policy;

            BuiltinFamilyArtifact::Sequence(prepare_pair(model, |model| {
                prepare_sequence_diagram_with_math_policy(
                    model,
                    meta.title.as_deref(),
                    &meta.effective_config,
                    execution
                        .native_family_theme()
                        .map(|theme| (theme, execution.family.session().canvas_background())),
                    execution.text_measurer(),
                    (
                        execution.math_backend(),
                        execution.family.session().compact_math_policy(),
                    ),
                    execution.work_meter(),
                )
            })?)
        }
        #[cfg(feature = "diagram-zenuml")]
        RenderSemanticModel::Zenuml(model) => prepare_zenuml_family(model, meta, &execution)?,
        #[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
        RenderSemanticModel::Flowchart(_) => unreachable!("handled by the flowchart provider"),
        #[cfg(any(feature = "layout-cytoscape", feature = "layout-shoal-flat"))]
        #[cfg(feature = "diagram-architecture")]
        RenderSemanticModel::Architecture(_) => {
            unreachable!("Architecture models use the stack-bounded family dispatch path")
        }
        #[cfg(not(any(feature = "layout-cytoscape", feature = "layout-shoal-flat")))]
        #[cfg(feature = "diagram-architecture")]
        RenderSemanticModel::Architecture(_) => {
            return Err(Error::MissingCapability {
                capability: crate::RenderCapability::LayoutCytoscape,
                diagram_type: diagram_type.to_string(),
            });
        }
        #[cfg(feature = "diagram-class")]
        RenderSemanticModel::Class(_) => {
            unreachable!("Class models use the stack-bounded family dispatch path")
        }
        #[cfg(feature = "diagram-c4")]
        RenderSemanticModel::C4(model) => prepare_c4_family(
            model,
            #[cfg(feature = "layout-shoal-flat")]
            parsed.render_context().c4_row_preferences(),
            meta,
            &execution,
        )?,
        #[cfg(feature = "diagram-cynefin")]
        RenderSemanticModel::Cynefin(model) => prepare_cynefin_family(model, meta, &execution)?,
        #[cfg(feature = "diagram-wardley")]
        RenderSemanticModel::Wardley(model) => prepare_wardley_family(model, meta, &execution)?,
        #[cfg(feature = "diagram-railroad")]
        RenderSemanticModel::Railroad(model) => {
            prepare_railroad_family(model, diagram_type, meta, &execution, preparation)?
        }
        #[cfg(feature = "diagram-kanban")]
        RenderSemanticModel::Kanban(model) => {
            BuiltinFamilyArtifact::Kanban(prepare_pair(model, |model| {
                let fit_width = execution.family.fit_width();
                crate::kanban::prepare_kanban_diagram(
                    model,
                    &meta.effective_config,
                    execution.native_family_theme(),
                    execution.text_measurer(),
                    execution.family.session().work_meter(),
                    fit_width,
                )
            })?)
        }
        #[cfg(feature = "diagram-gantt")]
        RenderSemanticModel::Gantt(model) => prepare_gantt_family(model, meta, &execution)?,
        #[cfg(feature = "diagram-pie")]
        RenderSemanticModel::Pie(model) => prepare_pie_family(model, meta, &execution)?,
        #[cfg(feature = "diagram-packet")]
        RenderSemanticModel::Packet(model) => prepare_packet_family(model, meta, &execution)?,
        #[cfg(feature = "diagram-timeline")]
        RenderSemanticModel::Timeline(model) => prepare_timeline_family(model, meta, &execution)?,
        #[cfg(feature = "diagram-journey")]
        RenderSemanticModel::Journey(model) => prepare_journey_family(model, meta, &execution)?,
        #[cfg(feature = "diagram-requirement")]
        RenderSemanticModel::Requirement(model) => {
            prepare_requirement_family(model, meta, &execution)?
        }
        #[cfg(feature = "diagram-sankey")]
        RenderSemanticModel::Sankey(model) => prepare_sankey_family(model, meta, &execution)?,
        #[cfg(feature = "diagram-radar")]
        RenderSemanticModel::Radar(model) => prepare_radar_family(model, meta, &execution)?,
        #[cfg(feature = "diagram-info")]
        RenderSemanticModel::Info(model) => prepare_info_family(model, meta, &execution)?,
        #[cfg(feature = "diagram-treemap")]
        RenderSemanticModel::Treemap(model) => prepare_treemap_family(model, meta, &execution)?,
        #[cfg(feature = "diagram-block")]
        RenderSemanticModel::Block(model) => prepare_block_family(model, meta, &execution)?,
        #[cfg(feature = "diagram-er")]
        RenderSemanticModel::Er(model) => prepare_er_family(
            model,
            #[cfg(feature = "layout-shoal-flat")]
            parsed.render_context().er_render_topology(),
            meta,
            &execution,
        )?,
        #[cfg(feature = "diagram-quadrant-chart")]
        RenderSemanticModel::QuadrantChart(model) => {
            prepare_quadrant_chart_family(model, meta, &execution)?
        }
        #[cfg(feature = "diagram-xychart")]
        RenderSemanticModel::XyChart(model) => prepare_xy_chart_family(model, meta, &execution)?,
        #[cfg(feature = "diagram-git-graph")]
        RenderSemanticModel::GitGraph(model) => prepare_gitgraph_family(model, meta, &execution)?,
        #[cfg(feature = "diagram-tree-view")]
        RenderSemanticModel::TreeView(model) => prepare_tree_view_family(model, meta, &execution)?,
        #[cfg(feature = "diagram-json")]
        RenderSemanticModel::Json(model) => prepare_json_family(model, meta, &execution)?,
        #[cfg(feature = "diagram-ishikawa")]
        RenderSemanticModel::Ishikawa(model) => prepare_ishikawa_family(model, meta, &execution)?,
        #[cfg(feature = "diagram-event-modeling")]
        RenderSemanticModel::EventModeling(model) => {
            prepare_eventmodeling_family(model, meta, &execution)?
        }
        #[cfg(feature = "diagram-venn")]
        RenderSemanticModel::Venn(model) => prepare_venn_family(model, meta, &execution)?,
        #[cfg(feature = "diagram-usecase")]
        RenderSemanticModel::Usecase(model) => {
            BuiltinFamilyArtifact::Usecase(prepare_pair(model, |model| {
                crate::usecase::prepare_usecase_diagram(model, &meta.effective_config, &execution)
            })?)
        }
        #[cfg(feature = "diagram-agentflow")]
        RenderSemanticModel::Agentflow(model) => {
            let (render_graph, render_context) = model.to_render_graph();
            let mut projected_metadata = Box::new(meta.clone());
            projected_metadata.effective_config = project_agentflow_flowchart_config(
                &meta.effective_config,
                execution.layout_backend(),
                execution.work_meter_ref().control(),
            )?;
            let flow = prepare_projected_flowchart(
                std::borrow::Cow::Owned(render_graph),
                std::borrow::Cow::Owned(render_context),
                &projected_metadata,
                &execution,
                preparation,
            )?;
            BuiltinFamilyArtifact::Agentflow {
                semantic: model,
                flow,
                projected_metadata,
            }
        }
        RenderSemanticModel::CustomJson(_) => {
            unreachable!("custom JSON models return before built-in family dispatch")
        }
        // Shared model features can be widened independently of this renderer's handlers.
        #[allow(unreachable_patterns)]
        _ => {
            return Err(Error::UnsupportedDiagram {
                diagram_type: diagram_type.to_owned(),
            });
        }
    };
    FamilyRenderArtifact::new(parsed, family, context)
}

#[cfg(all(test, feature = "diagram-er", feature = "layout-shoal"))]
mod tests {
    use super::*;
    use crate::environment::RenderEnvironment;
    use crate::resources::{RenderResourcePolicy, ResourceLimitId};
    use merman_core::{MermaidEngine, ParseOptions};

    #[test]
    fn er_topology_projection_and_family_preparation_enforce_exact_off_by_one_budget() {
        // Colliding subgraph/entity name forces er::topology::project through its full projection
        // loop, ending in trailing `work.charge_adapter(1)?` per relationship.
        let source = r#"---
config:
  layout: shoal
---
erDiagram
    A {
        int id
    }
    B {
        int id
    }
    subgraph A
        B
    end
    A ||--o{ B : owns
"#;
        let parsed = MermaidEngine::new()
            .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
            .unwrap()
            .unwrap()
            .into_presentation();
        let RenderSemanticModel::Er(model) = parsed.model() else {
            panic!("expected ER model");
        };
        let topology = parsed.render_context().er_render_topology();
        let policy = RenderResourcePolicy::unbounded_for_trusted_input();

        // 1. Direct scoped topology projection: exact fits, exact - 1 rejects.
        let probe_meter = std::sync::Arc::new(crate::resources::OperationWorkMeter::new(policy));
        let projected = crate::layout_work::OperationLayoutWorkControl::scope(
            std::sync::Arc::clone(&probe_meter),
            |work| crate::er::topology::project(model, topology, work),
        )
        .unwrap();
        assert!(projected.is_some());
        let project_exact = probe_meter.used();
        assert!(project_exact > 1);

        let project_off_by_one = std::sync::Arc::new(crate::resources::OperationWorkMeter::new(
            policy
                .with_limit(ResourceLimitId::MaxLayoutWorkUnits, project_exact - 1)
                .unwrap(),
        ));
        let project_err = crate::layout_work::OperationLayoutWorkControl::scope(
            std::sync::Arc::clone(&project_off_by_one),
            |work| crate::er::topology::project(model, topology, work),
        )
        .unwrap_err();
        assert!(matches!(
            project_err,
            Error::ResourceLimitExceeded(limit)
                if limit.limit == "max_layout_work_units" && limit.max == project_exact - 1
        ));

        // 2. Full family preparation (prepare_er_family): exact fits, exact - 1 rejects.
        let options = LayoutOptions::headless_svg_defaults();
        let full_probe = RenderEnvironment::deterministic()
            .with_resource_policy(policy)
            .begin_session()
            .unwrap();
        let full_probe_meter = std::sync::Arc::clone(full_probe.work_meter());
        prepare_layout(&parsed, &options, full_probe).unwrap();
        let full_exact = full_probe_meter.used();
        assert!(full_exact > project_exact);

        let exact_session = RenderEnvironment::deterministic()
            .with_resource_policy(
                policy
                    .with_limit(ResourceLimitId::MaxLayoutWorkUnits, full_exact)
                    .unwrap(),
            )
            .begin_session()
            .unwrap();
        let exact_meter = std::sync::Arc::clone(exact_session.work_meter());
        prepare_layout(&parsed, &options, exact_session).unwrap();
        assert_eq!(exact_meter.used(), full_exact);

        let denied_session = RenderEnvironment::deterministic()
            .with_resource_policy(
                policy
                    .with_limit(ResourceLimitId::MaxLayoutWorkUnits, full_exact - 1)
                    .unwrap(),
            )
            .begin_session()
            .unwrap();
        let err = match prepare_layout(&parsed, &options, denied_session) {
            Ok(_) => panic!("expected off-by-1 max_layout_work_units rejection"),
            Err(err) => err,
        };
        assert!(matches!(
            err,
            Error::ResourceLimitExceeded(limit)
                if limit.limit == "max_layout_work_units" && limit.max == full_exact - 1
        ));
    }
}
