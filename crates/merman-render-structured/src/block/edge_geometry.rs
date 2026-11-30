use std::collections::HashMap;

use merman_model::families::block::BlockEdge;
use merman_render_core::{
    Bounds, LayoutEdge, LayoutPoint, route_types::Marker,
    svg_edge_parity::markers::BaseEdgeMarkerKind,
};
use merman_theme_contract::v2::{EdgeStyle, MarkerStyle};

use super::BlockShapeGeometry;

/// Route paint prepared by the facade for one semantic edge occurrence.
#[derive(Debug)]
pub struct BlockOrthogonalRoute {
    pub path: String,
    pub bounds: Bounds,
    pub marker_refs: [LayoutPoint; 2],
    pub markers: (Marker, Marker),
}

#[derive(Clone, Copy)]
pub struct BlockEdgeMarkerGeometry {
    /// Signed extent from the marker reference toward the attached shape.
    pub front: f64,
    pub routing: Marker,
}

impl BlockEdgeMarkerGeometry {
    pub(super) const POINT_VIEWBOX: f64 = 10.0;
    pub(super) const POINT_WIDTH: f64 = 8.0;
    pub(super) const POINT_STROKE: f64 = 1.0;

    pub fn from_kind(kind: BaseEdgeMarkerKind) -> Option<Self> {
        Self::for_kind(kind, MarkerStyle::Classic)
    }

    #[doc(hidden)]
    pub fn for_edge(edge: &BlockEdge, start: bool, style: MarkerStyle) -> Option<Self> {
        let arrow = if start {
            edge.arrow_type_start.as_deref()
        } else {
            edge.arrow_type_end.as_deref()
        };
        BaseEdgeMarkerKind::from_arrow(arrow, start).and_then(|kind| Self::for_kind(kind, style))
    }

    pub(super) fn for_kind(kind: BaseEdgeMarkerKind, style: MarkerStyle) -> Option<Self> {
        use BaseEdgeMarkerKind::*;
        // Open tips are referenced at the vertex and have a visible rounded stroke outside the
        // view box. Filled points touch the clipped viewport tip. Circles and crosses leave a gap.
        let (front, depth, half_width): (f64, f64, f64) =
            if style == MarkerStyle::Open && matches!(kind, PointStart | PointEnd) {
                let scale = Self::POINT_WIDTH / Self::POINT_VIEWBOX;
                let radius = Self::POINT_STROKE / 2.0;
                (
                    radius * scale,
                    (9.0 + radius) * scale,
                    (4.0 + radius) * scale,
                )
            } else {
                match kind {
                    PointStart => (3.6, 4.4, 4.0),
                    PointEnd => (4.0, 4.0, 4.0),
                    CircleStart | CircleEnd => (-1.1, 12.1, 5.5),
                    CrossStart | CrossEnd => (-1.0, 12.0, 5.8),
                    _ => return None,
                }
            };
        Some(Self {
            front,
            routing: Marker {
                trim: front.max(0.0),
                depth,
                width: 2.0 * half_width,
            },
        })
    }

    /// Minimum contour-to-contour length for the two footprints on a straight shaft.
    #[doc(hidden)]
    pub fn straight_gap(markers: [Marker; 2]) -> f64 {
        markers
            .into_iter()
            .map(|marker| marker.trim + marker.depth)
            .sum()
    }
}

fn block_edge_start_marker_inset(arrow: Option<&str>) -> f64 {
    match arrow.unwrap_or("").trim() {
        "arrow_point" => 4.5,
        _ => 0.0,
    }
}

fn block_edge_end_marker_inset(arrow: Option<&str>) -> f64 {
    match arrow.unwrap_or("").trim() {
        "arrow_point" => 4.0,
        _ => 0.0,
    }
}

fn move_point_towards(point: &LayoutPoint, target: &LayoutPoint, distance: f64) -> LayoutPoint {
    if distance.abs() <= 1e-12 {
        return point.clone();
    }
    let dx = target.x - point.x;
    let dy = target.y - point.y;
    let len = (dx * dx + dy * dy).sqrt();
    if len <= 1e-12 {
        return point.clone();
    }
    LayoutPoint {
        x: point.x + dx / len * distance,
        y: point.y + dy / len * distance,
    }
}

pub struct BlockEdgePoints {
    /// Points before marker insets, matching Mermaid's `data-points` payload.
    pub(crate) data_points: Vec<LayoutPoint>,
    /// Points after marker insets, matching the emitted path and marker anchors.
    pub rendered_points: Vec<LayoutPoint>,
}

pub fn block_render_edge_points(
    edge: &BlockEdge,
    layout_edge: &LayoutEdge,
    shape_geometries_by_id: &HashMap<&str, &BlockShapeGeometry>,
    style: Option<EdgeStyle>,
) -> BlockEdgePoints {
    block_render_marked_edge_points(
        edge,
        layout_edge,
        shape_geometries_by_id,
        style,
        MarkerStyle::Classic,
    )
}

#[doc(hidden)]
pub fn block_render_marked_edge_points(
    edge: &BlockEdge,
    layout_edge: &LayoutEdge,
    shape_geometries_by_id: &HashMap<&str, &BlockShapeGeometry>,
    style: Option<EdgeStyle>,
    marker_style: MarkerStyle,
) -> BlockEdgePoints {
    let data_points = match (
        shape_geometries_by_id.get(edge.start.as_str()),
        shape_geometries_by_id.get(edge.end.as_str()),
    ) {
        (Some(from), Some(to)) => {
            let mid = layout_edge.points.get(1).cloned().unwrap_or(LayoutPoint {
                x: from.allocated.x + (to.allocated.x - from.allocated.x) / 2.0,
                y: from.allocated.y + (to.allocated.y - from.allocated.y) / 2.0,
            });
            if style == Some(EdgeStyle::Orthogonal) {
                let vertical = (from.allocated.y - to.allocated.y).abs()
                    > (from.allocated.x - to.allocated.x).abs();
                let bends = if vertical {
                    [
                        LayoutPoint {
                            x: from.allocated.x,
                            y: mid.y,
                        },
                        LayoutPoint {
                            x: to.allocated.x,
                            y: mid.y,
                        },
                    ]
                } else {
                    [
                        LayoutPoint {
                            x: mid.x,
                            y: from.allocated.y,
                        },
                        LayoutPoint {
                            x: mid.x,
                            y: to.allocated.y,
                        },
                    ]
                };
                let from_boundary = from.intersect_native(&bends[0]);
                let to_boundary = to.intersect_native(&bends[1]);
                // When the grid slots touch, the exterior bend can fall inside a block.
                // Keep such intervals ordered on the side of the clipped boundary.
                let bend_axis = |a: f64, b: f64| {
                    let low = a.min(b);
                    let high = a.max(b);
                    if vertical { mid.y } else { mid.x }.clamp(low, high)
                };
                let bends = if vertical {
                    bends.map(|point| LayoutPoint {
                        y: bend_axis(from_boundary.y, to_boundary.y),
                        ..point
                    })
                } else {
                    bends.map(|point| LayoutPoint {
                        x: bend_axis(from_boundary.x, to_boundary.x),
                        ..point
                    })
                };
                let mut points = Vec::from([
                    from_boundary,
                    bends[0].clone(),
                    bends[1].clone(),
                    to_boundary,
                ]);
                points.dedup_by(|a, b| a.x == b.x && a.y == b.y);
                points
            } else if style.is_some() {
                vec![
                    from.intersect_native(&mid),
                    mid.clone(),
                    to.intersect_native(&mid),
                ]
            } else {
                vec![from.intersect(&mid), mid.clone(), to.intersect(&mid)]
            }
        }
        _ => layout_edge.points.clone(),
    };
    let mut rendered_points = data_points.clone();

    if rendered_points.len() >= 2 {
        let inset = |start| {
            if marker_style == MarkerStyle::Open {
                BlockEdgeMarkerGeometry::for_edge(edge, start, marker_style)
                    .map_or(0.0, |marker| marker.routing.trim)
            } else if start {
                block_edge_start_marker_inset(edge.arrow_type_start.as_deref())
            } else {
                block_edge_end_marker_inset(edge.arrow_type_end.as_deref())
            }
        };
        let start_inset = inset(true);
        if start_inset > 0.0 {
            rendered_points[0] =
                move_point_towards(&rendered_points[0], &rendered_points[1], start_inset);
        }
        let end_inset = inset(false);
        if end_inset > 0.0 {
            let last = rendered_points.len() - 1;
            rendered_points[last] = move_point_towards(
                &rendered_points[last],
                &rendered_points[last - 1],
                end_inset,
            );
        }
    }

    BlockEdgePoints {
        data_points,
        rendered_points,
    }
}
