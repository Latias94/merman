//! Admission and dispatch for the terminal diagram families selected by this facade.

use crate::capability::{capability_for_diagram_type, local_handler_available};
use crate::{
    AsciiCapability, AsciiDiagram, AsciiError, AsciiGraphPresentation, AsciiGraphRoutingSpace,
    AsciiOutputEncoding, AsciiRenderOptions, AsciiSourceContext, AsciiViewportPolicy,
    OverflowPolicy, Result,
};
use merman_ascii_core::operation::AsciiExecution;
use merman_ascii_core::options::ResolvedAsciiPolicies;
use merman_ascii_core::output::RenderedPrimary;
use merman_model::{OperationPhase, time::LocalTimeZone};

pub(crate) fn render_primary(
    model: &AsciiDiagram<'_>,
    diagram_type: &str,
    options: &AsciiRenderOptions,
    policies: &ResolvedAsciiPolicies,
    execution: AsciiExecution<'_>,
    _local_time_zone: &LocalTimeZone,
    _source: AsciiSourceContext<'_>,
) -> Result<RenderedPrimary> {
    execution.checkpoint(OperationPhase::Admission)?;
    options.validate()?;
    validate_local_handler(diagram_type)?;
    if !matches!(model, AsciiDiagram::Unsupported(_)) {
        validate_model_identity(model.kind(), diagram_type)?;
    }
    validate_primary_request(capability_for_diagram_type(diagram_type), policies)?;

    let _static_primary = |text| {
        RenderedPrimary::new(
            text,
            super::projection_for(capability_for_diagram_type(diagram_type)),
        )
    };
    let rendered = match model {
        #[cfg(feature = "diagram-agentflow")]
        AsciiDiagram::Agentflow(agentflow_model) => super::retained::render_agentflow(
            agentflow_model,
            options,
            policies.layout.agentflow,
            _source,
            execution,
        ),
        #[cfg(feature = "diagram-architecture")]
        AsciiDiagram::Architecture(model) => {
            super::retained::render_architecture(model, options, _source, execution)
        }
        #[cfg(feature = "diagram-requirement")]
        AsciiDiagram::Requirement(model) => super::retained::render_requirement(
            model,
            options,
            policies.layout.requirement,
            _source,
            execution,
        ),
        #[cfg(feature = "diagram-c4")]
        AsciiDiagram::C4(model) => super::retained::render_c4(model, options, _source, execution),
        #[cfg(feature = "diagram-block")]
        AsciiDiagram::Block(model) => {
            merman_ascii_graph::render_block_diagram_with_execution(model, options, execution)
                .map(_static_primary)
        }
        #[cfg(feature = "diagram-class")]
        AsciiDiagram::Class(model) => {
            merman_ascii_graph::render_class_diagram_with_execution(model, options, execution)
                .map(_static_primary)
        }
        #[cfg(feature = "diagram-cynefin")]
        AsciiDiagram::Cynefin(model) => {
            merman_ascii_structured::render_cynefin_model(model, options, &execution)
                .map(_static_primary)
        }
        #[cfg(feature = "diagram-er")]
        AsciiDiagram::Er(model) => {
            merman_ascii_graph::render_er_diagram_with_execution(model, options, execution)
                .map(_static_primary)
        }
        #[cfg(feature = "diagram-event-modeling")]
        AsciiDiagram::EventModeling(model) => {
            merman_ascii_structured::render_event_modeling_model(model, options, &execution)
                .map(_static_primary)
        }
        #[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
        AsciiDiagram::Flowchart(model) => merman_ascii_graph::render_flowchart_model(
            model,
            options,
            policies.layout.flowchart,
            &execution,
        )
        .map(_static_primary),
        #[cfg(feature = "diagram-gantt")]
        AsciiDiagram::Gantt(model) => {
            super::retained::render_gantt(*model, options, _local_time_zone, _source, execution)
        }
        #[cfg(feature = "diagram-git-graph")]
        AsciiDiagram::GitGraph(model) => {
            super::retained::render_git_graph(model, options, _source, execution)
        }
        #[cfg(feature = "diagram-info")]
        AsciiDiagram::Info(model) => {
            merman_ascii_structured::render_info_model(model, options, &execution)
                .map(_static_primary)
        }
        #[cfg(feature = "diagram-ishikawa")]
        AsciiDiagram::Ishikawa(model) => {
            merman_ascii_structured::render_ishikawa_model(model, options, &execution)
                .map(_static_primary)
        }
        #[cfg(feature = "diagram-journey")]
        AsciiDiagram::Journey(model) => {
            merman_ascii_structured::render_journey_model(model, options, &execution)
                .map(_static_primary)
        }
        #[cfg(feature = "diagram-json")]
        AsciiDiagram::Json(model) => {
            let collapse_depth = _source
                .semantic_config
                .get_path(&["json", "collapseDepth"])
                .and_then(|value| {
                    value
                        .as_u64()
                        .or_else(|| value.as_i64().filter(|n| *n >= 0).map(|n| n as u64))
                })
                .map(|depth| usize::try_from(depth).unwrap_or(usize::MAX));
            merman_ascii_structured::render_json_model(model, collapse_depth, options, &execution)
                .map(_static_primary)
        }
        #[cfg(feature = "diagram-kanban")]
        AsciiDiagram::Kanban(model) => {
            merman_ascii_structured::render_kanban_model(*model, options, &execution)
                .map(_static_primary)
        }
        #[cfg(feature = "diagram-mindmap")]
        AsciiDiagram::Mindmap(model) => {
            merman_ascii_structured::render_mindmap_model(*model, options, &execution)
                .map(_static_primary)
        }
        #[cfg(feature = "diagram-packet")]
        AsciiDiagram::Packet(model) => merman_ascii_structured::render_packet_model(
            model,
            options,
            Some(_source.semantic_config),
            &execution,
        ),
        #[cfg(feature = "diagram-pie")]
        AsciiDiagram::Pie(model) => super::retained::render_pie(model, options, _source, execution),
        #[cfg(feature = "diagram-quadrant-chart")]
        AsciiDiagram::QuadrantChart(model) => {
            merman_ascii_structured::render_quadrant_chart_model(model, options, &execution)
                .map(_static_primary)
        }
        #[cfg(feature = "diagram-radar")]
        AsciiDiagram::Radar(model) => {
            merman_ascii_structured::render_radar_model(model, options, &execution)
                .map(_static_primary)
        }
        #[cfg(feature = "diagram-railroad")]
        AsciiDiagram::Railroad(model) => {
            merman_ascii_structured::render_railroad_model(model, options, &execution)
                .map(_static_primary)
        }
        #[cfg(feature = "diagram-sankey")]
        AsciiDiagram::Sankey(model) => {
            merman_ascii_structured::render_sankey_model(model, options, &execution)
                .map(_static_primary)
        }
        #[cfg(feature = "diagram-sequence")]
        AsciiDiagram::Sequence(model) => merman_ascii_sequence::render_sequence_model(
            model,
            options,
            policies.layout.sequence,
            &execution,
        )
        .map(_static_primary),
        #[cfg(feature = "diagram-state")]
        AsciiDiagram::State(model) => merman_ascii_graph::render_state_model(
            *model,
            options,
            policies.layout.state,
            &execution,
        )
        .map(_static_primary),
        #[cfg(feature = "diagram-timeline")]
        AsciiDiagram::Timeline(model) => {
            merman_ascii_structured::render_timeline_model(model, options, &execution)
                .map(_static_primary)
        }
        #[cfg(feature = "diagram-xychart")]
        AsciiDiagram::XyChart { model, display } => merman_ascii_structured::render_xychart_model(
            model,
            *display,
            options,
            policies.layout.xychart,
            &execution,
        )
        .map(_static_primary),
        #[cfg(feature = "diagram-tree-view")]
        AsciiDiagram::TreeView(model) => {
            merman_ascii_structured::render_tree_view_model(model, options, &execution)
                .map(_static_primary)
        }
        #[cfg(feature = "diagram-treemap")]
        AsciiDiagram::Treemap(model) => {
            merman_ascii_structured::render_treemap_model(model, options, &execution)
                .map(_static_primary)
        }
        #[cfg(feature = "diagram-usecase")]
        AsciiDiagram::Usecase(model) => merman_ascii_graph::render_usecase_diagram_with_execution(
            model,
            options,
            policies.layout.usecase,
            execution,
        )
        .map(_static_primary),
        #[cfg(feature = "diagram-venn")]
        AsciiDiagram::Venn(model) => {
            merman_ascii_structured::render_venn_model(model, options, &execution)
                .map(_static_primary)
        }
        #[cfg(feature = "diagram-wardley")]
        AsciiDiagram::Wardley(model) => {
            merman_ascii_structured::render_wardley_model(model, options, &execution)
                .map(_static_primary)
        }
        #[cfg(feature = "diagram-zenuml")]
        AsciiDiagram::Zenuml(model) => {
            super::retained::render_zenuml(model, options, _source, execution)
        }
        _ => Err(AsciiError::UnsupportedDiagram {
            diagram_type: model.kind().to_string(),
        }),
    }?;
    execution.checkpoint(OperationPhase::Emit)?;
    Ok(rendered)
}

pub(crate) fn validate_local_handler(diagram_type: &str) -> Result<()> {
    if local_handler_available(diagram_type) {
        Ok(())
    } else {
        Err(AsciiError::UnsupportedDiagram {
            diagram_type: diagram_type.to_string(),
        })
    }
}

pub(crate) fn validate_model_identity(kind: &str, diagram_type: &str) -> Result<()> {
    let actual = capability_for_diagram_type(kind).map(|capability| capability.diagram_type);
    let requested =
        capability_for_diagram_type(diagram_type).map(|capability| capability.diagram_type);
    if actual == requested || (kind == "flowchart" && requested == Some("swimlane")) {
        return Ok(());
    }
    Err(AsciiError::InvalidOption {
        field: "diagram_type",
        message: "does not match the borrowed terminal model family",
    })
}

pub(crate) fn validate_primary_request(
    capability: Option<AsciiCapability>,
    policies: &ResolvedAsciiPolicies,
) -> Result<()> {
    let Some(capability) = capability.filter(|capability| capability.is_supported()) else {
        return Ok(());
    };
    if policies.options.graph_routing_space == AsciiGraphRoutingSpace::Fixed
        && capability.diagram_type != "flowchart"
    {
        return Err(AsciiError::InvalidOption {
            field: "graph_routing_space",
            message: "fixed routing space is only available for flat Flowchart diagrams",
        });
    }
    if !capability.supports_graph_presentation(policies.options.graph_presentation) {
        return Err(AsciiError::InvalidOption {
            field: "graph_presentation",
            message: "is not admitted for this diagram family",
        });
    }
    if policies.options.graph_presentation == AsciiGraphPresentation::Adaptive
        && policies.output.encoding != AsciiOutputEncoding::Plain
    {
        return Err(AsciiError::InvalidOption {
            field: "graph_presentation",
            message: "adaptive graph presentation requires Plain output",
        });
    }
    if !capability.supports_layout_profile(policies.layout.profile) {
        return Err(AsciiError::InvalidOption {
            field: "layout_profile",
            message: "is not admitted for this diagram family",
        });
    }
    if !capability.supports_width_profile(policies.output.terminal_width_profile) {
        return Err(AsciiError::InvalidOption {
            field: "terminal_width_profile",
            message: "is not admitted for this diagram family",
        });
    }
    if !capability.supports_encoding(policies.output.encoding) {
        return Err(AsciiError::InvalidOption {
            field: "color_mode",
            message: "is not admitted for this diagram family",
        });
    }
    Ok(())
}

pub(crate) fn validate_fallback_request(
    capability: Option<AsciiCapability>,
    policies: &ResolvedAsciiPolicies,
    viewport: AsciiViewportPolicy,
) -> Result<()> {
    if viewport.overflow != OverflowPolicy::Fallback {
        return Ok(());
    }
    let Some(capability) = capability.filter(|capability| capability.is_supported()) else {
        return Ok(());
    };
    if !capability.supports_fallback_encoding(policies.output.encoding) {
        return Err(AsciiError::InvalidOption {
            field: "ascii_viewport.overflow",
            message: "fallback is not admitted for the selected output encoding",
        });
    }
    Ok(())
}
