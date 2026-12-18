use super::charset::GraphCharset;
#[cfg(test)]
use super::layout::layout_graph_with_resources;
use super::layout::{GraphLayout, GroupLayout, NodeLayout, graph_canvas_extent};
use super::model::{AsciiGraph, GraphGroupKind, GraphGroupStyle, GraphNodeShape};
use super::routing;
use super::surface::{GraphSurface, OutputTransform, TransformedSurface};
use crate::canvas::Canvas as RawCanvas;
use crate::color::AsciiColorRole;
use crate::error::{AsciiError, Result};
use crate::operation::AsciiExecution;
#[cfg(any(
    test,
    feature = "diagram-flowchart",
    feature = "diagram-swimlane",
    feature = "diagram-state",
    feature = "diagram-usecase",
    feature = "diagram-agentflow",
    feature = "diagram-requirement",
    feature = "diagram-block",
    feature = "diagram-architecture",
    feature = "diagram-c4"
))]
use crate::options::AsciiRenderOptions;
use crate::options::GraphLayoutPolicy;
#[cfg(test)]
use crate::resource::AsciiResourcePolicy;
use crate::resource::{AsciiResourceLimitPhase, ResourceContext};

type Canvas<'surface> = dyn GraphSurface + 'surface;

mod shapes;
use shapes::{
    draw_node_foreground, redraw_transformed_node_compartments, redraw_transformed_node_labels,
};

struct CooperativeSurface<'canvas, 'surface, 'execution> {
    inner: &'canvas mut Canvas<'surface>,
    execution: AsciiExecution<'execution>,
    iteration: usize,
}

impl<'canvas, 'surface, 'execution> CooperativeSurface<'canvas, 'surface, 'execution> {
    fn new(inner: &'canvas mut Canvas<'surface>, execution: AsciiExecution<'execution>) -> Self {
        Self {
            inner,
            execution,
            iteration: 0,
        }
    }

    fn checkpoint(&mut self) -> Result<()> {
        self.execution
            .checkpoint_loop(merman_model::OperationPhase::Emit, self.iteration)?;
        self.iteration = self.iteration.saturating_add(1);
        Ok(())
    }
}

impl GraphSurface for CooperativeSurface<'_, '_, '_> {
    fn get(&self, x: usize, y: usize) -> Option<char> {
        self.inner.get(x, y)
    }

    fn set(&mut self, x: usize, y: usize, ch: char) -> Result<()> {
        self.checkpoint()?;
        self.inner.set(x, y, ch)
    }

    fn set_role(&mut self, x: usize, y: usize, ch: char, role: AsciiColorRole) -> Result<()> {
        self.checkpoint()?;
        self.inner.set_role(x, y, ch, role)
    }

    fn set_color(&mut self, x: usize, y: usize, ch: char, color: crate::AsciiRgb) -> Result<()> {
        self.checkpoint()?;
        self.inner.set_color(x, y, ch, color)
    }

    fn set_canvas_color(
        &mut self,
        x: usize,
        y: usize,
        ch: char,
        color: crate::canvas::CanvasColor,
    ) -> Result<()> {
        self.checkpoint()?;
        self.inner.set_canvas_color(x, y, ch, color)
    }

    fn set_background_color(&mut self, x: usize, y: usize, color: crate::AsciiRgb) {
        self.inner.set_background_color(x, y, color);
    }

    fn write_text_role(
        &mut self,
        x: usize,
        y: usize,
        text: &str,
        role: AsciiColorRole,
    ) -> Result<()> {
        self.checkpoint()?;
        self.inner.write_text_role(x, y, text, role)
    }

    fn write_text_color(
        &mut self,
        x: usize,
        y: usize,
        text: &str,
        color: crate::AsciiRgb,
    ) -> Result<()> {
        self.checkpoint()?;
        self.inner.write_text_color(x, y, text, color)
    }
}

struct PreparedGraphRender {
    charset: GraphCharset,
    layout_policy: GraphLayoutPolicy,
    graph_layout: GraphLayout,
    route_scene: routing::RouteScene,
    width: usize,
    height: usize,
    output_transform: OutputTransform,
}

#[cfg(test)]
pub(crate) fn render_graph(
    graph: &AsciiGraph,
    options: &AsciiRenderOptions,
    policy: AsciiResourcePolicy,
) -> Result<String> {
    let mut resources = ResourceContext::new(policy);
    render_graph_with_resources_and_execution(
        graph,
        options,
        &mut resources,
        AsciiExecution::for_test(&policy),
    )
}

#[cfg(test)]
pub(crate) fn render_graph_with_resources(
    graph: &AsciiGraph,
    options: &AsciiRenderOptions,
    resources: &mut ResourceContext,
) -> Result<String> {
    let policy = resources.policy();
    render_graph_with_resources_and_execution(
        graph,
        options,
        resources,
        AsciiExecution::for_test(&policy),
    )
}

#[cfg(test)]
pub(crate) fn render_graph_with_execution(
    graph: &AsciiGraph,
    options: &AsciiRenderOptions,
    execution: AsciiExecution<'_>,
) -> Result<String> {
    let mut resources = ResourceContext::new(*execution.resources());
    render_graph_with_resources_and_execution(graph, options, &mut resources, execution)
}

#[cfg(test)]
fn render_graph_with_resources_and_execution(
    graph: &AsciiGraph,
    options: &AsciiRenderOptions,
    resources: &mut ResourceContext,
    execution: AsciiExecution<'_>,
) -> Result<String> {
    render_graph_with_resolved_policy_and_execution(
        graph,
        options,
        options.flowchart_layout().graph_policy(),
        resources,
        execution,
    )
}

#[cfg(any(
    test,
    feature = "diagram-flowchart",
    feature = "diagram-swimlane",
    feature = "diagram-state",
    feature = "diagram-usecase",
    feature = "diagram-agentflow",
    feature = "diagram-requirement"
))]
pub(crate) fn render_graph_with_resolved_policy_and_execution(
    graph: &AsciiGraph,
    options: &AsciiRenderOptions,
    layout_policy: GraphLayoutPolicy,
    resources: &mut ResourceContext,
    execution: AsciiExecution<'_>,
) -> Result<String> {
    let transaction = resources.clone();
    transaction.transaction(|_| {
        let result = transaction.transaction_preserving_layout_work(|_| {
            render_graph_with_resolved_policy_and_execution_inner(
                graph,
                options,
                layout_policy,
                resources,
                execution,
            )
        });
        match result {
            // Recoverable misses discard speculative document cells while retaining graph work.
            Err(error)
                if execution.preserves_graph_work_on_error(&error, options.graph_presentation) =>
            {
                Ok(Err(error))
            }
            Ok(rendered) => Ok(Ok(rendered)),
            Err(error) => Err(error),
        }
    })?
}

#[cfg(any(
    test,
    feature = "diagram-flowchart",
    feature = "diagram-swimlane",
    feature = "diagram-state",
    feature = "diagram-usecase",
    feature = "diagram-agentflow",
    feature = "diagram-requirement"
))]
fn render_graph_with_resolved_policy_and_execution_inner(
    graph: &AsciiGraph,
    options: &AsciiRenderOptions,
    layout_policy: GraphLayoutPolicy,
    resources: &mut ResourceContext,
    execution: AsciiExecution<'_>,
) -> Result<String> {
    debug_assert_eq!(resources.policy(), *execution.resources());
    options.validate()?;
    if graph.nodes.is_empty() && graph.groups.is_empty() {
        return Ok(String::new());
    }

    let mut layout_resources =
        execution.resource_context(resources, merman_model::OperationPhase::Layout);
    let prepared =
        prepare_graph_render_controlled(graph, &layout_policy, &mut layout_resources, execution)?;
    let mut emit_resources =
        execution.resource_context(&layout_resources, merman_model::OperationPhase::Emit);
    paint_graph_render_controlled(prepared, &mut emit_resources, execution)?
        .finish_with_options_with_execution(options, execution)
}

/// A planned graph component whose geometry has been admitted before canvas painting.
#[cfg(any(feature = "diagram-class", feature = "diagram-er"))]
pub(crate) struct PreparedGraphCanvas(PreparedGraphRender);

#[cfg(any(feature = "diagram-class", feature = "diagram-er"))]
impl PreparedGraphCanvas {
    pub(crate) fn paint(
        self,
        resources: &ResourceContext,
        execution: AsciiExecution<'_>,
    ) -> Result<RawCanvas> {
        let execution = execution.with_viewport(crate::AsciiViewportPolicy::unrestricted());
        let mut emit = execution.resource_context(resources, merman_model::OperationPhase::Emit);
        paint_graph_render_controlled(self.0, &mut emit, execution)
    }
}

/// Plans one component for a caller that admits the combined document before painting.
#[cfg(any(feature = "diagram-class", feature = "diagram-er"))]
pub(crate) fn prepare_graph_canvas(
    graph: &AsciiGraph,
    layout_policy: &GraphLayoutPolicy,
    resources: &ResourceContext,
    execution: AsciiExecution<'_>,
    planning_allowance: Option<usize>,
    admit_extent: impl FnOnce(usize, usize) -> Result<()>,
) -> Result<PreparedGraphCanvas> {
    let budget = crate::operation::GraphPlanningBudget::for_presentation_and_policy(
        crate::AsciiGraphPresentation::Strict,
        resources.policy(),
    );
    let execution = execution
        .with_viewport(crate::AsciiViewportPolicy::unrestricted())
        .with_component_graph_planning(&budget);
    let mut layout = execution.resource_context(resources, merman_model::OperationPhase::Layout);
    let mut planning = match planning_allowance {
        Some(work) => layout.clone().with_planning_work_allowance(work),
        None => layout.clone(),
    };
    execution.checkpoint(merman_model::OperationPhase::Layout)?;
    let charset = GraphCharset::for_policy(layout_policy);
    let super::planning::PlannedGraph {
        layout: graph_layout,
        routes: route_scene_plan,
    } = super::planning::plan_graph(graph, layout_policy, &charset, &mut planning, execution)?;
    let prepared = prepare_routed_graph_render(
        graph,
        graph_layout,
        route_scene_plan,
        layout_policy,
        &mut layout,
        execution,
    )?;
    admit_extent(prepared.width, prepared.height)?;
    Ok(PreparedGraphCanvas(prepared))
}

#[cfg(any(
    test,
    feature = "diagram-flowchart",
    feature = "diagram-swimlane",
    feature = "diagram-state",
    feature = "diagram-usecase",
    feature = "diagram-agentflow",
    feature = "diagram-requirement"
))]
fn prepare_graph_render_controlled(
    graph: &AsciiGraph,
    layout_policy: &GraphLayoutPolicy,
    resources: &mut ResourceContext,
    execution: AsciiExecution<'_>,
) -> Result<PreparedGraphRender> {
    execution.checkpoint(merman_model::OperationPhase::Layout)?;
    let charset = GraphCharset::for_policy(layout_policy);
    let super::planning::PlannedGraph {
        layout: graph_layout,
        routes: route_scene_plan,
    } = super::planning::plan_graph(graph, layout_policy, &charset, resources, execution)?;
    prepare_routed_graph_render(
        graph,
        graph_layout,
        route_scene_plan,
        layout_policy,
        resources,
        execution,
    )
}

/// Uses the same route, viewport, resource, and painting contract for family-owned positions.
#[cfg(any(
    feature = "diagram-architecture",
    feature = "diagram-block",
    feature = "diagram-c4"
))]
pub(super) fn render_positioned_graph(
    graph: &AsciiGraph,
    graph_layout: GraphLayout,
    options: &AsciiRenderOptions,
    layout_policy: &GraphLayoutPolicy,
    resources: &mut ResourceContext,
    execution: AsciiExecution<'_>,
) -> Result<String> {
    let transaction = resources.clone();
    transaction.transaction(|_| {
        let result = transaction.transaction_preserving_layout_work(|_| {
            options.validate()?;
            execution.rebind_resource_context(resources, merman_model::OperationPhase::Layout);
            execution.checkpoint(merman_model::OperationPhase::Layout)?;
            let charset = GraphCharset::for_policy(layout_policy);
            let input =
                routing::SceneRoutingInput::try_new(graph, &graph.edges, &charset, resources)?;
            let routes = routing::route_scene_with_input(
                graph,
                &graph_layout,
                &input,
                &charset,
                layout_policy,
                resources,
                execution,
            )?;
            let prepared = prepare_routed_graph_render(
                graph,
                graph_layout,
                routes,
                layout_policy,
                resources,
                execution,
            )?;
            let mut emit_resources =
                execution.resource_context(resources, merman_model::OperationPhase::Emit);
            paint_graph_render_controlled(prepared, &mut emit_resources, execution)?
                .finish_with_options_with_execution(options, execution)
        });
        match result {
            Err(error)
                if execution.preserves_graph_work_on_error(&error, options.graph_presentation) =>
            {
                Ok(Err(error))
            }
            Ok(rendered) => Ok(Ok(rendered)),
            Err(error) => Err(error),
        }
    })?
}

fn prepare_routed_graph_render(
    graph: &AsciiGraph,
    graph_layout: GraphLayout,
    route_scene_plan: routing::RouteScenePlan<'_>,
    layout_policy: &GraphLayoutPolicy,
    resources: &mut ResourceContext,
    execution: AsciiExecution<'_>,
) -> Result<PreparedGraphRender> {
    let charset = GraphCharset::for_policy(layout_policy);
    execution.checkpoint(merman_model::OperationPhase::Layout)?;
    let (edge_width, edge_height) = route_scene_plan.canvas_extent();
    let extent = graph_canvas_extent(
        &graph_layout.nodes,
        &graph_layout.groups,
        edge_width,
        edge_height,
        resources,
    )?;
    let width = extent.width();
    let height = extent.height();
    resources.check(
        crate::resource::AsciiResourceLimitId::MaxGridCells,
        extent.cells(),
    )?;
    execution.admit_graph_extent(width, height, layout_policy.terminal_width_profile)?;
    execution.checkpoint(merman_model::OperationPhase::Layout)?;
    let output_transform = OutputTransform::for_direction(graph.direction);
    if !output_transform.is_identity() {
        resources.charge_layout_work(extent.cells())?;
    }
    let route_scene = route_scene_plan.materialize(resources)?;

    Ok(PreparedGraphRender {
        charset,
        layout_policy: *layout_policy,
        graph_layout,
        route_scene,
        width,
        height,
        output_transform,
    })
}

fn paint_graph_render_controlled(
    prepared: PreparedGraphRender,
    resources: &mut ResourceContext,
    execution: AsciiExecution<'_>,
) -> Result<RawCanvas> {
    let PreparedGraphRender {
        charset,
        layout_policy,
        mut graph_layout,
        route_scene,
        width,
        height,
        output_transform,
    } = prepared;

    let mut canvas = RawCanvas::try_with_resources_and_execution(
        width,
        height,
        layout_policy.terminal_width_profile,
        resources,
        execution,
    )?;
    execution.checkpoint(merman_model::OperationPhase::Emit)?;
    let mut route_cells = routing::RouteCells::default();
    route_cells
        .try_reserve(route_scene.planned_cell_count())
        .map_err(|_| AsciiError::AllocationFailed {
            phase: AsciiResourceLimitPhase::LayoutWork.as_str(),
        })?;
    execution.checkpoint(merman_model::OperationPhase::Emit)?;
    {
        let mut surface = TransformedSurface::new(
            &mut canvas,
            output_transform,
            width,
            height,
            layout_policy.terminal_width_profile,
        );
        for group_index in &graph_layout.group_background_order {
            execution.checkpoint(merman_model::OperationPhase::Emit)?;
            if let Some(group) = graph_layout.groups.get(*group_index) {
                paint_group_background_with_execution(&mut surface, group, execution)?;
            }
        }
        for group in &graph_layout.groups {
            execution.checkpoint(merman_model::OperationPhase::Emit)?;
            draw_group_frame_with_execution(&mut surface, group, &charset, execution)?;
        }
    }
    // Paint nodes directly in post-transform coordinates so asymmetric shapes (Trapezoid, Lean,
    // Document, ManualInput, Asymmetric, Stacked, Tagged, Cylinder) preserve their authored
    // visual semantics under RL/BT mirroring.
    for layout in &mut graph_layout.nodes {
        execution.checkpoint(merman_model::OperationPhase::Emit)?;
        let original_x = layout.x;
        let original_y = layout.y;
        let original_shape = layout.shape;
        layout.x = output_transform.text_x(original_x, layout.width, width);
        layout.y = output_transform.box_y(original_y, layout.height, height);
        if !output_transform.is_identity() {
            layout.shape = invert_lean_shape(original_shape);
        }
        let draw_result =
            draw_node_with_execution(&mut canvas, layout, &charset, &layout_policy, execution);
        layout.x = original_x;
        layout.y = original_y;
        layout.shape = original_shape;
        draw_result?;
    }

    execution.checkpoint(merman_model::OperationPhase::Emit)?;
    redraw_transformed_node_compartments(
        &mut canvas,
        &graph_layout.nodes,
        &charset,
        output_transform,
        width,
        height,
        execution,
    )?;

    {
        let mut surface = TransformedSurface::new(
            &mut canvas,
            output_transform,
            width,
            height,
            layout_policy.terminal_width_profile,
        );
        let mut route_drawing = routing::RouteDrawing::new(&mut surface, &mut route_cells);
        route_scene.paint_routes_with_execution(&mut route_drawing, execution)?;
    }

    execution.checkpoint(merman_model::OperationPhase::Emit)?;
    redraw_transformed_node_labels(
        &mut canvas,
        &graph_layout.nodes,
        output_transform,
        width,
        height,
        execution,
    )?;
    route_scene.draw_labels_with_execution(
        &mut canvas,
        output_transform.route_label_transform(width, height),
        execution,
    )?;
    for group in &graph_layout.groups {
        execution.checkpoint(merman_model::OperationPhase::Emit)?;
        draw_group_title_with_execution(
            &mut canvas,
            group,
            output_transform,
            width,
            height,
            execution,
        )?;
    }

    execution.checkpoint(merman_model::OperationPhase::Emit)?;
    Ok(canvas)
}

impl OutputTransform {
    fn route_label_transform(self, width: usize, height: usize) -> routing::RouteLabelTransform {
        match self {
            Self::Identity => routing::RouteLabelTransform::Identity,
            Self::HorizontalMirror => routing::RouteLabelTransform::HorizontalMirror { width },
            Self::VerticalMirror => routing::RouteLabelTransform::VerticalMirror { height },
        }
    }
}

fn invert_lean_shape(shape: GraphNodeShape) -> GraphNodeShape {
    match shape {
        GraphNodeShape::LeanRight => GraphNodeShape::LeanLeft,
        GraphNodeShape::LeanLeft => GraphNodeShape::LeanRight,
        other => other,
    }
}

fn draw_node_with_execution(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
    layout_policy: &GraphLayoutPolicy,
    execution: AsciiExecution<'_>,
) -> Result<()> {
    paint_node_background_with_execution(canvas, layout, execution)?;
    let mut surface = CooperativeSurface::new(canvas, execution);
    draw_node_foreground(&mut surface, layout, charset, layout_policy)
}

fn draw_group_frame(
    canvas: &mut Canvas<'_>,
    group: &GroupLayout,
    charset: &GraphCharset,
) -> Result<()> {
    match group.kind {
        GraphGroupKind::Container => draw_group_box(canvas, group, charset),
        GraphGroupKind::Divider => draw_group_divider(canvas, group, charset),
    }
}

fn draw_group_frame_with_execution(
    canvas: &mut Canvas<'_>,
    group: &GroupLayout,
    charset: &GraphCharset,
    execution: AsciiExecution<'_>,
) -> Result<()> {
    let mut surface = CooperativeSurface::new(canvas, execution);
    draw_group_frame(&mut surface, group, charset)
}

fn paint_node_background_with_execution(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    execution: AsciiExecution<'_>,
) -> Result<()> {
    paint_background_cells(
        canvas,
        layout.style.background,
        layout.x,
        layout.y,
        layout.right(),
        layout.bottom(),
        execution,
    )
}

fn paint_group_background_with_execution(
    canvas: &mut Canvas<'_>,
    group: &GroupLayout,
    execution: AsciiExecution<'_>,
) -> Result<()> {
    if group.kind != GraphGroupKind::Container {
        return Ok(());
    }
    paint_background_cells(
        canvas,
        group.style.background,
        group.x,
        group.y,
        group.right(),
        group.bottom(),
        execution,
    )
}

fn paint_background_cells(
    canvas: &mut Canvas<'_>,
    color: Option<crate::AsciiRgb>,
    left: usize,
    top: usize,
    right: usize,
    bottom: usize,
    execution: AsciiExecution<'_>,
) -> Result<()> {
    let Some(color) = color else {
        return Ok(());
    };
    let mut iteration = 0usize;
    for y in top..=bottom {
        for x in left..=right {
            execution.checkpoint_loop(merman_model::OperationPhase::Emit, iteration)?;
            canvas.set_background_color(x, y, color);
            iteration += 1;
        }
    }
    Ok(())
}

fn draw_group_box(
    canvas: &mut Canvas<'_>,
    group: &GroupLayout,
    charset: &GraphCharset,
) -> Result<()> {
    let right = group.right();
    let bottom = group.bottom();

    set_group_border(canvas, group.x, group.y, charset.top_left, group.style)?;
    set_group_border(canvas, right, group.y, charset.top_right, group.style)?;
    set_group_border(canvas, group.x, bottom, charset.bottom_left, group.style)?;
    set_group_border(canvas, right, bottom, charset.bottom_right, group.style)?;

    for x in (group.x + 1)..right {
        set_group_border(canvas, x, group.y, charset.horizontal, group.style)?;
        set_group_border(canvas, x, bottom, charset.horizontal, group.style)?;
    }

    for y in (group.y + 1)..bottom {
        set_group_border(canvas, group.x, y, charset.vertical, group.style)?;
        set_group_border(canvas, right, y, charset.vertical, group.style)?;
    }
    Ok(())
}

fn draw_group_divider(
    canvas: &mut Canvas<'_>,
    group: &GroupLayout,
    charset: &GraphCharset,
) -> Result<()> {
    let Some(span) = group.divider_span else {
        return Ok(());
    };
    for x in span.x_start..=span.x_end {
        set_group_border(canvas, x, group.y, charset.dotted_horizontal, group.style)?;
    }
    Ok(())
}

fn draw_group_title(
    canvas: &mut Canvas<'_>,
    group: &GroupLayout,
    transform: OutputTransform,
    width: usize,
    height: usize,
) -> Result<()> {
    if group.kind == GraphGroupKind::Divider {
        return Ok(());
    }
    for (line_index, line) in group.title.lines().iter().enumerate() {
        let Some(position) = group.title_line_position(line_index) else {
            continue;
        };
        if (position.y == group.y || position.y == group.bottom()) && !line.is_empty() {
            let start = transform.text_x(position.x, group.title.line_width(line), width);
            canvas.set(start - 1, transform.text_y(position.y, height), ' ')?;
            canvas.set(
                start + group.title.line_width(line),
                transform.text_y(position.y, height),
                ' ',
            )?;
        }
        write_group_title(
            canvas,
            transform.text_x(position.x, group.title.line_width(line), width),
            transform.text_y(position.y, height),
            line,
            group.style,
        )?;
    }
    Ok(())
}

fn draw_group_title_with_execution(
    canvas: &mut Canvas<'_>,
    group: &GroupLayout,
    transform: OutputTransform,
    width: usize,
    height: usize,
    execution: AsciiExecution<'_>,
) -> Result<()> {
    let mut surface = CooperativeSurface::new(canvas, execution);
    draw_group_title(&mut surface, group, transform, width, height)
}

fn set_group_border(
    canvas: &mut Canvas<'_>,
    x: usize,
    y: usize,
    ch: char,
    style: GraphGroupStyle,
) -> Result<()> {
    if let Some(color) = style.border {
        canvas.set_color(x, y, ch, color)
    } else {
        canvas.set_role(x, y, ch, AsciiColorRole::GroupBorder)
    }
}

fn write_group_title(
    canvas: &mut Canvas<'_>,
    x: usize,
    y: usize,
    text: &str,
    style: GraphGroupStyle,
) -> Result<()> {
    if let Some(color) = style.title {
        canvas.write_text_color(x, y, text, color)
    } else {
        canvas.write_text_role(x, y, text, AsciiColorRole::Section)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TerminalWidthProfile;
    use crate::canvas::Canvas as RawCanvas;
    use crate::graph::label::{
        DeferredGraphLabelSectionPlan, DeferredGraphNodeLabelPlan, GraphLabel,
    };
    use crate::graph::model::{
        GraphDirection, GraphEdgeAttrs, GraphEdgeMarker, GraphMarkerGlyphs, GraphNodeStyle,
    };
    use crate::graph::surface::GraphSurface;
    use crate::resource::{AsciiResourceLimitId, AsciiResourcePolicy};
    use crate::text::display_width_with_profile;
    use merman_model::resources::ResourceProfile;
    use merman_model::{CancelReason, OperationControl, OperationPhase};

    #[test]
    fn rectangular_nodes_keep_every_compartment_in_order() {
        let resources = ResourceContext::new(AsciiResourcePolicy::unbounded());
        for (direction, tabular) in [
            (GraphDirection::TopDown, false),
            (GraphDirection::BottomTop, true),
        ] {
            let section = |text| {
                DeferredGraphLabelSectionPlan::try_single(
                    text,
                    None,
                    "flowchart",
                    TerminalWidthProfile::Unicode,
                    &resources,
                )
                .unwrap()
            };
            let title = section("Record");
            let sections = vec![
                section("key<br>name"),
                section("attributes"),
                section("methods"),
            ];
            let plan = if tabular {
                DeferredGraphNodeLabelPlan::table_sections(
                    title,
                    sections,
                    "flowchart",
                    TerminalWidthProfile::Unicode,
                    &resources,
                )
            } else {
                DeferredGraphNodeLabelPlan::compartment_sections(
                    title,
                    sections,
                    None,
                    "flowchart",
                    TerminalWidthProfile::Unicode,
                    &resources,
                )
            }
            .unwrap();
            let mut graph = AsciiGraph::new(direction);
            graph.add_node_with_prepared_text(
                "record",
                plan.materialize_after_admission(&resources).unwrap(),
                GraphNodeShape::Rect,
                GraphNodeStyle::default(),
                Default::default(),
            );
            let rendered = render_graph(
                &graph,
                &AsciiRenderOptions::unicode(),
                AsciiResourcePolicy::default(),
            )
            .unwrap();
            let contents: Vec<_> = rendered
                .lines()
                .filter_map(|row| {
                    let row = row.trim();
                    if row.starts_with('├') && row.ends_with('┤') {
                        Some("divider")
                    } else {
                        row.strip_prefix('│')?
                            .strip_suffix('│')
                            .map(str::trim)
                            .filter(|text| !text.is_empty())
                    }
                })
                .collect();
            assert_eq!(
                contents,
                [
                    "Record",
                    "divider",
                    "key",
                    "name",
                    "divider",
                    "attributes",
                    "divider",
                    "methods"
                ],
                "{rendered}"
            );
        }
    }

    #[test]
    fn endpoint_labels_follow_their_nodes_in_all_directions() {
        for direction in [
            GraphDirection::TopDown,
            GraphDirection::BottomTop,
            GraphDirection::LeftRight,
            GraphDirection::RightLeft,
        ] {
            let mut graph = AsciiGraph::new(direction);
            graph.add_node("a", "origin");
            graph.add_node("b", "destination");
            graph.add_edge_with_attrs(
                "a",
                "b",
                GraphEdgeAttrs {
                    label: Some("middle".into()),
                    start_label: Some("a:1".into()),
                    end_label: Some("b:9".into()),
                    start_marker: GraphEdgeMarker::Point,
                    ..GraphEdgeAttrs::default()
                },
            );
            let rendered = render_graph(
                &graph,
                &AsciiRenderOptions::ascii(),
                AsciiResourcePolicy::default(),
            )
            .unwrap_or_else(|error| panic!("{direction:?}: {error}"));
            let axis_position = |text: &str| {
                rendered
                    .lines()
                    .enumerate()
                    .find_map(|(y, row)| {
                        row.find(text).map(|x| match direction.canonical() {
                            GraphDirection::LeftRight => x + text.len() / 2,
                            _ => y,
                        })
                    })
                    .unwrap_or_else(|| panic!("missing {text:?} in {rendered}"))
            };
            let [source, start, middle, end, target] =
                ["origin", "a:1", "middle", "b:9", "destination"].map(axis_position);
            assert!(
                source.abs_diff(start) < target.abs_diff(start),
                "{direction:?}:\n{rendered}"
            );
            assert!(
                target.abs_diff(end) < source.abs_diff(end),
                "{direction:?}:\n{rendered}"
            );
            assert!(
                (start.min(end)..=start.max(end)).contains(&middle),
                "{direction:?}:\n{rendered}"
            );
        }
    }

    #[test]
    fn relation_markers_fit_the_terminal_berth_in_both_charsets() {
        const MARKER: GraphEdgeMarker = GraphEdgeMarker::Terminal {
            ascii: &GraphMarkerGlyphs {
                left: "{o",
                right: "o}",
                up: "^o",
                down: "vo",
            },
            unicode: &GraphMarkerGlyphs {
                left: "⋔○",
                right: "○⋔",
                up: "△○",
                down: "▽○",
            },
        };
        for (options, left, right, up, down, stroke) in [
            (AsciiRenderOptions::ascii(), "{o", "o}", "^o", "vo", '-'),
            (AsciiRenderOptions::unicode(), "⋔○", "○⋔", "△○", "▽○", '─'),
            (
                AsciiRenderOptions::unicode()
                    .with_terminal_width_profile(TerminalWidthProfile::Cjk),
                "{o",
                "o}",
                "^o",
                "vo",
                '-',
            ),
        ] {
            for direction in [
                GraphDirection::LeftRight,
                GraphDirection::RightLeft,
                GraphDirection::TopDown,
                GraphDirection::BottomTop,
            ] {
                let mut graph = AsciiGraph::new(direction);
                graph.add_node("a", "origin");
                graph.add_node("b", "destination");
                graph.add_edge_with_attrs(
                    "a",
                    "b",
                    GraphEdgeAttrs {
                        start_marker: MARKER,
                        end_marker: MARKER,
                        ..GraphEdgeAttrs::default()
                    },
                );
                let compact = options.with_graph_padding_x(0).with_graph_padding_y(0);
                let rendered = render_graph(&graph, &compact, AsciiResourcePolicy::default())
                    .unwrap_or_else(|error| panic!("{direction:?}: {error}"));
                if direction.canonical() == GraphDirection::LeftRight {
                    let row = rendered.lines().find(|line| line.contains(left)).unwrap();
                    let (_, tail) = row.split_once(left).unwrap();
                    let (body, _) = tail.split_once(right).unwrap();
                    assert_eq!(
                        body,
                        stroke.to_string().as_str(),
                        "{direction:?}:\n{rendered}"
                    );
                } else {
                    let rows: Vec<_> = rendered.lines().collect();
                    let source = rows.iter().position(|row| row.contains("origin")).unwrap();
                    let target = rows
                        .iter()
                        .position(|row| row.contains("destination"))
                        .unwrap();
                    let top = rows.iter().position(|row| row.contains(up)).unwrap();
                    let bottom = rows.iter().position(|row| row.contains(down)).unwrap();
                    assert!(
                        source.min(target) < top && top < bottom && bottom < source.max(target),
                        "{direction:?}:\n{rendered}"
                    );
                }
            }
        }
    }

    #[test]
    fn canvas_transform_preserves_complete_grapheme_clusters() {
        let mut canvas = RawCanvas::with_width_profile(8, 1, TerminalWidthProfile::Unicode);
        {
            let mut surface = TransformedSurface::new(
                &mut canvas,
                OutputTransform::HorizontalMirror,
                8,
                1,
                TerminalWidthProfile::Unicode,
            );
            surface
                .write_text_role(
                    1,
                    0,
                    "e\u{301}\u{1f469}\u{200d}\u{1f4bb}\u{1f1fa}\u{1f1f8}",
                    AsciiColorRole::Text,
                )
                .expect("test transformed label should fit the unbounded resource policy");
        }

        let rendered = canvas.finish_trimmed();

        assert!(rendered.contains("e\u{301}"), "{rendered:?}");
        assert!(
            rendered.contains("\u{1f469}\u{200d}\u{1f4bb}"),
            "{rendered:?}"
        );
        assert!(rendered.contains("\u{1f1fa}\u{1f1f8}"), "{rendered:?}");
    }

    #[test]
    fn controlled_group_background_observes_cancellation_inside_one_large_fill() {
        let width = 16;
        let height = 16;
        let mut canvas =
            RawCanvas::with_width_profile(width, height, TerminalWidthProfile::Unicode);
        let group = GroupLayout {
            id: "large".to_string(),
            kind: GraphGroupKind::Container,
            title: GraphLabel::new("Large"),
            title_transform: OutputTransform::Identity,
            style: GraphGroupStyle {
                background: Some(crate::AsciiRgb::new(1, 2, 3)),
                ..GraphGroupStyle::default()
            },
            divider_span: None,
            x: 0,
            y: 0,
            width,
            height,
        };
        let policy = AsciiResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput);
        let control = OperationControl::new();
        // Two fixed-cadence checks succeed inside the same background. The third must stop the
        // fill before all 256 cells are painted.
        control.cancel_after_checkpoints(2);
        let execution = AsciiExecution::new(&control, &policy);

        let error = paint_group_background_with_execution(&mut canvas, &group, execution)
            .expect_err("one large group background must remain cooperatively cancellable");

        assert!(matches!(
            error,
            AsciiError::Cancelled(cancelled)
                if cancelled.phase == OperationPhase::Emit
                    && cancelled.reason == CancelReason::Requested
        ));
    }

    #[test]
    fn graph_canvas_rows_match_cjk_width_with_ambiguous_node_and_edge_labels() {
        let mut graph = AsciiGraph::new(GraphDirection::LeftRight);
        graph.add_node("a", "A·B");
        graph.add_node("b", "C");
        graph.add_edge_with_attrs(
            "a",
            "b",
            GraphEdgeAttrs {
                label: Some("go·".to_string()),
                ..GraphEdgeAttrs::default()
            },
        );
        let options =
            AsciiRenderOptions::ascii().with_terminal_width_profile(TerminalWidthProfile::Cjk);

        let rendered = render_graph(&graph, &options, AsciiResourcePolicy::default())
            .expect("CJK graph should render");
        let widths = rendered
            .lines()
            .map(|line| display_width_with_profile(line, TerminalWidthProfile::Cjk))
            .collect::<Vec<_>>();

        assert!(rendered.contains("A·B"), "{rendered}");
        assert!(rendered.contains("go·"), "{rendered}");
        assert!(rendered.contains('>'), "{rendered}");
        assert!(
            widths.iter().all(|width| *width == widths[0]),
            "row widths {widths:?} should match under CJK profile:\n{rendered}"
        );
    }

    #[test]
    fn state_graph_mirror_keeps_complex_node_and_edge_labels() {
        for direction in [GraphDirection::BottomTop, GraphDirection::RightLeft] {
            let mut graph = AsciiGraph::new_for_diagram("state", direction);
            graph.add_node("a", "Cafe\u{301} \u{1f469}\u{200d}\u{1f4bb}");
            graph.add_node("b", "\u{1f1fa}\u{1f1f8} Done");
            graph.add_edge_with_attrs(
                "a",
                "b",
                GraphEdgeAttrs {
                    label: Some("go\u{301}\u{1f1fa}\u{1f1f8}".to_string()),
                    ..GraphEdgeAttrs::default()
                },
            );
            graph.add_group_with_style(
                "group",
                "Team e\u{301} \u{1f469}\u{200d}\u{1f4bb} \u{1f1fa}\u{1f1f8}",
                None,
                vec!["a".to_string(), "b".to_string()],
                GraphGroupStyle::default(),
            );

            let rendered = render_graph(
                &graph,
                &AsciiRenderOptions::ascii(),
                AsciiResourcePolicy::default(),
            )
            .expect("state graph should render");

            for authored in [
                "Cafe\u{301} \u{1f469}\u{200d}\u{1f4bb}",
                "\u{1f1fa}\u{1f1f8} Done",
                "go\u{301}\u{1f1fa}\u{1f1f8}",
                "Team e\u{301} \u{1f469}\u{200d}\u{1f4bb} \u{1f1fa}\u{1f1f8}",
            ] {
                assert!(
                    rendered.contains(authored),
                    "missing {authored:?} for {direction:?}:\n{rendered}"
                );
            }
        }
    }

    #[test]
    fn graph_grid_limit_accepts_exact_extent_and_rejects_max_minus_one() {
        let mut graph = AsciiGraph::new(GraphDirection::LeftRight);
        graph.add_node("a", "A");
        graph.add_node("b", "B");
        graph.add_edge("a", "b");
        let unbounded = AsciiResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput);
        let base_options = AsciiRenderOptions::ascii();
        let mut resources = ResourceContext::new(unbounded);
        let charset = GraphCharset::for_options(&base_options);
        let layout = layout_graph_with_resources(&graph, &base_options, &mut resources)
            .expect("test graph should lay out");
        let routes = routing::prepare_route_scene_with_resources(
            &graph,
            &layout,
            &graph.edges,
            &charset,
            &mut resources,
        )
        .expect("test graph should route");
        let (edge_width, edge_height) = routes.canvas_extent();
        let exact = graph_canvas_extent(
            &layout.nodes,
            &layout.groups,
            edge_width,
            edge_height,
            &resources,
        )
        .expect("test graph extent should be representable")
        .cells();

        let exact_policy = unbounded
            .with_limit(AsciiResourceLimitId::MaxGridCells, exact)
            .expect("exact grid limit should be valid");
        render_graph(&graph, &base_options, exact_policy).expect("exact grid limit should render");

        let below_policy = unbounded
            .with_limit(AsciiResourceLimitId::MaxGridCells, exact - 1)
            .expect("max-minus-one grid limit should be valid");
        let error = render_graph(&graph, &base_options, below_policy)
            .expect_err("max-minus-one grid limit should fail");
        let AsciiError::ResourceLimitExceeded(details) = error else {
            panic!("expected a grid resource error, got {error:?}");
        };
        assert_eq!(details.limit, AsciiResourceLimitId::MaxGridCells);
        assert_eq!(details.actual, exact);
        assert_eq!(details.max, exact - 1);
    }

    #[test]
    fn mirrored_graph_accepts_exact_work_limit_and_rejects_max_minus_one() {
        let mut graph = AsciiGraph::new(GraphDirection::BottomTop);
        graph.add_node("a", "A");
        let unbounded = AsciiResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput);
        let base_options = AsciiRenderOptions::ascii();
        let mut measured_resources = ResourceContext::new(unbounded);
        render_graph_with_resources(&graph, &base_options, &mut measured_resources)
            .expect("the unbounded mirror graph should render");
        let exact = measured_resources.layout_work_used();

        let exact_policy = unbounded
            .with_limit(AsciiResourceLimitId::MaxLayoutWorkUnits, exact)
            .expect("exact mirror-work limit should be valid");
        let mut exact_resources = ResourceContext::new(exact_policy);
        render_graph_with_resources(&graph, &base_options, &mut exact_resources)
            .expect("exact cumulative mirror-work limit should render");
        assert_eq!(exact_resources.layout_work_used(), exact);

        let below_policy = unbounded
            .with_limit(AsciiResourceLimitId::MaxLayoutWorkUnits, exact - 1)
            .expect("max-minus-one mirror-work limit should be valid");
        let mut below_resources = ResourceContext::new(below_policy);
        let error = render_graph_with_resources(&graph, &base_options, &mut below_resources)
            .expect_err("max-minus-one cumulative mirror-work limit should fail");
        let AsciiError::ResourceLimitExceeded(details) = error else {
            panic!("expected a layout-work resource error, got {error:?}");
        };
        assert_eq!(details.limit, AsciiResourceLimitId::MaxLayoutWorkUnits);
        assert_eq!(details.actual, exact);
        assert_eq!(details.max, exact - 1);
    }

    #[test]
    fn graph_canvas_extent_reports_checked_geometry_overflow() {
        let node = NodeLayout {
            id: "overflow".to_string(),
            label: GraphLabel::new("overflow"),
            shape: GraphNodeShape::Rect,
            style: GraphNodeStyle::default(),
            grid: super::super::layout::GridCoord { x: 0, y: 0 },
            x: usize::MAX,
            y: 0,
            width: 1,
            height: 1,
        };
        let resources = ResourceContext::new(AsciiResourcePolicy::for_profile(
            ResourceProfile::UnboundedForTrustedInput,
        ));

        let error = graph_canvas_extent(&[node], &[], 0, 0, &resources)
            .expect_err("overflowing graph geometry should fail");
        let AsciiError::ResourceLimitExceeded(details) = error else {
            panic!("expected a grid resource error, got {error:?}");
        };
        assert_eq!(details.limit, AsciiResourceLimitId::MaxGridCells);
        assert_eq!(details.actual, usize::MAX);
    }

    #[test]
    fn graph_render_reports_shape_geometry_overflow() {
        let mut graph = AsciiGraph::new(GraphDirection::LeftRight);
        graph.add_node("a", "A");
        let mut options = AsciiRenderOptions::ascii();
        options.box_border_padding = usize::MAX;

        let error = render_graph(&graph, &options, AsciiResourcePolicy::default())
            .expect_err("overflowing authored-node geometry should fail");
        let AsciiError::ResourceLimitExceeded(details) = error else {
            panic!("expected a grid resource error, got {error:?}");
        };
        assert_eq!(details.limit, AsciiResourceLimitId::MaxGridCells);
        assert_eq!(details.actual, usize::MAX);
    }
}
