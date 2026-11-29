use super::EdgeTerminalMetrics;
#[cfg(any(feature = "layout-dagre", feature = "layout-elk"))]
use super::Rect;
use merman_render_core::{
    Bounds, Error, LayoutCluster, LayoutEdge, LayoutLabel, LayoutNode, LayoutPoint, Result,
};

fn round_number(num: f64, precision: i32) -> f64 {
    if !num.is_finite() {
        return 0.0;
    }
    let factor = 10_f64.powi(precision);
    (num * factor).round() / factor
}

fn distance(a: &LayoutPoint, b: Option<&LayoutPoint>) -> f64 {
    let Some(b) = b else {
        return 0.0;
    };
    let dx = a.x - b.x;
    let dy = a.y - b.y;
    (dx * dx + dy * dy).sqrt()
}

pub fn calculate_point(points: &[LayoutPoint], distance_to_traverse: f64) -> Option<LayoutPoint> {
    if points.is_empty() {
        return None;
    }
    let mut prev: Option<&LayoutPoint> = None;
    let mut remaining = distance_to_traverse.max(0.0);
    for p in points {
        if let Some(prev_p) = prev {
            let vector_distance = distance(p, Some(prev_p));
            if vector_distance == 0.0 {
                return Some(prev_p.clone());
            }
            if vector_distance < remaining {
                remaining -= vector_distance;
            } else {
                let ratio = remaining / vector_distance;
                if ratio <= 0.0 {
                    return Some(prev_p.clone());
                }
                if ratio >= 1.0 {
                    return Some(p.clone());
                }
                return Some(LayoutPoint {
                    x: round_number((1.0 - ratio) * prev_p.x + ratio * p.x, 5),
                    y: round_number((1.0 - ratio) * prev_p.y + ratio * p.y, 5),
                });
            }
        }
        prev = Some(p);
    }
    None
}

#[derive(Debug, Clone, Copy)]
pub enum TerminalPos {
    StartLeft,
    StartRight,
    EndLeft,
    EndRight,
}

fn calc_terminal_label_position(
    terminal_marker_size: f64,
    position: TerminalPos,
    points: &[LayoutPoint],
) -> Option<(f64, f64)> {
    if points.len() < 2 {
        return None;
    }

    let mut pts = points.to_vec();
    match position {
        TerminalPos::StartLeft | TerminalPos::StartRight => {}
        TerminalPos::EndLeft | TerminalPos::EndRight => pts.reverse(),
    }

    let distance_to_cardinality_point = 25.0 + terminal_marker_size;
    let center = calculate_point(&pts, distance_to_cardinality_point)?;
    let d = 10.0 + terminal_marker_size * 0.5;
    let angle = (pts[0].y - center.y).atan2(pts[0].x - center.x);

    let (x, y) = match position {
        TerminalPos::StartLeft => {
            let a = angle + std::f64::consts::PI;
            (
                a.sin() * d + (pts[0].x + center.x) / 2.0,
                -a.cos() * d + (pts[0].y + center.y) / 2.0,
            )
        }
        TerminalPos::StartRight => (
            angle.sin() * d + (pts[0].x + center.x) / 2.0,
            -angle.cos() * d + (pts[0].y + center.y) / 2.0,
        ),
        TerminalPos::EndLeft => (
            angle.sin() * d + (pts[0].x + center.x) / 2.0,
            -angle.cos() * d + (pts[0].y + center.y) / 2.0,
        ),
        TerminalPos::EndRight => {
            let a = angle - std::f64::consts::PI;
            (
                a.sin() * d + (pts[0].x + center.x) / 2.0,
                -a.cos() * d + (pts[0].y + center.y) / 2.0,
            )
        }
    };
    Some((x, y))
}

#[cfg(any(feature = "layout-dagre", feature = "layout-elk"))]
fn intersect_segment_with_rect(
    p0: &LayoutPoint,
    p1: &LayoutPoint,
    rect: Rect,
) -> Option<LayoutPoint> {
    let dx = p1.x - p0.x;
    let dy = p1.y - p0.y;
    if dx == 0.0 && dy == 0.0 {
        return None;
    }

    let mut candidates: Vec<(f64, LayoutPoint)> = Vec::new();
    let eps = 1e-9;
    let min_x = rect.min_x();
    let max_x = rect.max_x();
    let min_y = rect.min_y();
    let max_y = rect.max_y();

    if dx.abs() > eps {
        for x_edge in [min_x, max_x] {
            let t = (x_edge - p0.x) / dx;
            if t < -eps || t > 1.0 + eps {
                continue;
            }
            let y = p0.y + t * dy;
            if y + eps >= min_y && y <= max_y + eps {
                candidates.push((t, LayoutPoint { x: x_edge, y }));
            }
        }
    }

    if dy.abs() > eps {
        for y_edge in [min_y, max_y] {
            let t = (y_edge - p0.y) / dy;
            if t < -eps || t > 1.0 + eps {
                continue;
            }
            let x = p0.x + t * dx;
            if x + eps >= min_x && x <= max_x + eps {
                candidates.push((t, LayoutPoint { x, y: y_edge }));
            }
        }
    }

    candidates.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    candidates
        .into_iter()
        .find(|(t, _)| *t >= 0.0)
        .map(|(_, p)| p)
}

#[cfg(any(feature = "layout-dagre", feature = "layout-elk"))]
pub fn terminal_path_for_edge(
    points: &[LayoutPoint],
    from_rect: Rect,
    to_rect: Rect,
) -> Vec<LayoutPoint> {
    if points.len() < 2 {
        return points.to_vec();
    }
    let mut out = points.to_vec();

    if let Some(p) = intersect_segment_with_rect(&out[0], &out[1], from_rect) {
        out[0] = p;
    }
    let last = out.len() - 1;
    if let Some(p) = intersect_segment_with_rect(&out[last], &out[last - 1], to_rect) {
        out[last] = p;
    }

    out
}

pub fn required_terminal_label_position(
    edge_id: &str,
    marker: f64,
    position: TerminalPos,
    points: &[LayoutPoint],
) -> Result<(f64, f64)> {
    // Mermaid's calculatePoint throws when the route cannot supply the sample distance.
    calc_terminal_label_position(marker, position, points).ok_or_else(|| Error::InvalidModel {
        message: format!(
            "Class edge {edge_id}: Could not find a suitable point for the given distance"
        ),
    })
}

pub fn apply_class_terminal_labels(
    edge: &mut LayoutEdge,
    meta: &EdgeTerminalMetrics,
    points: &[LayoutPoint],
) -> Result<()> {
    for (slot, metrics, marker, position) in [
        (
            &mut edge.start_label_left,
            meta.start_left,
            meta.start_marker,
            TerminalPos::StartLeft,
        ),
        (
            &mut edge.start_label_right,
            meta.start_right,
            meta.start_marker,
            TerminalPos::StartRight,
        ),
        (
            &mut edge.end_label_left,
            meta.end_left,
            meta.end_marker,
            TerminalPos::EndLeft,
        ),
        (
            &mut edge.end_label_right,
            meta.end_right,
            meta.end_marker,
            TerminalPos::EndRight,
        ),
    ] {
        if slot.is_none()
            && let Some((width, height)) = metrics
        {
            let (x, y) = required_terminal_label_position(&edge.id, marker, position, points)?;
            *slot = Some(LayoutLabel {
                x,
                y,
                width,
                height,
            });
        }
    }
    Ok(())
}

pub fn compute_bounds(
    nodes: &[LayoutNode],
    edges: &[LayoutEdge],
    clusters: &[LayoutCluster],
) -> Option<Bounds> {
    let label_corners = |label: &LayoutLabel| {
        Bounds::from_center(label.x, label.y, label.width, label.height).corner_points()
    };
    let cluster_corners = clusters.iter().flat_map(|cluster| {
        Bounds::from_center(cluster.x, cluster.y, cluster.width, cluster.height)
            .corner_points()
            .into_iter()
            .chain(label_corners(&cluster.title_label))
    });
    let node_corners = nodes.iter().flat_map(|node| {
        Bounds::from_center(node.x, node.y, node.width, node.height).corner_points()
    });
    let edge_points = edges.iter().flat_map(|edge| {
        let labels = [
            edge.label.as_ref(),
            edge.start_label_left.as_ref(),
            edge.start_label_right.as_ref(),
            edge.end_label_left.as_ref(),
            edge.end_label_right.as_ref(),
        ]
        .into_iter()
        .flatten()
        .flat_map(label_corners);
        edge.points
            .iter()
            .map(|point| (point.x, point.y))
            .chain(labels)
    });
    Bounds::from_points(cluster_corners.chain(node_corners).chain(edge_points))
}
