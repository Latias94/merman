use merman_render_core::{
    mermaid_style::{CssFontSizeContext, parse_style_declaration, resolve_mermaid_font_size_px},
    paint_scene::{positioned::*, *},
    text::resolve_css_font_weight,
};
use svgtypes::PathSegment;

use super::*;

/// Projects the same ordered native chart nodes used by the Parity writer.
pub fn with_xychart_compact_scene<T>(
    layout: &XyChartDiagramLayout,
    model: &XyChartDiagramRenderModel,
    style: &XyChartStyle,
    context: &XyChartSvgContext<'_>,
    canvas: Option<SceneColor>,
    measurer: &dyn TextMeasurer,
    visit: impl FnOnce(&PaintScene<'_>) -> Result<T>,
) -> Result<T> {
    let meter = context.work_meter;
    if context
        .native_theme
        .is_some_and(|theme| theme.elevation != Elevation::Flat)
        && bar_surfaces(layout).next().is_some()
    {
        return Err(unsupported("XYChart bar elevation"));
    }
    meter.charge_emit_work(layout.drawables.len())?;
    for drawable in &layout.drawables {
        meter.charge_emit_work(match drawable {
            XyChartDrawableElem::Rect { data, .. } => data.len(),
            XyChartDrawableElem::Text { data, .. } => data.len(),
            XyChartDrawableElem::Path { data, .. } => data.len(),
        })?;
    }
    let (arena, bounds) = build_chart_nodes(layout, model, style, context, measurer)?;
    let css = style.typography.common_css();
    let root_size =
        resolve_mermaid_font_size_px(css.font_size_css(), CssFontSizeContext::uniform(16.0))
            .ok_or_else(|| unsupported("XYChart root font size"))?;
    let mut projection = Projection {
        groups: Vec::new(),
        last_coalesce: None,
        bounds,
        chart: rect(0.0, 0.0, layout.width, layout.height)?,
        family: css.font_family(),
        root_size,
        measurer,
        meter,
    };
    projection.children(&arena, 0, "")?;
    with_scene(
        &projection.groups,
        viewport(projection.bounds, &context.viewport, canvas)?,
        SceneMetadata {
            title: model.acc_title.as_deref(),
            description: model.acc_descr.as_deref(),
        },
        meter,
        visit,
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct CoalesceKey {
    clipped: bool,
}

struct Projection<'a, 'context> {
    groups: Vec<PositionedGroup<'a>>,
    last_coalesce: Option<(String, CoalesceKey)>,
    bounds: Rect,
    chart: Rect,
    family: &'a str,
    root_size: f64,
    measurer: &'context dyn TextMeasurer,
    meter: &'context OperationWorkMeter,
}

impl<'a> Projection<'a, '_> {
    fn children(&mut self, arena: &'a [Node<'a>], parent: usize, prefix: &str) -> Result<()> {
        let Node::Element(element) = &arena[parent] else {
            unreachable!("only chart groups own children");
        };
        for (ordinal, &child) in element.children.iter().enumerate() {
            self.meter.charge_emit_work(1)?;
            if let Node::Element(element) = &arena[child] {
                self.last_coalesce = None;
                let name = element
                    .attrs
                    .iter()
                    .find(|(key, _)| *key == "class")
                    .expect("chart groups have a class")
                    .1
                    .as_str();
                let path = if prefix.is_empty() {
                    name.to_owned()
                } else {
                    format!("{prefix}-{name}")
                };
                self.children(arena, child, &path)?;
                self.last_coalesce = None;
            } else {
                self.primitive(&arena[child], prefix, ordinal)?;
            }
        }
        Ok(())
    }

    fn primitive(&mut self, node: &'a Node<'a>, prefix: &str, ordinal: usize) -> Result<()> {
        if let Node::Rectangle { data, .. } = node {
            let body = rect(data.x, data.y, data.width, data.height)?;
            // Missing and zero-valued bars have no painted rectangle in SVG.
            if body.width() == 0.0 || body.height() == 0.0 {
                return Ok(());
            }
        }
        let is_bg = matches!(node, Node::Background(_));
        let is_text = matches!(node, Node::Text { .. } | Node::BarLabel { .. });
        let is_rotated = matches!(node, Node::Text { data, .. } if data.rotation != 0.0);
        let is_plot = prefix.starts_with("plot-");
        let is_node = !is_bg && is_plot && !is_text;
        let role = if is_bg {
            SceneRole::Cluster
        } else if is_node {
            SceneRole::Node
        } else {
            SceneRole::Annotation
        };
        let clipped = !is_text && !is_bg;
        // Preserve per-element DrawList v1 group identity on data-series plot items while
        // coalescing repetitive non-plot chart chrome (axis ticks, labels, gridlines, legends).
        let coalesce_key = (!is_bg && !is_rotated && !is_plot).then_some(CoalesceKey { clipped });
        let reuse_group = coalesce_key.is_some_and(|key| {
            self.last_coalesce
                .as_ref()
                .is_some_and(|(last_prefix, last_key)| last_prefix == prefix && *last_key == key)
        });
        if !reuse_group {
            let id = if is_bg {
                "background".to_owned()
            } else if prefix.is_empty() {
                format!("item-{ordinal}")
            } else {
                format!("{prefix}-{ordinal}")
            };
            let mut group = PositionedGroup::new(id, role);
            // Keep the chart's original paint window even when an outside label extends the viewport.
            // The layout already clamps bars to the value domain. Text labels own their own bounds.
            if clipped {
                group.effects = Some(SceneGroupEffects {
                    clip: Some(scene_box(self.chart)),
                    ..Default::default()
                });
            }
            self.groups.push(group);
            self.last_coalesce = coalesce_key.map(|key| (prefix.to_owned(), key));
        }
        let group_index = self.groups.len() - 1;
        match node {
            Node::Element(_) => unreachable!("chart groups are visited recursively"),
            Node::Background(layout) => {
                self.groups[group_index].push(SceneItem::Rect(SceneRect {
                    bounds: scene_box(self.chart),
                    radius: 0.0,
                    paint: paint(&layout.background_color, "none", 0.0)?,
                }));
            }
            Node::Rectangle {
                data,
                outline,
                fill,
                radius,
                wireframe,
                ..
            } => {
                let body = rect(data.x, data.y, data.width, data.height)?;
                let mut paint = paint(fill, &data.stroke_fill, data.stroke_width)?;
                if *wireframe && let Some(fill) = &mut paint.fill {
                    fill.alpha *= 0.12;
                }
                if let Some(outline) = outline {
                    let commands = outline
                        .elements()
                        .iter()
                        .map(|element| match *element {
                            PathEl::MoveTo(p) => ScenePathCommand::MoveTo(point(p)),
                            PathEl::LineTo(p) => ScenePathCommand::LineTo(point(p)),
                            PathEl::QuadTo(control, end) => ScenePathCommand::QuadTo {
                                control: point(control),
                                end: point(end),
                            },
                            PathEl::CurveTo(a, b, end) => ScenePathCommand::CubicTo {
                                control1: point(a),
                                control2: point(b),
                                end: point(end),
                            },
                            PathEl::ClosePath => ScenePathCommand::Close,
                        })
                        .collect();
                    self.groups[group_index].path(commands, paint);
                } else {
                    self.groups[group_index].push(SceneItem::Rect(SceneRect {
                        bounds: scene_box(body),
                        radius: radius.max(0.0),
                        paint,
                    }));
                }
            }
            Node::Path { data, gridlines } => {
                let mut paint = paint(
                    data.fill.as_deref().unwrap_or("none"),
                    &data.stroke_fill,
                    if *gridlines { 0.8 } else { data.stroke_width },
                )?;
                if *gridlines && let Some(stroke) = &mut paint.stroke {
                    stroke.dash = Some([3.0, 3.0]);
                }
                let commands = path_commands(&data.path, self.meter)?;
                self.groups[group_index].path(commands, paint);
            }
            Node::LineMarker {
                center,
                fill,
                stroke,
            } => {
                self.groups[group_index].push(SceneItem::Circle(SceneCircle {
                    center: point(*center),
                    radius: 3.2,
                    paint: paint(fill, stroke, 1.8)?,
                }));
            }
            Node::Text {
                data,
                size,
                weight,
                family,
            } => {
                let size = size
                    .map(|size| resolve_xychart_label_font_size_px(size, self.root_size))
                    .transpose()?
                    .unwrap_or(data.font_size);
                let weight = weight
                    .map(|weight| {
                        resolve_css_font_weight(weight, 400)
                            .ok_or_else(|| unsupported("XYChart label font weight"))
                    })
                    .transpose()?;
                let style = LabelStyle {
                    family: family.unwrap_or(self.family),
                    size,
                    weight,
                    fill: ink(&data.fill)?,
                };
                self.label(
                    group_index,
                    &data.text,
                    Point::new(data.x, data.y),
                    data.rotation,
                    text_anchor(&data.horizontal_pos),
                    dominant_baseline(&data.vertical_pos),
                    style,
                )?;
            }
            Node::BarLabel {
                text,
                seat,
                fill,
                size,
            } => {
                let style = LabelStyle {
                    family: self.family,
                    size: *size,
                    weight: None,
                    fill: ink(fill)?,
                };
                self.label(
                    group_index,
                    text,
                    seat.at,
                    0.0,
                    seat.anchor,
                    seat.baseline,
                    style,
                )?;
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn label(
        &mut self,
        group_index: usize,
        text: &'a str,
        at: Point,
        degrees: f64,
        anchor: &str,
        baseline: &str,
        style: LabelStyle<'a>,
    ) -> Result<()> {
        self.meter.charge_emit_work(1 + text.len().div_ceil(32))?;
        let anchor = match anchor {
            "start" => SceneTextAnchor::Start,
            "end" => SceneTextAnchor::End,
            _ => SceneTextAnchor::Middle,
        };
        let baseline = match baseline {
            "middle" => LabelBaseline::Middle,
            "text-before-edge" => LabelBaseline::Top,
            "hanging" => LabelBaseline::Hanging,
            _ => LabelBaseline::Alphabetic,
        };
        let position = if degrees == 0.0 { at } else { Point::ORIGIN };
        if let Some(label) = label(text, position, anchor, baseline, style, self.measurer)? {
            let bounds = label.bounds();
            let bounds = if degrees == 0.0 {
                bounds
            } else {
                let (effects, transform) = rotation(at, degrees)?;
                self.groups[group_index].effects = Some(effects);
                transform.transform_rect_bbox(bounds)
            };
            self.bounds = self
                .bounds
                .union(bounds.inflate(BAR_LABEL_RASTER_OUTSET_PX, BAR_LABEL_RASTER_OUTSET_PX));
            self.groups[group_index].push_label(label);
        }
        Ok(())
    }
}

fn point(point: Point) -> [f64; 2] {
    [point.x, point.y]
}

fn resolve_xychart_label_font_size_px(size: &str, root_size: f64) -> Result<f64> {
    // XYChart layout (`typography.rs`) leaves root-relative (`rem`) font sizes unresolved and
    // falls back to `root_size` for layout measurement, whereas CSS resolves `rem` against the
    // document root. Decline Compact for root-relative declarations so Parity handles them.
    if parse_style_declaration(&format!("font-size:{size}"))
        .is_some_and(|declaration| declaration.analysis().depends_on_root_font_size())
    {
        return Err(unsupported("XYChart root-relative font size"));
    }
    resolve_mermaid_font_size_px(size, CssFontSizeContext::uniform(root_size))
        .ok_or_else(|| unsupported("XYChart label font size"))
}

/// The layout's path data consists of native line runs, axis segments and circular arcs.
/// Keep their geometry, including relative grid segments and arc commands, in v1 form.
fn path_commands(path: &str, meter: &OperationWorkMeter) -> Result<Vec<ScenePathCommand>> {
    meter.charge_emit_work(1 + path.len().div_ceil(32))?;
    let mut commands = Vec::new();
    let mut current = [0.0, 0.0];
    let mut start = current;
    for segment in svgtypes::PathParser::from(path) {
        meter.charge_emit_work(1)?;
        let segment = segment.map_err(|_| unsupported("XYChart path geometry"))?;
        let absolute = |abs: bool, x, y| {
            if abs {
                [x, y]
            } else {
                [current[0] + x, current[1] + y]
            }
        };
        let command = match segment {
            PathSegment::MoveTo { abs, x, y } => {
                current = absolute(abs, x, y);
                start = current;
                ScenePathCommand::MoveTo(current)
            }
            PathSegment::LineTo { abs, x, y } => {
                current = absolute(abs, x, y);
                ScenePathCommand::LineTo(current)
            }
            PathSegment::HorizontalLineTo { abs, x } => {
                current[0] = if abs { x } else { current[0] + x };
                ScenePathCommand::LineTo(current)
            }
            PathSegment::VerticalLineTo { abs, y } => {
                current[1] = if abs { y } else { current[1] + y };
                ScenePathCommand::LineTo(current)
            }
            PathSegment::EllipticalArc {
                abs,
                rx,
                ry,
                x_axis_rotation,
                large_arc,
                sweep,
                x,
                y,
            } => {
                current = absolute(abs, x, y);
                ScenePathCommand::ArcTo {
                    radii: [rx, ry],
                    x_axis_rotation_deg: x_axis_rotation,
                    large_arc,
                    clockwise: sweep,
                    end: current,
                }
            }
            PathSegment::ClosePath { .. } => {
                current = start;
                ScenePathCommand::Close
            }
            _ => return Err(unsupported("XYChart path command")),
        };
        if !current.into_iter().all(f64::is_finite) {
            return Err(unsupported("XYChart non-finite path geometry"));
        }
        commands.push(command);
    }
    Ok(commands)
}
