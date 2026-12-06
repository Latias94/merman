use merman_model::{OperationPhase, families::radar::RadarDiagramModel};
use merman_render_core::{
    LayoutPoint, Result,
    mermaid_style::{CssFontSizeContext, css_font_size_override, resolve_mermaid_font_size_px},
    number_format::canonicalize_number,
    paint_scene::{positioned::*, *},
    resources::OperationWorkMeter,
    root_svg::RootViewportContext,
    text::{FontStyle, TextMeasurer, parse_css_font_stack},
};

use crate::geometry_limits::{nonnegative_svg_number, svg_number};

use super::{
    RadarDiagramLayout, RadarStyle,
    layout::{LEGEND_SWATCH_SIZE, LEGEND_TEXT_OFFSET, round_curve_segments},
    svg::{axis_label_placement, effective_title, legend_label},
};

/// Projects the prepared Radar plot, its independent legend, and its accessible metadata.
#[allow(clippy::too_many_arguments)]
pub fn with_radar_compact_scene<T>(
    layout: &RadarDiagramLayout,
    model: &RadarDiagramModel,
    style: &RadarStyle,
    diagram_title: Option<&str>,
    measurer: &dyn TextMeasurer,
    root_viewport: &RootViewportContext<'_>,
    canvas: Option<SceneColor>,
    work_meter: &OperationWorkMeter,
    visit: impl FnOnce(&PaintScene<'_>) -> Result<T>,
) -> Result<T> {
    work_meter.checkpoint(OperationPhase::Emit)?;
    let typography = &style.typography;
    let graticules = if typography.show_grid() {
        layout.graticules.as_slice()
    } else {
        &[]
    };
    work_meter.charge_emit_work(
        graticules
            .len()
            .saturating_add(layout.axes.len())
            .saturating_add(layout.curves.len())
            .saturating_add(layout.legend_items.len()),
    )?;
    let viewport = viewport(
        rect(0.0, 0.0, layout.svg_width, layout.svg_height)?,
        root_viewport,
        canvas.map(checked_color).transpose()?,
    )
    .map_err(|_| unsupported("Radar viewport geometry"))?;
    if ![viewport.width, viewport.height]
        .into_iter()
        .all(|value| canonicalize_number(value) > 0.0)
    {
        return Err(unsupported("Radar viewport geometry"));
    }
    let center = (layout.center_x, layout.center_y);
    checked_point([0.0, 0.0], center)?;
    let effects = SceneGroupEffects {
        transform: Some(SceneGroupTransform {
            columns: [[1.0, 0.0], [0.0, 1.0]],
            translation: [center.0, center.1],
        }),
        ..Default::default()
    };
    let mut groups = Vec::new();
    let theme = typography.css_binding();
    if !graticules.is_empty() {
        let paint = fill_opacity_paint(
            &theme.graticule_color,
            &theme.graticule_color,
            theme.graticule_stroke_width,
            theme.graticule_opacity,
        )?;
        let pad = stroke_pad(paint.stroke);
        let mut grid = PositionedGroup::new("graticules", SceneRole::Cluster).with_effects(effects);
        for graticule in graticules {
            work_meter.charge_emit_work(1)?;
            if graticule.kind == "polygon" {
                add_polygon(
                    &mut grid,
                    &graticule.points,
                    paint,
                    center,
                    viewport.view_box,
                    work_meter,
                )?;
            } else if let Some(radius) = graticule.r {
                if !nonnegative_svg_number(radius) {
                    return Err(unsupported("Radar graticule radius"));
                }
                if radius == 0.0 {
                    continue;
                }
                if canonicalize_number(radius) <= 0.0 {
                    return Err(unsupported("Radar graticule radius"));
                }
                checked_point([radius, radius], center)?;
                checked_point([-radius, -radius], center)?;
                ensure_in_viewport(
                    center.0 - radius - pad,
                    center.1 - radius - pad,
                    center.0 + radius + pad,
                    center.1 + radius + pad,
                    viewport.view_box,
                )?;
                grid.push(SceneItem::Circle(SceneCircle {
                    center: [0.0, 0.0],
                    radius,
                    paint,
                }));
            }
        }
        groups.push(grid);
    }

    let family = typography.font_family_css();
    let (title_family, title_weight, label_weight) = match typography.native_text_style() {
        Some((title_family, title_weight, label_weight)) => {
            if ![title_weight, label_weight]
                .into_iter()
                .all(|weight| (1..=1000).contains(&weight))
            {
                return Err(unsupported("Radar font weight"));
            }
            (title_family, Some(title_weight), Some(label_weight))
        }
        None => (family, None, None),
    };
    let root_size_css = typography.font_size_css();
    let root_size = font_size(root_size_css, 16.0)?;
    let axis_font_stack = if layout.axes.is_empty() {
        None
    } else {
        work_meter.charge_emit_work(1 + family.len().div_ceil(32))?;
        Some(parse_css_font_stack(family).ok_or_else(|| unsupported("Radar axis font stack"))?)
    };
    let axis_fonts = axis_font_stack
        .iter()
        .flat_map(|stack| stack.resolved_families())
        .map(|(name, generic)| {
            generic.map_or(SceneFontFamily::Named(name), SceneFontFamily::Generic)
        })
        .collect::<Vec<_>>();
    if !layout.axes.is_empty() {
        let stroke =
            fill_opacity_paint("none", &theme.axis_color, theme.axis_stroke_width, 1.0)?.stroke;
        let label_style = LabelStyle {
            family,
            size: font_size(theme.axis_label_font_size.css(), root_size)?,
            weight: label_weight,
            fill: checked_color(ink(theme
                .axis_label_color
                .as_deref()
                .unwrap_or(&theme.text_color))?)?,
        };
        for (index, axis) in layout.axes.iter().enumerate() {
            work_meter.charge_emit_work(1 + axis.label.len().div_ceil(32))?;
            let mut group = PositionedGroup::new(format!("axis-{index}"), SceneRole::Annotation)
                .with_effects(effects);
            let end = checked_point([axis.line_x2, axis.line_y2], center)?;
            if let Some(stroke) = stroke {
                let pad = stroke.width / 2.0;
                ensure_point_in_viewport([0.0, 0.0], center, pad, viewport.view_box)?;
                ensure_point_in_viewport(end, center, pad, viewport.view_box)?;
                group.line([0.0, 0.0], end, stroke);
            }
            let (position, anchor, baseline) = axis_label_placement(axis);
            checked_point(position, center)?;
            let anchor = match anchor {
                "start" => SceneTextAnchor::Start,
                "end" => SceneTextAnchor::End,
                _ => SceneTextAnchor::Middle,
            };
            let seat = match baseline {
                "central" => LabelBaseline::Middle,
                "hanging" => LabelBaseline::Hanging,
                _ => LabelBaseline::Alphabetic,
            };
            let [x, y] = position;
            ensure_point_in_viewport(position, center, 0.0, viewport.view_box)?;
            if let Some(label) = label(
                &axis.label,
                Point::new(x, y),
                anchor,
                seat,
                label_style,
                measurer,
            )? {
                if baseline == "central" {
                    // Middle supplies the reserved bounds. SVG central remains the paint baseline.
                    group.push(SceneItem::Text(SceneText {
                        text: &axis.label,
                        position,
                        dy: 0.0,
                        anchor,
                        baseline: SceneTextBaseline::Central,
                        style: SceneTextStyle {
                            families: &axis_fonts,
                            size: label_style.size,
                            weight: label_style.weight,
                            style: FontStyle::Normal,
                            fill: label_style.fill,
                        },
                        reserved_bounds: Some(scene_box(label.bounds())),
                    }));
                } else {
                    group.push_label(label);
                }
            }
            groups.push(group);
        }
    }

    let series_paint = |index, stroke_width| {
        let colors = usize::try_from(index)
            .ok()
            .and_then(|index| style.series_paint.paints(model.curves.len()).nth(index));
        let (stroke, fill, opacity) = colors.map_or(
            ("none", theme.text_color.as_str(), 1.0),
            |(stroke, fill)| (stroke, fill, theme.curve_opacity),
        );
        fill_opacity_paint(fill, stroke, stroke_width, opacity)
    };
    let polygon_curves = model.options.graticule.trim() == "polygon";
    for curve in &layout.curves {
        work_meter.charge_emit_work(1)?;
        if curve.points.is_empty() {
            if !curve.path_d.is_empty() {
                return Err(unsupported("Radar curve is missing structured points"));
            }
            continue;
        }
        let paint = series_paint(curve.class_index, theme.curve_stroke_width)?;
        let mut group =
            PositionedGroup::new(format!("curve-{}", curve.class_index), SceneRole::Node)
                .with_effects(effects);
        if polygon_curves || curve.points.len() < 2 {
            add_polygon(
                &mut group,
                &curve.points,
                paint,
                center,
                viewport.view_box,
                work_meter,
            )?;
        } else {
            work_meter.charge_emit_work(curve.points.len())?;
            let pad = stroke_pad(paint.stroke);
            let start = point(&curve.points[0], center)?;
            ensure_point_in_viewport(start, center, pad, viewport.view_box)?;
            let mut commands = vec![ScenePathCommand::MoveTo(start)];
            for segment in round_curve_segments(&curve.points, style.curve_tension, center) {
                work_meter.checkpoint(OperationPhase::Emit)?;
                let segment = segment.map_err(|_| unsupported("Radar curve control points"))?;
                let control1 = point(&segment.control1, center)?;
                let control2 = point(&segment.control2, center)?;
                let end = point(&segment.end, center)?;
                for pt in [control1, control2, end] {
                    ensure_point_in_viewport(pt, center, pad, viewport.view_box)?;
                }
                commands.push(ScenePathCommand::CubicTo {
                    control1,
                    control2,
                    end,
                });
            }
            commands.push(ScenePathCommand::Close);
            group.path(commands, paint);
        }
        groups.push(group);
    }

    if !layout.legend_items.is_empty() {
        let style = LabelStyle {
            family,
            size: font_size(theme.legend_font_size.css(), root_size)?,
            weight: label_weight,
            fill: checked_color(ink(&theme.text_color)?)?,
        };
        for item in &layout.legend_items {
            let text = legend_label(model, item.class_index);
            work_meter.charge_emit_work(1 + text.len().div_ceil(32))?;
            let mut group = PositionedGroup::new(
                format!("legend-{}", item.class_index),
                SceneRole::Annotation,
            )
            .with_effects(effects);
            checked_point([item.x, item.y], center)?;
            checked_point(
                [item.x + LEGEND_SWATCH_SIZE, item.y + LEGEND_SWATCH_SIZE],
                center,
            )?;
            let swatch_paint = series_paint(item.class_index, 1.0)?;
            let swatch_pad = stroke_pad(swatch_paint.stroke);
            ensure_in_viewport(
                center.0 + item.x - swatch_pad,
                center.1 + item.y - swatch_pad,
                center.0 + item.x + LEGEND_SWATCH_SIZE + swatch_pad,
                center.1 + item.y + LEGEND_SWATCH_SIZE + swatch_pad,
                viewport.view_box,
            )?;
            group.push(SceneItem::Rect(SceneRect {
                bounds: scene_box(rect(
                    item.x,
                    item.y,
                    LEGEND_SWATCH_SIZE,
                    LEGEND_SWATCH_SIZE,
                )?),
                radius: 0.0,
                paint: swatch_paint,
            }));
            let [x, y] = checked_point([item.x + LEGEND_TEXT_OFFSET, item.y], center)?;
            ensure_point_in_viewport([x, y], center, 0.0, viewport.view_box)?;
            if let Some(label) = label(
                text,
                Point::new(x, y),
                SceneTextAnchor::Start,
                LabelBaseline::Hanging,
                style,
                measurer,
            )? {
                group.push_label(label);
            }
            groups.push(group);
        }
    }
    if let Some(title) = effective_title(model, diagram_title) {
        work_meter.charge_emit_work(1 + title.len().div_ceil(32))?;
        let style = LabelStyle {
            family: title_family,
            size: font_size(root_size_css, root_size)?,
            weight: title_weight,
            fill: checked_color(ink(&theme.title_color)?)?,
        };
        let [x, y] = checked_point([0.0, layout.title_y], center)?;
        ensure_point_in_viewport([x, y], center, 0.0, viewport.view_box)?;
        if let Some(label) = label(
            title,
            Point::new(x, y),
            SceneTextAnchor::Middle,
            LabelBaseline::Hanging,
            style,
            measurer,
        )? {
            let mut group =
                PositionedGroup::new("title", SceneRole::Annotation).with_effects(effects);
            group.push_label(label);
            groups.push(group);
        }
    }
    with_scene(
        &groups,
        viewport,
        SceneMetadata {
            title: model.acc_title.as_deref().filter(|value| !value.is_empty()),
            description: model.acc_descr.as_deref().filter(|value| !value.is_empty()),
        },
        work_meter,
        visit,
    )
}

fn font_size(value: &str, parent_size: f64) -> Result<f64> {
    if css_font_size_override(&format!("font-size:{value}")).is_none() {
        return Ok(parent_size);
    }
    resolve_mermaid_font_size_px(value, CssFontSizeContext::new(parent_size, 16.0))
        .filter(|&size| nonnegative_svg_number(size))
        .ok_or_else(|| unsupported("Radar font size"))
}

fn stroke_pad(stroke: Option<SceneStroke>) -> f64 {
    stroke.map_or(0.0, |stroke| stroke.width / 2.0)
}

fn ensure_in_viewport(min_x: f64, min_y: f64, max_x: f64, max_y: f64, vb: SceneBox) -> Result<()> {
    if ![min_x, min_y, max_x, max_y].into_iter().all(f64::is_finite)
        || min_x < vb.x
        || min_y < vb.y
        || max_x > vb.x + vb.width
        || max_y > vb.y + vb.height
    {
        return Err(unsupported("Radar overflow bounds"));
    }
    Ok(())
}

fn ensure_point_in_viewport(
    [x, y]: [f64; 2],
    (center_x, center_y): (f64, f64),
    pad: f64,
    vb: SceneBox,
) -> Result<()> {
    ensure_in_viewport(
        center_x + x - pad,
        center_y + y - pad,
        center_x + x + pad,
        center_y + y + pad,
        vb,
    )
}

fn checked_color(color: SceneColor) -> Result<SceneColor> {
    if ![color.red, color.green, color.blue]
        .into_iter()
        .all(|value| (0.0..=255.0).contains(&value))
        || !(0.0..=1.0).contains(&color.alpha)
    {
        return Err(unsupported("Radar color channels"));
    }
    Ok(color)
}

fn fill_opacity_paint(fill: &str, stroke: &str, width: f64, opacity: f64) -> Result<ScenePaint> {
    if !(0.0..=1.0).contains(&opacity) || !nonnegative_svg_number(width) {
        return Err(unsupported("Radar paint opacity or stroke width"));
    }
    let mut paint = paint(fill, stroke, width)?;
    paint.fill = paint
        .fill
        .map(|color| opacity_color(checked_color(color)?, opacity))
        .transpose()?;
    if let Some(stroke) = paint.stroke {
        checked_color(stroke.color)?;
    }
    Ok(paint)
}

fn checked_point([x, y]: [f64; 2], (center_x, center_y): (f64, f64)) -> Result<[f64; 2]> {
    if ![x, y, x + center_x, y + center_y]
        .into_iter()
        .all(svg_number)
    {
        return Err(unsupported("Radar non-finite or out-of-range coordinates"));
    }
    Ok([x, y])
}

fn point(point: &LayoutPoint, center: (f64, f64)) -> Result<[f64; 2]> {
    checked_point([point.x, point.y], center)
}

fn add_polygon(
    group: &mut PositionedGroup<'_>,
    points: &[LayoutPoint],
    paint: ScenePaint,
    center: (f64, f64),
    view_box: SceneBox,
    meter: &OperationWorkMeter,
) -> Result<()> {
    meter.charge_emit_work(points.len())?;
    let pad = stroke_pad(paint.stroke);
    let points = points
        .iter()
        .map(|p| {
            meter.checkpoint(OperationPhase::Emit)?;
            let pt = point(p, center)?;
            ensure_point_in_viewport(pt, center, pad, view_box)?;
            Ok(pt)
        })
        .collect::<Result<Vec<_>>>()?;
    match points.as_slice() {
        [] | [_] => {}
        [from, to] => {
            if let Some(stroke) = paint
                .stroke
                .filter(|stroke| stroke.width > 0.0 && stroke.color.alpha > 0.0)
            {
                group.line(*from, *to, stroke);
            }
        }
        _ => group.polygon(points, paint),
    }
    Ok(())
}

#[cfg(test)]
mod tests;
