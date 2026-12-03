use std::ops::Range;
use std::sync::Arc;

#[cfg(feature = "layout-shoal")]
use kurbo::Point;
use kurbo::{Rect, Vec2};
use merman_model::OperationPhase;
use merman_render_core::{
    Result,
    math::{NativeMathFallbackPolicy, contains_delimited_math},
    mermaid_style::parse_style_declaration,
    paint_scene::{
        SceneCircle, SceneEllipse, SceneFontFamily, SceneItem, ScenePaint, ScenePath,
        ScenePathCommand, ScenePolygon, SceneRect, SceneStroke, SceneText, SceneTextAnchor,
        SceneTextBaseline, SceneTextStyle,
    },
    resources::OperationWorkMeter,
    text::{GenericFontFamily, svg_label::SVG_SOURCE_WORD_LINE_HEIGHT_EM},
    theme_svg::elevation::HardShadows,
};
use rustc_hash::FxHashMap;

use crate::{
    bpmn,
    node_geometry::flowchart_node_svg_width_mode,
    shape_geometry::{
        FlowchartDecorationPaint as Decoration, FlowchartShapeBoundary as Boundary,
        FlowchartShapeCommand as Command, FlowchartShapeGeometry, ShapeCoverage, coverage,
        details::CONSOLE_FONT_SIZE, rectangle_commands,
    },
    shapes::FlowchartShape,
    svg_label::{FlowchartSvgLabelRenderPlan, markdown_matches_non_markdown_svg_source},
};

use super::{
    FlowchartRenderCtx, SVG_DEFAULT_MITER_LIMIT, admit_token, css_width, invalid,
    layers::NodeItemEnds, reserve, resolved_color, scene_box, unsupported,
};

enum Part<'a> {
    Item(SceneItem<'a>),
    Path(Range<usize>, ScenePaint),
    Math(usize, usize),
}

impl<'a> Part<'a> {
    fn item<'scene>(
        &'scene self,
        commands: &'scene [ScenePathCommand],
        math: &'scene [super::text::MathLabel<'a>],
    ) -> SceneItem<'scene> {
        match self {
            Self::Item(item) => *item,
            Self::Math(label, item) => math[*label].item(*item),
            Self::Path(range, paint) => SceneItem::Path(ScenePath {
                commands: &commands[range.clone()],
                paint: *paint,
                start_marker: None,
                end_marker: None,
            }),
        }
    }
}

pub(super) struct NodeExtents {
    pub(super) geometry: Rect,
    pub(super) strokes: Rect,
}

#[cfg(feature = "layout-shoal")]
struct ContactPaint {
    width: f64,
    preserve_fixed_rectangle_port: bool,
}

pub(super) struct PreparedNodes<'a> {
    by_id: FxHashMap<&'a str, &'a FlowchartShapeGeometry>,
    #[cfg(feature = "layout-shoal")]
    contacts: FxHashMap<&'a str, ContactPaint>,
    foreground: Vec<Part<'a>>,
    depth: Vec<Part<'a>>,
    commands: Vec<ScenePathCommand>,
    math: Vec<super::text::MathLabel<'a>>,
    math_policy: NativeMathFallbackPolicy,
    math_work: Arc<OperationWorkMeter>,
    ends: Vec<NodeItemEnds>,
    extents: Option<NodeExtents>,
}

impl<'a> PreparedNodes<'a> {
    pub(super) fn new(
        ctx: &FlowchartRenderCtx<'a>,
        count: usize,
        math_policy: NativeMathFallbackPolicy,
        math_work: &Arc<OperationWorkMeter>,
    ) -> Result<Self> {
        let geometries = ctx.layout.shape_geometries;
        ctx.work_meter.charge_emit_work(geometries.len())?;
        let mut by_id = FxHashMap::default();
        by_id
            .try_reserve(geometries.len())
            .map_err(|_| invalid("Flowchart compact shape index capacity"))?;
        for geometry in geometries {
            ctx.work_meter.checkpoint(OperationPhase::Emit)?;
            if by_id.insert(geometry.id.as_str(), geometry).is_some() {
                return Err(invalid("duplicate Flowchart prepared shape geometry"));
            }
        }
        ctx.work_meter.charge_emit_work(count)?;
        let mut ends = Vec::new();
        reserve(&mut ends, count)?;
        #[cfg(feature = "layout-shoal")]
        let contacts = if ctx.layout.route_contract.is_canonical_axis() {
            let mut contacts = FxHashMap::default();
            contacts
                .try_reserve(count)
                .map_err(|_| invalid("Flowchart compact stroke index capacity"))?;
            contacts
        } else {
            FxHashMap::default()
        };
        Ok(Self {
            by_id,
            #[cfg(feature = "layout-shoal")]
            contacts,
            ends,
            foreground: Vec::new(),
            depth: Vec::new(),
            commands: Vec::new(),
            math: Vec::new(),
            math_policy,
            math_work: Arc::clone(math_work),
            extents: None,
        })
    }

    pub(super) fn push(
        &mut self,
        ctx: &FlowchartRenderCtx<'a>,
        (id, world_y): (&str, f64),
        font: SceneTextStyle<'a>,
        shadows: HardShadows<'_>,
        element_count: &mut usize,
        has_interaction: bool,
    ) -> Result<()> {
        let meter = ctx.work_meter;
        meter.checkpoint(OperationPhase::Emit)?;
        let (shape, shape_name, label, label_type) = admit_node(ctx, id, has_interaction)?;
        let geometry = *self
            .by_id
            .get(id)
            .ok_or_else(|| invalid("missing Flowchart prepared shape geometry"))?;
        if matches!(
            shape,
            FlowchartShape::Process | FlowchartShape::RoundedRectangle
        ) && geometry.boundary.is_none()
        {
            return Err(unsupported(meter, "flowchart-rectangle-radius"));
        }
        let terminal = ctx
            .prepared_nodes
            .node(id)
            .ok_or_else(|| invalid("missing Flowchart terminal node style"))?;
        let allocated = geometry.allocated;
        let origin = Vec2::new(allocated.x + ctx.tx, allocated.y + ctx.ty + world_y);
        if ![origin.x, origin.y, allocated.width, allocated.height]
            .into_iter()
            .all(f64::is_finite)
            || allocated.width < 0.0
            || allocated.height < 0.0
        {
            return Err(unsupported(meter, "flowchart-node-geometry"));
        }

        let math = contains_delimited_math(label);
        let owner = ctx
            .svg_label_sidecar
            .and_then(|sidecar| sidecar.node_owner(id, false));
        let text_fill = match terminal.selection.native_label_color.as_deref() {
            Some(color) if geometry.label_bounds.is_some() && !label.is_empty() => {
                resolved_color(color, meter)?
            }
            _ => font.fill,
        };
        let math_label = if math && let Some(bounds) = geometry.label_bounds {
            Some(super::text::MathLabel::prepare(
                ctx,
                owner,
                label,
                scene_box(bounds.rect() + origin),
                SceneTextAnchor::Middle,
                SceneTextStyle {
                    fill: text_fill,
                    ..font
                },
                (self.math_policy, &self.math_work),
            )?)
        } else {
            None
        };
        let label_plan =
            (!math && !label.is_empty() && geometry.label_bounds.is_some()).then(|| {
                FlowchartSvgLabelRenderPlan::new(
                    ctx.svg_label_sidecar,
                    owner,
                    label,
                    ctx.measurer,
                    terminal.source_text_style.as_ref(),
                    Some(bpmn::wrapping_width(Some(shape_name), ctx.wrapping_width)),
                    true,
                    flowchart_node_svg_width_mode(
                        label,
                        label_type,
                        ctx.node_wrap_mode,
                        shape_name,
                    ),
                )
            });
        let wrapped = label_plan
            .as_ref()
            .map(FlowchartSvgLabelRenderPlan::wrapped_lines);
        if let Some(wrapped) = &wrapped
            && (wrapped.is_empty()
                || wrapped.iter().any(Vec::is_empty)
                || !wrapped
                    .iter()
                    .flatten()
                    .flat_map(|word| word.split(' '))
                    .eq(label.split(' ')))
        {
            return Err(unsupported(meter, "flowchart-literal-label"));
        }
        let compatibility = ctx.compatibility;
        let fill = resolved_color(terminal.fill_color(compatibility), meter)?;
        let border = resolved_color(terminal.stroke_color(compatibility), meter)?;
        let width = if compatibility.is_native() {
            f64::from(terminal.selection.stroke_width)
        } else {
            css_width(&compatibility.stroke_width, meter)?
        };
        let outline = SceneStroke::new(border, width);
        let mut surface = ScenePaint {
            fill: Some(fill),
            stroke: Some(outline),
        };
        let mut detail = outline;
        let mut accent = border;
        match shape {
            FlowchartShape::Anchor
            | FlowchartShape::SmallCircle
            | FlowchartShape::ForkJoin
            | FlowchartShape::FramedCircle => {
                let line = resolved_color(&compatibility.line_color, meter)?;
                match shape {
                    FlowchartShape::Anchor | FlowchartShape::SmallCircle => {
                        surface.fill = Some(line);
                        surface.stroke = None;
                    }
                    FlowchartShape::ForkJoin => {
                        surface.fill = Some(line);
                        surface.stroke = Some(SceneStroke {
                            color: line,
                            ..outline
                        });
                    }
                    _ => {
                        surface.stroke = Some(SceneStroke {
                            color: line,
                            width: 2.0,
                            ..outline
                        });
                        accent = resolved_color(&compatibility.state_inner_fill, meter)?;
                    }
                }
            }
            FlowchartShape::FilledCircle if terminal.selection.junction_style.is_some() => {
                surface.fill = Some(border)
            }
            FlowchartShape::Datastore => surface.stroke = None,
            FlowchartShape::Note => {
                surface.fill = Some(resolved_color(&compatibility.note_fill, meter)?);
                surface.stroke = Some(SceneStroke {
                    color: resolved_color(&compatibility.note_stroke, meter)?,
                    ..outline
                });
            }
            FlowchartShape::CollapsedGroup => {
                let agentflow = ctx.diagram_type == "agentflow";
                detail.color = resolved_color(
                    if agentflow {
                        &compatibility.collapsed_agentflow_stroke
                    } else {
                        &compatibility.cluster_border
                    },
                    meter,
                )?;
                accent = detail.color;
                surface = ScenePaint {
                    fill: if agentflow {
                        None
                    } else {
                        Some(resolved_color(&compatibility.cluster_bkg, meter)?)
                    },
                    stroke: Some(SceneStroke {
                        width: if agentflow { 0.75 } else { width },
                        ..detail
                    }),
                };
            }
            FlowchartShape::Bpmn(kind) => {
                if let Some((_, width)) = kind.event_rings() {
                    surface.stroke = Some(SceneStroke { width, ..outline });
                }
            }
            _ => {}
        }

        let body_count = geometry.boundary.as_ref().map_or(0, Boundary::part_count);
        let decoration_count = geometry
            .decorations
            .iter()
            .map(|decoration| match &decoration.paint {
                Decoration::Fill { geometry }
                | Decoration::Layer { geometry }
                | Decoration::Stroke { geometry, .. } => geometry.part_count(),
                Decoration::Glyph { .. } => 1,
            })
            .sum::<usize>();
        let foreground = body_count
            + decoration_count
            + wrapped.as_ref().map_or(0, |rows| rows.len())
            + math_label.as_ref().map_or(0, super::text::MathLabel::len);
        let casts_shadow = surface.fill.is_some();
        let depth = if casts_shadow {
            body_count
                .checked_mul(shadows.layer_count())
                .ok_or_else(|| meter.arithmetic_overflow())?
        } else {
            0
        };
        *element_count = element_count
            .checked_add(foreground)
            .and_then(|count| count.checked_add(depth))
            .ok_or_else(|| meter.arithmetic_overflow())?;
        meter.preflight_svg_element_count(*element_count, OperationPhase::Emit)?;
        meter.charge_emit_work(foreground + depth)?;
        reserve(&mut self.foreground, foreground)?;
        reserve(&mut self.depth, depth)?;

        #[cfg(feature = "layout-shoal")]
        if ctx.layout.route_contract.is_canonical_axis() {
            let stroke = if geometry.boundary.is_some() {
                surface.stroke
            } else {
                Some(detail)
            };
            self.contacts.insert(
                geometry.id.as_str(),
                ContactPaint {
                    width: stroke
                        .filter(|stroke| stroke.color.alpha > 0.0)
                        .map_or(0.0, |stroke| stroke.width),
                    preserve_fixed_rectangle_port: matches!(
                        shape,
                        FlowchartShape::Process | FlowchartShape::RoundedRectangle
                    ),
                },
            );
        }
        if let Some(boundary) = &geometry.boundary {
            if casts_shadow {
                for (offset, silhouette) in shadows.layers() {
                    self.geometry(boundary, origin + offset, silhouette, true, meter)?;
                }
            }
            self.geometry(boundary, origin, surface, false, meter)?;
        }
        let mut math_label = math_label;
        for after_label in [false, true] {
            if after_label
                && let (Some(bounds), Some(math_label)) = (geometry.label_bounds, math_label.take())
            {
                let label_index = self.math.len();
                self.foreground
                    .extend((0..math_label.len()).map(|item| Part::Math(label_index, item)));
                self.math.push(math_label);
                self.add_bounds(bounds.rect() + origin, 0.0);
            }
            if after_label
                && let (Some(bounds), Some(wrapped)) = (geometry.label_bounds, wrapped.as_ref())
            {
                let mut start = 0;
                for (index, words) in wrapped.iter().enumerate() {
                    meter.checkpoint(OperationPhase::Emit)?;
                    let end = start + words.iter().map(|word| word.len() + 1).sum::<usize>() - 1;
                    self.foreground.push(Part::Item(SceneItem::Text(SceneText {
                        text: &label[start..end],
                        position: [
                            origin.x + (bounds.x + bounds.width / 2.0),
                            origin.y
                                + bounds.y
                                + index as f64 * font.size * SVG_SOURCE_WORD_LINE_HEIGHT_EM,
                        ],
                        dy: font.size,
                        anchor: SceneTextAnchor::Middle,
                        baseline: SceneTextBaseline::Alphabetic,
                        reserved_bounds: Some(super::scene_box(bounds.rect() + origin)),
                        style: SceneTextStyle {
                            fill: text_fill,
                            ..font
                        },
                    })));
                    start = end + 1;
                }
                self.add_bounds(bounds.rect() + origin, 0.0);
            }
            for decoration in geometry
                .decorations
                .iter()
                .filter(|part| part.after_label == after_label)
            {
                let (geometry, paint) = match &decoration.paint {
                    Decoration::Stroke {
                        geometry,
                        width,
                        dash,
                        opacity,
                    } => {
                        let mut stroke = SceneStroke {
                            width: width.unwrap_or(detail.width),
                            dash: *dash,
                            ..detail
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
                    Decoration::Fill { geometry } => (
                        geometry,
                        ScenePaint {
                            fill: Some(accent),
                            stroke: None,
                        },
                    ),
                    Decoration::Layer { geometry } => (geometry, surface),
                    Decoration::Glyph {
                        text,
                        position,
                        bounds,
                    } => {
                        self.foreground.push(Part::Item(SceneItem::Text(SceneText {
                            text,
                            position: [origin.x + position[0], origin.y + position[1]],
                            dy: 0.0,
                            anchor: SceneTextAnchor::Start,
                            baseline: SceneTextBaseline::Alphabetic,
                            reserved_bounds: Some(super::scene_box(bounds.rect() + origin)),
                            style: SceneTextStyle {
                                families: &[SceneFontFamily::Generic(GenericFontFamily::Monospace)],
                                size: CONSOLE_FONT_SIZE,
                                weight: Some(700),
                                fill: accent,
                                ..font
                            },
                        })));
                        self.add_bounds(bounds.rect() + origin, 0.0);
                        continue;
                    }
                };
                self.geometry(geometry, origin, paint, false, meter)?;
            }
        }
        self.ends.push(NodeItemEnds {
            foreground: self.foreground.len(),
            depth: self.depth.len(),
        });
        Ok(())
    }

    fn geometry(
        &mut self,
        boundary: &'a Boundary,
        origin: Vec2,
        paint: ScenePaint,
        shadow: bool,
        meter: &OperationWorkMeter,
    ) -> Result<()> {
        if let Boundary::Compound { parts } = boundary {
            for part in parts {
                self.geometry(part, origin, paint, shadow, meter)?;
            }
            return Ok(());
        }
        meter.charge_emit_work(boundary.work_units())?;
        let bounds = boundary
            .bounds()
            .filter(|bounds| bounds.is_finite())
            .ok_or_else(|| unsupported(meter, "flowchart-node-geometry"))?
            + origin;
        let half_stroke = paint
            .stroke
            .filter(|stroke| stroke.color.alpha > 0.0)
            .map_or(0.0, |stroke| stroke.width / 2.0);
        let outset = if matches!(boundary, Boundary::Path { .. } | Boundary::Polygon { .. }) {
            SVG_DEFAULT_MITER_LIMIT * half_stroke
        } else {
            half_stroke
        };
        self.add_bounds(bounds, outset);
        let part = match boundary {
            Boundary::Rect { rx, ry, .. } if rx == ry => Part::Item(SceneItem::Rect(SceneRect {
                bounds: scene_box(bounds),
                radius: *rx,
                paint,
            })),
            Boundary::Rect { bounds, rx, ry } => {
                self.path(&rectangle_commands(bounds.rect(), *rx, *ry), origin, paint)?
            }
            Boundary::Circle { cx, cy, radius } => Part::Item(SceneItem::Circle(SceneCircle {
                center: [origin.x + cx, origin.y + cy],
                radius: *radius,
                paint,
            })),
            Boundary::Ellipse { cx, cy, rx, ry } => Part::Item(SceneItem::Ellipse(SceneEllipse {
                center: [origin.x + cx, origin.y + cy],
                radii: [*rx, *ry],
                paint,
            })),
            Boundary::Polygon { points } => Part::Item(SceneItem::Polygon(ScenePolygon {
                points,
                offset: [origin.x, origin.y],
                paint,
            })),
            Boundary::Path { commands } => self.path(commands, origin, paint)?,
            Boundary::Compound { .. } => {
                unreachable!("compound geometry is expanded before lowering")
            }
        };
        if shadow {
            &mut self.depth
        } else {
            &mut self.foreground
        }
        .push(part);
        Ok(())
    }

    fn path(&mut self, commands: &[Command], origin: Vec2, paint: ScenePaint) -> Result<Part<'a>> {
        reserve(&mut self.commands, commands.len())?;
        let start = self.commands.len();
        let at = |[x, y]: [f64; 2]| [x + origin.x, y + origin.y];
        self.commands
            .extend(commands.iter().map(|&command| match command {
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
        Ok(Part::Path(start..self.commands.len(), paint))
    }

    fn add_bounds(&mut self, geometry: Rect, outset: f64) {
        let strokes = geometry.inflate(outset, outset);
        if let Some(extents) = &mut self.extents {
            extents.geometry = extents.geometry.union(geometry);
            extents.strokes = extents.strokes.union(strokes);
        } else {
            self.extents = Some(NodeExtents { geometry, strokes });
        }
    }

    pub(super) fn foreground_count(&self) -> usize {
        self.foreground.len()
    }

    pub(super) fn shadow_count(&self) -> usize {
        self.depth.len()
    }

    pub(super) fn extents(&self) -> Option<&NodeExtents> {
        self.extents.as_ref()
    }

    pub(super) fn append_to<'scene>(
        &'scene self,
        foreground: &mut Vec<SceneItem<'scene>>,
        depth: &mut Vec<SceneItem<'scene>>,
        meter: &OperationWorkMeter,
        mut node_items_end: impl FnMut(NodeItemEnds),
    ) -> Result<()> {
        for (parts, items) in [(&self.foreground, foreground), (&self.depth, depth)] {
            for part in parts {
                meter.checkpoint(OperationPhase::Emit)?;
                items.push(part.item(&self.commands, &self.math));
            }
        }
        for &ends in &self.ends {
            meter.checkpoint(OperationPhase::Emit)?;
            node_items_end(ends);
        }
        Ok(())
    }
}

fn admit_node<'a>(
    ctx: &FlowchartRenderCtx<'a>,
    id: &str,
    has_interaction: bool,
) -> Result<(FlowchartShape, &'a str, &'a str, &'a str)> {
    let meter = ctx.work_meter;
    let rejected = || unsupported(meter, "flowchart-node-shape-style-or-interaction");
    let (shape_name, label, kind, classes, styles): (_, _, _, &[_], &[_]) =
        if ctx.is_subgraph_collapsed(id) {
            let subgraph = *ctx.subgraphs_by_id.get(id).ok_or_else(rejected)?;
            let index = ctx.subgraph_indices_by_id[id];
            let (classes, styles) = ctx.model.effective_subgraph_css(index, subgraph);
            (
                "collapsedGroup",
                ctx.model.subgraph_title_for_render(index, subgraph),
                subgraph.label_type.as_deref(),
                classes,
                styles,
            )
        } else {
            let node = *ctx.nodes_by_id.get(id).ok_or_else(rejected)?;
            if node.is_subgraph_anchor()
                || !has_interaction && (node.link.is_some() || node.link_target.is_some())
                || node.have_callback
                || node.icon.is_some()
                || node.img.is_some()
            {
                return Err(rejected());
            }
            (
                node.layout_shape.as_deref().unwrap_or("squareRect"),
                ctx.model.node_label_for_render(node).unwrap_or(&node.id),
                node.label_type.as_deref(),
                &node.classes,
                &node.styles,
            )
        };
    let shape = FlowchartShape::resolve(shape_name)
        .filter(|&shape| coverage(shape) == ShapeCoverage::CompactDrawable)
        .ok_or_else(rejected)?;
    let label_type = kind.unwrap_or("text");
    let math = contains_delimited_math(label);
    if classes
        .iter()
        .any(|class| !has_interaction || class != "clickable")
        || !(matches!(label_type, "text" | "markdown") || math && label_type == "string")
    {
        return Err(rejected());
    }
    for style in styles {
        admit_token(style, meter)?;
        if !matches!(
            shape,
            FlowchartShape::Process | FlowchartShape::RoundedRectangle
        ) || !parse_style_declaration(style).is_some_and(|declaration| {
            matches!(declaration.property(), "rx" | "ry")
                && declaration
                    .svg_number_or_px()
                    .is_some_and(|radius| radius.is_finite() && radius >= 0.0)
        }) {
            return Err(rejected());
        }
    }
    admit_token(label, meter)?;
    if !math
        && (label
        .chars()
        .any(|ch| (ch.is_whitespace() && ch != ' ') || ch.is_control() || matches!(ch, '<' | '>'))
        || merman_model::text::decoded_html_entity_matches(label).next().is_some()
        // Shape-data labels default to Markdown. Admit them if the SVG text projection is literal.
        || (label_type == "markdown" && !markdown_matches_non_markdown_svg_source(label)))
    {
        return Err(unsupported(meter, "flowchart-literal-label"));
    }
    Ok((shape, shape_name, label, label_type))
}

#[cfg(feature = "layout-shoal")]
impl PreparedNodes<'_> {
    pub(super) fn admit_shoal_contacts(
        &self,
        ctx: &FlowchartRenderCtx<'_>,
        axis: &crate::graph::AxisRoutes,
        key: crate::projection::FlowchartEdgeKey,
        tips: [Option<Point>; 2],
        to_layout: Vec2,
    ) -> Result<()> {
        use merman_render_core::route_types::{Axis, Endpoint, RoutePoint, Side};

        let Some(route) = axis
            .routes
            .get(key.semantic_index())
            .and_then(Option::as_ref)
        else {
            return Ok(());
        };
        for ((endpoint, side), tip) in [
            (route.endpoints.0, route.ports.0),
            (route.endpoints.1, route.ports.1),
        ]
        .into_iter()
        .zip(tips)
        {
            let (Endpoint::Node(index), Some(tip)) = (endpoint, tip) else {
                continue;
            };
            let layout = ctx
                .layout
                .nodes
                .get(index as usize)
                .ok_or_else(|| invalid("missing Flowchart canonical node"))?;
            let Some(geometry) = self.by_id.get(layout.id.as_str()) else {
                return Err(unsupported(ctx.work_meter, "flowchart-shoal-node-contour"));
            };
            let point = tip + to_layout - Vec2::new(layout.x, layout.y);
            let touches = |boundary: &Boundary, stroke_width: f64| -> Result<bool> {
                ctx.work_meter.charge_emit_work(boundary.work_units())?;
                Ok(boundary.touches(point, (stroke_width / 2.0).max(1e-6)))
            };
            let paint = self
                .contacts
                .get(layout.id.as_str())
                .ok_or_else(|| invalid("missing Flowchart compact node contact"))?;
            let attached = if let Some(boundary) = &geometry.boundary {
                if touches(boundary, paint.width)? {
                    true
                } else if paint.preserve_fixed_rectangle_port
                    && let Boundary::Rect { bounds, .. } = boundary
                {
                    let rect = bounds.rect();
                    let vertical = matches!(side, Side::Top | Side::Bottom);
                    let outside = if vertical {
                        point.x < rect.x0 || point.x > rect.x1
                    } else {
                        point.y < rect.y0 || point.y > rect.y1
                    };
                    outside
                        && axis.nodes[index as usize]
                            .try_contact(
                                &merman_render_core::LayoutPoint {
                                    x: layout.x,
                                    y: layout.y,
                                },
                                side,
                                RoutePoint::new(
                                    tip.x + to_layout.x,
                                    tip.y + to_layout.y,
                                    if vertical {
                                        Axis::Vertical
                                    } else {
                                        Axis::Horizontal
                                    },
                                ),
                            )
                            .is_none()
                } else {
                    false
                }
            } else if geometry.decorations.is_empty() {
                true
            } else {
                let mut attached = false;
                for decoration in &geometry.decorations {
                    if let Decoration::Stroke {
                        geometry, width, ..
                    } = &decoration.paint
                        && touches(geometry, width.unwrap_or(paint.width))?
                    {
                        attached = true;
                        break;
                    }
                }
                attached
            };
            if !attached {
                return Err(unsupported(ctx.work_meter, "flowchart-shoal-node-contour"));
            }
        }
        Ok(())
    }
}
