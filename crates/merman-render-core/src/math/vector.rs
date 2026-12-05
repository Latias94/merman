/// Native math paint in em space, in painter order.
#[derive(Debug, Clone, PartialEq)]
pub struct PreparedMathVectorProjection {
    pub view_box: [f64; 4],
    pub width_em: f64,
    pub height_em: f64,
    pub clips_viewport: bool,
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

#[cfg(all(feature = "math", feature = "lean-paint-scene"))]
impl PreparedMathColor {
    pub(super) fn scene_color(
        self,
        foreground: crate::paint_scene::SceneColor,
    ) -> crate::paint_scene::SceneColor {
        match self {
            Self::InheritForeground => foreground,
            Self::Rgba([red, green, blue, alpha]) => crate::paint_scene::SceneColor {
                red: f64::from(red),
                green: f64::from(green),
                blue: f64::from(blue),
                alpha: f64::from(alpha) / 255.0,
            },
        }
    }
}

#[cfg(all(feature = "math", feature = "lean-paint-scene"))]
impl PreparedMathVectorProjection {
    pub(super) fn append_scene<'a>(
        &self,
        origin: [f64; 2],
        scale: f64,
        foreground: crate::paint_scene::SceneColor,
        commands: &mut Vec<crate::paint_scene::ScenePathCommand>,
        items: &mut Vec<super::prepared::CompactMathSceneItem<'a>>,
        meter: &crate::resources::OperationWorkMeter,
    ) -> crate::Result<()> {
        use crate::paint_scene::{
            SceneBox, SceneItem, SceneLineCap, SceneLineJoin, ScenePaint, ScenePath,
            ScenePathCommand, SceneRect, SceneStroke,
        };

        let snap = crate::number_format::stabilize_outline_coordinate;
        let clip = self.clips_viewport.then(|| SceneBox {
            x: snap(origin[0]),
            y: snap(origin[1]),
            width: snap(origin[0] + self.width_em * scale) - snap(origin[0]),
            height: snap(origin[1] + self.height_em * scale) - snap(origin[1]),
        });
        let position = |[x, y]: [f64; 2]| {
            [
                origin[0] + scale * (x - self.view_box[0]),
                origin[1] + scale * (y - self.view_box[1]),
            ]
            .map(snap)
        };
        let paint =
            |fill: Option<PreparedMathColor>, stroke: Option<&PreparedMathStroke>| ScenePaint {
                fill: fill.map(|color| color.scene_color(foreground)),
                stroke: stroke.map(|stroke| SceneStroke {
                    color: stroke.color.scene_color(foreground),
                    width: snap(stroke.width_em * scale),
                    dash: <[f64; 2]>::try_from(stroke.dash_em.as_slice())
                        .ok()
                        .map(|dash| dash.map(|value| snap(value * scale))),
                    line_cap: if stroke.round_cap_join {
                        SceneLineCap::Round
                    } else {
                        SceneLineCap::Butt
                    },
                    line_join: if stroke.round_cap_join {
                        SceneLineJoin::Round
                    } else {
                        SceneLineJoin::Miter
                    },
                }),
            };
        for primitive in &self.primitives {
            meter.charge_emit_work(1)?;
            let start = commands.len();
            let item = match primitive {
                PreparedMathVectorPrimitive::Rect {
                    x,
                    y,
                    width,
                    height,
                    fill,
                    stroke,
                } => {
                    let [x, y] = position([*x, *y]);
                    SceneItem::Rect(SceneRect {
                        bounds: SceneBox {
                            x,
                            y,
                            width: snap(width * scale),
                            height: snap(height * scale),
                        },
                        radius: 0.0,
                        paint: paint(*fill, stroke.as_ref()),
                    })
                }
                PreparedMathVectorPrimitive::Line {
                    x1,
                    y1,
                    x2,
                    y2,
                    stroke,
                } => {
                    meter.charge_emit_work(2)?;
                    commands.push(ScenePathCommand::MoveTo(position([*x1, *y1])));
                    commands.push(ScenePathCommand::LineTo(position([*x2, *y2])));
                    SceneItem::Path(ScenePath {
                        commands: &[],
                        paint: paint(None, Some(stroke)),
                        start_marker: None,
                        end_marker: None,
                    })
                }
                PreparedMathVectorPrimitive::Path {
                    commands: path,
                    fill,
                    stroke,
                } => {
                    if path.is_empty() {
                        continue;
                    }
                    meter.charge_emit_work(path.len())?;
                    for (index, command) in path.iter().enumerate() {
                        if index.is_multiple_of(64) {
                            meter.checkpoint(merman_model::OperationPhase::Emit)?;
                        }
                        commands.push(match *command {
                            PreparedMathPathCommand::MoveTo(end) => {
                                ScenePathCommand::MoveTo(position(end))
                            }
                            PreparedMathPathCommand::LineTo(end) => {
                                ScenePathCommand::LineTo(position(end))
                            }
                            PreparedMathPathCommand::QuadTo { control, end } => {
                                ScenePathCommand::QuadTo {
                                    control: position(control),
                                    end: position(end),
                                }
                            }
                            PreparedMathPathCommand::CubicTo {
                                control1,
                                control2,
                                end,
                            } => ScenePathCommand::CubicTo {
                                control1: position(control1),
                                control2: position(control2),
                                end: position(end),
                            },
                            PreparedMathPathCommand::ArcTo {
                                radii,
                                x_axis_rotation_deg,
                                large_arc,
                                clockwise,
                                end,
                            } => ScenePathCommand::ArcTo {
                                radii: radii.map(|radius| snap(radius * scale)),
                                x_axis_rotation_deg,
                                large_arc,
                                clockwise,
                                end: position(end),
                            },
                            PreparedMathPathCommand::Close => ScenePathCommand::Close,
                        });
                    }
                    SceneItem::Path(ScenePath {
                        commands: &[],
                        paint: paint(*fill, stroke.as_ref()),
                        start_marker: None,
                        end_marker: None,
                    })
                }
            };
            let item = match (item, clip) {
                (SceneItem::Path(path), Some(clip)) => SceneItem::ViewportPath { path, clip },
                (SceneItem::Rect(rect), Some(clip)) => SceneItem::ViewportRect { rect, clip },
                (item, _) => item,
            };
            items.push((item, start..commands.len()));
        }
        Ok(())
    }
}
