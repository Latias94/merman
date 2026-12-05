use kurbo::{Rect, Vec2};
use merman_render_core::{
    Result,
    paint_scene::{
        SceneBox, SceneCircle, SceneEllipse, SceneItem, ScenePaint, ScenePath, ScenePathCommand,
        ScenePolygon, SceneRect,
    },
};

use super::{
    FlowchartShapeBoundary as Boundary, FlowchartShapeCommand as Command,
    outline::rectangle_commands, reserve_geometry,
};

pub(crate) fn scene_box(rect: Rect) -> SceneBox {
    SceneBox {
        x: rect.x0,
        y: rect.y0,
        width: rect.width(),
        height: rect.height(),
    }
}

/// Lowers one bounded shape part. A caller expands compound parts in painter order.
pub(crate) fn item<'a>(
    boundary: &'a Boundary,
    origin: Vec2,
    bounds: Rect,
    paint: ScenePaint,
    mut path: impl FnMut(&[Command]) -> Result<SceneItem<'a>>,
) -> Result<SceneItem<'a>> {
    Ok(match boundary {
        Boundary::Rect { rx, ry, .. } if rx == ry => SceneItem::Rect(SceneRect {
            bounds: scene_box(bounds),
            radius: *rx,
            paint,
        }),
        Boundary::Rect { bounds, rx, ry } => path(&rectangle_commands(bounds.rect(), *rx, *ry))?,
        Boundary::Circle { cx, cy, radius } => SceneItem::Circle(SceneCircle {
            center: [origin.x + cx, origin.y + cy],
            radius: *radius,
            paint,
        }),
        Boundary::Ellipse { cx, cy, rx, ry } => SceneItem::Ellipse(SceneEllipse {
            center: [origin.x + cx, origin.y + cy],
            radii: [*rx, *ry],
            paint,
        }),
        Boundary::Polygon { points } => SceneItem::Polygon(ScenePolygon {
            points,
            offset: [origin.x, origin.y],
            paint,
        }),
        Boundary::Path { commands } => path(commands)?,
        Boundary::Compound { .. } => unreachable!("compound geometry is expanded before lowering"),
    })
}

pub(crate) fn append_commands(
    out: &mut Vec<ScenePathCommand>,
    commands: &[Command],
    origin: Vec2,
) -> Result<()> {
    reserve_geometry(out, commands.len())?;
    let at = |[x, y]: [f64; 2]| [x + origin.x, y + origin.y];
    out.extend(commands.iter().map(|&command| match command {
        Command::Move { to } => ScenePathCommand::MoveTo(at(to)),
        Command::Line { to } => ScenePathCommand::LineTo(at(to)),
        Command::Quad { control, to } => ScenePathCommand::QuadTo {
            control: at(control),
            end: at(to),
        },
        Command::Cubic {
            control1,
            control2,
            to,
        } => ScenePathCommand::CubicTo {
            control1: at(control1),
            control2: at(control2),
            end: at(to),
        },
        Command::Arc {
            rx,
            ry,
            x_axis_rotation_deg,
            large_arc,
            sweep,
            to,
        } => ScenePathCommand::ArcTo {
            radii: [rx, ry],
            x_axis_rotation_deg,
            large_arc,
            clockwise: sweep,
            end: at(to),
        },
        Command::Close => ScenePathCommand::Close,
    }));
    Ok(())
}

pub(crate) fn unbound_path(paint: ScenePaint) -> SceneItem<'static> {
    SceneItem::Path(ScenePath {
        commands: &[],
        paint,
        start_marker: None,
        end_marker: None,
    })
}
