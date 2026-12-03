//! Shared Dagre and ELK edge paths, label placement, and paint bounds.

use super::{UsecaseDiagramLayout, UsecaseEdgePlan, UsecaseNodePlan};
use merman_render_core::{
    Bounds, Error, LayoutEdge, LayoutNode, LayoutPoint, Result,
    elk_edge_geometry::{self as geometry, Outline, Shape},
    graph_layout::elk_terminal_jogs,
    layout_work::OperationLayoutWorkControl,
};
#[cfg(test)]
use serde_json::Value;
use std::collections::HashMap;

fn intersect(node: &LayoutNode, ellipse: bool, target: &LayoutPoint) -> LayoutPoint {
    let dx = target.x - node.x;
    let dy = target.y - node.y;
    let rx = node.width / 2.0;
    let ry = node.height / 2.0;
    if dx == 0.0 && dy == 0.0 {
        return LayoutPoint {
            x: node.x + rx,
            y: node.y,
        };
    }
    let denominator = if ellipse {
        (dx * dx / (rx * rx) + dy * dy / (ry * ry)).sqrt()
    } else {
        (dx.abs() / rx).max(dy.abs() / ry)
    };
    if !denominator.is_finite() || denominator == 0.0 {
        return LayoutPoint {
            x: node.x,
            y: node.y,
        };
    }
    LayoutPoint {
        x: node.x + dx / denominator,
        y: node.y + dy / denominator,
    }
}

pub(super) fn edge_points(
    edge: &LayoutEdge,
    (start, start_ellipse): (&LayoutNode, bool),
    (end, end_ellipse): (&LayoutNode, bool),
) -> Vec<LayoutPoint> {
    let mut points = edge.points.clone();
    if points.is_empty() {
        points = vec![
            LayoutPoint {
                x: start.x,
                y: start.y,
            },
            LayoutPoint { x: end.x, y: end.y },
        ];
        let centers = points.clone();
        if (end.x - start.x).abs() >= start.width / 2.0
            || (end.y - start.y).abs() >= start.height / 2.0
        {
            points[0] = intersect(start, start_ellipse, &points[1]);
        }
        points[1] = intersect(end, end_ellipse, &points[0]);
        if (points[1].x - points[0].x).hypot(points[1].y - points[0].y) < 2.0 {
            points = centers;
        }
        points.dedup_by(|right, left| {
            (right.x - left.x).abs() <= 1e-6 && (right.y - left.y).abs() <= 1e-6
        });
    } else if points.len() >= 2 {
        let last = points.len() - 1;
        points[0] = intersect(start, start_ellipse, &points[1]);
        points[last] = intersect(end, end_ellipse, &points[last - 1]);
    }
    points
}

pub(super) fn prepare_edge_paths(
    layout: &mut UsecaseDiagramLayout,
    plans: &[UsecaseNodePlan],
    edge_plans: &[UsecaseEdgePlan],
    config: &(impl merman_render_core::config::ConfigLookup + ?Sized),
    elk: bool,
    work: &mut OperationLayoutWorkControl,
) -> Result<HashMap<String, Vec<LayoutPoint>>> {
    // Dagre's recursive paint measurement includes title labels which may extend beyond
    // a rect boundary's frame. Retain that measured contribution when clipping edge paths.
    let dagre_paint_bounds = (!elk).then(|| layout.bounds.clone()).flatten();
    let node_indexes: HashMap<_, _> = layout
        .nodes
        .iter()
        .enumerate()
        .map(|(index, node)| (node.id.clone(), index))
        .collect();
    let edge_indexes: HashMap<_, _> = layout
        .edges
        .iter()
        .enumerate()
        .map(|(index, edge)| (edge.id.as_str(), index))
        .collect();
    let plan_by_id: HashMap<_, _> = plans.iter().map(|plan| (plan.id.as_str(), plan)).collect();
    if elk {
        // The source resolves every node's first tiny-side anchor before building any route.
        let mut aligned = std::collections::HashSet::new();
        for edge in &layout.edges {
            for (id, anchor) in [
                (&edge.from, edge.points.first()),
                (&edge.to, edge.points.last()),
            ] {
                work.charge_adapter(1)?;
                let (Some(&index), Some(anchor)) = (node_indexes.get(id), anchor) else {
                    continue;
                };
                let node = &mut layout.nodes[index];
                let along_width = (anchor.y - (node.y - node.height / 2.0)).abs() <= 0.5
                    || (anchor.y - (node.y + node.height / 2.0)).abs() <= 0.5;
                if (if along_width { node.width } else { node.height }) >= 24.0
                    || !aligned.insert(index)
                {
                    continue;
                }
                let delta = if along_width {
                    anchor.x - node.x
                } else {
                    anchor.y - node.y
                };
                if delta.abs() < 0.01 {
                    continue;
                }
                if along_width {
                    node.x += delta;
                } else {
                    node.y += delta;
                }
            }
        }
    }
    work.charge_adapter(edge_plans.len())?;
    let mut route_layout_indexes = Vec::with_capacity(edge_plans.len());
    let mut routes = Vec::with_capacity(edge_plans.len());
    let endpoint = |id: &str| {
        let node = &layout.nodes[*node_indexes.get(id)?];
        let ellipse = plan_by_id.get(id).is_some_and(|plan| plan.ellipse);
        Some((node, ellipse))
    };
    for plan in edge_plans {
        let Some(&index) = edge_indexes.get(plan.id.as_str()) else {
            return Err(Error::InvalidModel {
                message: format!("Usecase layout omitted edge {}", plan.id),
            });
        };
        let edge = &layout.edges[index];
        work.charge_adapter(work.checked_add(edge.points.len(), 50)?)?;
        // Recursive Dagre paint uses the helper node even when the top-level edge has
        // been normalized back to its original self-loop endpoint.
        let helper = (!elk).then(|| plan.dagre_self_loop_endpoint()).flatten();
        let start_id = helper.unwrap_or(&edge.from);
        let end_id = helper.unwrap_or(&edge.to);
        let points = if let (Some(start), Some(end)) = (endpoint(start_id), endpoint(end_id)) {
            if !elk {
                edge_points(edge, start, end)
            } else {
                let start = Shape {
                    intersection: None,
                    node: start.0,
                    outline: if start.1 {
                        Outline::Ellipse
                    } else {
                        Outline::Rect
                    },
                };
                let end = Shape {
                    intersection: None,
                    node: end.0,
                    outline: if end.1 {
                        Outline::Ellipse
                    } else {
                        Outline::Rect
                    },
                };
                let mut input = Vec::with_capacity(edge.points.len() + 2);
                input.push(LayoutPoint {
                    x: start.node.x,
                    y: start.node.y,
                });
                input.extend_from_slice(&edge.points);
                input.push(LayoutPoint {
                    x: end.node.x,
                    y: end.node.y,
                });
                let mut points = geometry::sanitize(&input, start, end);
                if !edge.points.is_empty() {
                    geometry::marker_segment(&mut points, end, plan.end_marker.as_deref(), false);
                    geometry::marker_segment(
                        &mut points,
                        start,
                        plan.start_marker.as_deref(),
                        true,
                    );
                }
                points
            }
        } else if elk {
            return Err(Error::InvalidModel {
                message: format!("Usecase layout omitted an endpoint of edge {}", plan.id),
            });
        } else {
            edge.points.clone()
        };
        // Empty diagrams can have one coincident endpoint after source deduplication.
        // Do not synthesize a second terminal, which would change the source fallback.
        route_layout_indexes.push(index);
        routes.push(points);
    }
    drop(edge_indexes);
    if elk
        && merman_render_core::config::config_bool(config, &["elk", "straightenEdges"])
            != Some(false)
    {
        work.charge_adapter(work.checked_add(layout.edges.len(), routes.len())?)?;
        let mut labels: Vec<_> = layout
            .edges
            .iter_mut()
            .map(|edge| edge.label.as_mut())
            .collect();
        let mut labelled_routes: Vec<_> = routes
            .iter_mut()
            .zip(&route_layout_indexes)
            .map(|(points, &index)| elk_terminal_jogs::LabeledTerminalRoute {
                points,
                label: labels[index].take(),
            })
            .collect();
        elk_terminal_jogs::straighten_edge_terminals(&mut labelled_routes, |units| {
            work.charge_adapter(units)
        })?;
    }
    let paths: HashMap<_, _> = edge_plans
        .iter()
        .zip(routes)
        .map(|(plan, route)| (plan.id.clone(), route))
        .collect();
    // Missing sections use the two terminal midpoint before painting; routed labels
    // retain the provider's own label placement.
    if elk {
        for edge in &mut layout.edges {
            if edge.points.is_empty()
                && let Some(label) = edge.label.as_mut()
                && let Some(points) = paths.get(&edge.id)
                && let (Some(first), Some(last)) = (points.first(), points.last())
            {
                label.x = (first.x + last.x) / 2.0;
                label.y = (first.y + last.y) / 2.0;
            }
        }
    }
    if elk {
        elk_terminal_jogs::separate_opposite_edge_labels(
            layout
                .edges
                .iter_mut()
                .map(|edge| (edge.from.as_str(), edge.to.as_str(), edge.label.as_mut())),
            |units| work.charge_adapter(units),
        )?;
    }
    layout.bounds = Bounds::from_points(
        layout
            .nodes
            .iter()
            .flat_map(|node| {
                [
                    (node.x - node.width / 2.0, node.y - node.height / 2.0),
                    (node.x + node.width / 2.0, node.y + node.height / 2.0),
                ]
            })
            .chain(
                paths
                    .values()
                    .flat_map(|points| points.iter().map(|p| (p.x, p.y))),
            )
            .chain(
                layout
                    .edges
                    .iter()
                    .filter_map(|edge| edge.label.as_ref())
                    .flat_map(|label| {
                        [
                            (label.x - label.width / 2.0, label.y - label.height / 2.0),
                            (label.x + label.width / 2.0, label.y + label.height / 2.0),
                        ]
                    }),
            ),
    );
    if let Some(previous) = dagre_paint_bounds {
        if let Some(bounds) = &mut layout.bounds {
            bounds.min_x = bounds.min_x.min(previous.min_x);
            bounds.min_y = bounds.min_y.min(previous.min_y);
            bounds.max_x = bounds.max_x.max(previous.max_x);
            bounds.max_y = bounds.max_y.max(previous.max_y);
        } else {
            layout.bounds = Some(previous);
        }
    }
    Ok(paths)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usecase::{UsecaseLabelPlan, layout};
    use merman_render_core::{
        resources::{OperationWorkMeter, RenderResourcePolicy},
        text::TextMetrics,
    };
    use std::sync::Arc;

    fn node_plan(id: String, ellipse: bool) -> UsecaseNodePlan {
        let metrics = TextMetrics {
            width: 0.0,
            height: 0.0,
            line_count: 1,
        };
        UsecaseNodePlan {
            id,
            label: UsecaseLabelPlan {
                text: String::new(),
                label_type: Default::default(),
                metrics,
                text_metrics: metrics,
                style: Default::default(),
                max_width: None,
                styles: Default::default(),
                html: None,
                #[cfg(feature = "layout-layered")]
                layered_svg: None,
            },
            source_style: String::new(),
            _source_style_retained: None,
            #[cfg(feature = "layout-shoal")]
            stroke_width: 2.0,
            parent: None,
            source_label: String::new(),
            stereotype: None,
            folded_stereotype: false,
            width: 20.0,
            height: 20.0,
            is_boundary: false,
            package: false,
            ellipse,
            #[cfg(feature = "layout-layered")]
            layered_ellipse: None,
            table: None,
            dagre_helper: !ellipse,
        }
    }

    fn edge_plan(id: String, source: String, target: String) -> UsecaseEdgePlan {
        UsecaseEdgePlan {
            id,
            source,
            target,
            source_style: String::new(),
            _source_style_retained: None,
            stroke_width: 1.0,
            solid_marker_stem: false,
            #[cfg(feature = "layout-layered")]
            layered_marker_stroke: None,
            animated: false,
            original_id: None,
            self_loop_node: None,
            dagre_recursive: false,
            label: None,
            minlen: 1,
            start_marker: None,
            end_marker: None,
            dotted: false,
            internal: false,
        }
    }

    #[test]
    fn dagre_routes_keep_ellipse_clipping_and_self_loop_helpers_on_large_graphs() {
        const NODE_COUNT: usize = 2_048;
        let mut plans = (0..NODE_COUNT)
            .map(|index| node_plan(format!("node-{index}"), true))
            .collect::<Vec<_>>();
        let mut nodes = plans
            .iter()
            .enumerate()
            .map(|(index, plan)| {
                layout::node(
                    plan,
                    index as f64 * 60.0,
                    index as f64 * 80.0,
                    plan.width,
                    plan.height,
                )
            })
            .collect::<Vec<_>>();
        let helper = node_plan("helper".to_owned(), false);
        nodes.push(layout::node(
            &helper,
            150.0,
            250.0,
            helper.width,
            helper.height,
        ));
        plans.push(helper);
        let mut edge_plans = plans[..NODE_COUNT]
            .windows(2)
            .enumerate()
            .map(|(index, pair)| {
                edge_plan(
                    format!("edge-{index}"),
                    pair[0].id.clone(),
                    pair[1].id.clone(),
                )
            })
            .collect::<Vec<_>>();
        let mut edges = edge_plans
            .iter()
            .map(|plan| layout::edge(plan, Vec::new(), None))
            .collect::<Vec<_>>();
        let mut self_loop = edge_plan("loop".to_owned(), plans[0].id.clone(), plans[0].id.clone());
        self_loop.self_loop_node = Some("helper".to_owned());
        edges.push(layout::edge(
            &self_loop,
            vec![
                LayoutPoint { x: 150.0, y: 250.0 },
                LayoutPoint { x: 180.0, y: 290.0 },
                LayoutPoint { x: 120.0, y: 210.0 },
                LayoutPoint { x: 150.0, y: 250.0 },
            ],
            None,
        ));
        edge_plans.push(self_loop);

        let mut layout = UsecaseDiagramLayout {
            nodes,
            edges,
            bounds: None,
        };
        let meter = Arc::new(OperationWorkMeter::new(RenderResourcePolicy::interactive()));
        let paths = OperationLayoutWorkControl::scope(Arc::clone(&meter), |work| {
            prepare_edge_paths(&mut layout, &plans, &edge_plans, &Value::Null, false, work)
        })
        .unwrap();
        assert_eq!(paths.len(), NODE_COUNT);
        assert_eq!(meter.used(), NODE_COUNT * 51 + 4);
        for (index, plan) in edge_plans[..NODE_COUNT - 1].iter().enumerate() {
            let (x, y) = (index as f64 * 60.0, index as f64 * 80.0);
            let points = &paths[&plan.id];
            assert_eq!(points.len(), 2);
            assert_eq!((points[0].x, points[0].y), (x + 6.0, y + 8.0));
            assert_eq!((points[1].x, points[1].y), (x + 54.0, y + 72.0));
        }
        let loop_points = &paths["loop"];
        assert_eq!(loop_points.len(), 4);
        assert_eq!((loop_points[0].x, loop_points[0].y), (157.5, 260.0));
        assert_eq!((loop_points[3].x, loop_points[3].y), (142.5, 240.0));
    }
}
