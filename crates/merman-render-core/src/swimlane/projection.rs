//! Common layout projection for the measured Swimlane provider.

use super::working::{WorkingLayout, WorkingNode, WorkingNodeKind};
use crate::{
    Bounds, Error, Result, SwimlaneDirection, SwimlaneEdgeLayout, SwimlaneLaneLayout,
    SwimlaneNodeLayout,
};
use std::collections::HashMap;

/// Owned common fields of the facade's Swimlane layout. The facade adds route and render data.
pub type SwimlaneLayoutParts = (
    SwimlaneDirection,
    Vec<SwimlaneNodeLayout>,
    Vec<SwimlaneLaneLayout>,
    Vec<SwimlaneEdgeLayout>,
    Option<Bounds>,
);

fn node_output_bounds(node: &WorkingNode) -> Bounds {
    let (width, height) = if node.kind == WorkingNodeKind::EdgeLabel {
        (node.label_width, node.label_height)
    } else {
        (node.width, node.height)
    };
    Bounds::from_center(node.x, node.y, width, height)
}

pub(super) fn validate_geometry(layout: &WorkingLayout) -> Result<()> {
    let finite_bounds = |bounds: &Bounds| {
        bounds
            .corner_points()
            .into_iter()
            .all(|(x, y)| x.is_finite() && y.is_finite())
    };
    let mut output = None;
    for node in layout.nodes.values() {
        let bounds = Bounds::from_center(node.x, node.y, node.width, node.height);
        let projected = node_output_bounds(node);
        if ![
            node.x,
            node.y,
            node.width,
            node.height,
            node.label_width,
            node.label_height,
            node.padding,
        ]
        .into_iter()
        .all(f64::is_finite)
            || !finite_bounds(&bounds)
            || !finite_bounds(&projected)
            || node.content_top.is_some_and(|top| !top.is_finite())
            || node.title_rect.as_ref().is_some_and(|rect| {
                ![rect.left, rect.right, rect.top, rect.bottom]
                    .into_iter()
                    .all(f64::is_finite)
            })
        {
            return Err(Error::InvalidModel {
                message: format!("Swimlane node `{}` has non-finite geometry", node.id),
            });
        }
        if node.kind != WorkingNodeKind::Dummy {
            Bounds::accumulate_points(&mut output, projected.corner_points());
        }
    }
    for edge in &layout.original_edges {
        for point in &edge.points {
            if !point.x.is_finite() || !point.y.is_finite() {
                return Err(Error::InvalidModel {
                    message: format!("Swimlane edge `{}` has a non-finite point", edge.id),
                });
            }
            Bounds::accumulate_points(&mut output, [(point.x, point.y)]);
        }
    }
    if output.is_some_and(|bounds| {
        !(bounds.max_x - bounds.min_x).is_finite() || !(bounds.max_y - bounds.min_y).is_finite()
    }) {
        return Err(Error::InvalidModel {
            message: "Swimlane has non-finite overall bounds".into(),
        });
    }
    Ok(())
}

fn output_bounds(layout: &WorkingLayout) -> Option<Bounds> {
    let node_points = layout
        .nodes
        .values()
        .filter(|node| node.kind != WorkingNodeKind::Dummy)
        .flat_map(|node| node_output_bounds(node).corner_points());
    let edge_points = layout
        .original_edges
        .iter()
        .flat_map(|edge| edge.points.iter().map(|point| (point.x, point.y)));
    Bounds::from_points(node_points.chain(edge_points))
}

/// Projects measured nodes and original edge occurrences in their working order.
pub fn project_layout(
    working: WorkingLayout,
    curve_by_id: &HashMap<&str, &str>,
) -> SwimlaneLayoutParts {
    let bounds = output_bounds(&working);
    let mut nodes = Vec::new();
    let mut lanes = Vec::new();
    for node in working.nodes.into_values() {
        match node.kind {
            WorkingNodeKind::Content | WorkingNodeKind::EdgeLabel => {
                nodes.push(SwimlaneNodeLayout {
                    id: node.id,
                    label: node.label,
                    label_type: node.label_type,
                    shape: node.shape,
                    parent_id: node.parent_id,
                    top_lane_id: node.top_lane_id,
                    x: node.x,
                    y: node.y,
                    width: node.width,
                    height: node.height,
                    label_width: node.label_width,
                    label_height: node.label_height,
                    layer: node.layer,
                    order: node.order,
                    is_edge_label: node.kind == WorkingNodeKind::EdgeLabel,
                })
            }
            WorkingNodeKind::Group => lanes.push(SwimlaneLaneLayout {
                id: node.id,
                title: node.label,
                parent_id: node.parent_id,
                x: node.x,
                y: node.y,
                width: node.width,
                height: node.height,
                padding: node.padding,
                title_label_width: node.label_width,
                title_label_height: node.label_height,
                content_top: node.content_top,
                title_rect: node.title_rect,
                requested_dir: node.requested_dir,
            }),
            WorkingNodeKind::Dummy => {}
        }
    }
    let edges = working
        .original_edges
        .into_iter()
        .map(|edge| {
            let curve = match curve_by_id
                .get(edge.id.as_str())
                .copied()
                .unwrap_or("basis")
            {
                "basis" => "rounded",
                curve => curve,
            };
            SwimlaneEdgeLayout {
                id: edge.id,
                from: edge.from,
                to: edge.to,
                points: edge.points,
                label_node_id: edge.label_node_id,
                reversed_for_layout: edge.reversed_for_layout,
                curve: curve.into(),
            }
        })
        .collect();

    (working.direction, nodes, lanes, edges, bounds)
}
