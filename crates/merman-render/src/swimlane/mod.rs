#[cfg(all(
    feature = "layout-shoal-flat",
    any(feature = "diagram-flowchart", feature = "diagram-swimlane")
))]
mod prepare;
#[cfg(all(
    feature = "layout-shoal-flat",
    any(feature = "diagram-flowchart", feature = "diagram-swimlane")
))]
mod shoal;
#[cfg(all(
    feature = "layout-shoal-flat",
    any(feature = "diagram-flowchart", feature = "diagram-swimlane")
))]
pub(crate) use shoal::SwimlaneShoal;

#[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
use crate::LayoutExecution;
#[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
use crate::{Result, model::SwimlaneLayout};
#[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
use merman_model::families::flowchart::{
    FlowchartRenderContext, render_graph::RenderGraph as FlowchartModel,
};
#[cfg(all(
    feature = "layout-shoal-flat",
    any(feature = "diagram-flowchart", feature = "diagram-swimlane")
))]
use merman_render_flow::swimlane::working;
#[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
use merman_render_flow::swimlane::{FlowSwimlaneLayoutRequest, layout_flow_swimlane};
#[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
use {
    merman_model::presentation::PresentationConfig,
    merman_render_flow::swimlane::SwimlaneLayoutParts,
};

/// Lays out a Swimlane model under the resource policy owned by the render operation.
#[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
pub(crate) fn layout_swimlane_typed_with_work_meter_and_svg_label_sidecar(
    model: &FlowchartModel,
    render_label_sources: &FlowchartRenderContext,
    effective_config: &PresentationConfig,
    execution: &LayoutExecution<'_>,
    svg_label_sidecar: Option<&crate::flowchart::FlowchartSvgLabelSidecarBuilder>,
    edge_style_plan: &crate::svg::FlowchartEdgeStylePlan,
    #[cfg(feature = "layout-shoal-flat")] shoal_context: (
        &merman_render_flow::theme::FlowchartPreparedTheme,
        Option<&str>,
    ),
) -> Result<SwimlaneLayout> {
    #[cfg(feature = "layout-shoal-flat")]
    let (theme, diagram_title) = shoal_context;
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
    #[cfg(feature = "layout-shoal-flat")]
    let (projected, shoal) = if execution.layout_backend()
        == crate::layout_backend::GraphLayoutBackend::Shoal
    {
        let (projected, shoal) = merman_render_flow::swimlane::layout_canonical_flow_swimlane(
            request,
            theme,
            |input| {
                let route_style = crate::graph_layout::route_paint::RouteStyle::from_interpolate(
                    input.default_curve,
                    0.0,
                );
                shoal::solve(
                    input,
                    effective_config,
                    route_style.routing_style(),
                    execution,
                    (svg_label_sidecar, edge_style_plan, theme),
                    diagram_title,
                )
            },
        )?;
        (projected, Some(shoal))
    } else {
        (layout_flow_swimlane(request)?, None)
    };
    #[cfg(not(feature = "layout-shoal-flat"))]
    let projected = layout_flow_swimlane(request)?;

    let mut layout = assemble_layout(projected.parts);
    layout.edge_owners = projected.edge_owners;
    #[cfg(feature = "layout-shoal-flat")]
    {
        layout.shoal = shoal;
    }
    Ok(layout)
}

#[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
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
            feature = "layout-shoal-flat",
            any(feature = "diagram-flowchart", feature = "diagram-swimlane")
        ))]
        shoal: None,
        bounds,
    }
}
