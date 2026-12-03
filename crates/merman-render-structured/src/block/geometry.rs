//! Geometry owned by the Block family.
//!
//! Block layout has two different rectangles for many nodes: the rectangular slot allocated by
//! the grid and the actual outline emitted for the node.  Keeping those values in one artifact
//! prevents routing from accidentally treating a stretched slot as a circle, polygon, or
//! cylinder.

use super::BlockShapeSettings;
use merman_render_core::{LayoutNode, LayoutPoint, route_types::Side};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlockAllocatedBounds {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BlockRectangleKind {
    Basic,
    Composite,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "shape", rename_all = "camelCase")]
pub enum BlockShapeBoundary {
    Rectangle {
        width: f64,
        height: f64,
        radius: f64,
        kind: BlockRectangleKind,
    },
    Circle {
        radius: f64,
        width_attribute: f64,
        height_attribute: f64,
    },
    DoubleCircle {
        outer_radius: f64,
        inner_radius: f64,
        inner_width_attribute: f64,
        inner_height_attribute: f64,
    },
    Stadium {
        width: f64,
        height: f64,
    },
    Cylinder {
        width: f64,
        body_height: f64,
        radius_x: f64,
        radius_y: f64,
    },
    Polygon {
        points: Vec<LayoutPoint>,
        translation: LayoutPoint,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlockShapeGeometry {
    pub id: String,
    pub allocated: BlockAllocatedBounds,
    pub boundary: BlockShapeBoundary,
}

#[derive(Debug, Clone, Copy)]
struct BlockShapeInputs<'a> {
    block_type: &'a str,
    directions: &'a [String],
    label_width: f64,
    label_height: f64,
    padding: f64,
    shape_settings: BlockShapeSettings,
}

#[derive(Debug, Clone, Copy, Default)]
struct BlockShapeAllocation {
    width: f64,
    height: f64,
    width_in_columns: f64,
}

impl BlockShapeGeometry {
    #[cfg(feature = "layout-shoal")]
    pub(super) fn with_minimum_circle_diameter(mut self, diameter: f64) -> Self {
        match self.boundary {
            BlockShapeBoundary::Circle { radius, .. } if diameter > 2.0 * radius => {
                self.boundary = BlockShapeBoundary::Circle {
                    radius: diameter / 2.0,
                    width_attribute: diameter,
                    height_attribute: diameter,
                };
            }
            BlockShapeBoundary::DoubleCircle { outer_radius, .. }
                if diameter > 2.0 * outer_radius =>
            {
                self.boundary = double_circle_boundary(diameter / 2.0);
            }
            _ => {}
        }
        self
    }

    pub(crate) fn from_layout_node(
        node: &LayoutNode,
        block_type: &str,
        directions: &[String],
        padding: f64,
        width_in_columns: f64,
        shape_settings: BlockShapeSettings,
    ) -> Option<Self> {
        // Mermaid renders a block twice: the first pass measures the label and shape, while the
        // second pass supplies the grid-allocated slot.  Keep the final outline calculation
        // separate from the slot itself so routing never intersects the slot by accident.
        let mut boundary = rendered_boundary_for(
            BlockShapeInputs {
                block_type,
                directions,
                label_width: node.label_width.unwrap_or_default().max(0.0),
                label_height: node.label_height.unwrap_or_default().max(0.0),
                padding,
                shape_settings,
            },
            BlockShapeAllocation {
                width: node.width,
                height: node.height,
                width_in_columns,
            },
        )?;
        if let (
            Some((node_radius, container_radius)),
            BlockShapeBoundary::Rectangle {
                width,
                height,
                radius,
                kind,
            },
        ) = (shape_settings.native_radii, &mut boundary)
        {
            let requested = match kind {
                BlockRectangleKind::Basic => node_radius,
                BlockRectangleKind::Composite => container_radius,
            };
            *radius = requested.min((*width).min(*height) / 2.0);
        }

        Some(Self {
            id: node.id.clone(),
            allocated: BlockAllocatedBounds {
                x: node.x,
                y: node.y,
                width: node.width.max(0.0),
                height: node.height.max(0.0),
            },
            boundary,
        })
    }

    #[doc(hidden)]
    pub fn intersect(&self, target: &LayoutPoint) -> LayoutPoint {
        let center = LayoutPoint {
            x: self.allocated.x,
            y: self.allocated.y,
        };
        match &self.boundary {
            BlockShapeBoundary::Rectangle { width, height, .. } => {
                intersect_rect(&center, *width, *height, target)
            }
            BlockShapeBoundary::Circle { radius, .. }
            | BlockShapeBoundary::DoubleCircle {
                outer_radius: radius,
                ..
            } => intersect_circle(&center, *radius, target),
            BlockShapeBoundary::Stadium { width, height } => intersect_rounded_rect(
                &center,
                *width,
                *height,
                *height / 2.0,
                *height / 2.0,
                target,
            ),
            BlockShapeBoundary::Cylinder {
                width,
                body_height,
                radius_x,
                radius_y,
            } => intersect_cylinder(&center, *width, *body_height, *radius_x, *radius_y, target),
            BlockShapeBoundary::Polygon {
                points,
                translation,
            } => intersect_polygon(&center, points, translation, target),
        }
    }

    pub(crate) fn intersect_native(&self, target: &LayoutPoint) -> LayoutPoint {
        if let BlockShapeBoundary::Rectangle {
            width,
            height,
            radius,
            ..
        } = &self.boundary
            && *radius > 0.0
        {
            let center = LayoutPoint {
                x: self.allocated.x,
                y: self.allocated.y,
            };
            return intersect_rounded_rect(&center, *width, *height, *radius, *radius, target);
        }
        self.intersect(target)
    }

    /// Intersect the outline along a face normal at a fixed drawing coordinate.
    #[doc(hidden)]
    pub fn face_contact(&self, side: Side, across: f64) -> Option<LayoutPoint> {
        let vertical = matches!(side, Side::Top | Side::Bottom);
        let low = matches!(side, Side::Top | Side::Left);
        let (center_across, center_along) = if vertical {
            (self.allocated.x, self.allocated.y)
        } else {
            (self.allocated.y, self.allocated.x)
        };
        let offset = across - center_across;
        let along = match &self.boundary {
            BlockShapeBoundary::Polygon {
                points,
                translation,
            } => polygon_face_coordinate(points, translation, vertical, low, offset)?,
            boundary => {
                // Each symmetric Block outline is a rectangle with elliptical corners.
                let (width, height, rx, ry) = match *boundary {
                    BlockShapeBoundary::Rectangle {
                        width,
                        height,
                        radius,
                        ..
                    } => (width, height, radius, radius),
                    BlockShapeBoundary::Stadium { width, height } => {
                        (width, height, height / 2.0, height / 2.0)
                    }
                    BlockShapeBoundary::Circle { radius, .. }
                    | BlockShapeBoundary::DoubleCircle {
                        outer_radius: radius,
                        ..
                    } => (2.0 * radius, 2.0 * radius, radius, radius),
                    BlockShapeBoundary::Cylinder {
                        width,
                        body_height,
                        radius_x,
                        radius_y,
                    } => (width, body_height + 2.0 * radius_y, radius_x, radius_y),
                    BlockShapeBoundary::Polygon { .. } => unreachable!(),
                };
                let (half_across, half_along, round_across, round_along) = if vertical {
                    (width / 2.0, height / 2.0, rx, ry)
                } else {
                    (height / 2.0, width / 2.0, ry, rx)
                };
                if offset.abs() > half_across {
                    return None;
                }
                let round_across = round_across.min(half_across);
                let round_along = round_along.min(half_along);
                let corner_offset = offset.abs() - (half_across - round_across);
                let extent = if corner_offset > 0.0 {
                    let ratio = corner_offset / round_across;
                    half_along - round_along + round_along * (1.0 - ratio * ratio).max(0.0).sqrt()
                } else {
                    half_along
                };
                if low { -extent } else { extent }
            }
        } + center_along;
        let point = if vertical {
            LayoutPoint {
                x: across,
                y: along,
            }
        } else {
            LayoutPoint {
                x: along,
                y: across,
            }
        };
        (point.x.is_finite() && point.y.is_finite()).then_some(point)
    }

    /// Returns the geometric bounds of the emitted outline in diagram coordinates.
    ///
    /// Block layout stores the grid slot separately from the shape that Mermaid actually draws.
    /// The latter is the source of truth for the SVG root viewport, because several shapes may
    /// intentionally extend beyond their allocated slot.
    #[doc(hidden)]
    pub fn rendered_extents(&self) -> (f64, f64, f64, f64) {
        let (min_x, min_y, max_x, max_y) = boundary_extents(&self.boundary);
        (
            self.allocated.x + min_x,
            self.allocated.y + min_y,
            self.allocated.x + max_x,
            self.allocated.y + max_y,
        )
    }

    #[doc(hidden)]
    pub fn label_offset_x(&self, block_type: &str) -> f64 {
        match &self.boundary {
            BlockShapeBoundary::Polygon { translation, .. }
                if matches!(block_type, "odd" | "rect_left_inv_arrow") =>
            {
                translation.x
            }
            _ => 0.0,
        }
    }

    #[doc(hidden)]
    pub fn label_offset(
        &self,
        block_type: &str,
        label_height: f64,
        shoal_padding: Option<f64>,
    ) -> LayoutPoint {
        match (&self.boundary, shoal_padding) {
            (
                BlockShapeBoundary::Rectangle {
                    kind: BlockRectangleKind::Composite,
                    height,
                    ..
                },
                Some(padding),
            ) if label_height > 0.0 => LayoutPoint {
                x: 0.0,
                y: -height / 2.0 + composite_title_inset(padding) + label_height / 2.0,
            },
            (BlockShapeBoundary::Polygon { translation, .. }, Some(_))
                if block_type == "block_arrow" =>
            {
                // Shoal arrows have their polygon origin at the center of the label-bearing shaft.
                translation.clone()
            }
            _ => LayoutPoint {
                x: self.label_offset_x(block_type),
                y: 0.0,
            },
        }
    }
}

pub(super) fn composite_title_inset(padding: f64) -> f64 {
    // Leave room for the title and stroke even in a zero-padding grid.
    padding.max(4.0)
}

fn polygon_face_coordinate(
    points: &[LayoutPoint],
    translation: &LayoutPoint,
    vertical: bool,
    low: bool,
    offset: f64,
) -> Option<f64> {
    let axes = |point: &LayoutPoint| {
        if vertical {
            (point.x, point.y)
        } else {
            (point.y, point.x)
        }
    };
    let (translate_across, translate_along) = axes(translation);
    let at = offset - translate_across;
    points
        .iter()
        .zip(points.iter().cycle().skip(1))
        .filter_map(|(a, b)| {
            let ((u0, v0), (u1, v1)) = (axes(a), axes(b));
            if at < u0.min(u1) || at > u0.max(u1) {
                None
            } else if u0 == u1 {
                Some(if low { v0.min(v1) } else { v0.max(v1) })
            } else {
                Some(v0 + (v1 - v0) * ((at - u0) / (u1 - u0)))
            }
        })
        .reduce(|a, b| if low { a.min(b) } else { a.max(b) })
        .map(|along| along + translate_along)
}

/// Computes the intrinsic shape size used while the grid is choosing a common slot.
///
/// This is the equivalent of Mermaid's first `insertNode(..., positioned = false)` pass.  The
/// returned dimensions are shape dimensions, not the eventual grid slot dimensions.
pub(crate) fn natural_shape_size(
    block_type: &str,
    directions: &[String],
    label_width: f64,
    label_height: f64,
    padding: f64,
    has_label: bool,
    shape_settings: BlockShapeSettings,
) -> Option<(f64, f64)> {
    let boundary = intrinsic_boundary_for(BlockShapeInputs {
        block_type,
        directions,
        label_width,
        label_height,
        padding,
        shape_settings,
    })?;
    if matches!(block_type, "composite" | "group") && !has_label {
        return None;
    }
    if shape_settings.shoal {
        // Grid slots are centered at the shape origin, including for translated polygons.
        let (x0, y0, x1, y1) = boundary_extents(&boundary);
        return Some((2.0 * (-x0).max(x1), 2.0 * (-y0).max(y1)));
    }
    Some(boundary_size(&boundary))
}

impl BlockShapeAllocation {
    fn is_slot(self) -> bool {
        self.width > 0.0 || self.height > 0.0
    }
}

fn intrinsic_boundary_for(inputs: BlockShapeInputs<'_>) -> Option<BlockShapeBoundary> {
    // Keep these formulas aligned with Mermaid 12.1.0's rendering-util shape modules. This is
    // deliberately the unpositioned/intrinsic pass; slot-aware adjustments live below.
    let BlockShapeInputs {
        block_type,
        directions,
        label_width,
        label_height,
        padding,
        shape_settings,
    } = inputs;
    // `squareRect` uses fixed 16/12 padding for Neo and 2*padding/padding for Classic.
    // `drawRect` applies each padding on both sides. Rounded blocks use the separate
    // `roundedRect` helper and pass one
    // padding unit on each axis.  Keep the two intrinsic contracts distinct so
    // the layout measurement and positioned writer agree with Mermaid.
    let square_padding_x = if shape_settings.neo_square {
        16.0
    } else {
        2.0 * padding
    };
    let square_padding_y = if shape_settings.neo_square {
        12.0
    } else {
        padding
    };
    let square_width = (label_width + 2.0 * square_padding_x).max(1.0);
    let square_height = (label_height + 2.0 * square_padding_y).max(1.0);
    let round_width = (label_width + 2.0 * padding).max(1.0);
    let round_height = (label_height + 2.0 * padding).max(1.0);
    let shape_height = (label_height + padding).max(1.0);
    let block_arrow_height = label_height + 2.0 * padding;
    let natural_block_arrow_width = label_width + block_arrow_height + padding;

    Some(match block_type {
        "composite" => BlockShapeBoundary::Rectangle {
            width: label_width.max(1.0),
            height: label_height.max(1.0),
            radius: 0.0,
            kind: BlockRectangleKind::Composite,
        },
        "group" => BlockShapeBoundary::Rectangle {
            width: square_width,
            height: square_height,
            radius: 0.0,
            kind: BlockRectangleKind::Basic,
        },
        "space" => return None,
        "circle" => {
            // Mermaid uses the label width. Shoal reserves the measured corners
            // with proportional padding as well as the individual padded dimensions.
            let corner_clearance = (padding / 2.0).max(0.0);
            let mut diameter = (label_width + padding).max(1.0);
            if shape_settings.shoal && (label_width > 0.0 || label_height > 0.0) {
                diameter = diameter
                    .max(label_height + padding)
                    .max(label_width.hypot(label_height) + 2.0 * corner_clearance);
            }
            BlockShapeBoundary::Circle {
                radius: diameter / 2.0,
                width_attribute: diameter,
                height_attribute: diameter,
            }
        }
        "doublecircle" => {
            let corner_clearance = (padding / 2.0).max(0.0);
            let mut outer_radius = (label_width / 2.0 + padding).max(1.0);
            if shape_settings.shoal && (label_width > 0.0 || label_height > 0.0) {
                // Fit the measured corners inside the inner ring with proportional padding
                // while keeping the same vertical padding as a single circle.
                let corner_radius = label_width.hypot(label_height) / 2.0 + corner_clearance;
                let label_radius = corner_radius.max((label_height + padding) / 2.0);
                outer_radius = outer_radius.max(label_radius + DOUBLE_CIRCLE_INSET);
            }
            double_circle_boundary(outer_radius)
        }
        "stadium" => BlockShapeBoundary::Stadium {
            width: (label_width + shape_height / 4.0 + padding).max(1.0),
            height: shape_height,
        },
        "cylinder" => {
            let width = (label_width + padding).max(1.0);
            let radius_x = width / 2.0;
            let radius_y = radius_x / (2.5 + width / 50.0);
            let body_height = (label_height + padding + radius_y).max(1.0);
            BlockShapeBoundary::Cylinder {
                width,
                body_height,
                radius_x,
                radius_y,
            }
        }
        "diamond" => {
            let side = (label_width + padding + label_height + padding).max(1.0);
            BlockShapeBoundary::Polygon {
                points: vec![
                    LayoutPoint {
                        x: side / 2.0,
                        y: 0.0,
                    },
                    LayoutPoint {
                        x: side,
                        y: -side / 2.0,
                    },
                    LayoutPoint {
                        x: side / 2.0,
                        y: -side,
                    },
                    LayoutPoint {
                        x: 0.0,
                        y: -side / 2.0,
                    },
                ],
                translation: LayoutPoint {
                    x: -side / 2.0 + 0.5,
                    y: side / 2.0,
                },
            }
        }
        "hexagon" => {
            let height = shape_height;
            let shoulder = height / 4.0;
            let width = (label_width + 2.0 * shoulder + padding).max(1.0);
            let shoulder = height / 4.0;
            polygon_boundary(
                vec![
                    LayoutPoint {
                        x: shoulder,
                        y: 0.0,
                    },
                    LayoutPoint {
                        x: width - shoulder,
                        y: 0.0,
                    },
                    LayoutPoint {
                        x: width,
                        y: -height / 2.0,
                    },
                    LayoutPoint {
                        x: width - shoulder,
                        y: -height,
                    },
                    LayoutPoint {
                        x: shoulder,
                        y: -height,
                    },
                    LayoutPoint {
                        x: 0.0,
                        y: -height / 2.0,
                    },
                ],
                width,
                height,
            )
        }
        "rect_left_inv_arrow" => odd_boundary(label_width, label_height, padding),
        "subroutine" => subroutine_boundary(label_width, label_height, padding),
        "lean_right" => lean_boundary("lean_right", label_width, label_height, padding),
        "lean_left" => lean_boundary("lean_left", label_width, label_height, padding),
        "trapezoid" => lean_boundary("trapezoid", label_width, label_height, padding),
        "inv_trapezoid" => inverted_trapezoid_boundary(label_width, label_height, padding),
        "block_arrow" if shape_settings.shoal => shoal_arrow_boundary(inputs, 0.0),
        "block_arrow" => {
            let width = natural_block_arrow_width.max(1.0);
            let points =
                super::block_arrow_points_for_width(directions, label_height, padding, width)
                    .into_iter()
                    .map(|point| LayoutPoint {
                        x: point.x,
                        y: point.y,
                    })
                    .collect();
            polygon_boundary(points, width, block_arrow_height)
        }
        "round" => BlockShapeBoundary::Rectangle {
            width: round_width,
            height: round_height,
            radius: shape_settings.round_radius,
            kind: BlockRectangleKind::Basic,
        },
        _ => BlockShapeBoundary::Rectangle {
            width: square_width,
            height: square_height,
            radius: 0.0,
            kind: BlockRectangleKind::Basic,
        },
    })
}

fn rendered_boundary_for(
    inputs: BlockShapeInputs<'_>,
    allocation: BlockShapeAllocation,
) -> Option<BlockShapeBoundary> {
    if inputs.shape_settings.shoal && inputs.block_type == "block_arrow" {
        let min_width = if allocation.width_in_columns > 1.0 {
            allocation.width.max(0.0)
        } else {
            0.0
        };
        return Some(shoal_arrow_boundary(inputs, min_width));
    }
    let intrinsic = intrinsic_boundary_for(inputs)?;
    if !allocation.is_slot() {
        return Some(intrinsic);
    }

    let BlockShapeInputs {
        block_type,
        directions,
        label_width,
        label_height,
        padding,
        shape_settings,
    } = inputs;
    let slot_width = allocation.width.max(0.0);
    let (intrinsic_width, intrinsic_height) = boundary_size(&intrinsic);
    // The slants, notch, and stadium ends depend on their measured height. Use the
    // allocated width with that height so the positioned formulas preserve those features.
    let slot_height = if shape_settings.shoal
        && matches!(
            block_type,
            "hexagon"
                | "rect_left_inv_arrow"
                | "lean_right"
                | "lean_left"
                | "trapezoid"
                | "inv_trapezoid"
        ) {
        intrinsic_height
    } else {
        allocation.height.max(0.0)
    };

    Some(match block_type {
        // drawRect() uses max(label-derived dimensions, node.width/node.height) in the positioned
        // pass.
        "composite" => BlockShapeBoundary::Rectangle {
            width: slot_width.max(1.0),
            height: slot_height.max(1.0),
            radius: 0.0,
            kind: BlockRectangleKind::Composite,
        },
        "group" => BlockShapeBoundary::Rectangle {
            width: slot_width.max(intrinsic_width).max(1.0),
            height: slot_height.max(intrinsic_height).max(1.0),
            radius: 0.0,
            kind: BlockRectangleKind::Basic,
        },
        "square" | "default" | "round" => BlockShapeBoundary::Rectangle {
            width: slot_width.max(intrinsic_width).max(1.0),
            height: slot_height.max(intrinsic_height).max(1.0),
            radius: if block_type == "round" {
                shape_settings.round_radius
            } else {
                0.0
            },
            kind: BlockRectangleKind::Basic,
        },
        "stadium" if shape_settings.shoal => BlockShapeBoundary::Stadium {
            width: slot_width.max(intrinsic_width),
            height: intrinsic_height,
        },
        // circle.ts intentionally ignores node.width/node.height when computing the circle.  A
        // wider common grid slot only changes the label wrapping width, not the outline radius.
        "circle" | "stadium" | "diamond" => intrinsic,
        "doublecircle" if shape_settings.shoal => intrinsic,
        "doublecircle" => double_circle_boundary((slot_width / 2.0 + padding).max(1.0)),
        "cylinder" if shape_settings.shoal => {
            let width = slot_width.max(intrinsic_width);
            let height = slot_height.max(intrinsic_height);
            let radius_x = width / 2.0;
            // A wider cap must leave room for the measured label inside the allotted height.
            let radius_y = (radius_x / (2.5 + width / 50.0))
                .min((height - label_height - padding).max(0.0) / 3.0);
            BlockShapeBoundary::Cylinder {
                width,
                body_height: height - 2.0 * radius_y,
                radius_x,
                radius_y,
            }
        }
        "cylinder" => {
            cylinder_boundary(label_width, label_height, padding, slot_width, slot_height)
        }
        "hexagon" => hexagon_boundary(label_width, label_height, padding, slot_width, slot_height),
        "rect_left_inv_arrow" => {
            odd_boundary_slot(label_width, label_height, padding, slot_width, slot_height)
        }
        "subroutine" => {
            subroutine_boundary_slot(label_width, label_height, padding, slot_width, slot_height)
        }
        "lean_right" | "lean_left" | "trapezoid" => lean_boundary_slot(
            block_type,
            label_width,
            label_height,
            padding,
            slot_width,
            slot_height,
        ),
        "inv_trapezoid" => inverted_trapezoid_boundary_slot(
            label_width,
            label_height,
            padding,
            slot_width,
            slot_height,
        ),
        "block_arrow" => {
            let natural_width = label_width + label_height + 3.0 * padding;
            let height = label_height + 2.0 * padding;
            let width = if allocation.width_in_columns > 1.0 && slot_width > natural_width {
                slot_width
            } else {
                natural_width.max(1.0)
            };
            let points =
                super::block_arrow_points_for_width(directions, label_height, padding, width)
                    .into_iter()
                    .map(|point| LayoutPoint {
                        x: point.x,
                        y: point.y,
                    })
                    .collect();
            polygon_boundary(points, width, height)
        }
        // Unknown block shapes have the default rectangular renderer in Mermaid.
        _ => BlockShapeBoundary::Rectangle {
            width: slot_width.max(intrinsic_width).max(1.0),
            height: slot_height.max(intrinsic_height).max(1.0),
            radius: 0.0,
            kind: BlockRectangleKind::Basic,
        },
    })
}

#[derive(Default)]
struct BlockArrowHeads {
    left: bool,
    right: bool,
    up: bool,
    down: bool,
}

impl BlockArrowHeads {
    fn from_directions(directions: &[String]) -> Self {
        let mut heads = Self::default();
        for direction in directions {
            match direction.trim() {
                "left" => heads.left = true,
                "right" => heads.right = true,
                "up" => heads.up = true,
                "down" => heads.down = true,
                "x" => {
                    heads.left = true;
                    heads.right = true;
                }
                "y" => {
                    heads.up = true;
                    heads.down = true;
                }
                _ => {}
            }
        }
        heads
    }
}

fn shoal_arrow_boundary(inputs: BlockShapeInputs<'_>, min_width: f64) -> BlockShapeBoundary {
    // Pele's single-axis heads overhang the shaft. Mixed directions use shallower points on
    // the sides of a rectangular shaft, so one head never cuts into another head or the label.
    const OVERHANG: f64 = 7.0;
    const MAX_DEPTH: f64 = 20.0;
    const SIDE_HEAD_DEPTH: f64 = 12.0;
    const SIDE_HEAD_HALF_WIDTH: f64 = 10.0;

    let heads = BlockArrowHeads::from_directions(inputs.directions);
    let horizontal = heads.left || heads.right;
    let vertical = heads.up || heads.down;
    let horizontal_only = horizontal && !vertical;
    let vertical_only = vertical && !horizontal;
    let padding = inputs.padding.max(0.0);
    let (shaft_width, shaft_height) = if horizontal_only {
        (
            (inputs.label_width + 1.5 * padding).max(16.0),
            (inputs.label_height + padding).max(14.0),
        )
    } else if vertical_only {
        (
            (inputs.label_width + 2.0 * padding).max(14.0),
            (inputs.label_height + padding).max(16.0),
        )
    } else {
        (
            (inputs.label_width + 2.0 * padding).max(24.0),
            (inputs.label_height + padding).max(24.0),
        )
    };
    let head_width = if horizontal_only {
        (shaft_height / 2.0 + OVERHANG).min(MAX_DEPTH)
    } else {
        SIDE_HEAD_DEPTH
    };
    let head_height = if vertical_only {
        (shaft_width / 2.0 + OVERHANG).min(MAX_DEPTH)
    } else {
        SIDE_HEAD_DEPTH
    };
    let [left, right] = [heads.left, heads.right].map(|head| if head { head_width } else { 0.0 });
    let [up, down] = [heads.up, heads.down].map(|head| if head { head_height } else { 0.0 });
    let lateral_overhang = if vertical_only { OVERHANG } else { 0.0 };
    let x = shaft_width.max(min_width - left - right - 2.0 * lateral_overhang) / 2.0;
    let y = shaft_height / 2.0;
    let shoulder_x = if vertical_only {
        x + OVERHANG
    } else {
        x.min(SIDE_HEAD_HALF_WIDTH)
    };
    let shoulder_y = if horizontal_only {
        y + OVERHANG
    } else {
        y.min(SIDE_HEAD_HALF_WIDTH)
    };

    let head_count = [heads.left, heads.right, heads.up, heads.down]
        .into_iter()
        .filter(|head| *head)
        .count();
    let mut points = Vec::with_capacity(4 + 3 * head_count);
    let point = |x, y| LayoutPoint { x, y };
    points.push(point(-x, -y));
    if heads.up {
        points.extend([
            point(-shoulder_x, -y),
            point(0.0, -y - up),
            point(shoulder_x, -y),
        ]);
    }
    points.push(point(x, -y));
    if heads.right {
        points.extend([
            point(x, -shoulder_y),
            point(x + right, 0.0),
            point(x, shoulder_y),
        ]);
    }
    points.push(point(x, y));
    if heads.down {
        points.extend([
            point(shoulder_x, y),
            point(0.0, y + down),
            point(-shoulder_x, y),
        ]);
    }
    points.push(point(-x, y));
    if heads.left {
        points.extend([
            point(-x, shoulder_y),
            point(-x - left, 0.0),
            point(-x, -shoulder_y),
        ]);
    }
    // Keep the outer extents centered in the grid. The translation also locates the
    // shaft center for label painting and routing obstacles.
    polygon_with_translation(
        points,
        LayoutPoint {
            x: (left - right) / 2.0,
            y: (up - down) / 2.0,
        },
    )
}

// Kept as a small compatibility seam for geometry unit tests and callers that still want to
// provide an explicit allocation.  New code should use `intrinsic_boundary_for` for measurement
// and `rendered_boundary_for` for the final slot-aware outline.
#[cfg(test)]
fn boundary_for(
    inputs: BlockShapeInputs<'_>,
    allocation: BlockShapeAllocation,
) -> Option<BlockShapeBoundary> {
    rendered_boundary_for(inputs, allocation)
}

fn cylinder_boundary(
    label_width: f64,
    label_height: f64,
    padding: f64,
    slot_width: f64,
    slot_height: f64,
) -> BlockShapeBoundary {
    // cylinder.ts mutates node.width/node.height before labelHelper(), then adds the cap geometry
    // back after measuring.  Reproduce those mutations analytically without conflating the slot
    // with the final path body height.
    let original_width = slot_width.max(0.0);
    let adjusted_width = if original_width > 0.0 {
        (original_width - padding).max(8.0)
    } else {
        0.0
    };
    let original_radius_x = original_width / 2.0;
    let original_radius_y = if original_width > 0.0 {
        original_radius_x / (2.5 + original_width / 50.0)
    } else {
        0.0
    };
    let adjusted_height = if slot_height > 0.0 {
        let height = slot_height - padding - original_radius_y * 3.0;
        // The upstream minimum-height comparison leaves NaN untouched.
        if height < 8.0 { 8.0 } else { height }
    } else {
        0.0
    };
    let width = (adjusted_width.max(label_width) + padding).max(1.0);
    let radius_x = width / 2.0;
    let radius_y = radius_x / (2.5 + width / 50.0);
    // Math.max propagates a NaN cap-height adjustment; f64::max would replace it with the label.
    let measured_height = if adjusted_height.is_nan() {
        f64::NAN
    } else {
        adjusted_height.max(label_height)
    };
    let body_height = measured_height + padding + radius_y;
    let body_height = if body_height < 1.0 { 1.0 } else { body_height };
    BlockShapeBoundary::Cylinder {
        width,
        body_height,
        radius_x,
        radius_y,
    }
}

fn hexagon_boundary(
    label_width: f64,
    label_height: f64,
    padding: f64,
    slot_width: f64,
    slot_height: f64,
) -> BlockShapeBoundary {
    let original_height = slot_height.max(0.0);
    let m = original_height / 4.0;
    let adjusted_width = if original_height > 0.0 {
        (slot_width - 2.0 * m - padding).max(0.0)
    } else {
        0.0
    };
    let adjusted_height = if original_height > 0.0 {
        (slot_height - padding).max(0.0)
    } else {
        0.0
    };
    let height = (adjusted_height.max(label_height) + padding).max(1.0);
    let shoulder = height / 4.0;
    let width = (adjusted_width.max(label_width) + 2.0 * shoulder + padding).max(1.0);
    polygon_boundary(
        vec![
            LayoutPoint {
                x: shoulder,
                y: 0.0,
            },
            LayoutPoint {
                x: width - shoulder,
                y: 0.0,
            },
            LayoutPoint {
                x: width,
                y: -height / 2.0,
            },
            LayoutPoint {
                x: width - shoulder,
                y: -height,
            },
            LayoutPoint {
                x: shoulder,
                y: -height,
            },
            LayoutPoint {
                x: 0.0,
                y: -height / 2.0,
            },
        ],
        width,
        height,
    )
}

fn odd_boundary(label_width: f64, label_height: f64, padding: f64) -> BlockShapeBoundary {
    odd_boundary_with_slot(label_width, label_height, padding, 0.0, 0.0)
}

fn odd_boundary_slot(
    label_width: f64,
    label_height: f64,
    padding: f64,
    slot_width: f64,
    slot_height: f64,
) -> BlockShapeBoundary {
    odd_boundary_with_slot(label_width, label_height, padding, slot_width, slot_height)
}

fn odd_boundary_with_slot(
    label_width: f64,
    label_height: f64,
    padding: f64,
    slot_width: f64,
    slot_height: f64,
) -> BlockShapeBoundary {
    let height = (label_height + padding).max(slot_height).max(1.0);
    let notch_width = height / 4.0;
    let width = (label_width + padding)
        .max((slot_width - notch_width).max(0.0))
        .max(1.0);
    let x = -width / 2.0;
    let y = -height / 2.0;
    let notch = y / 2.0;
    polygon_with_translation(
        vec![
            LayoutPoint { x: x + notch, y },
            LayoutPoint { x, y: 0.0 },
            LayoutPoint {
                x: x + notch,
                y: -y,
            },
            LayoutPoint { x: -x, y: -y },
            LayoutPoint { x: -x, y },
        ],
        LayoutPoint {
            x: -notch / 2.0,
            y: 0.0,
        },
    )
}

fn subroutine_boundary(label_width: f64, label_height: f64, padding: f64) -> BlockShapeBoundary {
    subroutine_boundary_with_slot(label_width, label_height, padding, 0.0, 0.0)
}

fn subroutine_boundary_slot(
    label_width: f64,
    label_height: f64,
    padding: f64,
    slot_width: f64,
    slot_height: f64,
) -> BlockShapeBoundary {
    subroutine_boundary_with_slot(label_width, label_height, padding, slot_width, slot_height)
}

fn subroutine_boundary_with_slot(
    label_width: f64,
    label_height: f64,
    padding: f64,
    slot_width: f64,
    slot_height: f64,
) -> BlockShapeBoundary {
    const FRAME_WIDTH: f64 = 8.0;
    let total_width = (label_width + 2.0 * FRAME_WIDTH + padding)
        .max(slot_width)
        .max(1.0);
    let total_height = (label_height + padding).max(slot_height).max(1.0);
    let width = (total_width - 2.0 * FRAME_WIDTH).max(0.0);
    let points = vec![
        LayoutPoint { x: 0.0, y: 0.0 },
        LayoutPoint { x: width, y: 0.0 },
        LayoutPoint {
            x: width,
            y: -total_height,
        },
        LayoutPoint {
            x: 0.0,
            y: -total_height,
        },
        LayoutPoint { x: 0.0, y: 0.0 },
        LayoutPoint {
            x: -FRAME_WIDTH,
            y: 0.0,
        },
        LayoutPoint {
            x: width + FRAME_WIDTH,
            y: 0.0,
        },
        LayoutPoint {
            x: width + FRAME_WIDTH,
            y: -total_height,
        },
        LayoutPoint {
            x: -FRAME_WIDTH,
            y: -total_height,
        },
        LayoutPoint {
            x: -FRAME_WIDTH,
            y: 0.0,
        },
    ];
    polygon_boundary(points, width, total_height)
}

fn lean_boundary(
    kind: &str,
    label_width: f64,
    label_height: f64,
    padding: f64,
) -> BlockShapeBoundary {
    lean_boundary_with_slot(kind, label_width, label_height, padding, 0.0, 0.0)
}

fn lean_boundary_slot(
    kind: &str,
    label_width: f64,
    label_height: f64,
    padding: f64,
    slot_width: f64,
    slot_height: f64,
) -> BlockShapeBoundary {
    lean_boundary_with_slot(
        kind,
        label_width,
        label_height,
        padding,
        slot_width,
        slot_height,
    )
}

fn lean_boundary_with_slot(
    kind: &str,
    label_width: f64,
    label_height: f64,
    padding: f64,
    slot_width: f64,
    slot_height: f64,
) -> BlockShapeBoundary {
    let height = (label_height + padding).max(slot_height).max(1.0);
    let width = (label_width + padding)
        .max((slot_width - height).max(0.0))
        .max(1.0);
    let points = match kind {
        "lean_right" => vec![
            LayoutPoint {
                x: -3.0 * height / 6.0,
                y: 0.0,
            },
            LayoutPoint { x: width, y: 0.0 },
            LayoutPoint {
                x: width + 3.0 * height / 6.0,
                y: -height,
            },
            LayoutPoint { x: 0.0, y: -height },
        ],
        "lean_left" => vec![
            LayoutPoint { x: 0.0, y: 0.0 },
            LayoutPoint {
                x: width + 3.0 * height / 6.0,
                y: 0.0,
            },
            LayoutPoint {
                x: width,
                y: -height,
            },
            LayoutPoint {
                x: -3.0 * height / 6.0,
                y: -height,
            },
        ],
        "trapezoid" => vec![
            LayoutPoint {
                x: -3.0 * height / 6.0,
                y: 0.0,
            },
            LayoutPoint {
                x: width + 3.0 * height / 6.0,
                y: 0.0,
            },
            LayoutPoint {
                x: width,
                y: -height,
            },
            LayoutPoint { x: 0.0, y: -height },
        ],
        _ => vec![LayoutPoint { x: 0.0, y: 0.0 }],
    };
    polygon_boundary(points, width, height)
}

fn inverted_trapezoid_boundary(
    label_width: f64,
    label_height: f64,
    padding: f64,
) -> BlockShapeBoundary {
    inverted_trapezoid_boundary_with_slot(label_width, label_height, padding, 0.0, 0.0)
}

fn inverted_trapezoid_boundary_slot(
    label_width: f64,
    label_height: f64,
    padding: f64,
    slot_width: f64,
    slot_height: f64,
) -> BlockShapeBoundary {
    inverted_trapezoid_boundary_with_slot(
        label_width,
        label_height,
        padding,
        slot_width,
        slot_height,
    )
}

fn inverted_trapezoid_boundary_with_slot(
    label_width: f64,
    label_height: f64,
    padding: f64,
    slot_width: f64,
    slot_height: f64,
) -> BlockShapeBoundary {
    let height = (label_height + 2.0 * padding).max(slot_height).max(1.0);
    let width = (label_width + 2.0 * padding)
        .max((slot_width - height).max(0.0))
        .max(1.0);
    polygon_boundary(
        vec![
            LayoutPoint { x: 0.0, y: 0.0 },
            LayoutPoint { x: width, y: 0.0 },
            LayoutPoint {
                x: width + 3.0 * height / 6.0,
                y: -height,
            },
            LayoutPoint {
                x: -3.0 * height / 6.0,
                y: -height,
            },
        ],
        width,
        height,
    )
}

fn polygon_with_translation(
    points: Vec<LayoutPoint>,
    translation: LayoutPoint,
) -> BlockShapeBoundary {
    BlockShapeBoundary::Polygon {
        points,
        translation,
    }
}

fn polygon_boundary(
    points: Vec<LayoutPoint>,
    base_width: f64,
    base_height: f64,
) -> BlockShapeBoundary {
    BlockShapeBoundary::Polygon {
        points,
        translation: LayoutPoint {
            x: -base_width / 2.0,
            y: base_height / 2.0,
        },
    }
}

const DOUBLE_CIRCLE_INSET: f64 = 5.0;

fn double_circle_boundary(outer_radius: f64) -> BlockShapeBoundary {
    let inner_radius = (outer_radius - DOUBLE_CIRCLE_INSET).max(0.0);
    BlockShapeBoundary::DoubleCircle {
        outer_radius,
        inner_radius,
        inner_width_attribute: inner_radius * 2.0,
        inner_height_attribute: inner_radius * 2.0,
    }
}

fn boundary_size(boundary: &BlockShapeBoundary) -> (f64, f64) {
    let (min_x, min_y, max_x, max_y) = boundary_extents(boundary);
    ((max_x - min_x).max(0.0), (max_y - min_y).max(0.0))
}

fn boundary_extents(boundary: &BlockShapeBoundary) -> (f64, f64, f64, f64) {
    match boundary {
        BlockShapeBoundary::Rectangle { width, height, .. } => {
            (-width / 2.0, -height / 2.0, width / 2.0, height / 2.0)
        }
        BlockShapeBoundary::Circle { radius, .. }
        | BlockShapeBoundary::DoubleCircle {
            outer_radius: radius,
            ..
        } => (-radius, -radius, *radius, *radius),
        BlockShapeBoundary::Stadium { width, height } => {
            (-width / 2.0, -height / 2.0, width / 2.0, height / 2.0)
        }
        BlockShapeBoundary::Cylinder {
            width,
            body_height,
            radius_y,
            ..
        } => (
            -width / 2.0,
            -(body_height / 2.0 + radius_y),
            width / 2.0,
            body_height / 2.0 + radius_y,
        ),
        BlockShapeBoundary::Polygon {
            points,
            translation,
        } => {
            let mut min_x = f64::INFINITY;
            let mut max_x = f64::NEG_INFINITY;
            let mut min_y = f64::INFINITY;
            let mut max_y = f64::NEG_INFINITY;
            for point in points {
                min_x = min_x.min(point.x + translation.x);
                max_x = max_x.max(point.x + translation.x);
                min_y = min_y.min(point.y + translation.y);
                max_y = max_y.max(point.y + translation.y);
            }
            if points.is_empty() {
                (0.0, 0.0, 0.0, 0.0)
            } else {
                (min_x, min_y, max_x, max_y)
            }
        }
    }
}

fn intersect_rect(
    center: &LayoutPoint,
    width: f64,
    height: f64,
    target: &LayoutPoint,
) -> LayoutPoint {
    let dx = target.x - center.x;
    let dy = target.y - center.y;
    if dx.abs() <= f64::EPSILON && dy.abs() <= f64::EPSILON {
        return center.clone();
    }
    let half_width = width.max(0.0) / 2.0;
    let half_height = height.max(0.0) / 2.0;
    let scale = if dx.abs() * half_height > dy.abs() * half_width {
        half_width / dx.abs().max(f64::EPSILON)
    } else {
        half_height / dy.abs().max(f64::EPSILON)
    };
    LayoutPoint {
        x: center.x + dx * scale,
        y: center.y + dy * scale,
    }
}

fn intersect_circle(center: &LayoutPoint, radius: f64, target: &LayoutPoint) -> LayoutPoint {
    let dx = target.x - center.x;
    let dy = target.y - center.y;
    let distance = dx.hypot(dy);
    if distance <= f64::EPSILON {
        return center.clone();
    }
    LayoutPoint {
        x: center.x + dx / distance * radius.max(0.0),
        y: center.y + dy / distance * radius.max(0.0),
    }
}

fn intersect_rounded_rect(
    center: &LayoutPoint,
    width: f64,
    height: f64,
    radius_x: f64,
    radius_y: f64,
    target: &LayoutPoint,
) -> LayoutPoint {
    let dx = target.x - center.x;
    let dy = target.y - center.y;
    if dx.abs() <= f64::EPSILON && dy.abs() <= f64::EPSILON {
        return center.clone();
    }
    let half_width = width.max(0.0) / 2.0;
    let half_height = height.max(0.0) / 2.0;
    // SVG clamps rx/ry independently to half of the rendered width/height. In particular, a
    // short-label stadium can be narrower than it is tall and therefore renders as an ellipse.
    let radius_x = radius_x.max(0.0).min(half_width);
    let radius_y = radius_y.max(0.0).min(half_height);
    if radius_x <= f64::EPSILON || radius_y <= f64::EPSILON {
        return intersect_rect(center, width, height, target);
    }

    let straight_half_width = half_width - radius_x;
    let straight_half_height = half_height - radius_y;
    let mut candidate = f64::INFINITY;

    if dy.abs() > f64::EPSILON {
        let t = half_height / dy.abs();
        let x = t * dx;
        if x.abs() <= straight_half_width + 1e-12 {
            candidate = candidate.min(t);
        }
    }

    if dx.abs() > f64::EPSILON {
        let t = half_width / dx.abs();
        let y = t * dy;
        if y.abs() <= straight_half_height + 1e-12 {
            candidate = candidate.min(t);
        }
    }

    let side_x = if dx < 0.0 { -1.0 } else { 1.0 };
    let side_y = if dy < 0.0 { -1.0 } else { 1.0 };
    let center_x = side_x * straight_half_width;
    let center_y = side_y * straight_half_height;
    let normalized_dx = dx / radius_x;
    let normalized_dy = dy / radius_y;
    let normalized_center_x = center_x / radius_x;
    let normalized_center_y = center_y / radius_y;
    let a = normalized_dx * normalized_dx + normalized_dy * normalized_dy;
    let b = -2.0 * (normalized_dx * normalized_center_x + normalized_dy * normalized_center_y);
    let c =
        normalized_center_x * normalized_center_x + normalized_center_y * normalized_center_y - 1.0;
    let discriminant = (b * b - 4.0 * a * c).max(0.0);
    let root = discriminant.sqrt();
    for t in [(-b - root) / (2.0 * a), (-b + root) / (2.0 * a)] {
        if t < 0.0 {
            continue;
        }
        let x = t * dx;
        let y = t * dy;
        if x * side_x + 1e-12 >= straight_half_width && y * side_y + 1e-12 >= straight_half_height {
            candidate = candidate.min(t);
        }
    }

    if !candidate.is_finite() {
        return intersect_rect(center, width, height, target);
    }
    LayoutPoint {
        x: center.x + dx * candidate,
        y: center.y + dy * candidate,
    }
}

fn intersect_cylinder(
    center: &LayoutPoint,
    width: f64,
    body_height: f64,
    radius_x: f64,
    radius_y: f64,
    target: &LayoutPoint,
) -> LayoutPoint {
    let total_height = body_height + 2.0 * radius_y;
    let mut position = intersect_rect(center, width, total_height, target);
    let x = position.x - center.x;
    if radius_x > f64::EPSILON
        && (x.abs() < width / 2.0
            || ((x.abs() - width / 2.0).abs() < 1e-12
                && (position.y - center.y).abs() > total_height / 2.0 - radius_y))
    {
        let mut y = radius_y * radius_y * (1.0 - (x * x) / (radius_x * radius_x));
        y = y.max(0.0).sqrt();
        y = radius_y - y;
        if target.y - center.y > 0.0 {
            y = -y;
        }
        position.y += y;
    }
    position
}

fn intersect_polygon(
    center: &LayoutPoint,
    points: &[LayoutPoint],
    translation: &LayoutPoint,
    target: &LayoutPoint,
) -> LayoutPoint {
    let dx = target.x - center.x;
    let dy = target.y - center.y;
    if dx.abs() <= f64::EPSILON && dy.abs() <= f64::EPSILON {
        return center.clone();
    }

    let mut best_t: Option<f64> = None;
    for index in 0..points.len() {
        let a = LayoutPoint {
            x: points[index].x + translation.x + center.x,
            y: points[index].y + translation.y + center.y,
        };
        let b = LayoutPoint {
            x: points[(index + 1) % points.len()].x + translation.x + center.x,
            y: points[(index + 1) % points.len()].y + translation.y + center.y,
        };
        let ex = b.x - a.x;
        let ey = b.y - a.y;
        let denominator = dx * ey - dy * ex;
        if denominator.abs() <= 1e-12 {
            continue;
        }
        let acx = a.x - center.x;
        let acy = a.y - center.y;
        let t = (acx * ey - acy * ex) / denominator;
        let u = (acx * dy - acy * dx) / denominator;
        let segment = -1e-12..=1.0 + 1e-12;
        if segment.contains(&t) && segment.contains(&u) {
            best_t = Some(best_t.map_or(t, |best| best.max(t)));
        }
    }

    let t = best_t.unwrap_or(0.0);
    LayoutPoint {
        x: center.x + dx * t,
        y: center.y + dy * t,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nonfinite_cylinder_caps_preserve_nan_until_root_admission() {
        // cylinder.ts computes Infinity / Infinity before its minimum-height comparison.
        // It must not be turned into an ordinary finite cylinder by f64::max.
        let BlockShapeBoundary::Cylinder {
            width,
            body_height,
            radius_x,
            radius_y,
        } = cylinder_boundary(20.0, 20.0, 8.0, f64::INFINITY, 40.0)
        else {
            panic!("expected cylinder geometry")
        };
        assert_eq!(width, f64::INFINITY);
        assert_eq!(radius_x, f64::INFINITY);
        assert!(radius_y.is_nan());
        assert!(body_height.is_nan());
    }

    fn point_segment_distance(point: &LayoutPoint, start: &LayoutPoint, end: &LayoutPoint) -> f64 {
        let dx = end.x - start.x;
        let dy = end.y - start.y;
        let length_sq = dx * dx + dy * dy;
        if length_sq <= f64::EPSILON {
            return (point.x - start.x).hypot(point.y - start.y);
        }
        let projection =
            (((point.x - start.x) * dx + (point.y - start.y) * dy) / length_sq).clamp(0.0, 1.0);
        (point.x - (start.x + projection * dx)).hypot(point.y - (start.y + projection * dy))
    }

    fn rounded_rect_boundary_residual(
        width: f64,
        height: f64,
        radius_x: f64,
        radius_y: f64,
        point: &LayoutPoint,
    ) -> f64 {
        let half_width = width / 2.0;
        let half_height = height / 2.0;
        let radius_x = radius_x.min(half_width);
        let radius_y = radius_y.min(half_height);
        if radius_x <= f64::EPSILON || radius_y <= f64::EPSILON {
            let horizontal = if point.x.abs() <= half_width + 1e-9 {
                (point.y.abs() - half_height).abs()
            } else {
                f64::INFINITY
            };
            let vertical = if point.y.abs() <= half_height + 1e-9 {
                (point.x.abs() - half_width).abs()
            } else {
                f64::INFINITY
            };
            return horizontal.min(vertical);
        }

        let straight_half_width = half_width - radius_x;
        let straight_half_height = half_height - radius_y;
        let horizontal = if point.x.abs() <= straight_half_width + 1e-9 {
            (point.y.abs() - half_height).abs()
        } else {
            f64::INFINITY
        };
        let vertical = if point.y.abs() <= straight_half_height + 1e-9 {
            (point.x.abs() - half_width).abs()
        } else {
            f64::INFINITY
        };
        let corner = (((point.x.abs() - straight_half_width) / radius_x).powi(2)
            + ((point.y.abs() - straight_half_height) / radius_y).powi(2)
            - 1.0)
            .abs();
        horizontal.min(vertical).min(corner)
    }

    fn distance_to_boundary(boundary: &BlockShapeBoundary, point: &LayoutPoint) -> f64 {
        match boundary {
            BlockShapeBoundary::Rectangle { width, height, .. } => {
                rounded_rect_boundary_residual(*width, *height, 0.0, 0.0, point)
            }
            BlockShapeBoundary::Circle { radius, .. }
            | BlockShapeBoundary::DoubleCircle {
                outer_radius: radius,
                ..
            } => (point.x.hypot(point.y) - radius).abs(),
            BlockShapeBoundary::Stadium { width, height } => {
                rounded_rect_boundary_residual(*width, *height, *height / 2.0, *height / 2.0, point)
            }
            BlockShapeBoundary::Cylinder {
                width,
                body_height,
                radius_x,
                radius_y,
            } => {
                let side = if point.y.abs() <= body_height / 2.0 + 1e-9 {
                    (point.x.abs() - width / 2.0).abs()
                } else {
                    f64::INFINITY
                };
                let cap_center_y = point.y.signum() * body_height / 2.0;
                let cap = ((point.x / radius_x).powi(2)
                    + ((point.y - cap_center_y) / radius_y).powi(2)
                    - 1.0)
                    .abs();
                side.min(cap)
            }
            BlockShapeBoundary::Polygon {
                points,
                translation,
            } => points
                .iter()
                .enumerate()
                .map(|(index, start)| {
                    let end = &points[(index + 1) % points.len()];
                    point_segment_distance(
                        point,
                        &LayoutPoint {
                            x: start.x + translation.x,
                            y: start.y + translation.y,
                        },
                        &LayoutPoint {
                            x: end.x + translation.x,
                            y: end.y + translation.y,
                        },
                    )
                })
                .fold(f64::INFINITY, f64::min),
        }
    }

    fn assert_intersections_reach_boundary(boundary: BlockShapeBoundary) {
        let geometry = BlockShapeGeometry {
            id: "node".to_string(),
            allocated: BlockAllocatedBounds {
                x: 0.0,
                y: 0.0,
                width: 240.0,
                height: 180.0,
            },
            boundary,
        };
        for target in [
            LayoutPoint { x: 300.0, y: 0.0 },
            LayoutPoint { x: -300.0, y: 0.0 },
            LayoutPoint { x: 0.0, y: 300.0 },
            LayoutPoint { x: 0.0, y: -300.0 },
            LayoutPoint { x: 300.0, y: 240.0 },
            LayoutPoint {
                x: -300.0,
                y: -240.0,
            },
        ] {
            let intersection = geometry.intersect(&target);
            let distance = distance_to_boundary(&geometry.boundary, &intersection);
            assert!(
                distance <= 1e-7,
                "intersection {intersection:?} misses {:?} by {distance}",
                geometry.boundary
            );
        }
    }

    #[test]
    fn every_boundary_representation_uses_its_shape_specific_routing_contract() {
        assert_intersections_reach_boundary(BlockShapeBoundary::Rectangle {
            width: 80.0,
            height: 40.0,
            radius: 0.0,
            kind: BlockRectangleKind::Basic,
        });
        assert_intersections_reach_boundary(BlockShapeBoundary::Circle {
            radius: 24.0,
            width_attribute: 48.0,
            height_attribute: 32.0,
        });
        assert_intersections_reach_boundary(BlockShapeBoundary::DoubleCircle {
            outer_radius: 29.0,
            inner_radius: 24.0,
            inner_width_attribute: 48.0,
            inner_height_attribute: 32.0,
        });
        assert_intersections_reach_boundary(BlockShapeBoundary::Stadium {
            width: 96.0,
            height: 36.0,
        });
        assert_intersections_reach_boundary(BlockShapeBoundary::Cylinder {
            width: 72.0,
            body_height: 40.0,
            radius_x: 36.0,
            radius_y: 9.0,
        });
        assert_intersections_reach_boundary(polygon_boundary(
            vec![
                LayoutPoint { x: 30.0, y: 0.0 },
                LayoutPoint { x: 60.0, y: -30.0 },
                LayoutPoint { x: 30.0, y: -60.0 },
                LayoutPoint { x: 0.0, y: -30.0 },
            ],
            60.0,
            60.0,
        ));
    }

    #[test]
    fn narrow_stadium_uses_the_svg_clamped_ellipse_boundary() {
        let geometry = BlockShapeGeometry {
            id: "stadium".to_string(),
            allocated: BlockAllocatedBounds {
                x: 0.0,
                y: 0.0,
                width: 40.0,
                height: 80.0,
            },
            boundary: BlockShapeBoundary::Stadium {
                width: 40.0,
                height: 80.0,
            },
        };

        let horizontal = geometry.intersect(&LayoutPoint { x: 100.0, y: 0.0 });
        assert!((horizontal.x - 20.0).abs() <= 1e-9);
        assert!(horizontal.y.abs() <= 1e-9);

        let diagonal = geometry.intersect(&LayoutPoint { x: 100.0, y: 100.0 });
        let ellipse_residual = (diagonal.x / 20.0).powi(2) + (diagonal.y / 40.0).powi(2);
        assert!((ellipse_residual - 1.0).abs() <= 1e-9);
    }

    #[test]
    fn rounded_rectangle_intersection_uses_the_pinned_rectangular_routing_boundary() {
        let geometry = BlockShapeGeometry {
            id: "round".to_string(),
            allocated: BlockAllocatedBounds {
                x: 0.0,
                y: 0.0,
                width: 80.0,
                height: 40.0,
            },
            boundary: BlockShapeBoundary::Rectangle {
                width: 80.0,
                height: 40.0,
                radius: 5.0,
                kind: BlockRectangleKind::Basic,
            },
        };

        let intersection = geometry.intersect(&LayoutPoint { x: 80.0, y: 40.0 });
        assert!((intersection.x - 40.0).abs() <= 1e-9);
        assert!((intersection.y - 20.0).abs() <= 1e-9);
    }

    #[test]
    fn face_contacts_follow_translated_nonrectangular_outlines() {
        let mut geometry = BlockShapeGeometry {
            id: "node".to_string(),
            allocated: BlockAllocatedBounds {
                x: 10.0,
                y: -20.0,
                width: 80.0,
                height: 60.0,
            },
            boundary: BlockShapeBoundary::Circle {
                radius: 5.0,
                width_attribute: 10.0,
                height_attribute: 10.0,
            },
        };
        let assert_contacts = |geometry: &BlockShapeGeometry, cases: [(Side, f64, f64, f64); 4]| {
            for (side, across, x, y) in cases {
                let port = geometry.face_contact(side, across).unwrap();
                assert!(
                    (port.x - x).abs() < 1e-10 && (port.y - y).abs() < 1e-10,
                    "{side:?}: {port:?}"
                );
            }
        };
        assert_contacts(
            &geometry,
            [
                (Side::Top, 13.0, 13.0, -24.0),
                (Side::Right, -17.0, 14.0, -17.0),
                (Side::Bottom, 13.0, 13.0, -16.0),
                (Side::Left, -17.0, 6.0, -17.0),
            ],
        );
        assert!(geometry.face_contact(Side::Bottom, 15.5).is_none());

        geometry.boundary = BlockShapeBoundary::Cylinder {
            width: 20.0,
            body_height: 20.0,
            radius_x: 10.0,
            radius_y: 5.0,
        };
        assert_contacts(
            &geometry,
            [
                (Side::Top, 18.0, 18.0, -33.0),
                (Side::Right, -7.0, 18.0, -7.0),
                (Side::Bottom, 18.0, 18.0, -7.0),
                (Side::Left, -14.0, 0.0, -14.0),
            ],
        );
        assert!(geometry.face_contact(Side::Right, -4.5).is_none());

        geometry.boundary = BlockShapeBoundary::Polygon {
            points: vec![
                LayoutPoint { x: 6.0, y: 0.0 },
                LayoutPoint { x: 12.0, y: 6.0 },
                LayoutPoint { x: 6.0, y: 12.0 },
                LayoutPoint { x: 0.0, y: 6.0 },
            ],
            translation: LayoutPoint { x: -6.0, y: -6.0 },
        };
        assert_contacts(
            &geometry,
            [
                (Side::Top, 12.0, 12.0, -24.0),
                (Side::Right, -18.0, 14.0, -18.0),
                (Side::Bottom, 12.0, 12.0, -16.0),
                (Side::Left, -18.0, 6.0, -18.0),
            ],
        );
        assert!(geometry.face_contact(Side::Left, -13.5).is_none());
    }

    #[test]
    fn all_block_shapes_materialize_a_closed_boundary_from_one_shape_factory() {
        let directions = vec!["right".to_string(), "down".to_string()];
        let cases = [
            "square",
            "round",
            "composite",
            "group",
            "circle",
            "doublecircle",
            "stadium",
            "cylinder",
            "diamond",
            "hexagon",
            "rect_left_inv_arrow",
            "subroutine",
            "lean_right",
            "lean_left",
            "trapezoid",
            "inv_trapezoid",
            "block_arrow",
        ];
        for block_type in cases {
            let boundary = boundary_for(
                BlockShapeInputs {
                    block_type,
                    directions: &directions,
                    label_width: 64.0,
                    label_height: 24.0,
                    padding: 8.0,
                    shape_settings: BlockShapeSettings::resolve(&serde_json::json!({}), None),
                },
                BlockShapeAllocation {
                    width: 120.0,
                    height: 72.0,
                    width_in_columns: 2.0,
                },
            )
            .unwrap_or_else(|| panic!("{block_type} must own a visible boundary"));
            let (width, height) = boundary_size(&boundary);
            assert!(
                width.is_finite() && width > 0.0,
                "invalid {block_type} width"
            );
            assert!(
                height.is_finite() && height > 0.0,
                "invalid {block_type} height"
            );
            assert_intersections_reach_boundary(boundary);
        }
        assert!(
            boundary_for(
                BlockShapeInputs {
                    block_type: "space",
                    directions: &[],
                    label_width: 0.0,
                    label_height: 0.0,
                    padding: 8.0,
                    shape_settings: BlockShapeSettings::resolve(&serde_json::json!({}), None),
                },
                BlockShapeAllocation::default(),
            )
            .is_none(),
            "space is allocation-only and must not fabricate a visible boundary"
        );
    }

    fn geometry_in_slot(
        block_type: &str,
        directions: &[String],
        span: f64,
        settings: BlockShapeSettings,
    ) -> BlockShapeGeometry {
        BlockShapeGeometry::from_layout_node(
            &LayoutNode {
                id: "node".to_string(),
                x: 0.0,
                y: 0.0,
                width: 240.0,
                height: 180.0,
                is_cluster: false,
                label_width: Some(64.0),
                label_height: Some(24.0),
            },
            block_type,
            directions,
            8.0,
            span,
            settings,
        )
        .unwrap()
    }

    #[test]
    fn shoal_block_shapes_use_fixed_width_only_and_full_allocation() {
        let settings = BlockShapeSettings::resolve(&serde_json::json!({"layout": "shoal"}), None);
        let circle_diameter = 64.0_f64.hypot(24.0) + 8.0;
        let doublecircle_diameter = circle_diameter + 2.0 * DOUBLE_CIRCLE_INSET;
        for (block_type, expected) in [
            ("circle", (circle_diameter, circle_diameter)),
            (
                "doublecircle",
                (doublecircle_diameter, doublecircle_diameter),
            ),
            ("diamond", (104.0, 104.0)),
            ("stadium", (240.0, 32.0)),
            ("hexagon", (240.0, 32.0)),
            ("rect_left_inv_arrow", (240.0, 32.0)),
            ("lean_right", (240.0, 32.0)),
            ("lean_left", (240.0, 32.0)),
            ("trapezoid", (240.0, 32.0)),
            ("inv_trapezoid", (240.0, 40.0)),
            ("square", (240.0, 180.0)),
            ("round", (240.0, 180.0)),
            ("composite", (240.0, 180.0)),
            ("subroutine", (240.0, 180.0)),
            ("cylinder", (240.0, 180.0)),
        ] {
            let geometry = geometry_in_slot(block_type, &[], 2.0, settings);
            let (width, height) = boundary_size(&geometry.boundary);
            assert!(
                (width - expected.0).abs() < 1e-9 && (height - expected.1).abs() < 1e-9,
                "{block_type}: expected {expected:?}, got {width}×{height}"
            );
        }

        let hexagon = geometry_in_slot("hexagon", &[], 2.0, settings);
        assert_eq!(hexagon.face_contact(Side::Right, 0.0).unwrap().x, 120.0);
        assert_eq!(hexagon.face_contact(Side::Right, -16.0).unwrap().x, 112.0);
    }

    #[test]
    fn shoal_circle_contains_all_label_corners_with_zero_padding() {
        let config = serde_json::json!({"layout": "shoal"});
        let settings = BlockShapeSettings::resolve(&config, None);
        let size = natural_shape_size("circle", &[], 24.0, 32.0, 0.0, true, settings);
        assert_eq!(size, Some((40.0, 40.0)));
    }

    #[test]
    fn shoal_block_arrow_span_widens_without_stretching_its_height() {
        let settings = BlockShapeSettings::resolve(&serde_json::json!({"layout": "shoal"}), None);
        for (direction, intrinsic, label_offset) in [
            ("right", (96.0, 46.0), (-10.0, 0.0)),
            ("up", (94.0, 52.0), (0.0, 10.0)),
        ] {
            let directions = [direction.to_string()];
            assert_eq!(
                natural_shape_size("block_arrow", &directions, 64.0, 24.0, 8.0, true, settings),
                Some(intrinsic)
            );
            let single = geometry_in_slot("block_arrow", &directions, 1.0, settings);
            let wide = geometry_in_slot("block_arrow", &directions, 3.0, settings);
            assert_eq!(boundary_size(&single.boundary), intrinsic);
            assert_eq!(boundary_size(&wide.boundary), (240.0, intrinsic.1));
            for geometry in [single, wide] {
                let offset = geometry.label_offset("block_arrow", 24.0, Some(8.0));
                assert_eq!((offset.x, offset.y), label_offset);
            }
        }
    }

    #[test]
    fn shoal_block_arrow_exposes_a_routing_contact_for_each_head() {
        let settings = BlockShapeSettings::resolve(&serde_json::json!({"layout": "shoal"}), None);
        let directions = ["right".to_string(), "up".to_string()];
        let geometry = geometry_in_slot("block_arrow", &directions, 3.0, settings);
        assert_eq!(geometry.rendered_extents(), (-120.0, -22.0, 120.0, 22.0));
        let offset = geometry.label_offset("block_arrow", 24.0, Some(8.0));
        assert_eq!((offset.x, offset.y), (-6.0, 6.0));
        assert_eq!(geometry.face_contact(Side::Right, 6.0).unwrap().x, 120.0);
        assert_eq!(geometry.face_contact(Side::Top, -6.0).unwrap().y, -22.0);
        assert_eq!(geometry.face_contact(Side::Right, 22.0).unwrap().x, 108.0);

        let directions = ["x".to_string(), " y ".to_string(), "up".to_string()];
        let geometry = geometry_in_slot("block_arrow", &directions, 1.0, settings);
        assert_eq!(geometry.rendered_extents(), (-52.0, -28.0, 52.0, 28.0));
        let offset = geometry.label_offset("block_arrow", 24.0, Some(8.0));
        assert_eq!((offset.x, offset.y), (0.0, 0.0));
        for (side, expected) in [
            (Side::Left, (-52.0, 0.0)),
            (Side::Right, (52.0, 0.0)),
            (Side::Top, (0.0, -28.0)),
            (Side::Bottom, (0.0, 28.0)),
        ] {
            let point = geometry.face_contact(side, 0.0).unwrap();
            assert_eq!((point.x, point.y), expected);
        }
    }

    #[test]
    fn mermaid_block_arrows_keep_the_positioned_polygon() {
        let directions = ["right".to_string(), "up".to_string()];
        for layout in ["dagre", "elk"] {
            let settings =
                BlockShapeSettings::resolve(&serde_json::json!({"layout": layout}), None);
            let geometry = geometry_in_slot("block_arrow", &directions, 3.0, settings);
            assert_eq!(geometry.rendered_extents(), (-120.0, -20.0, 120.0, 20.0));
            assert_eq!(geometry.face_contact(Side::Top, 0.0).unwrap().y, -10.0);
            let offset = geometry.label_offset("block_arrow", 24.0, None);
            assert_eq!((offset.x, offset.y), (0.0, 0.0));
        }
    }

    #[test]
    fn square_and_round_intrinsic_sizes_match_mermaid_padding_contracts() {
        let directions = Vec::new();
        let classic = BlockShapeSettings::resolve(&serde_json::json!({}), None);

        assert_eq!(
            natural_shape_size("square", &directions, 64.0, 24.0, 8.0, true, classic),
            Some((96.0, 40.0))
        );
        assert_eq!(
            natural_shape_size("round", &directions, 64.0, 24.0, 8.0, true, classic),
            Some((80.0, 40.0))
        );
        assert_eq!(
            natural_shape_size("default", &directions, 64.0, 24.0, 8.0, true, classic),
            Some((96.0, 40.0))
        );
        let neo = BlockShapeSettings::resolve(&serde_json::json!({"look": "neo"}), None);
        for padding in [8.0, 20.0] {
            assert_eq!(
                natural_shape_size("square", &directions, 64.0, 24.0, padding, true, neo),
                Some((96.0, 48.0))
            );
            assert_eq!(
                natural_shape_size("round", &directions, 64.0, 24.0, padding, true, neo),
                Some((64.0 + 2.0 * padding, 24.0 + 2.0 * padding))
            );
        }
    }
}
