use std::collections::HashMap;

use merman_model::families::block::{BlockEdge, BlockEdgeThickness};
use merman_render_core::{
    Bounds, LayoutEdge, LayoutPoint, number_format::canonicalize_number, route_types::Marker,
    svg_edge_parity::markers::BaseEdgeMarkerKind, theme_svg::marker::CanonicalMarkerSpec,
};
use merman_theme_contract::v2::{EdgeStyle, Form, MarkerStyle};

use super::BlockShapeGeometry;

/// Route paint prepared by the facade for one semantic edge occurrence.
#[derive(Debug)]
pub struct BlockOrthogonalRoute {
    pub path: String,
    pub bounds: Bounds,
    pub marker_refs: [LayoutPoint; 2],
    pub markers: (Marker, Marker),
}

/// Borrowed routes and their optional painted shaft geometry in edge occurrence order.
#[doc(hidden)]
pub struct BlockSvgRoutes<'a> {
    pub(super) edges: &'a [Option<BlockOrthogonalRoute>],
    #[cfg(feature = "layout-shoal")]
    pub(super) shafts: &'a [Vec<kurbo::PathSeg>],
}

impl<'a> BlockSvgRoutes<'a> {
    pub const fn new(edges: &'a [Option<BlockOrthogonalRoute>]) -> Self {
        Self {
            edges,
            #[cfg(feature = "layout-shoal")]
            shafts: &[],
        }
    }

    pub const fn empty() -> Self {
        Self::new(&[])
    }

    #[cfg(feature = "layout-shoal")]
    pub const fn with_shafts(mut self, shafts: &'a [Vec<kurbo::PathSeg>]) -> Self {
        self.shafts = shafts;
        self
    }
}

#[derive(Clone, Copy)]
#[doc(hidden)]
pub struct BlockEdgeMarkerTheme {
    style: MarkerStyle,
    connector_width: f64,
}

impl BlockEdgeMarkerTheme {
    const POINT_SIZE: f64 = 8.0;
    const MIN_POINT_TO_SHAFT_RATIO: f64 = 1.5;

    pub const CLASSIC: Self = Self {
        style: MarkerStyle::Classic,
        connector_width: 0.0,
    };

    pub(super) fn native(form: Form) -> Self {
        Self {
            style: form.marker_style,
            connector_width: form.connector_width,
        }
    }

    pub(super) fn spec(
        self,
        kind: BaseEdgeMarkerKind,
        thickness: BlockEdgeThickness,
    ) -> Option<CanonicalMarkerSpec> {
        self.point(kind, thickness).point_spec()
    }

    fn point(self, kind: BaseEdgeMarkerKind, thickness: BlockEdgeThickness) -> Self {
        if self.style == MarkerStyle::Classic
            || !matches!(
                kind,
                BaseEdgeMarkerKind::PointStart | BaseEdgeMarkerKind::PointEnd
            )
        {
            return Self::CLASSIC;
        }
        Self {
            connector_width: native_stroke_width(self.connector_width, thickness),
            ..self
        }
    }

    fn point_spec(self) -> Option<CanonicalMarkerSpec> {
        if self.style == MarkerStyle::Classic {
            return None;
        }
        // Keep the standard point size until a wide shaft needs a larger glyph.
        let size = Self::POINT_SIZE.max(self.connector_width * Self::MIN_POINT_TO_SHAFT_RATIO);
        CanonicalMarkerSpec::new(self.style, size, self.connector_width)
    }

    pub(super) fn uses_thick_point(self) -> bool {
        self.style != MarkerStyle::Classic
            && (self.style == MarkerStyle::Open
                || native_stroke_width(self.connector_width, BlockEdgeThickness::Thick)
                    * Self::MIN_POINT_TO_SHAFT_RATIO
                    > Self::POINT_SIZE)
    }
}

pub(super) fn native_stroke_width(connector_width: f64, thickness: BlockEdgeThickness) -> f64 {
    canonicalize_number(match thickness {
        BlockEdgeThickness::Normal => connector_width,
        BlockEdgeThickness::Thick => connector_width * 2.0,
    })
}

#[derive(Clone, Copy)]
pub struct BlockEdgeMarkerGeometry {
    /// Signed extent from the marker reference toward the attached shape.
    pub front: f64,
    pub routing: Marker,
    point: BlockEdgeMarkerTheme,
    minimum_runway: f64,
}

impl BlockEdgeMarkerGeometry {
    pub fn from_kind(kind: BaseEdgeMarkerKind) -> Option<Self> {
        use BaseEdgeMarkerKind::*;
        let (front, depth, half_width): (f64, f64, f64) = match kind {
            PointStart => (3.6, 4.4, 4.0),
            PointEnd => (4.0, 4.0, 4.0),
            CircleStart | CircleEnd => (-1.1, 12.1, 5.5),
            CrossStart | CrossEnd => (-1.0, 12.0, 5.8),
            _ => return None,
        };
        Some(Self {
            front,
            routing: Marker {
                trim: front.max(0.0),
                depth,
                width: 2.0 * half_width,
            },
            point: BlockEdgeMarkerTheme::CLASSIC,
            minimum_runway: 0.0,
        })
    }

    #[doc(hidden)]
    pub fn for_edge(edge: &BlockEdge, start: bool, theme: BlockEdgeMarkerTheme) -> Option<Self> {
        let arrow = if start {
            edge.arrow_type_start.as_deref()
        } else {
            edge.arrow_type_end.as_deref()
        };
        let kind = BaseEdgeMarkerKind::from_arrow(arrow, start)?;
        let base = Self::from_kind(kind)?;
        let point = theme.point(kind, edge.thickness);
        if let Some(canonical) = point.point_spec() {
            let mut routing = canonical.routing();
            routing.width = routing.width.max(base.routing.width);
            return Some(Self {
                front: routing.trim,
                routing,
                point,
                minimum_runway: base.runway(),
            });
        }
        Some(base)
    }

    #[doc(hidden)]
    pub fn canonical(self) -> Option<CanonicalMarkerSpec> {
        self.point.point_spec()
    }

    /// The layout still needs space to turn when a point moves its reference to the tip.
    #[doc(hidden)]
    pub fn runway(self) -> f64 {
        use merman_render_core::route_types::MIN_MARKER_LEAD;

        self.minimum_runway
            .max(self.routing.trim + self.routing.depth.max(MIN_MARKER_LEAD))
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
    /// A collapsed fallback cannot carry a canonical marker at its intended contact.
    #[doc(hidden)]
    pub suppressed_markers: [bool; 2],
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
        BlockEdgeMarkerTheme::CLASSIC,
    )
}

#[doc(hidden)]
pub fn block_render_marked_edge_points(
    edge: &BlockEdge,
    layout_edge: &LayoutEdge,
    shape_geometries_by_id: &HashMap<&str, &BlockShapeGeometry>,
    style: Option<EdgeStyle>,
    marker_theme: BlockEdgeMarkerTheme,
) -> BlockEdgePoints {
    let shapes = shape_geometries_by_id
        .get(edge.start.as_str())
        .zip(shape_geometries_by_id.get(edge.end.as_str()))
        .map(|(&from, &to)| [from, to]);
    block_render_marked_edge_points_for_shapes(edge, layout_edge, shapes, style, marker_theme)
}

#[doc(hidden)]
pub fn block_render_marked_edge_points_for_shapes(
    edge: &BlockEdge,
    layout_edge: &LayoutEdge,
    shapes: Option<[&BlockShapeGeometry; 2]>,
    style: Option<EdgeStyle>,
    marker_theme: BlockEdgeMarkerTheme,
) -> BlockEdgePoints {
    let data_points = match shapes {
        Some([from, to]) => {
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
    let canonical = if marker_theme.style == MarkerStyle::Classic {
        [None; 2]
    } else {
        [true, false].map(|start| {
            BlockEdgeMarkerGeometry::for_edge(edge, start, marker_theme)
                .and_then(BlockEdgeMarkerGeometry::canonical)
        })
    };
    let mut suppressed_markers = [false; 2];

    if canonical.iter().any(Option::is_some) {
        rendered_points.dedup_by(|a, b| a.x == b.x && a.y == b.y);
        if let [a, b, c] = rendered_points.as_slice() {
            let ab = kurbo::Vec2::new(b.x - a.x, b.y - a.y);
            let bc = kurbo::Vec2::new(c.x - b.x, c.y - b.y);
            // A straight grid midpoint must not limit the trim to half the available shaft.
            if ab.cross(bc) == 0.0 && ab.dot(bc) > 0.0 {
                rendered_points.remove(1);
            }
        }
        let trim = canonical.map(|spec| spec.map_or(0.0, |spec| spec.routing().trim));
        if rendered_points.len() >= 2 {
            let last = rendered_points.len() - 1;
            for (slot, (index, neighbor)) in [(0, 1), (last, last - 1)].into_iter().enumerate() {
                let distance = (rendered_points[index].x - rendered_points[neighbor].x)
                    .hypot(rendered_points[index].y - rendered_points[neighbor].y);
                let required = if last == 1 {
                    trim[0] + trim[1]
                } else {
                    trim[slot]
                };
                if canonical[slot].is_some() && distance <= required + 1e-12 {
                    suppressed_markers[slot] = true;
                }
            }
            let [start, end] = [0, 1].map(|slot| {
                if suppressed_markers[slot] {
                    0.0
                } else {
                    trim[slot]
                }
            });
            let new_start = move_point_towards(&rendered_points[0], &rendered_points[1], start);
            let new_end =
                move_point_towards(&rendered_points[last], &rendered_points[last - 1], end);
            rendered_points[0] = new_start;
            rendered_points[last] = new_end;
        } else {
            suppressed_markers = canonical.map(|spec| spec.is_some());
        }
    } else if rendered_points.len() >= 2 {
        let start_inset = block_edge_start_marker_inset(edge.arrow_type_start.as_deref());
        if start_inset > 0.0 {
            rendered_points[0] =
                move_point_towards(&rendered_points[0], &rendered_points[1], start_inset);
        }
        let end_inset = block_edge_end_marker_inset(edge.arrow_type_end.as_deref());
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
        suppressed_markers,
    }
}
