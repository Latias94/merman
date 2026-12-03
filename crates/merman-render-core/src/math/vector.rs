/// Native math paint in em space, in painter order.
#[derive(Debug, Clone, PartialEq)]
pub struct PreparedMathVectorProjection {
    pub view_box: [f64; 4],
    pub width_em: f64,
    pub height_em: f64,
    pub primitives: Vec<PreparedMathVectorPrimitive>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PreparedMathVectorPrimitive {
    Path {
        commands: Vec<PreparedMathPathCommand>,
        fill: Option<PreparedMathColor>,
        stroke: Option<PreparedMathStroke>,
    },
    Rect {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        fill: Option<PreparedMathColor>,
        stroke: Option<PreparedMathStroke>,
    },
    Line {
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
        stroke: PreparedMathStroke,
    },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PreparedMathPathCommand {
    MoveTo([f64; 2]),
    LineTo([f64; 2]),
    QuadTo {
        control: [f64; 2],
        end: [f64; 2],
    },
    CubicTo {
        control1: [f64; 2],
        control2: [f64; 2],
        end: [f64; 2],
    },
    ArcTo {
        radii: [f64; 2],
        x_axis_rotation_deg: f64,
        large_arc: bool,
        clockwise: bool,
        end: [f64; 2],
    },
    Close,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreparedMathColor {
    InheritForeground,
    Rgba([u8; 4]),
}

#[derive(Debug, Clone, PartialEq)]
pub struct PreparedMathStroke {
    pub color: PreparedMathColor,
    pub width_em: f64,
    pub dash_em: Vec<f64>,
    pub round_cap_join: bool,
}

impl PreparedMathVectorProjection {
    pub(crate) fn retained_bytes(&self) -> usize {
        use PreparedMathVectorPrimitive::*;

        self.primitives.iter().fold(
            size_of::<Self>().saturating_add(
                self.primitives
                    .capacity()
                    .saturating_mul(size_of::<PreparedMathVectorPrimitive>()),
            ),
            |bytes, primitive| {
                let (command_bytes, stroke) = match primitive {
                    Path {
                        commands, stroke, ..
                    } => (
                        commands
                            .capacity()
                            .saturating_mul(size_of::<PreparedMathPathCommand>()),
                        stroke.as_ref(),
                    ),
                    Rect { stroke, .. } => (0, stroke.as_ref()),
                    Line { stroke, .. } => (0, Some(stroke)),
                };
                bytes
                    .saturating_add(command_bytes)
                    .saturating_add(stroke.map_or(0, |stroke| {
                        stroke.dash_em.capacity().saturating_mul(size_of::<f64>())
                    }))
            },
        )
    }
}
