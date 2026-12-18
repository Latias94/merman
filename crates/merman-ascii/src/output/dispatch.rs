//! Admission and dispatch for the terminal diagram families selected by this facade.

use crate::capability::{capability_for_diagram_type, local_handler_available};
use crate::{
    AsciiCapability, AsciiDiagram, AsciiError, AsciiGraphPresentation, AsciiGraphRoutingSpace,
    AsciiOutputEncoding, AsciiViewportPolicy, OverflowPolicy, Result,
};
use merman_ascii_core::options::ResolvedAsciiPolicies;
use merman_ascii_core::output::RenderedPrimary;
use merman_ascii_core::output::{FallbackContext, FamilyContext};
use merman_model::OperationPhase;

macro_rules! route_family {
    ($model:expr, $source:expr, $hook:ident, $context:expr) => {
        match $model {
            #[cfg(feature = "diagram-swimlane")]
            AsciiDiagram::Flowchart(model)
                if capability_for_diagram_type($source.diagram_type)
                    .is_some_and(|cap| cap.diagram_type == "swimlane") =>
            {
                super::graph::swimlane::$hook(model, $context)
            }
            #[cfg(feature = "diagram-agentflow")]
            AsciiDiagram::Agentflow(model) => super::agentflow::$hook(model, $context),
            #[cfg(feature = "diagram-architecture")]
            AsciiDiagram::Architecture(model) => super::architecture::$hook(model, $context),
            #[cfg(feature = "diagram-block")]
            AsciiDiagram::Block(model) => super::block::$hook(model, $context),
            #[cfg(feature = "diagram-c4")]
            AsciiDiagram::C4(model) => super::c4::$hook(model, $context),
            #[cfg(feature = "diagram-class")]
            AsciiDiagram::Class(model) => super::relation::class::$hook(model, $context),
            #[cfg(feature = "diagram-cynefin")]
            AsciiDiagram::Cynefin(model) => {
                merman_ascii_structured::cynefin::$hook(model, $context)
            }
            #[cfg(feature = "diagram-er")]
            AsciiDiagram::Er(model) => super::relation::er::$hook(model, $context),
            #[cfg(feature = "diagram-event-modeling")]
            AsciiDiagram::EventModeling(model) => {
                merman_ascii_structured::event_modeling::$hook(model, $context)
            }
            #[cfg(feature = "diagram-flowchart")]
            AsciiDiagram::Flowchart(model) => super::graph::flowchart::$hook(model, $context),
            #[cfg(feature = "diagram-gantt")]
            AsciiDiagram::Gantt(model) => super::gantt::$hook(*model, $context),
            #[cfg(feature = "diagram-git-graph")]
            AsciiDiagram::GitGraph(model) => super::git_graph::$hook(model, $context),
            #[cfg(feature = "diagram-info")]
            AsciiDiagram::Info(model) => merman_ascii_structured::info::$hook(model, $context),
            #[cfg(feature = "diagram-ishikawa")]
            AsciiDiagram::Ishikawa(model) => {
                merman_ascii_structured::ishikawa::$hook(model, $context)
            }
            #[cfg(feature = "diagram-journey")]
            AsciiDiagram::Journey(model) => {
                merman_ascii_structured::journey::$hook(model, $context)
            }
            #[cfg(feature = "diagram-json")]
            AsciiDiagram::Json(model) => merman_ascii_structured::json::$hook(model, $context),
            #[cfg(feature = "diagram-kanban")]
            AsciiDiagram::Kanban(model) => merman_ascii_structured::kanban::$hook(*model, $context),
            #[cfg(feature = "diagram-mindmap")]
            AsciiDiagram::Mindmap(model) => {
                merman_ascii_structured::mindmap::$hook(*model, $context)
            }
            #[cfg(feature = "diagram-packet")]
            AsciiDiagram::Packet(model) => super::packet::$hook(model, $context),
            #[cfg(feature = "diagram-pie")]
            AsciiDiagram::Pie(model) => super::pie::$hook(model, $context),
            #[cfg(feature = "diagram-quadrant-chart")]
            AsciiDiagram::QuadrantChart(model) => {
                merman_ascii_structured::quadrant_chart::$hook(model, $context)
            }
            #[cfg(feature = "diagram-radar")]
            AsciiDiagram::Radar(model) => merman_ascii_structured::radar::$hook(model, $context),
            #[cfg(feature = "diagram-railroad")]
            AsciiDiagram::Railroad(model) => {
                merman_ascii_structured::railroad::$hook(model, $context)
            }
            #[cfg(feature = "diagram-requirement")]
            AsciiDiagram::Requirement(model) => super::requirement::$hook(model, $context),
            #[cfg(feature = "diagram-sankey")]
            AsciiDiagram::Sankey(model) => merman_ascii_structured::sankey::$hook(model, $context),
            #[cfg(feature = "diagram-sequence")]
            AsciiDiagram::Sequence(model) => {
                merman_ascii_sequence::sequence::$hook(model, $context)
            }
            #[cfg(feature = "diagram-state")]
            AsciiDiagram::State(model) => super::graph::state::$hook(*model, $context),
            #[cfg(feature = "diagram-timeline")]
            AsciiDiagram::Timeline(model) => {
                merman_ascii_structured::timeline::$hook(model, $context)
            }
            #[cfg(feature = "diagram-tree-view")]
            AsciiDiagram::TreeView(model) => {
                merman_ascii_structured::tree_view::$hook(model, $context)
            }
            #[cfg(feature = "diagram-treemap")]
            AsciiDiagram::Treemap(model) => {
                merman_ascii_structured::treemap::$hook(model, $context)
            }
            #[cfg(feature = "diagram-usecase")]
            AsciiDiagram::Usecase(model) => super::usecase::$hook(model, $context),
            #[cfg(feature = "diagram-venn")]
            AsciiDiagram::Venn(model) => merman_ascii_structured::venn::$hook(model, $context),
            #[cfg(feature = "diagram-wardley")]
            AsciiDiagram::Wardley(model) => {
                merman_ascii_structured::wardley::$hook(model, $context)
            }
            #[cfg(feature = "diagram-zenuml")]
            AsciiDiagram::Zenuml(model) => super::zenuml::$hook(model, $context),
            #[cfg(feature = "diagram-xychart")]
            AsciiDiagram::XyChart { model, display } => {
                merman_ascii_structured::xychart::$hook(model, *display, $context)
            }
            _ => Err(AsciiError::UnsupportedDiagram {
                diagram_type: $model.kind().to_string(),
            }),
        }
    };
}

pub(crate) fn render_primary(
    model: &AsciiDiagram<'_>,
    ctx: FamilyContext<'_>,
) -> Result<RenderedPrimary> {
    let diagram_type = ctx.source.diagram_type;
    ctx.execution.checkpoint(OperationPhase::Admission)?;
    ctx.policies.options.validate()?;
    validate_local_handler(diagram_type)?;
    if !matches!(model, AsciiDiagram::Unsupported(_)) {
        validate_model_identity(model.kind(), diagram_type)?;
    }
    validate_primary_request(capability_for_diagram_type(diagram_type), ctx.policies)?;
    let rendered = route_family!(model, ctx.source, render_primary, ctx)?;
    ctx.execution.checkpoint(OperationPhase::Emit)?;
    Ok(rendered)
}

pub(crate) fn render_fallback(
    model: &AsciiDiagram<'_>,
    ctx: FallbackContext<'_>,
) -> Result<String> {
    ctx.family.execution.checkpoint(OperationPhase::Semantic)?;
    route_family!(model, ctx.family.source, render_fallback, ctx)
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
