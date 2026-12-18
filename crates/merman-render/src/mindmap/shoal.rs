//! Optional Shoal layered layout adapter for Mindmap.

use merman_layout_shoal as shoal;
use merman_model::{
    families::mindmap::MindmapDiagramRenderModel, presentation::PresentationConfig,
};
use merman_render_core::{Error, LayoutNode, LayoutPoint, Result, config as render_config};
use serde_json::Value;

use crate::{
    LayoutExecution,
    layout_work::{OperationLayoutWorkControl, measure_layout_solve},
};

pub(super) fn layout(
    model: &MindmapDiagramRenderModel,
    config: &PresentationConfig,
    execution: &LayoutExecution<'_>,
    nodes: &mut [LayoutNode],
    edge_indices: &[(usize, usize)],
    work: &mut OperationLayoutWorkControl,
) -> Result<(Vec<Vec<LayoutPoint>>, bool)> {
    if nodes.len() != model.nodes.len() {
        return Err(Error::InvalidModel {
            message: format!(
                "Shoal received {} measured nodes for {} Mindmap nodes",
                nodes.len(),
                model.nodes.len()
            ),
        });
    }
    let (direction, direction_authored) = resolve_direction(config);
    let default_vertical = matches!(direction, shoal::Direction::Down | shoal::Direction::Up);
    if nodes.is_empty() {
        return Ok((Vec::new(), default_vertical));
    }

    let mut graph = shoal::Graph::default();
    graph.direction = direction;
    graph.nodes = work.try_vec_with_capacity(nodes.len())?;
    for (index, (node, source)) in nodes.iter().zip(&model.nodes).enumerate() {
        let seq = u32::try_from(index).map_err(|_| work.record_arithmetic_overflow())?;
        let mut spec = shoal::NodeSpec::new(
            shoal::Size {
                width: node.width.max(1.0),
                height: node.height.max(1.0),
            },
            seq,
        );
        if matches!(source.shape.as_str(), "mindmapCircle" | "circle") {
            spec.contour = shoal::ShapeContourHint::Ellipse;
        }
        graph.nodes.push(spec);
    }

    graph.edges = work.try_vec_with_capacity(edge_indices.len())?;
    for &(source, target) in edge_indices {
        let src = u32::try_from(source).map_err(|_| work.record_arithmetic_overflow())?;
        let dst = u32::try_from(target).map_err(|_| work.record_arithmetic_overflow())?;
        graph.edges.push(shoal::EdgeSpec::new(
            shoal::Endpoint::Node(shoal::NodeId(src)),
            shoal::Endpoint::Node(shoal::NodeId(dst)),
        ));
    }

    let options = layout_options(config, execution, direction_authored);
    let mut scratch = execution.shoal_preview_scratch(None);
    let solved = measure_layout_solve!(shoal::layout_geometry_with_control(
        &graph,
        &options,
        &mut scratch,
        work,
    ))
    .map_err(|error| work.map_shoal_error(error))?;

    if solved.nodes.len() != nodes.len() || solved.edges.len() != edge_indices.len() {
        return Err(Error::InvalidModel {
            message: "Shoal returned geometry slots that do not match the Mindmap model".into(),
        });
    }

    for (node, rect) in nodes.iter_mut().zip(&solved.nodes) {
        let center = rect.center();
        node.x = center.x;
        node.y = center.y;
    }

    let mut routes = work.try_vec_with_capacity(solved.edges.len())?;
    for edge in &solved.edges {
        work.charge_adapter(edge.points.len())?;
        let mut points = work.try_vec_with_capacity(edge.points.len())?;
        for pt in &edge.points {
            points.push(LayoutPoint { x: pt.x, y: pt.y });
        }
        routes.push(points);
    }
    let vertical = matches!(
        solved.direction,
        shoal::Direction::Down | shoal::Direction::Up
    );
    Ok((routes, vertical))
}

fn resolve_direction(config: &PresentationConfig) -> (shoal::Direction, bool) {
    let raw = config
        .get_path(&["mindmap", "direction"])
        .or_else(|| config.get("direction"))
        .and_then(Value::as_str)
        .map(str::trim);
    match raw {
        Some("TB" | "TD") => (shoal::Direction::Down, true),
        Some("BT") => (shoal::Direction::Up, true),
        Some("RL") => (shoal::Direction::Left, true),
        Some("LR") => (shoal::Direction::Right, true),
        _ => (shoal::Direction::Right, false),
    }
}

fn layout_options(
    config: &PresentationConfig,
    execution: &LayoutExecution<'_>,
    direction_authored: bool,
) -> shoal::Options {
    let mut options = shoal::Options::default();
    options.routing = shoal::RoutingStyle::Curved;
    let spacing = |key: &str, default: f64| -> (f64, bool) {
        match config
            .get_path(&["mindmap", key])
            .or_else(|| config.get(key))
            .and_then(render_config::json_f64)
            .filter(|value| value.is_finite() && *value > 0.0)
        {
            Some(value) => (value, true),
            None => (default, false),
        }
    };
    let (node_spacing, preserve_node_spacing) = spacing("nodeSpacing", options.spacing.node);
    let (rank_spacing, preserve_rank_spacing) = spacing("rankSpacing", options.spacing.rank);
    options.spacing.node = node_spacing;
    options.spacing.rank = rank_spacing;

    #[cfg(feature = "layout-shoal")]
    if execution.adaptation == crate::LayoutAdaptation::FitWidth
        && execution.container_width.is_finite()
        && execution.container_width > 0.0
    {
        let viewport_padding = config
            .get_path(&["mindmap", "padding"])
            .and_then(render_config::json_f64)
            .filter(|value| value.is_finite() && *value >= 0.0 && (2.0 * value).is_finite())
            .unwrap_or(10.0);
        let canvas_padding = execution.canvas_padding();
        let canvas_padding = if canvas_padding.is_finite() {
            canvas_padding.max(0.0)
        } else {
            0.0
        };
        let max_width =
            (execution.container_width - 2.0 * (viewport_padding + canvas_padding)).max(1.0);
        let mut fit = shoal::FitWidthOptions::new(max_width)
            .with_host_width(execution.container_width)
            .with_rank_folding(execution.fold_wide_ranks);
        if !direction_authored {
            fit = fit.with_turn_breakpoint(640.0);
        }
        fit.preserve_node_spacing = preserve_node_spacing;
        fit.preserve_rank_spacing = preserve_rank_spacing;
        options.width_policy = shoal::WidthPolicy::FitWidth(fit);
    }
    #[cfg(not(feature = "layout-shoal"))]
    let _ = (
        execution,
        direction_authored,
        preserve_node_spacing,
        preserve_rank_spacing,
    );

    options
}
