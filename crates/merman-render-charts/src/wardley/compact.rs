#![forbid(unsafe_code)]

use std::borrow::Cow;

use merman_model::{OperationPhase, families::wardley::WardleyDiagramModel, text::is_xml_1_0_char};
use merman_render_core::{
    Bounds, Result,
    number_format::canonicalize_number,
    paint_scene::{positioned::*, *},
    resources::OperationWorkMeter,
    root_svg::{DiagramBounds, RootViewportContext, RootViewportSpec},
    text::{FontStyle, TextMeasurer, parse_css_font_stack},
};

use crate::geometry_limits::{nonnegative_svg_number, svg_bounds, svg_number};

use super::{
    WardleyArrowLayout, WardleyCircleLayout, WardleyDiagramLayout, WardleyDominantBaseline,
    WardleyFontWeight, WardleyLineLayout, WardleyNodeShapeLayout, WardleyRectLayout,
    WardleySourceOverlayLayout, WardleyStyle, WardleyTextAnchor, WardleyTextLayout,
    geometry::viewport_text_length,
    theme::{WardleyPaintBinding, WardleyTextRole},
};

/// Projects the prepared Wardley map into a borrowed native-compact paint scene.
#[allow(clippy::too_many_arguments)]
pub fn with_wardley_compact_scene<T>(
    layout: &WardleyDiagramLayout,
    model: &WardleyDiagramModel,
    style: &WardleyStyle,
    measurer: &dyn TextMeasurer,
    root_viewport: &RootViewportContext<'_>,
    canvas: Option<SceneColor>,
    work_meter: &OperationWorkMeter,
    visit: impl FnOnce(&PaintScene<'_>) -> Result<T>,
) -> Result<T> {
    work_meter.checkpoint(OperationPhase::Emit)?;
    if !svg_number(layout.width) || !svg_number(layout.height) {
        return Err(unsupported("wardley viewport geometry"));
    }
    if layout.bounds.as_ref().is_some_and(|b| !svg_bounds(b)) {
        return Err(unsupported("wardley viewport geometry"));
    }
    let root_bounds = layout.bounds.as_ref().map_or_else(
        || DiagramBounds::from_view_box(0.0, 0.0, layout.width, layout.height),
        |bounds| {
            DiagramBounds::from_extents(bounds.min_x, bounds.min_y, bounds.max_x, bounds.max_y, 0.0)
        },
    );
    let view_box = root_viewport
        .plan(RootViewportSpec::mermaid(root_bounds, layout.use_max_width))
        .map_err(|_| unsupported("wardley viewport geometry"))?
        .view_box()
        .ok_or_else(|| unsupported("wardley scene requires a viewBox"))?;
    let view = rect(
        view_box.min_x,
        view_box.min_y,
        view_box.width,
        view_box.height,
    )?;
    if !positive_svg_number(view.width())
        || !positive_svg_number(view.height())
        || ![view.x0, view.y0, view.x1, view.y1]
            .into_iter()
            .all(svg_number)
    {
        return Err(unsupported("wardley viewport geometry"));
    }
    let canvas = canvas.map(checked_color).transpose()?;
    let scene_viewport = SceneViewport {
        view_box: scene_box(view),
        width: view_box.width,
        height: view_box.height,
        canvas,
    };

    let theme = style.paint_binding();
    if !nonnegative_svg_number(theme.connector_width) {
        return Err(unsupported("wardley connector stroke width"));
    }

    let body_family = style.font_family_css();
    work_meter.charge_emit_work(1 + body_family.len().div_ceil(32))?;
    let body_font_stack = parse_css_font_stack(body_family);
    let body_fonts = body_font_stack
        .iter()
        .flat_map(|stack| stack.resolved_families())
        .map(|(name, generic)| {
            generic.map_or(SceneFontFamily::Named(name), SceneFontFamily::Generic)
        })
        .collect::<Vec<_>>();
    let body_fonts_valid = body_font_stack.is_some() && font_families_valid(&body_fonts);

    let title_fonts_valid = match style.native_title_family() {
        Some(family) => {
            work_meter.charge_emit_work(1 + family.len().div_ceil(32))?;
            parse_css_font_stack(family).is_some_and(|stack| {
                let mut count = 0usize;
                for (name, generic) in stack.resolved_families() {
                    count += 1;
                    if count > 32
                        || (generic.is_none()
                            && (name.len() > 256
                                || name.trim().is_empty()
                                || name
                                    .chars()
                                    .any(|ch| ch.is_control() || !is_xml_1_0_char(ch))))
                    {
                        return false;
                    }
                }
                count > 0
            })
        }
        None => body_fonts_valid,
    };

    let canvas_bounds = Bounds {
        min_x: 0.0,
        min_y: 0.0,
        max_x: layout.width,
        max_y: layout.height,
    };
    let text_ctx = TextContext {
        style,
        body_family,
        body_fonts: &body_fonts,
        body_fonts_valid,
        title_fonts_valid,
        viewport: style
            .is_native()
            .then(|| layout.bounds.as_ref().unwrap_or(&canvas_bounds)),
        measurer,
        work_meter,
    };

    let mut groups = Vec::new();

    if !style.is_native() && canvas.is_none() {
        let bg_bounds = scene_box(rect(0.0, 0.0, layout.width, layout.height)?);
        if let Some(bg_fill) = fill(&theme.background_color)?
            .map(checked_color)
            .transpose()?
        {
            let mut group = PositionedGroup::new("background", SceneRole::Depth);
            group.push(SceneItem::Rect(SceneRect {
                bounds: bg_bounds,
                radius: 0.0,
                paint: ScenePaint {
                    fill: Some(bg_fill),
                    stroke: None,
                },
            }));
            groups.push(group);
        }
    }

    if let Some(title) = &layout.title {
        text_ctx.push_group(
            &mut groups,
            "title",
            SceneRole::Annotation,
            title,
            style.title_color(),
            true,
            WardleyTextRole::Title,
        )?;
    }

    push_axes(layout, theme, &text_ctx, &mut groups)?;
    push_stages(layout, theme, &text_ctx, work_meter, &mut groups)?;
    push_grid(layout, theme, work_meter, &mut groups)?;
    push_pipelines(layout, model, theme, work_meter, &mut groups)?;
    push_links(layout, theme, &text_ctx, work_meter, &mut groups)?;
    push_trends(layout, theme, work_meter, &mut groups)?;
    push_nodes(layout, theme, &text_ctx, work_meter, &mut groups)?;
    push_annotations(layout, theme, &text_ctx, work_meter, &mut groups)?;
    push_notes(layout, theme, &text_ctx, work_meter, &mut groups)?;
    push_arrows(
        "accelerator",
        &layout.accelerators,
        WardleyTextRole::Accelerator,
        theme,
        &text_ctx,
        work_meter,
        &mut groups,
    )?;
    push_arrows(
        "deaccelerator",
        &layout.deaccelerators,
        WardleyTextRole::Deaccelerator,
        theme,
        &text_ctx,
        work_meter,
        &mut groups,
    )?;

    with_scene(
        &groups,
        scene_viewport,
        SceneMetadata {
            title: model.acc_title.as_deref().filter(|value| !value.is_empty()),
            description: model.acc_descr.as_deref().filter(|value| !value.is_empty()),
        },
        work_meter,
        visit,
    )
}

struct TextContext<'a> {
    style: &'a WardleyStyle,
    body_family: &'a str,
    body_fonts: &'a [SceneFontFamily<'a>],
    body_fonts_valid: bool,
    title_fonts_valid: bool,
    viewport: Option<&'a Bounds>,
    measurer: &'a dyn TextMeasurer,
    work_meter: &'a OperationWorkMeter,
}

enum BuiltText<'a> {
    Label(PositionedLabel<'a>),
    Central(SceneText<'a>),
}

impl<'a> TextContext<'a> {
    fn build(
        &self,
        text: &'a WardleyTextLayout,
        fill_css: &str,
        include_font_weight: bool,
        role: WardleyTextRole,
    ) -> Result<Option<(BuiltText<'a>, Option<SceneGroupEffects>)>> {
        self.work_meter
            .charge_emit_work(1 + text.text.len().div_ceil(32))?;
        let size_px = match self.style.font_size(role) {
            Some(font_size) => font_size
                .used_px
                .ok_or_else(|| unsupported("wardley unresolved font size"))?,
            None => {
                if !nonnegative_svg_number(text.font_size) {
                    return Err(unsupported("wardley font size"));
                }
                text.font_size
            }
        };
        if text.text.is_empty() || size_px == 0.0 {
            return Ok(None);
        }
        if !nonnegative_svg_number(size_px)
            || canonicalize_number(size_px) <= 0.0
            || !(size_px as f32).is_normal()
        {
            return Err(unsupported("wardley font size"));
        }
        if !svg_number(text.x) || !svg_number(text.y) {
            return Err(unsupported("wardley text coordinates"));
        }
        let (family, family_valid) = if role == WardleyTextRole::Title {
            match self.style.native_title_family() {
                Some(family) => (family, self.title_fonts_valid),
                None => (self.body_family, self.body_fonts_valid),
            }
        } else {
            (self.body_family, self.body_fonts_valid)
        };
        if !family_valid {
            return Err(unsupported("wardley font stack"));
        }
        let weight = if let Some(weight) = self.style.native_font_weight(role) {
            if !(1..=1000).contains(&weight) {
                return Err(unsupported("wardley font weight"));
            }
            Some(weight)
        } else if include_font_weight {
            match text.font_weight {
                WardleyFontWeight::Normal => None,
                WardleyFontWeight::Bold => Some(700),
            }
        } else {
            None
        };
        let fill_color = checked_color(ink(fill_css)?)?;
        let anchor = match text.text_anchor {
            WardleyTextAnchor::Start => SceneTextAnchor::Start,
            WardleyTextAnchor::Middle => SceneTextAnchor::Middle,
        };
        let is_central = matches!(
            text.dominant_baseline,
            Some(WardleyDominantBaseline::Central)
        );
        let seat = match text.dominant_baseline {
            Some(WardleyDominantBaseline::Middle | WardleyDominantBaseline::Central) => {
                LabelBaseline::Middle
            }
            None | Some(WardleyDominantBaseline::Auto) => LabelBaseline::Alphabetic,
        };
        let (local_pos, effects) = if let Some(rot) = text.rotation {
            if ![
                rot.degrees,
                rot.cx,
                rot.cy,
                text.x - rot.cx,
                text.y - rot.cy,
            ]
            .into_iter()
            .all(svg_number)
            {
                return Err(unsupported("wardley text rotation"));
            }
            let (effects, _) = rotation(Point::new(rot.cx, rot.cy), rot.degrees)?;
            (Point::new(text.x - rot.cx, text.y - rot.cy), Some(effects))
        } else {
            (Point::new(text.x, text.y), None)
        };

        let label_style = LabelStyle {
            family,
            size: size_px,
            weight,
            fill: fill_color,
        };
        let Some(mut positioned) = label(
            &text.text,
            local_pos,
            anchor,
            seat,
            label_style,
            self.measurer,
        )?
        else {
            return Ok(None);
        };
        let mut has_exact_width = false;
        if let Some(viewport) = self.viewport {
            self.work_meter.charge_emit_work(text.text.len())?;
            if let Some(length) =
                viewport_text_length(text, role, self.style, self.measurer, viewport)
            {
                positioned = positioned.with_exact_width(length)?;
                has_exact_width = true;
            }
        }
        if is_central && !has_exact_width && family == self.body_family {
            let scene_text = SceneText {
                text: &text.text,
                position: [local_pos.x, local_pos.y],
                dy: 0.0,
                anchor,
                baseline: SceneTextBaseline::Central,
                style: SceneTextStyle {
                    families: self.body_fonts,
                    size: size_px,
                    weight,
                    style: FontStyle::Normal,
                    fill: fill_color,
                },
                reserved_bounds: Some(scene_box(positioned.bounds())),
            };
            Ok(Some((BuiltText::Central(scene_text), effects)))
        } else {
            Ok(Some((BuiltText::Label(positioned), effects)))
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn push_group(
        &self,
        groups: &mut Vec<PositionedGroup<'a>>,
        id: impl Into<Cow<'a, str>>,
        role: SceneRole,
        text: &'a WardleyTextLayout,
        fill_css: &str,
        include_font_weight: bool,
        role_kind: WardleyTextRole,
    ) -> Result<()> {
        let Some((built, effects)) = self.build(text, fill_css, include_font_weight, role_kind)?
        else {
            return Ok(());
        };
        let mut group = PositionedGroup::new(id, role);
        if let Some(effects) = effects {
            group = group.with_effects(effects);
        }
        push_built_text(&mut group, built);
        groups.push(group);
        Ok(())
    }
}

fn push_built_text<'a>(group: &mut PositionedGroup<'a>, built: BuiltText<'a>) {
    match built {
        BuiltText::Label(label) => group.push_label(label),
        BuiltText::Central(text) => group.push(SceneItem::Text(text)),
    }
}

fn push_axes<'a>(
    layout: &'a WardleyDiagramLayout,
    theme: &WardleyPaintBinding,
    text_ctx: &TextContext<'a>,
    groups: &mut Vec<PositionedGroup<'a>>,
) -> Result<()> {
    if let Some(stroke) = stroke_for(&theme.axis_color, theme.connector_width, None, 1.0)? {
        let mut axes = PositionedGroup::new("axes", SceneRole::Annotation);
        push_line(&mut axes, layout.axes.x_axis, stroke)?;
        push_line(&mut axes, layout.axes.y_axis, stroke)?;
        groups.push(axes);
    }
    text_ctx.push_group(
        groups,
        "axis-label-x",
        SceneRole::Annotation,
        &layout.axes.x_label,
        &theme.axis_text_color,
        true,
        WardleyTextRole::AxisLabel,
    )?;
    text_ctx.push_group(
        groups,
        "axis-label-y",
        SceneRole::Annotation,
        &layout.axes.y_label,
        &theme.axis_text_color,
        true,
        WardleyTextRole::AxisLabel,
    )?;
    Ok(())
}

fn push_stages<'a>(
    layout: &'a WardleyDiagramLayout,
    theme: &WardleyPaintBinding,
    text_ctx: &TextContext<'a>,
    work_meter: &OperationWorkMeter,
    groups: &mut Vec<PositionedGroup<'a>>,
) -> Result<()> {
    if layout.stages.is_empty() {
        return Ok(());
    }
    let divider_stroke = stroke_for(&theme.stage_divider_color, 1.0, Some([5.0, 5.0]), 0.8)?;
    for (index, stage) in layout.stages.iter().enumerate() {
        work_meter.charge_emit_work(1)?;
        if let Some(divider) = stage.divider
            && let Some(stroke) = divider_stroke
        {
            let mut group =
                PositionedGroup::new(format!("stage-{index}-divider"), SceneRole::Annotation);
            push_line(&mut group, divider, stroke)?;
            groups.push(group);
        }
        text_ctx.push_group(
            groups,
            format!("stage-{index}-label"),
            SceneRole::Annotation,
            &stage.label,
            &theme.axis_text_color,
            false,
            WardleyTextRole::StageLabel,
        )?;
    }
    Ok(())
}

fn push_grid(
    layout: &WardleyDiagramLayout,
    theme: &WardleyPaintBinding,
    work_meter: &OperationWorkMeter,
    groups: &mut Vec<PositionedGroup<'_>>,
) -> Result<()> {
    if layout.grid.is_empty() {
        return Ok(());
    }
    let Some(stroke) = stroke_for(&theme.grid_color, 1.0, Some([2.0, 6.0]), 1.0)? else {
        return Ok(());
    };
    let mut group = PositionedGroup::new("grid", SceneRole::Depth);
    for grid in &layout.grid {
        work_meter.charge_emit_work(1)?;
        push_line(&mut group, grid.vertical, stroke)?;
        push_line(&mut group, grid.horizontal, stroke)?;
    }
    groups.push(group);
    Ok(())
}

fn push_pipelines(
    layout: &WardleyDiagramLayout,
    model: &WardleyDiagramModel,
    theme: &WardleyPaintBinding,
    work_meter: &OperationWorkMeter,
    groups: &mut Vec<PositionedGroup<'_>>,
) -> Result<()> {
    if model.pipelines.is_empty() {
        return Ok(());
    }
    if !layout.pipeline_boxes.is_empty()
        && let Some(stroke) = stroke_for(&theme.axis_color, 1.5, None, 1.0)?
    {
        let mut group = PositionedGroup::new("pipelines", SceneRole::Cluster);
        let box_paint = ScenePaint {
            fill: None,
            stroke: Some(stroke),
        };
        for pipeline in &layout.pipeline_boxes {
            work_meter.charge_emit_work(1)?;
            push_rect(&mut group, pipeline.rect, box_paint, true)?;
        }
        groups.push(group);
    }
    if !layout.pipeline_links.is_empty()
        && let Some(stroke) = stroke_for(
            &theme.link_stroke,
            theme.connector_width,
            Some([4.0, 4.0]),
            1.0,
        )?
    {
        let mut group = PositionedGroup::new("pipeline-links", SceneRole::Edge);
        for link in &layout.pipeline_links {
            work_meter.charge_emit_work(1)?;
            push_line(&mut group, link.line, stroke)?;
        }
        groups.push(group);
    }
    Ok(())
}

fn push_links<'a>(
    layout: &'a WardleyDiagramLayout,
    theme: &WardleyPaintBinding,
    text_ctx: &TextContext<'a>,
    work_meter: &OperationWorkMeter,
    groups: &mut Vec<PositionedGroup<'a>>,
) -> Result<()> {
    if layout.links.is_empty() {
        return Ok(());
    }
    let solid_stroke = stroke_for(&theme.link_stroke, theme.connector_width, None, 1.0)?;
    let dashed_stroke = solid_stroke.map(|mut stroke| {
        stroke.dash = Some([6.0, 6.0]);
        stroke
    });
    for (index, link) in layout.links.iter().enumerate() {
        work_meter.charge_emit_work(1)?;
        if link.line.x1 == link.line.x2 && link.line.y1 == link.line.y2 {
            continue;
        }
        let stroke = if link.dashed {
            dashed_stroke
        } else {
            solid_stroke
        };
        let Some(stroke) = stroke else {
            continue;
        };
        let mut group = PositionedGroup::new(format!("link-{index}"), SceneRole::Edge);
        push_line(&mut group, link.line, stroke)?;
        if link.markers.end {
            push_arrowhead(
                &mut group,
                link.line,
                ArrowMarker {
                    at_end: true,
                    ref_x: 9.0,
                    ref_y: 5.0,
                    size: 5.0,
                    stroke_width: theme.connector_width,
                    tip_right: true,
                },
                stroke.color,
            )?;
        }
        if link.markers.start {
            push_arrowhead(
                &mut group,
                link.line,
                ArrowMarker {
                    at_end: false,
                    ref_x: 1.0,
                    ref_y: 5.0,
                    size: 5.0,
                    stroke_width: theme.connector_width,
                    tip_right: false,
                },
                stroke.color,
            )?;
        }
        groups.push(group);
    }
    for (index, link) in layout.links.iter().enumerate() {
        work_meter.charge_emit_work(1)?;
        if let Some(label_layout) = &link.label {
            text_ctx.push_group(
                groups,
                format!("link-label-{index}"),
                SceneRole::EdgeLabel,
                label_layout,
                &theme.axis_text_color,
                false,
                WardleyTextRole::LinkLabel,
            )?;
        }
    }
    Ok(())
}

fn push_trends(
    layout: &WardleyDiagramLayout,
    theme: &WardleyPaintBinding,
    work_meter: &OperationWorkMeter,
    groups: &mut Vec<PositionedGroup<'_>>,
) -> Result<()> {
    if layout.trends.is_empty() {
        return Ok(());
    }
    let Some(stroke) = stroke_for(&theme.evolution_stroke, 1.0, Some([4.0, 4.0]), 1.0)? else {
        return Ok(());
    };
    for (index, trend) in layout.trends.iter().enumerate() {
        work_meter.charge_emit_work(1)?;
        let mut group = PositionedGroup::new(format!("trend-{index}"), SceneRole::Edge);
        push_line(&mut group, trend.line, stroke)?;
        push_arrowhead(
            &mut group,
            trend.line,
            ArrowMarker {
                at_end: true,
                ref_x: 9.0,
                ref_y: 5.0,
                size: 6.0,
                stroke_width: 1.0,
                tip_right: true,
            },
            stroke.color,
        )?;
        groups.push(group);
    }
    Ok(())
}

fn push_nodes<'a>(
    layout: &'a WardleyDiagramLayout,
    theme: &WardleyPaintBinding,
    text_ctx: &TextContext<'a>,
    work_meter: &OperationWorkMeter,
    groups: &mut Vec<PositionedGroup<'a>>,
) -> Result<()> {
    for (index, node) in layout.nodes.iter().enumerate() {
        work_meter.charge_emit_work(1)?;
        let mut group = PositionedGroup::new(format!("node-{index}"), SceneRole::Node);
        let mut has_items = false;

        if let Some(overlay) = &node.source_overlay {
            has_items |= push_source_overlay(&mut group, overlay, theme, work_meter)?;
        }

        match &node.shape {
            WardleyNodeShapeLayout::Circle { circle } => {
                let node_paint = shape_paint(&theme.component_fill, &theme.component_stroke, 1.0)?;
                has_items |= push_circle(&mut group, *circle, node_paint)?;
            }
            WardleyNodeShapeLayout::PipelineSquare { rect } => {
                let node_paint = shape_paint(&theme.component_fill, &theme.component_stroke, 1.0)?;
                has_items |= push_rect(&mut group, *rect, node_paint, false)?;
            }
            WardleyNodeShapeLayout::Anchor | WardleyNodeShapeLayout::None => {}
        }

        if let Some(inertia) = node.inertia
            && let Some(stroke) = stroke_for(&theme.component_stroke, 6.0, None, 1.0)?
        {
            push_line(&mut group, inertia, stroke)?;
            has_items = true;
        }

        let (label_fill, label_role) = match node.class_name.as_deref() {
            Some("evolved") => (&theme.evolution_stroke, WardleyTextRole::EvolvedLabel),
            Some("anchor") => (&theme.anchor_label_color, WardleyTextRole::AnchorLabel),
            _ => (&theme.component_label_color, WardleyTextRole::NodeLabel),
        };
        let built_label = text_ctx.build(&node.label_layout, label_fill, true, label_role)?;
        match built_label {
            Some((built, None)) => {
                push_built_text(&mut group, built);
                groups.push(group);
            }
            Some((built, Some(effects))) => {
                if has_items {
                    groups.push(group);
                }
                let mut label_group =
                    PositionedGroup::new(format!("node-{index}-label"), SceneRole::Node)
                        .with_effects(effects);
                push_built_text(&mut label_group, built);
                groups.push(label_group);
            }
            None => {
                if has_items {
                    groups.push(group);
                }
            }
        }
    }
    Ok(())
}

fn push_source_overlay(
    group: &mut PositionedGroup<'_>,
    overlay: &WardleySourceOverlayLayout,
    theme: &WardleyPaintBinding,
    work_meter: &OperationWorkMeter,
) -> Result<bool> {
    let (fill_css, stroke_css) = match overlay {
        WardleySourceOverlayLayout::Build { .. } => (&theme.build_fill, &theme.build_stroke),
        WardleySourceOverlayLayout::Buy { .. } => (&theme.buy_fill, &theme.component_stroke),
        WardleySourceOverlayLayout::Outsource { .. } => {
            (&theme.outsource_fill, &theme.component_stroke)
        }
        WardleySourceOverlayLayout::Market { .. } => (&theme.market_fill, &theme.component_stroke),
    };
    let overlay_paint = shape_paint(fill_css, stroke_css, 1.0)?;
    match overlay {
        WardleySourceOverlayLayout::Build { circle }
        | WardleySourceOverlayLayout::Buy { circle }
        | WardleySourceOverlayLayout::Outsource { circle } => {
            push_circle(group, *circle, overlay_paint)
        }
        WardleySourceOverlayLayout::Market {
            outer_circle,
            connectors,
            dots,
        } => {
            let mut has_items = push_circle(group, *outer_circle, overlay_paint)?;
            if !connectors.is_empty()
                && let Some(stroke) = stroke_for(stroke_css, 1.0, None, 1.0)?
            {
                for connector in connectors {
                    work_meter.charge_emit_work(1)?;
                    push_line(group, *connector, stroke)?;
                    has_items = true;
                }
            }
            if !dots.is_empty() {
                let dot_paint = shape_paint(fill_css, stroke_css, 2.0)?;
                for dot in dots {
                    work_meter.charge_emit_work(1)?;
                    has_items |= push_circle(group, *dot, dot_paint)?;
                }
            }
            Ok(has_items)
        }
    }
}

fn push_annotations<'a>(
    layout: &'a WardleyDiagramLayout,
    theme: &WardleyPaintBinding,
    text_ctx: &TextContext<'a>,
    work_meter: &OperationWorkMeter,
    groups: &mut Vec<PositionedGroup<'a>>,
) -> Result<()> {
    if layout.annotations.is_empty() {
        return Ok(());
    }
    let line_stroke = stroke_for(&theme.axis_color, 1.5, Some([4.0, 4.0]), 1.0)?;
    let box_paint = shape_paint(&theme.annotation_fill, &theme.axis_color, 1.5)?;
    for (index, annotation) in layout.annotations.iter().enumerate() {
        work_meter.charge_emit_work(1)?;
        if !annotation.segments.is_empty()
            && let Some(stroke) = line_stroke
        {
            let mut seg_group =
                PositionedGroup::new(format!("annotation-{index}-lines"), SceneRole::Annotation);
            for segment in &annotation.segments {
                work_meter.charge_emit_work(1)?;
                push_line(&mut seg_group, *segment, stroke)?;
            }
            groups.push(seg_group);
        }
        for (point_index, point) in annotation.points.iter().enumerate() {
            work_meter.charge_emit_work(1)?;
            let mut point_group = PositionedGroup::new(
                format!("annotation-{index}-point-{point_index}"),
                SceneRole::Annotation,
            );
            let has_items = push_circle(
                &mut point_group,
                WardleyCircleLayout {
                    center: point.center,
                    radius: point.radius,
                },
                box_paint,
            )?;
            match text_ctx.build(
                &point.label,
                &theme.annotation_text,
                true,
                WardleyTextRole::AnnotationPoint,
            )? {
                Some((built, None)) => {
                    push_built_text(&mut point_group, built);
                    groups.push(point_group);
                }
                Some((built, Some(effects))) => {
                    if has_items {
                        groups.push(point_group);
                    }
                    let mut label_group = PositionedGroup::new(
                        format!("annotation-{index}-point-{point_index}-label"),
                        SceneRole::Annotation,
                    )
                    .with_effects(effects);
                    push_built_text(&mut label_group, built);
                    groups.push(label_group);
                }
                None => {
                    if has_items {
                        groups.push(point_group);
                    }
                }
            }
        }
    }
    if let Some(annotations_box) = &layout.annotations_box {
        let mut box_group = PositionedGroup::new("annotations-box", SceneRole::Annotation);
        let mut has_items = false;
        if let Some(rect_layout) = annotations_box.rect {
            has_items |= push_rect(&mut box_group, rect_layout, box_paint, true)?;
        }
        if has_items {
            groups.push(box_group);
        }
        for (line_index, line) in annotations_box.lines.iter().enumerate() {
            work_meter.charge_emit_work(1)?;
            text_ctx.push_group(
                groups,
                format!("annotations-box-line-{line_index}"),
                SceneRole::Annotation,
                line,
                &theme.annotation_text,
                false,
                WardleyTextRole::AnnotationBoxLine,
            )?;
        }
    }
    Ok(())
}

fn push_notes<'a>(
    layout: &'a WardleyDiagramLayout,
    theme: &WardleyPaintBinding,
    text_ctx: &TextContext<'a>,
    work_meter: &OperationWorkMeter,
    groups: &mut Vec<PositionedGroup<'a>>,
) -> Result<()> {
    for (index, note) in layout.notes.iter().enumerate() {
        work_meter.charge_emit_work(1)?;
        text_ctx.push_group(
            groups,
            format!("note-{index}"),
            SceneRole::Note,
            &note.text,
            &theme.axis_text_color,
            true,
            WardleyTextRole::Note,
        )?;
    }
    Ok(())
}

fn push_arrows<'a>(
    prefix: &str,
    arrows: &'a [WardleyArrowLayout],
    role: WardleyTextRole,
    theme: &WardleyPaintBinding,
    text_ctx: &TextContext<'a>,
    work_meter: &OperationWorkMeter,
    groups: &mut Vec<PositionedGroup<'a>>,
) -> Result<()> {
    if arrows.is_empty() {
        return Ok(());
    }
    let arrow_paint = shape_paint(&theme.arrow_fill, &theme.component_stroke, 1.0)?;
    for (index, arrow) in arrows.iter().enumerate() {
        work_meter.charge_emit_work(1)?;
        let mut group = PositionedGroup::new(format!("{prefix}-{index}"), SceneRole::Annotation);
        let mut has_items = false;
        let points = arrow
            .path
            .iter()
            .map(|point| {
                work_meter.charge_emit_work(1)?;
                if !svg_number(point.x) || !svg_number(point.y) {
                    return Err(unsupported("wardley arrow geometry"));
                }
                Ok([point.x, point.y])
            })
            .collect::<Result<Vec<_>>>()?;
        match points.as_slice() {
            [] | [_] => {}
            [from, to] => {
                if let Some(stroke) = arrow_paint.stroke {
                    group.line(*from, *to, stroke);
                    has_items = true;
                }
            }
            _ => {
                if arrow_paint.fill.is_some() || arrow_paint.stroke.is_some() {
                    group.polygon(points, arrow_paint);
                    has_items = true;
                }
            }
        }
        match text_ctx.build(&arrow.label, &theme.arrow_text, true, role)? {
            Some((built, None)) => {
                push_built_text(&mut group, built);
                groups.push(group);
            }
            Some((built, Some(effects))) => {
                if has_items {
                    groups.push(group);
                }
                let mut label_group =
                    PositionedGroup::new(format!("{prefix}-{index}-label"), SceneRole::Annotation)
                        .with_effects(effects);
                push_built_text(&mut label_group, built);
                groups.push(label_group);
            }
            None => {
                if has_items {
                    groups.push(group);
                }
            }
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct ArrowMarker {
    at_end: bool,
    ref_x: f64,
    ref_y: f64,
    size: f64,
    stroke_width: f64,
    tip_right: bool,
}

fn push_arrowhead(
    group: &mut PositionedGroup<'_>,
    line: WardleyLineLayout,
    marker: ArrowMarker,
    color: SceneColor,
) -> Result<()> {
    if marker.stroke_width <= 0.0 {
        return Ok(());
    }
    let dx = line.x2 - line.x1;
    let dy = line.y2 - line.y1;
    let length = dx.hypot(dy);
    if !length.is_finite() || length == 0.0 {
        return Ok(());
    }
    let ux = dx / length;
    let uy = dy / length;
    let nx = -uy;
    let ny = ux;
    let (ax, ay) = if marker.at_end {
        (line.x2, line.y2)
    } else {
        (line.x1, line.y1)
    };
    let scale = (marker.size / 10.0) * marker.stroke_width;
    let local_vertices = if marker.tip_right {
        [(0.0, 0.0), (10.0, 5.0), (0.0, 10.0)]
    } else {
        [(10.0, 0.0), (0.0, 5.0), (10.0, 10.0)]
    };
    let mut world_vertices = Vec::with_capacity(3);
    for (mx, my) in local_vertices {
        let lx = (mx - marker.ref_x) * scale;
        let ly = (my - marker.ref_y) * scale;
        let wx = ax + ux * lx + nx * ly;
        let wy = ay + uy * lx + ny * ly;
        if !svg_number(wx) || !svg_number(wy) {
            return Err(unsupported("wardley arrowhead geometry"));
        }
        world_vertices.push([wx, wy]);
    }
    group.polygon(
        world_vertices,
        ScenePaint {
            fill: Some(color),
            stroke: None,
        },
    );
    Ok(())
}

fn push_line(
    group: &mut PositionedGroup<'_>,
    line: WardleyLineLayout,
    stroke: SceneStroke,
) -> Result<()> {
    if ![line.x1, line.y1, line.x2, line.y2]
        .into_iter()
        .all(svg_number)
    {
        return Err(unsupported("wardley line geometry"));
    }
    group.line([line.x1, line.y1], [line.x2, line.y2], stroke);
    Ok(())
}

fn push_circle(
    group: &mut PositionedGroup<'_>,
    circle: WardleyCircleLayout,
    paint: ScenePaint,
) -> Result<bool> {
    if !svg_number(circle.center.x)
        || !svg_number(circle.center.y)
        || !nonnegative_svg_number(circle.radius)
    {
        return Err(unsupported("wardley circle geometry"));
    }
    if circle.radius == 0.0 || (paint.fill.is_none() && paint.stroke.is_none()) {
        return Ok(false);
    }
    if canonicalize_number(circle.radius) <= 0.0 {
        return Err(unsupported("wardley circle radius"));
    }
    group.push(SceneItem::Circle(SceneCircle {
        center: [circle.center.x, circle.center.y],
        radius: circle.radius,
        paint,
    }));
    Ok(true)
}

fn push_rect(
    group: &mut PositionedGroup<'_>,
    layout: WardleyRectLayout,
    paint: ScenePaint,
    rounded: bool,
) -> Result<bool> {
    let radius = if rounded { layout.corner_radius } else { 0.0 };
    if !nonnegative_svg_number(radius) {
        return Err(unsupported("wardley rectangle radius"));
    }
    let bounds = rect(layout.x, layout.y, layout.width, layout.height)?;
    if ![bounds.x0, bounds.y0, bounds.x1, bounds.y1]
        .into_iter()
        .all(svg_number)
    {
        return Err(unsupported("wardley rectangle geometry"));
    }
    if paint.fill.is_none() && paint.stroke.is_none() {
        return Ok(false);
    }
    group.push(SceneItem::Rect(SceneRect {
        bounds: scene_box(bounds),
        radius,
        paint,
    }));
    Ok(true)
}

fn stroke_for(
    color_css: &str,
    width: f64,
    dash: Option<[f64; 2]>,
    opacity: f64,
) -> Result<Option<SceneStroke>> {
    if !nonnegative_svg_number(width) {
        return Err(unsupported("wardley stroke width"));
    }
    let Some(color) = fill(color_css)? else {
        return Ok(None);
    };
    let color = opacity_color(checked_color(color)?, opacity)?;
    let mut stroke = SceneStroke::new(color, width);
    stroke.dash = dash;
    Ok(Some(stroke))
}

fn shape_paint(fill_css: &str, stroke_css: &str, width: f64) -> Result<ScenePaint> {
    if !nonnegative_svg_number(width) {
        return Err(unsupported("wardley stroke width"));
    }
    let resolved = paint(fill_css, stroke_css, width)?;
    if let Some(fill_color) = resolved.fill {
        checked_color(fill_color)?;
    }
    if let Some(stroke) = resolved.stroke {
        checked_color(stroke.color)?;
    }
    Ok(resolved)
}

fn font_families_valid(families: &[SceneFontFamily<'_>]) -> bool {
    !families.is_empty()
        && families.len() <= 32
        && families.iter().all(|family| match family {
            SceneFontFamily::Generic(_) => true,
            SceneFontFamily::Named(name) => {
                name.len() <= 256
                    && !name.trim().is_empty()
                    && !name
                        .chars()
                        .any(|ch| ch.is_control() || !is_xml_1_0_char(ch))
            }
        })
}

fn checked_color(color: SceneColor) -> Result<SceneColor> {
    if ![color.red, color.green, color.blue]
        .into_iter()
        .all(|channel| (0.0..=255.0).contains(&channel))
        || !(0.0..=1.0).contains(&color.alpha)
    {
        return Err(unsupported("wardley color channels"));
    }
    Ok(color)
}

fn positive_svg_number(value: f64) -> bool {
    svg_number(value) && canonicalize_number(value) > 0.0
}
