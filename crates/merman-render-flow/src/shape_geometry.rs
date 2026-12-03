//! Node-local visible geometry. Layout ports and compatibility paint are separate contracts.

use kurbo::{Point, Rect, Vec2};
use merman_render_core::{Error, LayoutNode, Result, resources::OperationWorkMeter};
use serde::{Deserialize, Serialize};

use crate::{node_geometry::ImageSquareGeometry, shapes::FlowchartShape};

mod bodies;
pub(crate) mod details;
#[cfg(any(
    feature = "canonical-edge-paint",
    all(
        feature = "native-compact",
        feature = "diagram-flowchart",
        any(
            feature = "layout-dagre",
            feature = "layout-elk",
            feature = "layout-shoal"
        )
    )
))]
mod outline;
#[cfg(test)]
mod tests;
#[cfg(all(
    feature = "native-compact",
    feature = "diagram-flowchart",
    any(
        feature = "layout-dagre",
        feature = "layout-elk",
        feature = "layout-shoal"
    )
))]
pub(crate) use outline::rectangle_commands;

/// The allocated slot uses a diagram-space center. All other geometry is local to it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FlowchartShapeGeometry {
    pub id: String,
    /// The allocated slot in diagram coordinates. `x` and `y` are its center.
    pub allocated: FlowchartShapeRect,
    pub boundary: Option<FlowchartShapeBoundary>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub decorations: Vec<FlowchartShapeDecoration>,
    pub label_bounds: Option<FlowchartShapeRect>,
    pub content_bounds: Option<FlowchartShapeRect>,
}

impl FlowchartShapeGeometry {
    /// The allocated slot as a top-left rectangle in diagram coordinates.
    pub fn allocated_bounds(&self) -> FlowchartShapeRect {
        let FlowchartShapeRect {
            x,
            y,
            width,
            height,
        } = self.allocated;
        FlowchartShapeRect {
            x: x - width / 2.0,
            y: y - height / 2.0,
            width,
            height,
        }
    }
}

/// A top-left rectangle in node-local coordinates, except for the allocated slot.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct FlowchartShapeRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl From<Rect> for FlowchartShapeRect {
    fn from(rect: Rect) -> Self {
        Self {
            x: rect.x0,
            y: rect.y0,
            width: rect.width(),
            height: rect.height(),
        }
    }
}

impl FlowchartShapeRect {
    pub fn rect(self) -> Rect {
        Rect::from_origin_size((self.x, self.y), (self.width, self.height))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "shape", rename_all = "camelCase")]
pub enum FlowchartShapeBoundary {
    Rect {
        #[serde(flatten)]
        bounds: FlowchartShapeRect,
        rx: f64,
        ry: f64,
    },
    Circle {
        cx: f64,
        cy: f64,
        radius: f64,
    },
    Ellipse {
        cx: f64,
        cy: f64,
        rx: f64,
        ry: f64,
    },
    Polygon {
        points: Vec<[f64; 2]>,
    },
    Path {
        commands: Vec<FlowchartShapeCommand>,
    },
    /// Separate closed parts in painter order. No boolean union is performed.
    Compound {
        parts: Vec<FlowchartShapeBoundary>,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(
    tag = "command",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum FlowchartShapeCommand {
    Move {
        to: [f64; 2],
    },
    Line {
        to: [f64; 2],
    },
    Quad {
        control: [f64; 2],
        to: [f64; 2],
    },
    Cubic {
        control1: [f64; 2],
        control2: [f64; 2],
        to: [f64; 2],
    },
    Arc {
        rx: f64,
        ry: f64,
        x_axis_rotation_deg: f64,
        large_arc: bool,
        sweep: bool,
        to: [f64; 2],
    },
    Close,
}

impl FlowchartShapeCommand {
    pub(crate) fn moveto(x: f64, y: f64) -> Self {
        Self::Move { to: [x, y] }
    }

    pub(crate) fn line(x: f64, y: f64) -> Self {
        Self::Line { to: [x, y] }
    }

    pub(crate) fn arc(rx: f64, ry: f64, sweep: bool, to: [f64; 2]) -> Self {
        Self::Arc {
            rx,
            ry,
            x_axis_rotation_deg: 0.0,
            large_arc: false,
            sweep,
            to,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FlowchartShapeDecoration {
    #[serde(flatten)]
    pub paint: FlowchartDecorationPaint,
    #[serde(default, skip_serializing_if = "is_false")]
    pub after_label: bool,
}

fn is_false(value: &bool) -> bool {
    !value
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum FlowchartDecorationPaint {
    Stroke {
        geometry: FlowchartShapeBoundary,
        #[serde(skip_serializing_if = "Option::is_none")]
        width: Option<f64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        dash: Option<[f64; 2]>,
        #[serde(skip_serializing_if = "Option::is_none")]
        opacity: Option<f64>,
    },
    Fill {
        geometry: FlowchartShapeBoundary,
    },
    Layer {
        geometry: FlowchartShapeBoundary,
    },
    /// The literal, asset-free console prompt, with a local alphabetic baseline.
    Glyph {
        text: String,
        position: [f64; 2],
        bounds: FlowchartShapeRect,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ShapeCoverage {
    CompactDrawable,
    GeometryOnly,
    ExplicitReject,
}

pub(crate) fn coverage(shape: FlowchartShape) -> ShapeCoverage {
    use FlowchartShape::*;
    match shape {
        Ellipse => ShapeCoverage::ExplicitReject,
        Icon | IconCircle | IconRounded | IconSquare | ImageSquare => ShapeCoverage::GeometryOnly,
        Anchor | Bang | Bpmn(_) | Browser | BowTieRectangle | BraceLeft | BraceRight | Braces
        | Bucket | Choice | Circle | Cloud | CollapsedGroup | Console | CrossedCircle
        | CurvedTrapezoid | Cylinder | Datastore | Delay | Diamond | Folder | DividedRectangle
        | Document | DoubleCircle | FilledCircle | ForkJoin | FramedCircle | Hexagon
        | HorizontalCylinder | Hourglass | InvertedTrapezoid | LeanLeft | LeanRight
        | LightningBolt | LinedCylinder | LinedDocument | ManualFile | ManualInput
        | NotchedPentagon | NotchedRectangle | Note | Odd | PaperTape | Person | Process
        | RoundedRectangle | ShadedProcess | SmallCircle | StackedDocument | StackedRectangle
        | Stadium | Subroutine | TaggedDocument | TaggedRectangle | Text | Trapezoid | Triangle
        | WindowPane => ShapeCoverage::CompactDrawable,
    }
}

#[derive(Clone, Copy)]
pub(crate) struct LocalShapeInput<'a> {
    pub shape: FlowchartShape,
    pub node: &'a LayoutNode,
    pub label: Option<kurbo::Size>,
    pub padding: f64,
    pub neo: bool,
    pub canonical: bool,
    pub html_labels: bool,
    pub bbox_y_offset: f64,
    pub rectangle: Rect,
    pub radii: Option<[f64; 2]>,
    pub icon_size: Option<f64>,
    pub asset_present: bool,
    pub asset_label_on_top: bool,
    pub image: Option<ImageSquareGeometry>,
    pub agentflow: bool,
}

pub(crate) fn prepare_local_shape(
    input: LocalShapeInput<'_>,
    meter: &OperationWorkMeter,
) -> Result<Option<FlowchartShapeGeometry>> {
    if coverage(input.shape) == ShapeCoverage::ExplicitReject {
        return Ok(None);
    }
    meter.charge(1 + input.node.id.len().div_ceil(64))?;
    let mut builder = LocalShapeBuilder {
        meter,
        decorations: Vec::new(),
        offset: Vec2::ZERO,
        content: None,
        label: input.label,
    };
    let boundary = bodies::prepare(input, &mut builder)?;
    let label_bounds = builder
        .label
        .map(|size| Rect::from_center_size(Point::ORIGIN + builder.offset, size).into());
    Ok(Some(FlowchartShapeGeometry {
        id: input.node.id.clone(),
        allocated: FlowchartShapeRect {
            x: input.node.x,
            y: input.node.y,
            width: input.node.width,
            height: input.node.height,
        },
        boundary,
        decorations: builder.decorations,
        label_bounds,
        content_bounds: builder.content.or(label_bounds),
    }))
}

pub(crate) fn reserve_geometry(items: &mut Vec<impl Sized>, additional: usize) -> Result<()> {
    items
        .try_reserve(additional)
        .map_err(|_| Error::LayoutAllocationFailed {
            backend: "flowchart",
        })
}

struct LocalShapeBuilder<'a> {
    meter: &'a OperationWorkMeter,
    decorations: Vec<FlowchartShapeDecoration>,
    offset: Vec2,
    content: Option<FlowchartShapeRect>,
    label: Option<kurbo::Size>,
}

impl LocalShapeBuilder<'_> {
    fn rect(&self, bounds: Rect, radii: [f64; 2]) -> Result<FlowchartShapeBoundary> {
        self.meter.charge(1)?;
        let [rx, ry] = radii;
        Ok(FlowchartShapeBoundary::Rect {
            bounds: bounds.into(),
            rx: rx.max(0.0).min(bounds.width().max(0.0) / 2.0),
            ry: ry.max(0.0).min(bounds.height().max(0.0) / 2.0),
        })
    }

    fn circle(&self, cx: f64, cy: f64, radius: f64) -> Result<FlowchartShapeBoundary> {
        self.meter.charge(1)?;
        Ok(FlowchartShapeBoundary::Circle { cx, cy, radius })
    }

    fn ellipse(&self, cx: f64, cy: f64, rx: f64, ry: f64) -> Result<FlowchartShapeBoundary> {
        self.meter.charge(1)?;
        Ok(FlowchartShapeBoundary::Ellipse { cx, cy, rx, ry })
    }

    fn polygon(
        &self,
        points: &[(f64, f64)],
        (tx, ty): (f64, f64),
    ) -> Result<FlowchartShapeBoundary> {
        self.meter.charge(1 + points.len())?;
        let mut local = Vec::new();
        reserve_geometry(&mut local, points.len())?;
        local.extend(points.iter().map(|&(x, y)| [x + tx, y + ty]));
        Ok(FlowchartShapeBoundary::Polygon { points: local })
    }

    fn path(&self, commands: &[FlowchartShapeCommand]) -> Result<FlowchartShapeBoundary> {
        self.meter.charge(1 + commands.len())?;
        let mut local = Vec::new();
        reserve_geometry(&mut local, commands.len())?;
        local.extend_from_slice(commands);
        Ok(FlowchartShapeBoundary::Path { commands: local })
    }

    fn compound<const N: usize>(
        &self,
        parts: [FlowchartShapeBoundary; N],
    ) -> Result<FlowchartShapeBoundary> {
        self.meter.charge(1 + N)?;
        let mut local = Vec::new();
        reserve_geometry(&mut local, N)?;
        local.extend(parts);
        Ok(FlowchartShapeBoundary::Compound { parts: local })
    }

    fn decorate(&mut self, paint: FlowchartDecorationPaint, after_label: bool) -> Result<()> {
        self.meter.charge(1)?;
        reserve_geometry(&mut self.decorations, 1)?;
        self.decorations
            .push(FlowchartShapeDecoration { paint, after_label });
        Ok(())
    }

    fn stroke(&mut self, geometry: FlowchartShapeBoundary) -> Result<()> {
        self.decorate(
            FlowchartDecorationPaint::Stroke {
                geometry,
                width: None,
                dash: None,
                opacity: None,
            },
            false,
        )
    }

    fn line(&self, from: [f64; 2], to: [f64; 2]) -> Result<FlowchartShapeBoundary> {
        self.path(&[
            FlowchartShapeCommand::Move { to: from },
            FlowchartShapeCommand::Line { to },
        ])
    }
}
