#[cfg(all(
    feature = "layout-shoal",
    any(feature = "diagram-flowchart", feature = "diagram-swimlane")
))]
mod prepare;
#[cfg(all(
    feature = "layout-shoal",
    any(feature = "diagram-flowchart", feature = "diagram-swimlane")
))]
mod shoal;
#[cfg(all(
    feature = "layout-shoal",
    any(feature = "diagram-flowchart", feature = "diagram-swimlane")
))]
pub(crate) use shoal::SwimlaneShoal;

#[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
use crate::LayoutExecution;
use crate::Result;
#[cfg(any(feature = "diagram-er", feature = "diagram-mindmap"))]
use crate::model::LayoutEdge;
#[cfg(feature = "diagram-mindmap")]
use crate::model::LayoutNode;
#[cfg(feature = "diagram-er")]
use crate::model::SwimlaneDirection;
use crate::model::SwimlaneLayout;
#[cfg(any(feature = "diagram-er", feature = "diagram-mindmap"))]
use crate::resources::OperationWorkMeter;
#[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
use merman_model::families::flowchart::{FlowchartModel, FlowchartRenderContext};
#[cfg(any(
    feature = "diagram-flowchart",
    feature = "diagram-mindmap",
    feature = "diagram-swimlane"
))]
use merman_model::presentation::PresentationConfig;
#[cfg(feature = "diagram-er")]
pub(crate) use merman_render_flow::swimlane::MeasuredNode;
use merman_render_flow::swimlane::SwimlaneLayoutParts;
#[cfg(all(
    feature = "layout-shoal",
    any(feature = "diagram-flowchart", feature = "diagram-swimlane")
))]
use merman_render_flow::swimlane::working;
#[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
use merman_render_flow::swimlane::{FlowSwimlaneLayoutRequest, layout_flow_swimlane};
#[cfg(any(feature = "diagram-er", feature = "diagram-mindmap"))]
use std::sync::Arc;

// The facade's Flow selectors own BPMN outlines even when other crates unify Flow features.
#[cfg(any(feature = "diagram-er", feature = "diagram-mindmap"))]
const USE_BPMN_DRAWN_SIZE: bool = cfg!(any(
    feature = "diagram-flowchart",
    feature = "diagram-swimlane"
));

#[cfg(feature = "diagram-mindmap")]
pub(crate) fn layout_flat(
    measured: &[(&LayoutNode, &str)],
    edges: &[LayoutEdge],
    config: &PresentationConfig,
    work_meter: Arc<OperationWorkMeter>,
) -> Result<SwimlaneLayout> {
    merman_render_flow::swimlane::layout_flat(
        measured,
        edges,
        config,
        USE_BPMN_DRAWN_SIZE,
        work_meter,
    )
    .map(assemble_layout)
}

#[cfg(feature = "diagram-er")]
pub(crate) fn layout_compound(
    measured: &[MeasuredNode<'_>],
    edges: &[LayoutEdge],
    direction: SwimlaneDirection,
    config: &(impl crate::config::ConfigLookup + ?Sized),
    spacing: (f64, f64),
    work_meter: Arc<OperationWorkMeter>,
) -> Result<SwimlaneLayout> {
    merman_render_flow::swimlane::layout_compound(
        measured,
        edges,
        direction,
        config,
        spacing,
        USE_BPMN_DRAWN_SIZE,
        work_meter,
    )
    .map(assemble_layout)
}

/// Lays out a Swimlane model under the resource policy owned by the render operation.
#[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
pub(crate) fn layout_swimlane_typed_with_work_meter_and_svg_label_sidecar(
    model: &FlowchartModel,
    render_label_sources: &FlowchartRenderContext,
    effective_config: &PresentationConfig,
    execution: &LayoutExecution<'_>,
    svg_label_sidecar: Option<&crate::flowchart::FlowchartSvgLabelSidecarBuilder>,
    edge_style_plan: &crate::svg::FlowchartEdgeStylePlan,
) -> Result<SwimlaneLayout> {
    let request = FlowSwimlaneLayoutRequest {
        model,
        render_context: render_label_sources,
        effective_config,
        work_meter: execution.work_meter(),
        measurer: execution.text_measurer(),
        math_renderer: execution.math_renderer(),
        svg_label_sidecar,
        edge_style_plan,
    };
    #[cfg(feature = "layout-shoal")]
    let (projected, shoal) = if execution.layout_backend()
        == crate::layout_backend::GraphLayoutBackend::Shoal
    {
        let edge_style = execution
            .native_family_theme()
            .map(|theme| theme.form.edge_style);
        let (projected, shoal) = merman_render_flow::swimlane::layout_canonical_flow_swimlane(
            request,
            edge_style,
            |input| {
                let route_style = crate::graph_layout::route_paint::RouteStyle::from_interpolate(
                    input.default_curve,
                    0.0,
                );
                shoal::solve(
                    input.working,
                    &input.render_model,
                    input.visible_edges,
                    effective_config,
                    (input.config, route_style.routing_style()),
                    execution,
                    (svg_label_sidecar, edge_style_plan),
                )
            },
        )?;
        (projected, Some(shoal))
    } else {
        (layout_flow_swimlane(request)?, None)
    };
    #[cfg(not(feature = "layout-shoal"))]
    let projected = layout_flow_swimlane(request)?;

    let mut layout = assemble_layout(projected.parts);
    layout.edge_owners = projected.edge_owners;
    #[cfg(feature = "layout-shoal")]
    {
        layout.shoal = shoal;
    }
    Ok(layout)
}

fn assemble_layout(
    (direction, nodes, lanes, edges, bounds): SwimlaneLayoutParts,
) -> SwimlaneLayout {
    SwimlaneLayout {
        direction,
        nodes,
        lanes,
        edges,
        #[cfg(any(
            feature = "diagram-flowchart",
            feature = "diagram-swimlane",
            feature = "diagram-agentflow"
        ))]
        edge_owners: crate::flowchart::FlowchartEdgeOwners::default(),
        #[cfg(all(
            feature = "layout-shoal",
            any(feature = "diagram-flowchart", feature = "diagram-swimlane")
        ))]
        shoal: None,
        bounds,
    }
}
