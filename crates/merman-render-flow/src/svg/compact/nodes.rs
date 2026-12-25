use std::ops::Range;
use std::sync::Arc;

#[cfg(feature = "layout-shoal-flat")]
use kurbo::Point;
use kurbo::{Rect, Vec2};
use merman_model::{OperationPhase, families::flowchart::FlowchartLabelSourceOwner};
use merman_render_core::{
    Result,
    math::{NativeMathFallbackPolicy, contains_delimited_math},
    paint_scene::{
        SceneColor, SceneFontFamily, SceneItem, ScenePaint, ScenePathCommand, SceneStroke,
        SceneText, SceneTextAnchor, SceneTextBaseline, SceneTextStyle,
    },
    resources::OperationWorkMeter,
    text::{
        GenericFontFamily, line_break::split_mermaid_common_br_lines,
        svg_label::SVG_SOURCE_WORD_LINE_HEIGHT_EM,
    },
    theme_svg::elevation::HardShadows,
};
use rustc_hash::FxHashMap;

use crate::{
    bpmn,
    compact_style::{CompactStyle, CompactStyles},
    node_geometry::flowchart_node_svg_width_mode,
    shape_geometry::{
        FlowchartDecorationPaint as Decoration, FlowchartShapeBoundary as Boundary,
        FlowchartShapeGeometry, ShapeCoverage, coverage, details::CONSOLE_FONT_SIZE,
        scene as shape_scene,
    },
    shapes::FlowchartShape,
    style::node::label_over_node_fill,
    svg::agentflow::{collapsed_palette_fill, collapsed_palette_label_ink, container_color_slot},
    svg_label::{FlowchartSvgLabelRenderPlan, markdown_matches_non_markdown_svg_source},
};

use super::{
    FlowchartRenderCtx, SVG_DEFAULT_MITER_LIMIT, admit_token, css_width, invalid,
    layers::NodeItemEnds, reserve, resolved_color, resolved_fill, scene_box, text::RetainedRows,
    unsupported,
};

#[derive(Default)]
pub(super) struct NodeItems<'a> {
    pub(super) foreground: Vec<SceneItem<'a>>,
    pub(super) depth: Vec<SceneItem<'a>>,
    foreground_paths: Vec<(usize, Range<usize>)>,
    depth_paths: Vec<(usize, Range<usize>)>,
    math: Vec<(usize, usize)>,
    retained_rows: Vec<(usize, usize)>,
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
        for &(start, label) in &self.retained_rows {
            for (slot, text) in self.foreground[start..]
                .iter_mut()
                .zip(nodes.rows[label].iter())
            {
                meter.checkpoint(OperationPhase::Emit)?;
                let SceneItem::Text(row) = slot else {
                    return Err(invalid("missing Flowchart compact text row"));
                };
                row.text = text;
            }
        }
        Ok(())
    }
}

pub(super) struct NodeExtents {
    pub(super) geometry: Rect,
    pub(super) strokes: Rect,
}

#[cfg(feature = "layout-shoal-flat")]
struct ContactPaint {
    width: f64,
    preserve_fixed_rectangle_port: bool,
}

pub(super) struct PreparedNodes<'a> {
    geometries: &'a [FlowchartShapeGeometry],
    by_id: Option<FxHashMap<&'a str, usize>>,
    dense_model_nodes: bool,
    #[cfg(feature = "layout-shoal-flat")]
    layout_slots: Option<Vec<Option<usize>>>,
    #[cfg(feature = "layout-shoal-flat")]
    contacts: Vec<Option<ContactPaint>>,
    commands: Vec<ScenePathCommand>,
    math: Vec<super::text::MathLabel<'a>>,
    rows: Vec<RetainedRows>,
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
        // Equal IDs in both orders also establish uniqueness through the layout's ID index or
        // the frozen RenderGraph node index when the compact flat fast path skips `layout_nodes_by_id`.
        let layout_ids_unique = ctx.layout_nodes_by_id.len() == geometries.len()
            || (ctx.layout_nodes_by_id.is_empty()
                && ctx.model.indexed_endpoints().is_some()
                && ctx.layout.nodes.len() == ctx.model.nodes.len()
                && ctx
                    .layout
                    .nodes
                    .iter()
                    .zip(&ctx.model.nodes)
                    .all(|(layout_node, model_node)| model_node.id == layout_node.id));
        let dense = flat_order.is_some_and(|order| {
            order.len() == geometries.len()
                && ctx.layout.nodes.len() == geometries.len()
                && layout_ids_unique
                && geometries
                    .iter()
                    .zip(order)
                    .zip(ctx.layout.nodes)
                    .all(|((geometry, &id), node)| geometry.id == id && geometry.id == node.id)
        });
        let dense_model_nodes = dense
            && ctx.subgraphs_by_id.is_empty()
            && ctx.model.indexed_endpoints().is_some()
            && ctx.model.nodes.len() == geometries.len()
            && geometries
                .iter()
                .zip(&ctx.model.nodes)
                .all(|(geometry, node)| node.id == geometry.id);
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
        #[cfg(feature = "layout-shoal-flat")]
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
            dense_model_nodes,
            #[cfg(feature = "layout-shoal-flat")]
            layout_slots,
            #[cfg(feature = "layout-shoal-flat")]
            contacts,
            commands: Vec::new(),
            math: Vec::new(),
            rows: Vec::new(),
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
        (font, shadows, styles): (SceneTextStyle<'a>, HardShadows<'_>, &CompactStyles<'_>),
        (element_count, output): (&mut usize, &mut NodeItems<'scene>),
        has_interaction: bool,
    ) -> Result<NodeItemEnds>
    where
        'a: 'scene,
    {
        let meter = ctx.work_meter;
        meter.checkpoint(OperationPhase::Emit)?;
        let geometry_slot = match &self.by_id {
            Some(slots) => *slots
                .get(id)
                .ok_or_else(|| invalid("missing Flowchart prepared shape geometry"))?,
            None => paint_slot,
        };
        let direct_node = self
            .dense_model_nodes
            .then(|| &ctx.model.nodes[geometry_slot]);
        let AdmittedNode {
            shape,
            shape_name,
            label,
            label_type,
            math,
            hard_breaks,
            style,
            palette_slot,
        } = admit_node(ctx, styles, id, direct_node, has_interaction)?;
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
            .node_at(geometry_slot, id)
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

        let owner = ctx.svg_label_sidecar.and_then(|sidecar| {
            if self.dense_model_nodes {
                sidecar.node_owner_for_dense_slot(
                    ctx.model.nodes.len(),
                    true,
                    geometry_slot,
                    id,
                    false,
                )
            } else {
                sidecar.node_owner(id, false)
            }
        });
        let agentflow = ctx.diagram_type == "agentflow";
        let collapsed = shape == FlowchartShape::CollapsedGroup;
        let native_label_color = terminal.selection.native_label_color.as_deref();
        let default_ink = native_label_color.unwrap_or(&ctx.compatibility.node_text_color);
        let adaptive_ink = if agentflow
            && ctx.layout.route_contract.is_canonical_axis()
            && label_over_node_fill(Some(shape))
        {
            terminal.authored_fill_label_ink(default_ink).or_else(|| {
                if !collapsed {
                    return None;
                }
                let fill = collapsed_palette_fill(ctx, terminal, palette_slot)?;
                collapsed_palette_label_ink(ctx, terminal, fill, default_ink)
            })
        } else {
            None
        };
        let text_fill = match (style.text_color(), adaptive_ink.or(native_label_color)) {
            (Some(color), _) => color,
            (None, Some(color)) if geometry.label_bounds.is_some() && !label.is_empty() => {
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
        let single_plain_row = (!hard_breaks)
            .then(|| {
                label_plan
                    .as_ref()
                    .and_then(FlowchartSvgLabelRenderPlan::plain_line)
                    .filter(|&plain| plain == label)
            })
            .flatten();
        let wrapped = if single_plain_row.is_some() {
            None
        } else {
            label_plan
                .as_ref()
                .map(FlowchartSvgLabelRenderPlan::wrapped_lines)
        };
        meter.checkpoint(OperationPhase::Emit)?;
        if let Some(wrapped) = &wrapped
            && (wrapped.is_empty()
                || !hard_breaks
                    && (wrapped.iter().any(Vec::is_empty)
                        || !wrapped
                            .iter()
                            .flatten()
                            .flat_map(|word| word.split(' '))
                            .eq(label.split(' '))))
        {
            return Err(unsupported(meter, "flowchart-literal-label"));
        }
        let compatibility = ctx.compatibility;
        let raw_border = match palette_slot {
            Some(slot) => ctx
                .palette
                .border_color(slot)
                .ok_or_else(|| unsupported(meter, "agentflow-node-palette"))?,
            // The node stylesheet takes precedence over the collapsed rect's stroke attribute.
            None if agentflow && collapsed => terminal
                .selection
                .agentflow_border()
                .unwrap_or(&compatibility.node_border),
            None => terminal.stroke_color(compatibility),
        };
        let border = match style.stroke_color() {
            Some(stroke) => stroke,
            None => cached_color(&mut self.stroke, raw_border, meter)?,
        };
        let width = if let Some(width) = style.stroke_width() {
            width
        } else if compatibility.is_native() && !agentflow {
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
        let raw_fill = palette_slot
            .and_then(|slot| ctx.palette.background_color(slot))
            .unwrap_or_else(|| terminal.fill_color(compatibility));
        let mut surface = ScenePaint {
            fill: match style.fill() {
                Some(fill) => fill,
                None if agentflow && raw_fill.trim().eq_ignore_ascii_case("none") => {
                    resolved_fill(raw_fill, meter)?
                }
                None => Some(cached_color(&mut self.fill, raw_fill, meter)?),
            },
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
                // The separator and indicators have their own `.node` rules in Parity.
                detail.color = resolved_color(&compatibility.cluster_border, meter)?;
                accent = detail.color;
                if agentflow {
                    accent.alpha *= 0.6;
                } else {
                    surface = ScenePaint {
                        fill: Some(resolved_color(&compatibility.cluster_bkg, meter)?),
                        stroke: Some(detail),
                    };
                }
            }
            FlowchartShape::Bpmn(kind) => {
                if let Some((_, width)) = kind.event_rings() {
                    surface.stroke = Some(SceneStroke { width, ..outline });
                }
            }
            _ => {}
        }

        if style.has_body_paint() && geometry.boundary.is_none() {
            return Err(unsupported(meter, "flowchart-node-style"));
        }
        if let Some(fill) = style.fill() {
            surface.fill = fill;
        }
        if style.has_stroke() {
            surface.stroke = Some(style.stroke(surface.stroke.unwrap_or(outline)));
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

        #[cfg(feature = "layout-shoal-flat")]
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
                    shape_scene::unbound_path(ScenePaint::default()),
                );
                self.math.push(math_label);
                self.add_bounds(bounds.rect() + origin, 0.0);
            }
            if after_label
                && let Some(bounds) = geometry.label_bounds
                && (single_plain_row.is_some() || wrapped.is_some())
            {
                let row = |index, text| {
                    SceneItem::Text(SceneText {
                        text,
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
                    })
                };
                if single_plain_row.is_some() {
                    meter.checkpoint(OperationPhase::Emit)?;
                    output.foreground.push(row(0, label));
                } else if let Some(wrapped) = wrapped.as_ref() {
                    if hard_breaks {
                        reserve(&mut self.rows, 1)?;
                        reserve(&mut output.retained_rows, 1)?;
                        let rows = RetainedRows::from_source_words(wrapped, &self.math_work)?;
                        output
                            .retained_rows
                            .push((output.foreground.len(), self.rows.len()));
                        output
                            .foreground
                            .extend((0..rows.len()).map(|index| row(index, "")));
                        self.rows.push(rows);
                    } else {
                        let mut start = 0;
                        for (index, words) in wrapped.iter().enumerate() {
                            meter.checkpoint(OperationPhase::Emit)?;
                            let end =
                                start + words.iter().map(|word| word.len() + 1).sum::<usize>() - 1;
                            let text = label
                                .get(start..end)
                                .ok_or_else(|| invalid("invalid Flowchart text row"))?;
                            output.foreground.push(row(index, text));
                            start = end + 1;
                        }
                    }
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
                        let mut stroke = style.stroke(SceneStroke {
                            width: width.unwrap_or(detail.width),
                            dash: *dash,
                            ..detail
                        });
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
        let item = shape_scene::item(boundary, origin, bounds, paint, |commands| {
            reserve(paths, 1)?;
            let start = self.commands.len();
            shape_scene::append_commands(&mut self.commands, commands, origin)?;
            paths.push((items.len(), start..self.commands.len()));
            Ok(shape_scene::unbound_path(paint))
        })?;
        items.push(item);
        Ok(())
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

struct AdmittedNode<'a> {
    shape: FlowchartShape,
    shape_name: &'a str,
    label: &'a str,
    label_type: &'a str,
    math: bool,
    hard_breaks: bool,
    style: CompactStyle,
    palette_slot: Option<usize>,
}

fn admit_node<'a>(
    ctx: &FlowchartRenderCtx<'a>,
    stylesheet: &CompactStyles<'_>,
    id: &str,
    direct_node: Option<&'a merman_model::families::flowchart::render_graph::RenderNode>,
    has_interaction: bool,
) -> Result<AdmittedNode<'a>> {
    let meter = ctx.work_meter;
    let rejected = || unsupported(meter, "flowchart-node-shape-style-or-interaction");
    let (shape_name, label, svg_source, kind, classes, styles, resolved_node): (
        _,
        _,
        _,
        _,
        &[_],
        &[_],
        Option<&'a merman_model::families::flowchart::render_graph::RenderNode>,
    ) = if direct_node.is_none() && ctx.is_subgraph_collapsed(id) {
        let subgraph = *ctx.subgraphs_by_id.get(id).ok_or_else(rejected)?;
        let index = ctx.subgraph_indices_by_id[id];
        let (classes, styles) = ctx.model.effective_subgraph_css(index, subgraph);
        (
            "collapsedGroup",
            ctx.model.subgraph_title_for_render(index, subgraph),
            None,
            subgraph.label_type.as_deref(),
            classes,
            styles,
            None,
        )
    } else {
        let node = direct_node
            .or_else(|| ctx.node_by_id(id))
            .ok_or_else(rejected)?;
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
            ctx.model
                .render_context
                .svg_text_source(FlowchartLabelSourceOwner::Node(id)),
            node.label_type.as_deref(),
            &node.classes,
            &node.styles,
            Some(node),
        )
    };
    let shape = FlowchartShape::resolve(shape_name)
        .filter(|&shape| coverage(shape) == ShapeCoverage::CompactDrawable)
        .ok_or_else(rejected)?;
    let label_type = kind.unwrap_or("text");
    if !has_interaction && classes.iter().any(|class| class == "clickable")
        || !matches!(label_type, "text" | "string" | "markdown")
    {
        return Err(rejected());
    }
    let style = stylesheet.node(shape, classes, styles)?;
    let palette_slot = if ctx.diagram_type == "agentflow" && ctx.palette.color_count() > 0 {
        meter.charge_emit_work(classes.len())?;
        let wrapped_in_a = resolved_node.is_some_and(|node| {
            crate::svg::navigation::resolve_node_navigation(node, ctx.root.navigation_security())
                .is_some()
        });
        container_color_slot(ctx, id).or_else(|| {
            (!wrapped_in_a)
                .then(|| ctx.palette.agentflow_node_slot(classes))
                .flatten()
        })
    } else {
        None
    };
    admit_token(label, meter)?;
    let fast_plain_ascii = label
        .bytes()
        .all(|b| (b' '..=b'~').contains(&b) && !matches!(b, b'<' | b'>' | b'&' | b'$'));
    let math = if fast_plain_ascii {
        false
    } else {
        contains_delimited_math(label)
    };
    let mut hard_breaks = false;
    if !math {
        let has_entities = |text: &str| {
            text.as_bytes().contains(&b'&')
                && merman_model::text::decoded_html_entity_matches(text)
                    .next()
                    .is_some()
        };
        let plain = if fast_plain_ascii {
            true
        } else {
            let literal = |text: &str| {
                !text.chars().any(|ch| {
                    (ch.is_whitespace() && ch != ' ') || ch.is_control() || matches!(ch, '<' | '>')
                })
            };
            if label.contains('<') {
                let rows = split_mermaid_common_br_lines(label);
                hard_breaks = rows.len() > 1;
                rows.into_iter().all(literal)
            } else {
                literal(label)
            }
        };
        if let Some(source) = svg_source.filter(|&source| source != label) {
            admit_token(source, meter)?;
            if has_entities(source) {
                return Err(unsupported(meter, "flowchart-literal-label"));
            }
        }
        if !plain
            || (!fast_plain_ascii && has_entities(label))
            // Shape-data labels default to Markdown. Admit them if the SVG text projection is literal.
            || label_type == "markdown" && !markdown_matches_non_markdown_svg_source(label)
        {
            return Err(unsupported(meter, "flowchart-literal-label"));
        }
    }
    Ok(AdmittedNode {
        shape,
        shape_name,
        label,
        label_type,
        math,
        hard_breaks,
        style,
        palette_slot,
    })
}

#[cfg(feature = "layout-shoal-flat")]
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
