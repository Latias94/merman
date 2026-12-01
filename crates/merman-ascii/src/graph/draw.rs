use super::charset::GraphCharset;
#[cfg(test)]
use super::layout::layout_graph_with_resources;
use super::layout::{GraphLayout, GroupLayout, NodeLayout, graph_canvas_extent};
use super::model::{AsciiGraph, GraphGroupKind, GraphGroupStyle, GraphNodeShape, GraphNodeStyle};
use super::routing;
use super::shape::GraphNodeShapeSemantics;
use super::surface::{GraphSurface, OutputTransform, TransformedSurface};
use crate::canvas::Canvas as RawCanvas;
use crate::color::AsciiColorRole;
use crate::error::{AsciiError, Result};
use crate::operation::AsciiExecution;
use crate::options::{AsciiRenderOptions, GraphLayoutPolicy};
#[cfg(test)]
use crate::resource::AsciiResourcePolicy;
use crate::resource::{AsciiResourceLimitPhase, ResourceContext};

type Canvas<'surface> = dyn GraphSurface + 'surface;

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
    paint_graph_render_controlled(prepared, options, &mut emit_resources, execution)
}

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
            paint_graph_render_controlled(prepared, options, &mut emit_resources, execution)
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
    options: &AsciiRenderOptions,
    resources: &mut ResourceContext,
    execution: AsciiExecution<'_>,
) -> Result<String> {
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
    canvas.finish_with_options_with_execution(options, execution)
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

fn draw_node_foreground(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
    layout_policy: &GraphLayoutPolicy,
) -> Result<()> {
    match layout.shape {
        GraphNodeShape::Rect => draw_rect_node(canvas, layout, charset),
        GraphNodeShape::StateWithTitle => draw_rect_node(canvas, layout, charset),
        GraphNodeShape::Rounded => draw_rounded_node(canvas, layout, charset),
        GraphNodeShape::Circle => draw_circle_node(canvas, layout, charset),
        GraphNodeShape::Stadium => draw_stadium_node(canvas, layout, charset),
        GraphNodeShape::DoubleCircle => draw_double_circle_node(canvas, layout, charset),
        GraphNodeShape::Diamond => draw_diamond_node(canvas, layout, charset),
        GraphNodeShape::Subroutine => draw_subroutine_node(canvas, layout, charset, layout_policy),
        GraphNodeShape::Cylinder => draw_cylinder_node(canvas, layout, charset, layout_policy),
        GraphNodeShape::LeanRight => draw_lean_node(canvas, layout, charset),
        GraphNodeShape::LeanLeft => draw_lean_node(canvas, layout, charset),
        GraphNodeShape::ManualInput => draw_manual_input_node(canvas, layout, charset),
        GraphNodeShape::Datastore => draw_datastore_node(canvas, layout, charset),
        GraphNodeShape::BowTie => draw_bow_tie_node(canvas, layout, charset),
        GraphNodeShape::Document => draw_document_node(canvas, layout, charset),
        GraphNodeShape::StackedDocument => draw_stacked_document_node(canvas, layout, charset),
        GraphNodeShape::LinedDocument => draw_lined_document_node(canvas, layout, charset),
        GraphNodeShape::TaggedDocument => draw_tagged_document_node(canvas, layout, charset),
        GraphNodeShape::StackedRect => draw_stacked_rect_node(canvas, layout, charset),
        GraphNodeShape::LinedRect => draw_lined_rect_node(canvas, layout, charset),
        GraphNodeShape::TaggedRect => draw_tagged_rect_node(canvas, layout, charset),
        GraphNodeShape::PaperTape => draw_paper_tape_node(canvas, layout, charset),
        GraphNodeShape::Text => Ok(()),
        GraphNodeShape::Hexagon => draw_hexagon_node(canvas, layout, charset),
        GraphNodeShape::Asymmetric => draw_asymmetric_node(canvas, layout, charset),
        GraphNodeShape::Trapezoid => draw_trapezoid_node(canvas, layout, charset),
        GraphNodeShape::TrapezoidAlt => draw_trapezoid_alt_node(canvas, layout, charset),
        GraphNodeShape::StateStart => draw_state_start_node(canvas, layout, charset),
        GraphNodeShape::StateEnd => draw_state_end_node(canvas, layout, charset),
        GraphNodeShape::ForkJoinHorizontal => draw_fork_join_node(canvas, layout, charset, false),
        GraphNodeShape::ForkJoinVertical => draw_fork_join_node(canvas, layout, charset, true),
        GraphNodeShape::Choice => draw_choice_node(canvas, layout),
    }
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

fn set_node_border(
    canvas: &mut Canvas<'_>,
    x: usize,
    y: usize,
    ch: char,
    style: GraphNodeStyle,
) -> Result<()> {
    if let Some(color) = style.border {
        canvas.set_color(x, y, ch, color)
    } else {
        canvas.set_role(x, y, ch, AsciiColorRole::NodeBorder)
    }
}

fn write_node_text(
    canvas: &mut Canvas<'_>,
    x: usize,
    y: usize,
    text: &str,
    style: GraphNodeStyle,
) -> Result<()> {
    if let Some(color) = style.text {
        canvas.write_text_color(x, y, text, color)
    } else {
        canvas.write_text_role(x, y, text, AsciiColorRole::Text)
    }
}

fn draw_rect_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    let right = layout.right();
    let bottom = layout.bottom();

    set_node_border(canvas, layout.x, layout.y, charset.top_left, layout.style)?;
    set_node_border(canvas, right, layout.y, charset.top_right, layout.style)?;
    set_node_border(canvas, layout.x, bottom, charset.bottom_left, layout.style)?;
    set_node_border(canvas, right, bottom, charset.bottom_right, layout.style)?;

    for x in (layout.x + 1)..right {
        set_node_border(canvas, x, layout.y, charset.horizontal, layout.style)?;
        set_node_border(canvas, x, bottom, charset.horizontal, layout.style)?;
    }

    for y in (layout.y + 1)..bottom {
        set_node_border(canvas, layout.x, y, charset.vertical, layout.style)?;
        set_node_border(canvas, right, y, charset.vertical, layout.style)?;
    }

    Ok(())
}

fn draw_rounded_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    draw_node_with_corners(
        canvas,
        layout,
        charset,
        RoundedCorners {
            top_left: charset.rounded_top_left,
            top_right: charset.rounded_top_right,
            bottom_left: charset.rounded_bottom_left,
            bottom_right: charset.rounded_bottom_right,
        },
    )
}

fn draw_circle_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    draw_node_with_corners(
        canvas,
        layout,
        charset,
        RoundedCorners {
            top_left: if charset.unicode { '◯' } else { 'o' },
            top_right: if charset.unicode { '◯' } else { 'o' },
            bottom_left: if charset.unicode { '◯' } else { 'o' },
            bottom_right: if charset.unicode { '◯' } else { 'o' },
        },
    )
}

fn draw_stadium_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    let corners = if layout.height == 3 || !charset.unicode {
        RoundedCorners {
            top_left: '(',
            top_right: ')',
            bottom_left: '(',
            bottom_right: ')',
        }
    } else {
        RoundedCorners {
            top_left: charset.rounded_top_left,
            top_right: charset.rounded_top_right,
            bottom_left: charset.rounded_bottom_left,
            bottom_right: charset.rounded_bottom_right,
        }
    };

    draw_node_with_corners(canvas, layout, charset, corners)
}

fn draw_double_circle_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    draw_node_with_corners(
        canvas,
        layout,
        charset,
        RoundedCorners {
            top_left: if charset.unicode { '◎' } else { '@' },
            top_right: if charset.unicode { '◎' } else { '@' },
            bottom_left: if charset.unicode { '◎' } else { '@' },
            bottom_right: if charset.unicode { '◎' } else { '@' },
        },
    )
}

#[derive(Debug, Clone, Copy)]
struct RoundedCorners {
    top_left: char,
    top_right: char,
    bottom_left: char,
    bottom_right: char,
}

fn draw_node_with_corners(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
    corners: RoundedCorners,
) -> Result<()> {
    let right = layout.right();
    let bottom = layout.bottom();

    set_node_border(canvas, layout.x, layout.y, corners.top_left, layout.style)?;
    set_node_border(canvas, right, layout.y, corners.top_right, layout.style)?;
    set_node_border(canvas, layout.x, bottom, corners.bottom_left, layout.style)?;
    set_node_border(canvas, right, bottom, corners.bottom_right, layout.style)?;

    for x in (layout.x + 1)..right {
        set_node_border(canvas, x, layout.y, charset.horizontal, layout.style)?;
        set_node_border(canvas, x, bottom, charset.horizontal, layout.style)?;
    }

    for y in (layout.y + 1)..bottom {
        set_node_border(canvas, layout.x, y, charset.vertical, layout.style)?;
        set_node_border(canvas, right, y, charset.vertical, layout.style)?;
    }

    Ok(())
}

fn draw_diamond_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    let right = layout.right();
    let bottom = layout.bottom();
    let center_y = layout.center_y();

    set_node_border(
        canvas,
        layout.x,
        layout.y,
        charset.rounded_top_left,
        layout.style,
    )?;
    set_node_border(
        canvas,
        right,
        layout.y,
        charset.rounded_top_right,
        layout.style,
    )?;
    // The second row is the sloped shoulder of the diamond. Repeating the
    // rounded corners here makes Unicode output look like two stacked boxes.
    let (top_left_slope, top_right_slope) = if charset.unicode {
        ('╱', '╲')
    } else {
        ('/', '\\')
    };
    if layout.y + 1 < center_y {
        set_node_border(canvas, layout.x, layout.y + 1, top_left_slope, layout.style)?;
        set_node_border(canvas, right, layout.y + 1, top_right_slope, layout.style)?;
    }
    set_node_border(canvas, layout.x, center_y, '<', layout.style)?;
    set_node_border(canvas, right, center_y, '>', layout.style)?;
    let (bottom_left_slope, bottom_right_slope) = if charset.unicode {
        ('╲', '╱')
    } else {
        ('\\', '/')
    };
    if bottom - 1 > center_y {
        set_node_border(
            canvas,
            layout.x,
            bottom - 1,
            bottom_left_slope,
            layout.style,
        )?;
        set_node_border(canvas, right, bottom - 1, bottom_right_slope, layout.style)?;
    }
    set_node_border(
        canvas,
        layout.x,
        bottom,
        charset.rounded_bottom_left,
        layout.style,
    )?;
    set_node_border(
        canvas,
        right,
        bottom,
        charset.rounded_bottom_right,
        layout.style,
    )?;

    for x in (layout.x + 1)..right {
        set_node_border(canvas, x, layout.y, charset.horizontal, layout.style)?;
        set_node_border(canvas, x, bottom, charset.horizontal, layout.style)?;
    }

    Ok(())
}

fn draw_subroutine_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
    layout_policy: &GraphLayoutPolicy,
) -> Result<()> {
    draw_rect_node(canvas, layout, charset)?;
    if layout.width > 3 {
        let decoration_inset = 1 + usize::from(layout_policy.node_padding_x > 0);
        let left_inner = layout.x + decoration_inset;
        let right_inner = layout.right().saturating_sub(decoration_inset);
        for y in (layout.y + 1)..layout.bottom() {
            set_node_border(canvas, left_inner, y, charset.vertical, layout.style)?;
            set_node_border(canvas, right_inner, y, charset.vertical, layout.style)?;
        }
        let text_y = layout.y + 1 + layout_policy.node_padding_y;
        for x in (left_inner + 1)..right_inner {
            canvas.set(x, text_y, ' ')?;
        }
    }
    Ok(())
}

fn draw_cylinder_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
    layout_policy: &GraphLayoutPolicy,
) -> Result<()> {
    draw_rounded_node(canvas, layout, charset)?;
    if !layout_policy.expands_routing_space() {
        // Cylinder sizing reserves a cell on either side of the text and its padding.
        // Use those cells for the lid even when the first interior row contains text.
        let lid_y = layout.y + 1;
        let left = layout.x + 1;
        let right = layout.right() - 1;
        set_node_border(
            canvas,
            left,
            lid_y,
            charset.rounded_bottom_left,
            layout.style,
        )?;
        set_node_border(
            canvas,
            right,
            lid_y,
            charset.rounded_bottom_right,
            layout.style,
        )?;
        if label_content_y(layout) > lid_y {
            for x in (left + 1)..right {
                set_node_border(canvas, x, lid_y, charset.horizontal, layout.style)?;
            }
        }
        return Ok(());
    }
    if layout.height > 3 {
        for x in (layout.x + 1)..layout.right() {
            set_node_border(canvas, x, layout.y + 1, charset.horizontal, layout.style)?;
        }
    }
    let text_y = layout.y + 1 + layout_policy.node_padding_y;
    for x in (layout.x + 1)..layout.right() {
        canvas.set(x, text_y, ' ')?;
    }
    Ok(())
}

fn draw_lean_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    let lean_right = layout.shape == GraphNodeShape::LeanRight;
    let top = layout.y;
    let bottom = layout.bottom();
    let semantics = GraphNodeShapeSemantics::new(layout.shape);
    let (top_left, top_right) =
        semantics
            .horizontal_span(layout, top)
            .ok_or(AsciiError::UnsupportedFeature {
                diagram_type: "flowchart",
                feature: "nodes without a top contour",
            })?;
    let (bottom_left, bottom_right) =
        semantics
            .horizontal_span(layout, bottom)
            .ok_or(AsciiError::UnsupportedFeature {
                diagram_type: "flowchart",
                feature: "nodes without a bottom contour",
            })?;

    set_node_border(
        canvas,
        top_left,
        top,
        if lean_right { '/' } else { '\\' },
        layout.style,
    )?;
    set_node_border(
        canvas,
        top_right,
        top,
        if lean_right { '\\' } else { '/' },
        layout.style,
    )?;
    set_node_border(
        canvas,
        bottom_left,
        bottom,
        if lean_right { '\\' } else { '/' },
        layout.style,
    )?;
    set_node_border(
        canvas,
        bottom_right,
        bottom,
        if lean_right { '/' } else { '\\' },
        layout.style,
    )?;

    let top_inner_start = top_left + 1;
    let top_inner_end = top_right;
    for x in top_inner_start..top_inner_end {
        set_node_border(canvas, x, top, charset.horizontal, layout.style)?;
    }

    let bottom_inner_start = bottom_left + 1;
    let bottom_inner_end = bottom_right;
    for x in bottom_inner_start..bottom_inner_end {
        set_node_border(canvas, x, bottom, charset.horizontal, layout.style)?;
    }

    let start_y = top + 1;
    let end_y = bottom.saturating_sub(1);
    for y in start_y..=end_y {
        let (left_x, right_x) =
            semantics
                .horizontal_span(layout, y)
                .ok_or(AsciiError::UnsupportedFeature {
                    diagram_type: "flowchart",
                    feature: "nodes without a row contour",
                })?;
        set_node_border(
            canvas,
            left_x,
            y,
            if lean_right { '/' } else { '\\' },
            layout.style,
        )?;
        set_node_border(
            canvas,
            right_x,
            y,
            if lean_right { '\\' } else { '/' },
            layout.style,
        )?;
        for x in (left_x + 1)..right_x {
            canvas.set(x, y, ' ')?;
        }
    }

    Ok(())
}

fn draw_datastore_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    draw_rect_node(canvas, layout, charset)?;

    let right = layout.right();
    for y in (layout.y + 1)..layout.bottom() {
        set_node_border(canvas, layout.x, y, ' ', layout.style)?;
        set_node_border(canvas, right, y, ' ', layout.style)?;
    }
    Ok(())
}

fn draw_document_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    draw_rect_node(canvas, layout, charset)?;

    let bottom = layout.bottom();
    let fold_start = layout.right().saturating_sub(2);
    for x in layout.x..=layout.right() {
        let ch = if x >= fold_start { '/' } else { '~' };
        set_node_border(canvas, x, bottom, ch, layout.style)?;
    }
    Ok(())
}

fn draw_stacked_rect_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    draw_rect_node(canvas, layout, charset)?;
    draw_stacked_decorator(canvas, layout, charset)
}

fn draw_lined_rect_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    draw_rect_node(canvas, layout, charset)?;
    draw_lined_decorator(canvas, layout, charset)
}

fn draw_tagged_rect_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    draw_rect_node(canvas, layout, charset)?;
    draw_tagged_decorator(canvas, layout)
}

fn draw_stacked_document_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    draw_document_node(canvas, layout, charset)?;
    draw_stacked_decorator(canvas, layout, charset)
}

fn draw_lined_document_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    draw_document_node(canvas, layout, charset)?;
    draw_lined_decorator(canvas, layout, charset)
}

fn draw_tagged_document_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    draw_document_node(canvas, layout, charset)?;
    draw_tagged_decorator(canvas, layout)
}

fn draw_stacked_decorator(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    if layout.width < 6 || layout.height < 4 {
        return Ok(());
    }
    let inner_right = layout.right().saturating_sub(2);
    let inner_bottom = layout.bottom().saturating_sub(1);
    for y in (layout.y + 1)..inner_bottom {
        set_node_border(canvas, inner_right, y, charset.vertical, layout.style)?;
    }
    for x in (layout.x + 2)..inner_right {
        set_node_border(canvas, x, inner_bottom, charset.horizontal, layout.style)?;
    }
    Ok(())
}

fn draw_lined_decorator(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    if layout.width < 7 {
        return Ok(());
    }
    let left_inner = layout.x + 2;
    let right_inner = layout.right().saturating_sub(2);
    for y in (layout.y + 1)..layout.bottom() {
        set_node_border(canvas, left_inner, y, charset.vertical, layout.style)?;
        set_node_border(canvas, right_inner, y, charset.vertical, layout.style)?;
    }
    Ok(())
}

fn draw_tagged_decorator(canvas: &mut Canvas<'_>, layout: &NodeLayout) -> Result<()> {
    let right = layout.right();
    let center_y = layout.center_y();
    if center_y > layout.y {
        set_node_border(canvas, right, center_y - 1, '\\', layout.style)?;
    }
    set_node_border(canvas, right, center_y, '>', layout.style)?;
    if center_y < layout.bottom() {
        set_node_border(canvas, right, center_y + 1, '/', layout.style)?;
    }
    Ok(())
}

fn draw_manual_input_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    let right = layout.right();
    let bottom = layout.bottom();
    let sloped_left_y = (layout.y + 1).min(bottom);

    set_node_border(canvas, layout.x, sloped_left_y, '/', layout.style)?;
    set_node_border(canvas, right, layout.y, charset.top_right, layout.style)?;
    set_node_border(canvas, layout.x, bottom, charset.bottom_left, layout.style)?;
    set_node_border(canvas, right, bottom, charset.bottom_right, layout.style)?;
    for x in (layout.x + 1)..right {
        set_node_border(canvas, x, layout.y, charset.horizontal, layout.style)?;
        set_node_border(canvas, x, bottom, charset.horizontal, layout.style)?;
    }
    for y in (sloped_left_y + 1)..bottom {
        set_node_border(canvas, layout.x, y, charset.vertical, layout.style)?;
    }
    for y in (layout.y + 1)..bottom {
        set_node_border(canvas, right, y, charset.vertical, layout.style)?;
    }
    Ok(())
}

fn draw_bow_tie_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    let right = layout.right();
    let bottom = layout.bottom();

    set_node_border(canvas, layout.x, layout.y, charset.top_left, layout.style)?;
    set_node_border(canvas, right, layout.y, charset.top_right, layout.style)?;
    set_node_border(canvas, layout.x, bottom, charset.bottom_left, layout.style)?;
    set_node_border(canvas, right, bottom, charset.bottom_right, layout.style)?;
    for x in (layout.x + 1)..right {
        set_node_border(canvas, x, layout.y, charset.horizontal, layout.style)?;
        set_node_border(canvas, x, bottom, charset.horizontal, layout.style)?;
    }
    for y in (layout.y + 1)..bottom {
        set_node_border(canvas, layout.x, y, ')', layout.style)?;
        set_node_border(canvas, right, y, '(', layout.style)?;
    }
    Ok(())
}

fn draw_paper_tape_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    draw_rect_node(canvas, layout, charset)?;
    for x in (layout.x + 1)..layout.right() {
        set_node_border(canvas, x, layout.y, '~', layout.style)?;
        set_node_border(canvas, x, layout.bottom(), '~', layout.style)?;
    }
    Ok(())
}

fn draw_hexagon_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    draw_node_with_corners(
        canvas,
        layout,
        charset,
        RoundedCorners {
            top_left: if charset.unicode { '⌜' } else { '*' },
            top_right: if charset.unicode { '⌝' } else { '*' },
            bottom_left: if charset.unicode { '⌞' } else { '*' },
            bottom_right: if charset.unicode { '⌟' } else { '*' },
        },
    )
}

fn draw_asymmetric_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    draw_node_with_corners(
        canvas,
        layout,
        charset,
        RoundedCorners {
            top_left: if charset.unicode { '▷' } else { '>' },
            top_right: if charset.unicode { '┐' } else { '+' },
            bottom_left: if charset.unicode { '▷' } else { '>' },
            bottom_right: if charset.unicode { '┘' } else { '+' },
        },
    )
}

fn draw_trapezoid_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    draw_node_with_corners(
        canvas,
        layout,
        charset,
        RoundedCorners {
            top_left: '/',
            top_right: '\\',
            bottom_left: if charset.unicode { '└' } else { '+' },
            bottom_right: if charset.unicode { '┘' } else { '+' },
        },
    )
}

fn draw_trapezoid_alt_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    draw_node_with_corners(
        canvas,
        layout,
        charset,
        RoundedCorners {
            top_left: if charset.unicode { '┌' } else { '+' },
            top_right: if charset.unicode { '┐' } else { '+' },
            bottom_left: '\\',
            bottom_right: '/',
        },
    )
}

fn draw_state_start_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    let symbol = if charset.unicode { '●' } else { '*' };
    draw_state_pseudo_node(canvas, layout, charset, symbol)
}

fn draw_state_end_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    let symbol = if charset.unicode { '◎' } else { '@' };
    draw_state_pseudo_node(canvas, layout, charset, symbol)
}

fn draw_state_pseudo_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
    symbol: char,
) -> Result<()> {
    draw_node_with_corners(
        canvas,
        layout,
        charset,
        RoundedCorners {
            top_left: charset.rounded_top_left,
            top_right: charset.rounded_top_right,
            bottom_left: charset.rounded_bottom_left,
            bottom_right: charset.rounded_bottom_right,
        },
    )?;
    let symbol = symbol.to_string();
    write_node_text(
        canvas,
        layout.center_x(),
        layout.center_y(),
        &symbol,
        layout.style,
    )
}

fn draw_fork_join_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
    vertical: bool,
) -> Result<()> {
    if vertical {
        for y in layout.y..=layout.bottom() {
            set_node_border(
                canvas,
                layout.center_x(),
                y,
                charset.thick_vertical,
                layout.style,
            )?;
        }
    } else {
        for x in layout.x..=layout.right() {
            set_node_border(
                canvas,
                x,
                layout.center_y(),
                charset.thick_horizontal,
                layout.style,
            )?;
        }
    }
    Ok(())
}

fn draw_choice_node(canvas: &mut Canvas<'_>, layout: &NodeLayout) -> Result<()> {
    let center_x = layout.center_x();
    let center_y = layout.center_y();
    set_node_border(
        canvas,
        center_x.saturating_sub(1),
        layout.y,
        '/',
        layout.style,
    )?;
    set_node_border(canvas, center_x + 1, layout.y, '\\', layout.style)?;
    set_node_border(canvas, layout.x, center_y, '<', layout.style)?;
    set_node_border(canvas, layout.right(), center_y, '>', layout.style)?;
    set_node_border(
        canvas,
        center_x.saturating_sub(1),
        layout.bottom(),
        '\\',
        layout.style,
    )?;
    set_node_border(canvas, center_x + 1, layout.bottom(), '/', layout.style)
}

fn redraw_transformed_node_compartments(
    canvas: &mut RawCanvas,
    layouts: &[NodeLayout],
    charset: &GraphCharset,
    transform: OutputTransform,
    width: usize,
    height: usize,
    execution: AsciiExecution<'_>,
) -> Result<()> {
    let mut surface = CooperativeSurface::new(canvas, execution);
    for layout in layouts {
        execution.checkpoint(merman_model::OperationPhase::Emit)?;
        if !matches!(
            layout.shape,
            GraphNodeShape::Rect | GraphNodeShape::StateWithTitle
        ) {
            continue;
        }
        let Some(title_line_count) = layout.label.compartment_break_after() else {
            continue;
        };
        let node_left = transform.text_x(layout.x, layout.width, width);
        let node_top = match transform {
            OutputTransform::VerticalMirror => transform.text_y(layout.bottom(), height),
            OutputTransform::Identity | OutputTransform::HorizontalMirror => layout.y,
        };
        let node_right = node_left.saturating_add(layout.width.saturating_sub(1));
        let node_bottom = node_top.saturating_add(layout.height.saturating_sub(1));
        let divider_offset = layout
            .label
            .line_y_offset(title_line_count)
            .saturating_sub(1);
        let divider_y =
            transformed_label_content_y(layout, transform, height).saturating_add(divider_offset);
        if divider_y <= node_top || divider_y >= node_bottom {
            continue;
        }

        set_node_border(
            &mut surface,
            node_left,
            divider_y,
            charset.compartment_left,
            layout.style,
        )?;
        set_node_border(
            &mut surface,
            node_right,
            divider_y,
            charset.compartment_right,
            layout.style,
        )?;
        for x in (node_left + 1)..node_right {
            set_node_border(&mut surface, x, divider_y, charset.horizontal, layout.style)?;
        }
    }
    Ok(())
}

fn redraw_transformed_node_labels(
    canvas: &mut Canvas<'_>,
    layouts: &[NodeLayout],
    transform: OutputTransform,
    width: usize,
    height: usize,
    execution: AsciiExecution<'_>,
) -> Result<()> {
    let mut surface = CooperativeSurface::new(canvas, execution);
    for layout in layouts {
        execution.checkpoint(merman_model::OperationPhase::Emit)?;
        if !node_shape_draws_centered_label(layout.shape) {
            continue;
        }
        redraw_transformed_node_label(&mut surface, layout, transform, width, height)?;
    }
    Ok(())
}

fn node_shape_draws_centered_label(shape: GraphNodeShape) -> bool {
    !matches!(
        shape,
        GraphNodeShape::StateStart
            | GraphNodeShape::StateEnd
            | GraphNodeShape::Choice
            | GraphNodeShape::ForkJoinHorizontal
            | GraphNodeShape::ForkJoinVertical
    )
}

fn redraw_transformed_node_label(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    transform: OutputTransform,
    width: usize,
    height: usize,
) -> Result<()> {
    let content_y = label_content_y(layout);
    let transformed_content_y = transformed_label_content_y(layout, transform, height);

    for (line_index, line) in layout.label.lines().iter().enumerate() {
        let text_width = layout.label.line_width(line);
        let text_y = if layout.label.is_tabular() {
            transform.text_y(
                transformed_content_y + layout.label.line_y_offset(line_index),
                height,
            )
        } else {
            content_y + layout.label.line_y_offset(line_index)
        };
        let block_width = if layout.label.is_tabular_body(line_index) {
            layout.label.width()
        } else {
            text_width
        };
        let text_x = node_label_x(layout, text_y, block_width);
        clear_text_span(
            canvas,
            transform.text_x(text_x, block_width, width),
            transform.text_y(text_y, height),
            text_width,
        )?;
    }

    for (line_index, line) in layout.label.lines().iter().enumerate() {
        let text_width = layout.label.line_width(line);
        let transformed_y = transformed_content_y + layout.label.line_y_offset(line_index);
        let contour_y = transform.text_y(transformed_y, height);
        let block_width = if layout.label.is_tabular_body(line_index) {
            layout.label.width()
        } else {
            text_width
        };
        let text_x = node_label_x(layout, contour_y, block_width);
        let transformed_x = transform.text_x(text_x, block_width, width);
        write_node_text(canvas, transformed_x, transformed_y, line, layout.style)?;
    }
    Ok(())
}

fn node_label_x(layout: &NodeLayout, y: usize, text_width: usize) -> usize {
    let (left, right) = GraphNodeShapeSemantics::new(layout.shape)
        .horizontal_span(layout, y)
        .unwrap_or((layout.x, layout.right()));
    left + centered_label_offset(right - left + 1, text_width)
}

fn label_content_y(layout: &NodeLayout) -> usize {
    if layout.shape == GraphNodeShape::Text {
        layout.y
    } else {
        let inner_height = layout.height.saturating_sub(2);
        layout.y + 1 + inner_height.saturating_sub(layout.label.content_height()) / 2
    }
}

fn transformed_label_content_y(
    layout: &NodeLayout,
    transform: OutputTransform,
    height: usize,
) -> usize {
    let content_y = label_content_y(layout);
    let last_line_y = content_y
        + layout
            .label
            .line_y_offset(layout.label.lines().len().saturating_sub(1));
    match transform {
        OutputTransform::VerticalMirror => height.saturating_sub(1).saturating_sub(last_line_y),
        OutputTransform::Identity | OutputTransform::HorizontalMirror => content_y,
    }
}

fn clear_text_span(canvas: &mut Canvas<'_>, x: usize, y: usize, text_width: usize) -> Result<()> {
    for offset in 0..text_width {
        canvas.set(x + offset, y, ' ')?;
    }
    Ok(())
}

fn centered_label_offset(width: usize, text_width: usize) -> usize {
    let center = width.saturating_sub(1) / 2 + 1;
    center.saturating_sub(text_width.div_ceil(2))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TerminalWidthProfile;
    use crate::canvas::Canvas as RawCanvas;
    use crate::graph::label::GraphLabel;
    use crate::graph::model::{GraphDirection, GraphEdgeAttrs};
    use crate::graph::surface::GraphSurface;
    use crate::resource::{AsciiResourceLimitId, AsciiResourcePolicy};
    use crate::text::display_width_with_profile;
    use merman_model::resources::ResourceProfile;
    use merman_model::{CancelReason, OperationControl, OperationPhase};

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
