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
        SceneCircle, SceneColor, SceneEllipse, SceneFontFamily, SceneItem, ScenePaint, ScenePath,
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

#[derive(Default)]
pub(super) struct NodeItems<'a> {
    pub(super) foreground: Vec<SceneItem<'a>>,
    pub(super) depth: Vec<SceneItem<'a>>,
    foreground_paths: Vec<(usize, Range<usize>)>,
    depth_paths: Vec<(usize, Range<usize>)>,
    math: Vec<(usize, usize)>,
}

impl<'a> NodeItems<'a> {
    pub(super) fn bind(
        &mut self,
        nodes: &'a PreparedNodes<'_>,
        meter: &OperationWorkMeter,
    ) -> Result<()> {
        for (items, paths) in [
            (&mut self.foreground, &self.foreground_paths),
            (&mut self.depth, &self.depth_paths),
        ] {
            for (slot, range) in paths {
                meter.checkpoint(OperationPhase::Emit)?;
                items[*slot] = items[*slot].with_path_commands(&nodes.commands[range.clone()]);
            }
        }
        for &(start, label) in &self.math {
            let label = &nodes.math[label];
            for item in 0..label.len() {
                meter.checkpoint(OperationPhase::Emit)?;
                self.foreground[start + item] = label.item(item);
            }
        }
        Ok(())
    }
}

fn unbound_path(paint: ScenePaint) -> SceneItem<'static> {
    SceneItem::Path(ScenePath {
        commands: &[],
        paint,
        start_marker: None,
        end_marker: None,
    })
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
    geometries: &'a [FlowchartShapeGeometry],
    by_id: Option<FxHashMap<&'a str, usize>>,
    #[cfg(feature = "layout-shoal")]
    layout_slots: Option<Vec<Option<usize>>>,
    #[cfg(feature = "layout-shoal")]
    contacts: Vec<Option<ContactPaint>>,
    commands: Vec<ScenePathCommand>,
    math: Vec<super::text::MathLabel<'a>>,
    math_policy: NativeMathFallbackPolicy,
    math_work: Arc<OperationWorkMeter>,
    extents: Option<NodeExtents>,
    fill: Option<(&'a str, SceneColor)>,
    stroke: Option<(&'a str, SceneColor)>,
    compatibility_width: Option<f64>,
}

fn cached_color<'a>(
    cache: &mut Option<(&'a str, SceneColor)>,
    text: &'a str,
    meter: &OperationWorkMeter,
) -> Result<SceneColor> {
    if let Some((previous, color)) = *cache
        && previous == text
    {
        admit_token(text, meter)?;
        meter.checkpoint(OperationPhase::Emit)?;
        return Ok(color);
    }
    let color = resolved_color(text, meter)?;
    *cache = Some((text, color));
    Ok(color)
}

impl<'a> PreparedNodes<'a> {
    pub(super) fn new(
        ctx: &FlowchartRenderCtx<'a>,
        (count, flat_order): (usize, Option<&[&str]>),
        math_policy: NativeMathFallbackPolicy,
        math_work: &Arc<OperationWorkMeter>,
    ) -> Result<Self> {
        let geometries = ctx.layout.shape_geometries;
        ctx.work_meter.charge_emit_work(geometries.len())?;
        // Equal IDs in both orders also establish uniqueness through the layout's ID index.
        let dense = flat_order.is_some_and(|order| {
            order.len() == geometries.len()
                && ctx.layout.nodes.len() == geometries.len()
                && ctx.layout_nodes_by_id.len() == geometries.len()
                && geometries
                    .iter()
                    .zip(order)
                    .zip(ctx.layout.nodes)
                    .all(|((geometry, &id), node)| geometry.id == id && geometry.id == node.id)
        });
        let by_id = if dense {
            None
        } else {
            let mut slots = FxHashMap::default();
            slots
                .try_reserve(geometries.len())
                .map_err(|_| invalid("Flowchart compact shape index capacity"))?;
            for (slot, geometry) in geometries.iter().enumerate() {
                ctx.work_meter.checkpoint(OperationPhase::Emit)?;
                if slots.insert(geometry.id.as_str(), slot).is_some() {
                    return Err(invalid("duplicate Flowchart prepared shape geometry"));
                }
            }
            Some(slots)
        };
        ctx.work_meter.charge_emit_work(count)?;
        #[cfg(feature = "layout-shoal")]
        let (contacts, layout_slots) = if ctx.layout.route_contract.is_canonical_axis() {
            let mut contacts = Vec::new();
            reserve(&mut contacts, geometries.len())?;
            contacts.resize_with(geometries.len(), || None);
            let layout_slots = if let Some(by_id) = &by_id {
                let mut slots = Vec::new();
                reserve(&mut slots, ctx.layout.nodes.len())?;
                for node in ctx.layout.nodes {
                    ctx.work_meter.checkpoint(OperationPhase::Emit)?;
                    slots.push(by_id.get(node.id.as_str()).copied());
                }
                Some(slots)
            } else {
                None
            };
            (contacts, layout_slots)
        } else {
            (Vec::new(), None)
        };
        Ok(Self {
            geometries,
            by_id,
            #[cfg(feature = "layout-shoal")]
            layout_slots,
            #[cfg(feature = "layout-shoal")]
            contacts,
            commands: Vec::new(),
            math: Vec::new(),
            math_policy,
            math_work: Arc::clone(math_work),
            extents: None,
            fill: None,
            stroke: None,
            compatibility_width: None,
        })
    }

    pub(super) fn push<'scene>(
        &mut self,
        ctx: &FlowchartRenderCtx<'a>,
        (paint_slot, id, world_y): (usize, &str, f64),
        font: SceneTextStyle<'a>,
        shadows: HardShadows<'_>,
        (element_count, output): (&mut usize, &mut NodeItems<'scene>),
        has_interaction: bool,
    ) -> Result<NodeItemEnds>
    where
        'a: 'scene,
    {
        let meter = ctx.work_meter;
        meter.checkpoint(OperationPhase::Emit)?;
        let (shape, shape_name, label, label_type, math) = admit_node(ctx, id, has_interaction)?;
        let geometry_slot = match &self.by_id {
            Some(slots) => *slots
                .get(id)
                .ok_or_else(|| invalid("missing Flowchart prepared shape geometry"))?,
            None => paint_slot,
        };
        let geometry = &self.geometries[geometry_slot];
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
        let fill = cached_color(&mut self.fill, terminal.fill_color(compatibility), meter)?;
        let border = cached_color(
            &mut self.stroke,
            terminal.stroke_color(compatibility),
            meter,
        )?;
        let width = if compatibility.is_native() {
            f64::from(terminal.selection.stroke_width)
        } else if let Some(width) = self.compatibility_width {
            admit_token(&compatibility.stroke_width, meter)?;
            width
        } else {
            let width = css_width(&compatibility.stroke_width, meter)?;
            self.compatibility_width = Some(width);
            width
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
        reserve(&mut output.foreground, foreground)?;
        reserve(&mut output.depth, depth)?;

        #[cfg(feature = "layout-shoal")]
        if ctx.layout.route_contract.is_canonical_axis() {
            let stroke = if geometry.boundary.is_some() {
                surface.stroke
            } else {
                Some(detail)
            };
            self.contacts[geometry_slot] = Some(ContactPaint {
                width: stroke
                    .filter(|stroke| stroke.color.alpha > 0.0)
                    .map_or(0.0, |stroke| stroke.width),
                preserve_fixed_rectangle_port: matches!(
                    shape,
                    FlowchartShape::Process | FlowchartShape::RoundedRectangle
                ),
            });
        }
        if let Some(boundary) = &geometry.boundary {
            if casts_shadow {
                for (offset, silhouette) in shadows.layers() {
                    self.geometry(
                        boundary,
                        origin + offset,
                        silhouette,
                        (&mut output.depth, &mut output.depth_paths),
                        meter,
                    )?;
                }
            }
            self.geometry(
                boundary,
                origin,
                surface,
                (&mut output.foreground, &mut output.foreground_paths),
                meter,
            )?;
        }
        let mut math_label = math_label;
        for after_label in [false, true] {
            if after_label
                && let (Some(bounds), Some(math_label)) = (geometry.label_bounds, math_label.take())
            {
                let label_index = self.math.len();
                reserve(&mut output.math, 1)?;
                output.math.push((output.foreground.len(), label_index));
                output.foreground.resize(
                    output.foreground.len() + math_label.len(),
                    unbound_path(ScenePaint::default()),
                );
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
                    output.foreground.push(SceneItem::Text(SceneText {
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
                    }));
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
                        output.foreground.push(SceneItem::Text(SceneText {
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
                        }));
                        self.add_bounds(bounds.rect() + origin, 0.0);
                        continue;
                    }
                };
                self.geometry(
                    geometry,
                    origin,
                    paint,
                    (&mut output.foreground, &mut output.foreground_paths),
                    meter,
                )?;
            }
        }
        Ok(NodeItemEnds {
            foreground: output.foreground.len(),
            depth: output.depth.len(),
        })
    }

    fn geometry<'scene>(
        &mut self,
        boundary: &'a Boundary,
        origin: Vec2,
        paint: ScenePaint,
        (items, paths): (&mut Vec<SceneItem<'scene>>, &mut Vec<(usize, Range<usize>)>),
        meter: &OperationWorkMeter,
    ) -> Result<()>
    where
        'a: 'scene,
    {
        if let Boundary::Compound { parts } = boundary {
            for part in parts {
                self.geometry(part, origin, paint, (items, paths), meter)?;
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
        let mut path = |this: &mut Self, commands: &[Command]| -> Result<_> {
            reserve(paths, 1)?;
            let range = this.path(commands, origin)?;
            paths.push((items.len(), range));
            Ok(unbound_path(paint))
        };
        let item = match boundary {
            Boundary::Rect { rx, ry, .. } if rx == ry => SceneItem::Rect(SceneRect {
                bounds: scene_box(bounds),
                radius: *rx,
                paint,
            }),
            Boundary::Rect { bounds, rx, ry } => {
                path(self, &rectangle_commands(bounds.rect(), *rx, *ry))?
            }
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
            Boundary::Path { commands } => path(self, commands)?,
            Boundary::Compound { .. } => {
                unreachable!("compound geometry is expanded before lowering")
            }
        };
        items.push(item);
        Ok(())
    }

    fn path(&mut self, commands: &[Command], origin: Vec2) -> Result<Range<usize>> {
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
        Ok(start..self.commands.len())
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

    pub(super) fn extents(&self) -> Option<&NodeExtents> {
        self.extents.as_ref()
    }
}

fn admit_node<'a>(
    ctx: &FlowchartRenderCtx<'a>,
    id: &str,
    has_interaction: bool,
) -> Result<(FlowchartShape, &'a str, &'a str, &'a str, bool)> {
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
        || !matches!(label_type, "text" | "string" | "markdown")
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
    Ok((shape, shape_name, label, label_type, math))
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
            let geometry_slot = match &self.layout_slots {
                None => Some(index as usize),
                Some(slots) => slots[index as usize],
            }
            .ok_or_else(|| unsupported(ctx.work_meter, "flowchart-shoal-node-contour"))?;
            let geometry = &self.geometries[geometry_slot];
            let point = tip + to_layout - Vec2::new(layout.x, layout.y);
            let touches = |boundary: &Boundary, stroke_width: f64| -> Result<bool> {
                ctx.work_meter.charge_emit_work(boundary.work_units())?;
                Ok(boundary.touches(point, (stroke_width / 2.0).max(1e-6)))
            };
            let paint = self.contacts[geometry_slot]
                .as_ref()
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
