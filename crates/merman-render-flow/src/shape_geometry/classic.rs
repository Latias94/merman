use kurbo::{Point, Rect, Size};
use merman_render_core::{Error, Result};

use crate::{
    classic_geometry::{FRAME_WIDTH, circle_radius, diamond_translation, inner_width},
    cylinders::CylinderBody,
    node_geometry::{
        DoubleCircleGeometry, HexagonGeometry, LeanGeometry, LeanKind, OddGeometry, StadiumGeometry,
    },
    shapes::FlowchartShape,
};

use super::{
    FlowchartDecorationPaint as Decoration, FlowchartShapeBoundary as Boundary, LocalShapeBuilder,
};

pub(crate) fn supports_classic_shape(shape: FlowchartShape) -> bool {
    use FlowchartShape::*;
    matches!(
        shape,
        Process
            | RoundedRectangle
            | Stadium
            | Circle
            | Diamond
            | Hexagon
            | DoubleCircle
            | LeanLeft
            | LeanRight
            | Trapezoid
            | InvertedTrapezoid
            | Odd
            | Cylinder
            | Subroutine
            | Text
    )
}

pub(super) struct ClassicShapeInput {
    pub shape: FlowchartShape,
    pub size: Size,
    pub label: Size,
    pub padding: f64,
    pub neo: bool,
    pub canonical: bool,
    pub rectangle: Rect,
    pub radii: Option<[f64; 2]>,
}

pub(super) fn prepare(
    input: ClassicShapeInput,
    build: &mut LocalShapeBuilder<'_>,
) -> Result<Option<Boundary>> {
    use FlowchartShape::*;
    let (width, height) = (input.size.width, input.size.height);
    let center = |width, height| Rect::from_center_size(Point::ORIGIN, (width, height));
    let boundary = match input.shape {
        Process | RoundedRectangle => {
            return input
                .radii
                .map(|radii| build.rect(input.rectangle, radii))
                .transpose();
        }
        Stadium => {
            let stadium = if input.canonical {
                StadiumGeometry { width, height }
            } else {
                StadiumGeometry::from_label(
                    input.label.width,
                    input.label.height,
                    input.padding,
                    input.neo,
                )
            };
            build.rect(
                center(stadium.width, stadium.height),
                [stadium.height / 2.0; 2],
            )?
        }
        Circle => build.circle(0.0, 0.0, circle_radius(width, height))?,
        Diamond => {
            let width = width.max(1.0);
            let height = height.max(1.0);
            let [dx, dy] = diamond_translation(width, height, input.canonical);
            build.polygon(
                &[
                    (width / 2.0, 0.0),
                    (width, -height / 2.0),
                    (width / 2.0, -height),
                    (0.0, -height / 2.0),
                ],
                (dx, dy),
            )?
        }
        Hexagon => {
            let hex = HexagonGeometry::from_bounds(width, height, input.neo);
            build.polygon(&hex.points, (-hex.width / 2.0, hex.height / 2.0))?
        }
        DoubleCircle => {
            let rings = DoubleCircleGeometry::from_outer_diameter(width.min(height), input.neo);
            let outer = build.circle(0.0, 0.0, rings.outer_radius)?;
            if rings.inner_radius > 0.0 {
                build.decorate(
                    Decoration::Layer {
                        geometry: build.circle(0.0, 0.0, rings.inner_radius)?,
                    },
                    false,
                )?;
            }
            outer
        }
        LeanLeft | LeanRight | Trapezoid | InvertedTrapezoid => {
            let kind = match input.shape {
                LeanLeft => LeanKind::Left,
                LeanRight => LeanKind::Right,
                Trapezoid => LeanKind::Trapezoid,
                _ => LeanKind::InvertedTrapezoid,
            };
            let lean = LeanGeometry::from_bounds(kind, width, height);
            build.polygon(&lean.points, (lean.translate_x, lean.translate_y))?
        }
        Odd => {
            let odd = OddGeometry::from_bounds(width, height);
            build.offset.x = odd.shift_x;
            build.polygon(&odd.points, (odd.shift_x, 0.0))?
        }
        Cylinder => {
            build.offset.y = CylinderBody::vertical_label_offset(input.padding);
            let (silhouette, rims, rim_count) = CylinderBody::vertical(width, height).commands();
            for rim in &rims[..rim_count] {
                build.stroke(build.path(rim)?)?;
            }
            build.path(&silhouette)?
        }
        Subroutine => {
            let inner = inner_width(width.max(1.0));
            let frame = center(inner + 2.0 * FRAME_WIDTH, height.max(1.0));
            for x in [inner / 2.0, -inner / 2.0] {
                build.stroke(build.line([x, frame.y0], [x, frame.y1])?)?;
            }
            build.rect(frame, [0.0; 2])?
        }
        Text => return Ok(None),
        _ => {
            return Err(Error::InvalidModel {
                message: "expected a classic Flowchart shape".into(),
            });
        }
    };
    Ok(Some(boundary))
}

#[cfg(all(feature = "lean-flowchart", feature = "layout-shoal-flat"))]
pub(crate) fn prepare_classic_shape(
    shape: FlowchartShape,
    node: &merman_render_core::LayoutNode,
    label: Option<Size>,
    padding: f64,
    radii: Option<[f64; 2]>,
    meter: &merman_render_core::resources::OperationWorkMeter,
) -> Result<super::FlowchartShapeGeometry> {
    let size = Size::new(node.width, node.height);
    super::prepare_shape_geometry(node, label, meter, |build| {
        prepare(
            ClassicShapeInput {
                shape,
                size,
                label: label.unwrap_or(Size::ZERO),
                padding,
                neo: false,
                canonical: true,
                rectangle: Rect::from_center_size(Point::ORIGIN, size),
                radii: Some(radii.unwrap_or_else(|| {
                    [if shape == FlowchartShape::RoundedRectangle {
                        5.0
                    } else {
                        0.0
                    }; 2]
                })),
            },
            build,
        )
    })
}
