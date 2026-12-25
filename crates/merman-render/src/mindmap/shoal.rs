//! Optional Shoal layout adapter for Mindmap (balanced bilateral tree, FitWidth indented
//! outline, and explicit-direction layered fallback).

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

    if !direction_authored
        && let Some(result) =
            try_bilateral_tree_layout(model, config, execution, nodes, edge_indices, work)?
    {
        return Ok(result);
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

/// Balanced two-sided mindmap tree using Pele's subtree-extent DP, automatically switching
/// to an indented vertical outline when `FitWidth` cannot fit the bilateral span.
fn try_bilateral_tree_layout(
    model: &MindmapDiagramRenderModel,
    config: &PresentationConfig,
    execution: &LayoutExecution<'_>,
    nodes: &mut [LayoutNode],
    edge_indices: &[(usize, usize)],
    work: &mut OperationLayoutWorkControl,
) -> Result<Option<(Vec<Vec<LayoutPoint>>, bool)>> {
    let n = nodes.len();
    if edge_indices.len() + 1 != n {
        return Ok(None);
    }
    work.charge_adapter(n.saturating_add(edge_indices.len()))?;
    let mut parent: Vec<Option<usize>> = work.try_filled(n, None)?;
    let mut children: Vec<Vec<usize>> = work.try_filled(n, Vec::new())?;
    for &(src, dst) in edge_indices {
        if src >= n || dst >= n || src == dst || parent[dst].is_some() {
            return Ok(None);
        }
        parent[dst] = Some(src);
        work.try_reserve_vec(&mut children[src], 1)?;
        children[src].push(dst);
    }
    let mut root_iter = (0..n).filter(|&i| parent[i].is_none());
    let Some(root) = root_iter.next() else {
        return Ok(None);
    };
    if root_iter.next().is_some() {
        return Ok(None);
    }

    // Iterative DFS to collect preorder and depths and verify acyclicity/connectivity.
    let mut preorder = work.try_vec_with_capacity(n)?;
    let mut depth = work.try_filled(n, 0usize)?;
    let mut visited = work.try_filled(n, false)?;
    let mut stack = work.try_vec_with_capacity(n)?;
    stack.push(root);
    while let Some(u) = stack.pop() {
        work.charge_adapter(1)?;
        if visited[u] {
            return Ok(None);
        }
        visited[u] = true;
        preorder.push(u);
        for &child in children[u].iter().rev() {
            depth[child] = depth[u] + 1;
            stack.push(child);
        }
    }
    if preorder.len() != n {
        return Ok(None);
    }

    let configured_spacing = |key: &str| {
        config
            .get_path(&["mindmap", key])
            .or_else(|| config.get(key))
            .and_then(render_config::json_f64)
            .filter(|value| value.is_finite() && *value > 0.0)
    };
    let gap_y = configured_spacing("nodeSpacing").unwrap_or(14.0);
    let group_gap = (gap_y * 1.35).max(18.0);
    let branch_gap_y = (gap_y * 1.5).max(22.0);
    let gap_x = configured_spacing("rankSpacing").unwrap_or(40.0);
    let branch_gap_x = (gap_x * 1.25).max(48.0);

    let widths: Vec<f64> = nodes.iter().map(|node| node.width.max(1.0)).collect();
    let heights: Vec<f64> = nodes.iter().map(|node| node.height.max(1.0)).collect();
    let anchors: Vec<f64> = heights.iter().map(|&h| h * 0.5).collect();

    let mut extent = work.try_filled(n, 0.0_f64)?;
    let mut own = work.try_filled(n, 0.0_f64)?;
    let mut kids = work.try_filled(n, 0.0_f64)?;
    let mut rel = work.try_filled(n, 0.0_f64)?;

    let stack_list = |list: &[usize],
                      gap: f64,
                      children: &[Vec<usize>],
                      extent: &[f64],
                      own: &[f64],
                      anchors: &[f64],
                      rel: &mut [f64]|
     -> (f64, f64) {
        if list.is_empty() {
            return (0.0, 0.0);
        }
        let mut y = 0.0;
        let mut last = 0.0;
        for (k, &c) in list.iter().enumerate() {
            rel[c] = y;
            let grouped = !children[c].is_empty()
                || (k + 1 < list.len() && !children[list[k + 1]].is_empty());
            last = if grouped { gap.max(group_gap) } else { gap };
            y += extent[c] + last;
        }
        let stacked = (y - last).max(0.0);
        let a = list[0];
        let b = list[list.len() - 1];
        let mid = (rel[a] + own[a] + anchors[a] + rel[b] + own[b] + anchors[b]) * 0.5;
        (stacked, mid)
    };

    // Bottom-up subtree extent DP (preorder reversed visits children before their parent).
    for &u in preorder.iter().rev() {
        work.charge_adapter(1)?;
        if u == root {
            continue;
        }
        if children[u].is_empty() {
            extent[u] = heights[u];
            continue;
        }
        let (stacked, mid) = stack_list(
            &children[u],
            gap_y,
            &children,
            &extent,
            &own,
            &anchors,
            &mut rel,
        );
        let top = mid - anchors[u];
        let low = top.min(0.0);
        extent[u] = stacked.max(top + heights[u]) - low;
        own[u] = top - low;
        kids[u] = -low;
    }

    let mut cx = work.try_filled(n, 0.0_f64)?;
    let mut top_y = work.try_filled(n, 0.0_f64)?;
    let mut band = work.try_filled(n, 0.0_f64)?;
    let mut side = work.try_filled(n, 0_i8)?;

    let branches = &children[root];
    let branch_count = branches.len();
    if branch_count > 0 {
        let total: f64 = branches.iter().map(|&b| extent[b]).sum();
        let mut split = branch_count;
        if branch_count >= 2 {
            let mut best = f64::INFINITY;
            let mut right = 0.0;
            for k in 1..branch_count {
                right += extent[branches[k - 1]];
                let diff = (2.0 * right - total
                    + (2 * k as isize - branch_count as isize) as f64 * branch_gap_y)
                    .abs();
                if diff < best {
                    best = diff;
                    split = k;
                }
            }
        }
        for (slice, dir) in [(&branches[..split], 1_i8), (&branches[split..], -1_i8)] {
            if slice.is_empty() {
                continue;
            }
            let (_, middle) = stack_list(
                slice,
                branch_gap_y,
                &children,
                &extent,
                &own,
                &anchors,
                &mut rel,
            );
            for &c in slice {
                band[c] = rel[c] - middle;
                side[c] = dir;
            }
        }
    }
    top_y[root] = -heights[root] * 0.5;
    for &u in &preorder {
        work.charge_adapter(1)?;
        if u != root {
            top_y[u] = band[u] + own[u];
        }
        let step_x = if u == root { branch_gap_x } else { gap_x };
        for &c in &children[u] {
            if u != root {
                side[c] = side[u];
                band[c] = band[u] + kids[u] + rel[c];
            }
            let dir = f64::from(side[c]);
            cx[c] = cx[u] + dir * (widths[u] * 0.5 + step_x + widths[c] * 0.5);
        }
    }

    let (mut min_x, mut max_x, mut min_y) = (f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY);
    for i in 0..n {
        min_x = min_x.min(cx[i] - widths[i] * 0.5);
        max_x = max_x.max(cx[i] + widths[i] * 0.5);
        min_y = min_y.min(top_y[i]);
    }
    let bilateral_width = (max_x - min_x).max(0.0);

    // Narrow FitWidth: switch to Pele's indented vertical outline when the bilateral tree
    // overflows the available content width.
    let fit_budget = fit_width_budget(config, execution);
    let use_vertical_outline =
        fit_budget.is_some_and(|max_width| n >= 2 && bilateral_width > max_width);

    if use_vertical_outline {
        const INDENT: f64 = 28.0;
        const ROW_GAP: f64 = 10.0;
        const STEM: f64 = 14.0;

        let mut row = 0.0;
        let mut seen_first_branch = false;
        let mut left_x = work.try_filled(n, 0.0_f64)?;
        let mut node_top = work.try_filled(n, 0.0_f64)?;
        for &u in &preorder {
            work.charge_adapter(1)?;
            if parent[u] == Some(root) {
                if seen_first_branch {
                    row += ROW_GAP;
                }
                seen_first_branch = true;
            }
            left_x[u] = depth[u] as f64 * INDENT;
            node_top[u] = row;
            nodes[u].x = left_x[u] + widths[u] * 0.5;
            nodes[u].y = node_top[u] + heights[u] * 0.5;
            row += heights[u] + ROW_GAP;
        }

        let mut routes = work.try_vec_with_capacity(edge_indices.len())?;
        // Track each parent's last trunk y so sibling branches chain seamlessly along the
        // vertical trunk without later section colors overdrawing earlier branches.
        let mut trunk_y: Vec<Option<f64>> = work.try_filled(n, None)?;
        for &(p, c) in edge_indices {
            work.charge_adapter(3)?;
            let stem = if p == root {
                STEM.min(heights[root] * 0.5)
                    .max(8.0)
                    .min(INDENT - 6.0)
                    .min(widths[p] * 0.5)
            } else {
                STEM.min(widths[p] * 0.5).min(INDENT - 6.0)
            };
            let x1 = left_x[p] + stem.max(4.0);
            let x2 = left_x[c];
            let y2 = node_top[c] + anchors[c];
            let default_y1 = if matches!(
                model.nodes[p].shape.as_str(),
                "mindmapCircle" | "circle" | "bang" | "cloud"
            ) {
                let rx = (widths[p] * 0.5).max(1.0);
                let ry = (heights[p] * 0.5).max(1.0);
                let cx = left_x[p] + rx;
                let cy = node_top[p] + ry;
                let dx = ((x1 - cx) / rx).clamp(-1.0, 1.0);
                (cy + ry * (1.0 - dx * dx).sqrt() - 3.0).max(cy)
            } else {
                node_top[p] + heights[p]
            };
            let y1 = trunk_y[p]
                .filter(|&prev| prev < y2 - 1.0)
                .unwrap_or(default_y1);
            let corner_r = 18.0_f64
                .min((y2 - y1).max(0.0) * 0.5)
                .min((x2 - x1).abs() * 0.5);
            trunk_y[p] = Some((y2 - corner_r).max(y1));
            routes.push(vec![
                LayoutPoint { x: x1, y: y1 },
                LayoutPoint { x: x1, y: y2 },
                LayoutPoint { x: x2, y: y2 },
            ]);
        }
        return Ok(Some((routes, true)));
    }

    for i in 0..n {
        nodes[i].x = cx[i] - min_x;
        nodes[i].y = top_y[i] - min_y + anchors[i];
    }
    let mut routes = work.try_vec_with_capacity(edge_indices.len())?;
    for &(p, c) in edge_indices {
        work.charge_adapter(2)?;
        let dir = f64::from(side[c]);
        let x1 = nodes[p].x + dir * (widths[p] * 0.5);
        let y1 = nodes[p].y;
        let x2 = nodes[c].x - dir * (widths[c] * 0.5);
        let y2 = nodes[c].y;
        routes.push(vec![
            LayoutPoint { x: x1, y: y1 },
            LayoutPoint { x: x2, y: y2 },
        ]);
    }
    Ok(Some((routes, false)))
}

fn fit_width_budget(config: &PresentationConfig, execution: &LayoutExecution<'_>) -> Option<f64> {
    if execution.adaptation != crate::LayoutAdaptation::FitWidth
        || !execution.container_width.is_finite()
        || execution.container_width <= 0.0
    {
        return None;
    }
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
    Some((execution.container_width - 2.0 * (viewport_padding + canvas_padding)).max(1.0))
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
    if let Some(max_width) = fit_width_budget(config, execution) {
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
