use kurbo::{Point, Rect, Vec2};
use merman_layout_shoal as shoal;
use merman_model::{
    OperationPhase,
    families::flowchart::{FlowEdgeMarker, FlowEdgeStroke, FlowchartModel},
    presentation::PresentationConfig,
};
use merman_render_core::{
    Error, LayoutPoint, Result,
    paint_scene::{
        PaintScene, SceneColor, SceneGroup, SceneItem, SceneLineJoin, SceneMarker,
        SceneMarkerOrient, SceneMarkerRef, SceneMarkerUnits, SceneMetadata, ScenePaint, ScenePath,
        ScenePathCommand, SceneRect, SceneRole, SceneStroke, SceneText, SceneTextAnchor,
        SceneTextBaseline, SceneTextStyle, SceneViewport,
    },
    resources::OperationWorkMeter,
    svg_css::SvgId,
};
use merman_theme_contract::v2::Color;

use crate::shape_geometry::{
    FlowchartDecorationPaint, FlowchartShapeBoundary, scene as shape_scene,
};
use shape_scene::scene_box;

use super::{Edge, Label, LabelMeasure, MARKER_SIZE, Node, invalid, unsupported};

#[allow(clippy::too_many_arguments)]
pub(super) fn project<T>(
    nodes: &[Node],
    edges: &[Edge<'_>],
    solved: &shoal::ArenaLayoutGeometry,
    measure: &LabelMeasure<'_>,
    config: &PresentationConfig,
    model: &FlowchartModel,
    canvas: Option<Color>,
    padding: f64,
    meter: &OperationWorkMeter,
    visit: impl FnOnce(&PaintScene<'_>) -> Result<T>,
) -> Result<T> {
    meter.checkpoint(OperationPhase::Emit)?;
    let color = |key: &str, fallback: Color| -> Result<SceneColor> {
        let Some(value) = config.get_str(key) else {
            return Ok(rgba(fallback));
        };
        meter.charge_emit_work(1 + value.len().div_ceil(32))?;
        merman_model::css_color::parse(value)
            .map(|color| color.rgba)
            .ok_or_else(|| unsupported("flowchart-color"))
    };
    let node_fill = color("themeVariables.mainBkg", Color::rgb(236, 236, 255))?;
    let node_stroke = SceneStroke {
        line_join: SceneLineJoin::Round,
        ..SceneStroke::new(
            color("themeVariables.nodeBorder", Color::rgb(147, 112, 219))?,
            1.0,
        )
    };
    let edge_ink = color("themeVariables.lineColor", Color::rgb(51, 51, 51))?;
    let caption_fill = color(
        "themeVariables.edgeLabelBackground",
        Color::rgb(232, 232, 232),
    )?;
    let fonts: Vec<_> = measure.families().collect();
    let text = measure.scene_style(
        &fonts,
        color("themeVariables.nodeTextColor", Color::rgb(51, 51, 51))?,
    );
    let markers = [point_marker(edge_ink)];
    let node_paint = ScenePaint {
        fill: Some(node_fill),
        stroke: Some(node_stroke),
    };
    let mut bodies = Vec::new();
    reserve(&mut bodies, nodes.len())?;
    for (node, rect) in nodes.iter().zip(&solved.geometry.nodes) {
        meter.charge_emit_work(1 + node.body.decorations.len())?;
        let offset = point(rect.center()).to_vec2();
        let mut parts = Vec::new();
        reserve(&mut parts, 1 + node.body.decorations.len())?;
        if let Some(boundary) = &node.body.boundary {
            parts.push(Shape::lower(boundary, node_paint, offset, meter)?);
        }
        for part in &node.body.decorations {
            let (geometry, paint) = match &part.paint {
                FlowchartDecorationPaint::Layer { geometry } => (geometry, node_paint),
                FlowchartDecorationPaint::Stroke {
                    geometry,
                    width,
                    dash,
                    opacity,
                } => {
                    let mut stroke = SceneStroke {
                        width: width.unwrap_or(node_stroke.width),
                        dash: *dash,
                        ..node_stroke
                    };
                    stroke.color.alpha *= opacity.unwrap_or(1.0);
                    (
                        geometry,
                        ScenePaint {
                            fill: None,
                            stroke: Some(stroke),
                        },
                    )
                }
                _ => return Err(invalid("unexpected classic Flowchart decoration")),
            };
            parts.push(Shape::lower(geometry, paint, offset, meter)?);
        }
        bodies.push(parts);
    }

    let mut routes = Vec::new();
    reserve(&mut routes, edges.len())?;
    for (edge, route) in edges.iter().zip(&solved.geometry.edges) {
        let knots = solved
            .routes
            .get(route.points.clone())
            .ok_or_else(|| invalid("missing Flowchart route"))?;
        if knots.len() < 2 {
            return Err(invalid("empty Flowchart route"));
        }
        meter.charge_emit_work(knots.len())?;
        let mut commands = Vec::new();
        reserve(&mut commands, knots.len())?;
        for (index, &point) in knots.iter().enumerate() {
            if index.is_multiple_of(128) {
                meter.checkpoint(OperationPhase::Emit)?;
            }
            let endpoint = if index == 0 {
                Some((edge.endpoints[0], route.ports.0))
            } else if index == knots.len() - 1 {
                Some((edge.endpoints[1], route.ports.1))
            } else {
                None
            };
            let point = endpoint
                .and_then(|(slot, side)| {
                    let center = solved.geometry.nodes[slot].center();
                    nodes[slot].profile.try_contact(
                        &LayoutPoint {
                            x: center.x,
                            y: center.y,
                        },
                        side,
                        point,
                    )
                })
                .unwrap_or(point);
            let at = [point.x, point.y];
            commands.push(if index == 0 {
                ScenePathCommand::MoveTo(at)
            } else {
                ScenePathCommand::LineTo(at)
            });
        }
        routes.push(commands);
    }

    let mut items = Vec::new();
    let cap = nodes.len().saturating_add(edges.len().saturating_mul(2));
    reserve(&mut items, cap)?;
    for (edge, route) in edges.iter().zip(&routes) {
        let marker = |marker| (marker == FlowEdgeMarker::Point).then_some(SceneMarkerRef(0));
        let paint = ScenePaint {
            fill: None,
            stroke: Some(SceneStroke {
                dash: (edge.source.stroke_kind == FlowEdgeStroke::Dotted).then_some([2.0, 2.0]),
                line_join: SceneLineJoin::Round,
                ..SceneStroke::new(edge_ink, edge.shaft_width)
            }),
        };
        items.push((
            SceneRole::Edge,
            SvgId::new(&edge.source.id),
            vec![SceneItem::Path(ScenePath {
                commands: route,
                paint,
                start_marker: marker(edge.source.start_marker),
                end_marker: marker(edge.source.end_marker),
            })],
        ));
    }
    for (edge, route) in edges.iter().zip(&solved.geometry.edges) {
        if let Some(label) = &edge.label {
            let center = route
                .label_center
                .ok_or_else(|| invalid("missing Flowchart caption position"))?;
            let mut caption = Vec::new();
            let center = point(center);
            let rect =
                Rect::from_center_size(center, (label.metrics.width + 4.0, label.metrics.height));
            reserve(&mut caption, 1 + label.lines.len())?;
            caption.push(SceneItem::Rect(SceneRect {
                bounds: scene_box(rect),
                radius: 0.0,
                paint: ScenePaint {
                    fill: Some(caption_fill),
                    stroke: None,
                },
            }));
            push_rows(&mut caption, label, center, text, meter)?;
            items.push((SceneRole::EdgeLabel, None, caption));
        }
    }
    for ((node, parts), rect) in nodes.iter().zip(&bodies).zip(&solved.geometry.nodes) {
        let mut painted = Vec::new();
        reserve(
            &mut painted,
            parts.len().saturating_add(node.label.lines.len()),
        )?;
        painted.extend(parts.iter().map(Shape::as_item));
        if let Some(local) = node.body.label_bounds {
            push_rows(
                &mut painted,
                &node.label,
                point(rect.center()) + local.rect().center().to_vec2(),
                text,
                meter,
            )?;
        }
        items.push((SceneRole::Node, SvgId::new(&node.body.id), painted));
    }
    let mut groups = Vec::new();
    reserve(&mut groups, items.len())?;
    groups.extend(items.iter().map(|(role, id, items)| SceneGroup {
        id: *id,
        role: *role,
        effects: None,
        interaction: None,
        items,
    }));
    let outset = edges
        .iter()
        .fold(0.5_f64, |margin, edge| margin.max(edge.shaft_width / 2.0));
    let bounds = Rect::from_origin_size(
        Point::ORIGIN,
        (solved.geometry.bounds.width, solved.geometry.bounds.height),
    )
    .inflate(padding + outset, padding + outset);
    visit(&PaintScene {
        viewport: SceneViewport {
            view_box: scene_box(bounds),
            width: bounds.width(),
            height: bounds.height(),
            canvas: canvas.map(rgba),
        },
        metadata: SceneMetadata {
            title: model.acc_title.as_deref(),
            description: model.acc_descr.as_deref(),
        },
        markers: if edges.iter().any(|edge| {
            edge.source.start_marker == FlowEdgeMarker::Point
                || edge.source.end_marker == FlowEdgeMarker::Point
        }) {
            &markers
        } else {
            &[]
        },
        groups: &groups,
    })
}

fn push_rows<'a>(
    items: &mut Vec<SceneItem<'a>>,
    label: &'a Label,
    center: Point,
    style: SceneTextStyle<'a>,
    meter: &OperationWorkMeter,
) -> Result<()> {
    for row in &label.lines {
        meter.charge_emit_work(1 + row.text.len().div_ceil(32))?;
        let y = center.y + row.y;
        items.push(SceneItem::Text(SceneText {
            text: &row.text,
            position: [center.x, y],
            dy: 0.0,
            anchor: SceneTextAnchor::Middle,
            baseline: SceneTextBaseline::Central,
            style,
            reserved_bounds: Some(scene_box(Rect::from_center_size(
                (center.x, y),
                (row.width, row.height),
            ))),
        }));
    }
    Ok(())
}

struct Shape<'a> {
    item: SceneItem<'a>,
    path: Vec<ScenePathCommand>,
}

impl<'a> Shape<'a> {
    fn lower(
        boundary: &'a FlowchartShapeBoundary,
        paint: ScenePaint,
        offset: Vec2,
        meter: &OperationWorkMeter,
    ) -> Result<Self> {
        if matches!(boundary, FlowchartShapeBoundary::Compound { .. }) {
            return Err(invalid("unexpected compound classic Flowchart shape"));
        }
        let bounds = boundary
            .bounds()
            .ok_or_else(|| invalid("invalid classic Flowchart bounds"))?
            + offset;
        let mut path = Vec::new();
        let item = shape_scene::item(boundary, offset, bounds, paint, |commands| {
            meter.charge_emit_work(commands.len())?;
            shape_scene::append_commands(&mut path, commands, offset)?;
            Ok(shape_scene::unbound_path(paint))
        })?;
        Ok(Self { item, path })
    }

    fn as_item(&self) -> SceneItem<'_> {
        self.item.with_path_commands(&self.path)
    }
}

fn reserve<T>(values: &mut Vec<T>, additional: usize) -> Result<()> {
    values
        .try_reserve(additional)
        .map_err(|_| Error::LayoutAllocationFailed {
            backend: "Flowchart scene",
        })
}

fn point(point: shoal::Point) -> Point {
    Point::new(point.x, point.y)
}

fn rgba(color: Color) -> SceneColor {
    let [red, green, blue, alpha] = color.channels().map(f64::from);
    SceneColor {
        red,
        green,
        blue,
        alpha: alpha / 255.0,
    }
}

pub(super) fn shaft_width(style: FlowEdgeStroke) -> f64 {
    if style == FlowEdgeStroke::Thick {
        3.5
    } else {
        2.0
    }
}

fn point_marker(ink: SceneColor) -> SceneMarker<'static> {
    const COMMANDS: &[ScenePathCommand] = &[
        ScenePathCommand::MoveTo([0.0, 0.0]),
        ScenePathCommand::LineTo([MARKER_SIZE, MARKER_SIZE / 2.0]),
        ScenePathCommand::LineTo([0.0, MARKER_SIZE]),
        ScenePathCommand::Close,
    ];
    SceneMarker {
        view_box: None,
        reference: [MARKER_SIZE, MARKER_SIZE / 2.0],
        width: MARKER_SIZE,
        height: MARKER_SIZE,
        units: SceneMarkerUnits::UserSpaceOnUse,
        orient: SceneMarkerOrient::AutoStartReverse,
        round_stroke: false,
        commands: COMMANDS,
        paint: ScenePaint {
            fill: Some(ink),
            stroke: None,
        },
        extra_parts: &[],
        overflow_visible: Some(true),
    }
}
