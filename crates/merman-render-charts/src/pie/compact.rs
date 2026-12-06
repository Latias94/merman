use merman_model::{
    OperationPhase, families::pie::PieDiagramModel, presentation::PresentationConfig,
};
use merman_render_core::{
    Result,
    mermaid_style::parse_css_absolute_length_px,
    number_format::canonicalize_number,
    paint_scene::{positioned::*, *},
    resources::OperationWorkMeter,
    root_svg::{RootMaxWidth, RootViewportContext, RootViewportSpec},
    text::{TextMeasurer, svg_title_bbox_vertical_extents_px},
    theme_svg::cssom_color_value,
};
use merman_theme_contract::v2::Color;

use crate::geometry_limits::{nonnegative_svg_number, svg_bounds, svg_number};

use super::{
    PIE_LEGEND_RECT_SIZE_PX, PIE_LEGEND_SPACING_PX, PIE_TITLE_BASELINE_Y_PX, PieAppearance,
    PieConfigView, PieDiagramLayout, PieLegendPosition, PieNativeStyle, PieNativeSvgContext,
    PieSliceLayout, PieTextRole, PieThemePlan,
    geometry::{PiePathCommand, pie_slice_commands},
    native_legend_baseline_y, pie_group_offset, pie_legend_text, pie_slice_class,
    svg::pie_viewport,
};

/// Projects the prepared Pie chart using its compiled ink and resolved scene canvas.
#[allow(clippy::too_many_arguments)]
pub fn with_pie_compact_scene<T>(
    layout: &PieDiagramLayout,
    model: &PieDiagramModel,
    appearance: &PieAppearance,
    config: &PresentationConfig,
    measurer: &dyn TextMeasurer,
    root_viewport: &RootViewportContext<'_>,
    canvas: Option<SceneColor>,
    work_meter: &OperationWorkMeter,
    visit: impl FnOnce(&PaintScene<'_>) -> Result<T>,
) -> Result<T> {
    with_pie_compact_scene_with_native_context(
        layout,
        model,
        appearance,
        config,
        measurer,
        root_viewport,
        canvas,
        None,
        work_meter,
        visit,
    )
}

/// Projects Pie with the same optional host canvas and backdrop inputs as the native Parity writer.
#[allow(clippy::too_many_arguments)]
pub fn with_pie_compact_scene_with_native_context<T>(
    layout: &PieDiagramLayout,
    model: &PieDiagramModel,
    appearance: &PieAppearance,
    config: &PresentationConfig,
    measurer: &dyn TextMeasurer,
    root_viewport: &RootViewportContext<'_>,
    canvas: Option<SceneColor>,
    native_context: Option<&PieNativeSvgContext>,
    work_meter: &OperationWorkMeter,
    visit: impl FnOnce(&PaintScene<'_>) -> Result<T>,
) -> Result<T> {
    work_meter.checkpoint(OperationPhase::Emit)?;
    work_meter.charge_emit_work(
        layout
            .slices
            .len()
            .saturating_add(layout.legend_items.len()),
    )?;
    let settings = PieConfigView::new(config).render_settings();
    let (bounds, max_width) = pie_viewport(layout, model);
    if matches!(max_width, RootMaxWidth::CssSixSignificant(_))
        && layout
            .bounds
            .as_ref()
            .is_some_and(|bounds| !svg_bounds(bounds))
    {
        return Err(unsupported("Pie viewport geometry"));
    }
    let view_box = root_viewport
        .plan(RootViewportSpec::mermaid(bounds, settings.use_max_width).with_max_width(max_width))
        .map_err(|_| unsupported("Pie viewport geometry"))?
        .view_box()
        .ok_or_else(|| unsupported("Pie scene requires a viewBox"))?;
    if ![view_box.width, view_box.height]
        .into_iter()
        .all(|value| canonicalize_number(value) > 0.0)
    {
        return Err(unsupported("Pie viewport geometry"));
    }
    let canvas = canvas.map(checked_color).transpose()?;
    let viewport = SceneViewport {
        view_box: SceneBox {
            x: view_box.min_x,
            y: view_box.min_y,
            width: view_box.width,
            height: view_box.height,
        },
        width: view_box.width,
        height: view_box.height,
        canvas,
    };

    let center = Point::new(layout.center_x, layout.center_y);
    let center_effects = translation(center)?;
    let (content_width, gap, slice_stroke, slice_opacity) = match appearance {
        PieAppearance::Mermaid(plan) => {
            let style = plan.mermaid_style();
            let content_width = if settings.legend_position == PieLegendPosition::Left {
                style
                    .content_width()
                    .map_err(|_| unsupported("unprepared Pie legend geometry"))?
            } else {
                0.0
            };
            let css = style.css_binding();
            let (stroke, opacity) = if layout.slices.is_empty() {
                (None, None)
            } else {
                (
                    pie_stroke(&css.slice_stroke, &css.slice_stroke_width)?,
                    pie_opacity(&css.slice_opacity)?,
                )
            };
            (content_width, 0.0, stroke, opacity)
        }
        PieAppearance::Native(style) => {
            if style.slice_ordinals.len() != layout.slices.len()
                || (!layout.slices.is_empty() && style.data.fill_ink.is_empty())
                || ((!layout.slices.is_empty() || !layout.legend_items.is_empty())
                    && style.data.fill.is_empty())
            {
                return Err(unsupported("unpaired native Pie palette"));
            }
            (style.content_width, style.slice_gap_px, None, None)
        }
    };
    if !nonnegative_svg_number(layout.radius)
        || !nonnegative_svg_number(gap)
        || (settings.legend_position == PieLegendPosition::Left && !svg_number(content_width))
    {
        return Err(unsupported("Pie slice or legend geometry"));
    }
    let (offset_x, offset_y) = pie_group_offset(layout, settings.legend_position, content_width);
    let chart_effects = translation(center + (offset_x, offset_y))?;
    // Classic opacity composites the entire slice, including the overlap of its fill and stroke.
    let slice_effects = SceneGroupEffects {
        opacity: slice_opacity,
        ..chart_effects
    };
    let mut groups = Vec::new();
    if let PieAppearance::Mermaid(plan) = appearance {
        if !nonnegative_svg_number(layout.outer_radius) {
            return Err(unsupported("Pie outer circle radius"));
        }
        if canonicalize_number(layout.outer_radius) > 0.0 {
            let css = plan.mermaid_style().css_binding();
            let mut border = PositionedGroup::new("outer-circle", SceneRole::Annotation)
                .with_effects(chart_effects);
            border.push(SceneItem::Circle(SceneCircle {
                center: [0.0, 0.0],
                radius: layout.outer_radius,
                paint: ScenePaint {
                    fill: None,
                    stroke: pie_stroke(&css.outer_stroke, &css.outer_stroke_width)?,
                },
            }));
            groups.push(border);
        }
    }
    let inner_radius = settings.donut_hole * layout.radius;
    let mut percentages = Vec::new();
    for (index, slice) in layout.slices.iter().enumerate() {
        work_meter.charge_emit_work(1)?;
        if (matches!(appearance, PieAppearance::Mermaid(_)) || !settings.highlight_slice.is_empty())
            && pie_slice_class(settings.highlight_slice, &slice.label) != "pieCircle"
        {
            return Err(unsupported("Pie slice highlight"));
        }
        let fill = match appearance {
            PieAppearance::Mermaid(_) => solid_fill(&slice.fill)?,
            PieAppearance::Native(style) => Some(native_fill(style, style.slice_ordinals[index])?),
        };
        let mut group = PositionedGroup::new(format!("slice-{index}"), SceneRole::Node)
            .with_effects(slice_effects);
        group.path(
            slice_commands(slice, layout.radius, inner_radius, gap)?,
            ScenePaint {
                fill,
                stroke: slice_stroke,
            },
        );
        groups.push(group);
        percentages.push(format!("{}%", slice.percent));
    }

    let mut legend_labels = Vec::new();
    for item in &layout.legend_items {
        work_meter.charge_emit_work(1 + item.label.len().div_ceil(32))?;
        legend_labels.push(pie_legend_text(&item.label, item.value, model.show_data));
    }
    let native_ink = if let (PieAppearance::Native(style), Some(context)) =
        (appearance, native_context)
        && !layout.slices.is_empty()
    {
        if context
            .appearance_and_backdrop
            .is_some_and(|(_, backdrop)| backdrop.is_some())
        {
            work_meter.charge_emit_work(style.data.fill.len())?;
        }
        Some(style.percentage_ink(context.canvas_background, context.appearance_and_backdrop))
    } else {
        None
    };
    let host_canvas = canvas.map(|value| {
        let [r, g, b, a] = value.to_rgba8();
        Color::rgba(r, g, b, a)
    });
    if !percentages.is_empty() {
        let label_style = pie_label_style(appearance, PieTextRole::Section)?;
        for (index, (slice, text)) in layout.slices.iter().zip(&percentages).enumerate() {
            work_meter.charge_emit_work(1 + text.len().div_ceil(32))?;
            let fill = match appearance {
                PieAppearance::Mermaid(_) => label_style.fill,
                PieAppearance::Native(style) => {
                    let ordinal = style.slice_ordinals[index];
                    rgba(match &native_ink {
                        Some(ink) => ink(ordinal),
                        None => style.compact_percentage_ink(ordinal, host_canvas)?,
                    })
                }
            };
            let mut group =
                PositionedGroup::new(format!("percentage-{index}"), SceneRole::Annotation)
                    .with_effects(chart_effects);
            add_label(
                &mut group,
                text,
                Point::new(slice.text_x, slice.text_y),
                SceneTextAnchor::Middle,
                LabelStyle {
                    fill,
                    ..label_style
                },
                measurer,
            )?;
            groups.push(group);
        }
    }
    if let Some(title) = &layout.title {
        work_meter.charge_emit_work(1 + title.len().div_ceil(32))?;
        let mut group =
            PositionedGroup::new("title", SceneRole::Annotation).with_effects(center_effects);
        add_label(
            &mut group,
            title,
            Point::new(0.0, PIE_TITLE_BASELINE_Y_PX),
            SceneTextAnchor::Middle,
            pie_label_style(appearance, PieTextRole::Title)?,
            measurer,
        )?;
        groups.push(group);
    }

    if !legend_labels.is_empty() {
        let label_style = pie_label_style(appearance, PieTextRole::Legend)?;
        let text_position = match appearance {
            PieAppearance::Mermaid(_) => {
                Point::new(PIE_LEGEND_RECT_SIZE_PX + PIE_LEGEND_SPACING_PX, 14.0)
            }
            PieAppearance::Native(style) => {
                let extents = match native_context {
                    Some(context) => (context.title_vertical_extents)(&style.label),
                    None => svg_title_bbox_vertical_extents_px(&style.label),
                };
                Point::new(
                    PIE_LEGEND_RECT_SIZE_PX + style.legend_spacing,
                    native_legend_baseline_y(extents),
                )
            }
        };
        for (ordinal, (item, text)) in layout.legend_items.iter().zip(&legend_labels).enumerate() {
            work_meter.charge_emit_work(1 + text.len().div_ceil(32))?;
            let paint = match appearance {
                PieAppearance::Mermaid(_) => {
                    let color = solid_fill(&cssom_color_value(&item.fill))?;
                    ScenePaint {
                        fill: color,
                        stroke: color.map(|color| SceneStroke::new(color, 1.0)),
                    }
                }
                PieAppearance::Native(style) => ScenePaint {
                    fill: Some(native_fill(style, ordinal)?),
                    stroke: None,
                },
            };
            let effects = translation(center + (layout.legend_x, item.y))?;
            let mut group =
                PositionedGroup::new(format!("legend-{ordinal}"), SceneRole::Annotation)
                    .with_effects(effects);
            group.push(SceneItem::Rect(SceneRect {
                bounds: scene_box(rect(
                    0.0,
                    0.0,
                    PIE_LEGEND_RECT_SIZE_PX,
                    PIE_LEGEND_RECT_SIZE_PX,
                )?),
                radius: 0.0,
                paint,
            }));
            add_label(
                &mut group,
                text,
                text_position,
                SceneTextAnchor::Start,
                label_style,
                measurer,
            )?;
            groups.push(group);
        }
    }
    with_scene(
        &groups,
        viewport,
        SceneMetadata {
            title: model.acc_title.as_deref(),
            description: model.acc_descr.as_deref(),
        },
        work_meter,
        visit,
    )
}

fn translation(at: Point) -> Result<SceneGroupEffects> {
    if !svg_number(at.x) || !svg_number(at.y) {
        return Err(unsupported("Pie group position"));
    }
    Ok(SceneGroupEffects {
        transform: Some(SceneGroupTransform {
            columns: [[1.0, 0.0], [0.0, 1.0]],
            translation: [at.x, at.y],
        }),
        ..Default::default()
    })
}

fn slice_commands(
    slice: &PieSliceLayout,
    radius: f64,
    inner_radius: f64,
    gap: f64,
) -> Result<Vec<ScenePathCommand>> {
    if ![slice.start_angle, slice.end_angle]
        .into_iter()
        .all(svg_number)
        || slice.end_angle < slice.start_angle
    {
        return Err(unsupported("Pie slice angles"));
    }
    let mut commands = Vec::new();
    pie_slice_commands(slice, radius, inner_radius, gap, |command| {
        commands.push(match command {
            PiePathCommand::MoveTo(at) => ScenePathCommand::MoveTo(at),
            PiePathCommand::LineTo(at) => ScenePathCommand::LineTo(at),
            PiePathCommand::ArcTo {
                radius,
                large_arc,
                clockwise,
                end,
            } => ScenePathCommand::ArcTo {
                radii: [radius; 2],
                x_axis_rotation_deg: 0.0,
                large_arc,
                clockwise,
                end,
            },
            PiePathCommand::Close => ScenePathCommand::Close,
        });
    });
    Ok(commands)
}

fn is_valid_css_number(token: &str) -> bool {
    let bytes = token.as_bytes();
    let mut index = 0;
    if matches!(bytes.get(index), Some(b'+' | b'-')) {
        index += 1;
    }
    let int_start = index;
    while matches!(bytes.get(index), Some(b'0'..=b'9')) {
        index += 1;
    }
    let has_int = index > int_start;
    if matches!(bytes.get(index), Some(b'.')) {
        index += 1;
        let frac_start = index;
        while matches!(bytes.get(index), Some(b'0'..=b'9')) {
            index += 1;
        }
        if index == frac_start {
            return false;
        }
    } else if !has_int {
        return false;
    }
    if matches!(bytes.get(index), Some(b'e' | b'E')) {
        index += 1;
        if matches!(bytes.get(index), Some(b'+' | b'-')) {
            index += 1;
        }
        let exp_start = index;
        while matches!(bytes.get(index), Some(b'0'..=b'9')) {
            index += 1;
        }
        if index == exp_start {
            return false;
        }
    }
    index == bytes.len()
}

fn pie_opacity(value: &str) -> Result<Option<f64>> {
    let value = value.trim();
    let opacity = if let Some(percent) = value.strip_suffix('%') {
        is_valid_css_number(percent)
            .then(|| percent.parse::<f64>().ok().map(|value| value / 100.0))
            .flatten()
    } else {
        is_valid_css_number(value)
            .then(|| value.parse::<f64>().ok())
            .flatten()
    }
    .filter(|opacity| (0.0..=1.0).contains(opacity))
    .ok_or_else(|| unsupported("Pie slice opacity"))?;
    Ok((opacity != 1.0).then_some(opacity))
}

fn checked_color(color: SceneColor) -> Result<SceneColor> {
    if ![color.red, color.green, color.blue]
        .into_iter()
        .all(|value| (0.0..=255.0).contains(&value))
        || !(0.0..=1.0).contains(&color.alpha)
    {
        return Err(unsupported("Pie color channels"));
    }
    Ok(color)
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

fn solid_fill(value: &str) -> Result<Option<SceneColor>> {
    fill(value)?.map(checked_color).transpose()
}

fn pie_stroke(color: &str, width: &str) -> Result<Option<SceneStroke>> {
    let width = parse_css_absolute_length_px(width)
        .filter(|&width| nonnegative_svg_number(width))
        .ok_or_else(|| unsupported("Pie stroke width"))?;
    Ok(solid_fill(color)?.map(|color| SceneStroke::new(color, width)))
}

fn native_fill(style: &PieNativeStyle, ordinal: usize) -> Result<SceneColor> {
    if style.uses_pattern(ordinal) {
        return Err(unsupported("native Pie pattern"));
    }
    opacity_color(rgba(style.data.fill(ordinal)), style.slice_opacity)
}

fn classic_label_style(plan: &PieThemePlan, role: PieTextRole) -> Result<LabelStyle<'_>> {
    let css = plan.mermaid_style().css_binding();
    Ok(LabelStyle {
        family: plan.common_css().font_family(),
        size: css
            .compact_text_size(role)
            .ok_or_else(|| unsupported("Pie font size"))?,
        weight: None,
        fill: checked_color(ink(css.text_fill(role))?)?,
    })
}

fn pie_label_style(appearance: &PieAppearance, role: PieTextRole) -> Result<LabelStyle<'_>> {
    match appearance {
        PieAppearance::Mermaid(plan) => classic_label_style(plan, role),
        PieAppearance::Native(style) => match role {
            PieTextRole::Title => {
                LabelStyle::from_text_style(&style.title, rgba(style.title_color))
            }
            PieTextRole::Section | PieTextRole::Legend => {
                LabelStyle::from_text_style(&style.label, rgba(style.legend_color))
            }
        },
    }
}

fn add_label<'a>(
    group: &mut PositionedGroup<'a>,
    text: &'a str,
    at: Point,
    anchor: SceneTextAnchor,
    style: LabelStyle<'a>,
    measurer: &dyn TextMeasurer,
) -> Result<()> {
    if !svg_number(at.x) || !svg_number(at.y) || !nonnegative_svg_number(style.size) {
        return Err(unsupported("Pie text geometry"));
    }
    if let Some(label) = label(text, at, anchor, LabelBaseline::Alphabetic, style, measurer)? {
        group.push_label(label);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
