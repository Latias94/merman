use merman_model::{
    families::quadrant_chart::QuadrantChartDiagramModel, presentation::PresentationConfig,
};
use merman_render_core::{
    Result,
    mermaid_style::{parse_svg_number_or_px, resolve_explicit_css_absolute_font_size_px},
    paint_scene::{positioned::*, *},
    resources::OperationWorkMeter,
    root_svg::RootViewportContext,
    text::TextMeasurer,
};

use super::{QuadrantChartDiagramLayout, QuadrantChartPointThemePlan, QuadrantChartTextData};

#[allow(clippy::too_many_arguments)]
pub fn with_quadrantchart_compact_scene<T>(
    layout: &QuadrantChartDiagramLayout,
    model: &QuadrantChartDiagramModel,
    theme: &QuadrantChartPointThemePlan,
    config: &PresentationConfig,
    measurer: &dyn TextMeasurer,
    context: &RootViewportContext<'_>,
    canvas: Option<SceneColor>,
    meter: &OperationWorkMeter,
    visit: impl FnOnce(&PaintScene<'_>) -> Result<T>,
) -> Result<T> {
    let (min_y, max_y) = layout.viewport_y_extents();
    let mut bounds = rect(0.0, min_y, layout.width, max_y - min_y)?;
    let mut groups = Vec::new();
    for (index, quadrant) in layout.quadrants.iter().enumerate() {
        meter.charge_emit_work(1)?;
        let body = rect(quadrant.x, quadrant.y, quadrant.width, quadrant.height)?;
        let mut group = PositionedGroup::new(format!("quadrant-{}", index + 1), SceneRole::Cluster);
        group.push(SceneItem::Rect(SceneRect {
            bounds: scene_box(body),
            radius: 0.0,
            paint: ScenePaint {
                fill: fill(&quadrant.fill)?,
                stroke: None,
            },
        }));
        add_label(
            &mut group,
            &mut bounds,
            &quadrant.text,
            theme,
            false,
            measurer,
            meter,
        )?;
        groups.push(group);
    }
    let mut borders = PositionedGroup::new("dividers", SceneRole::Annotation);
    for line in &layout.border_lines {
        meter.charge_emit_work(1)?;
        let from = Point::new(line.x1, line.y1);
        let to = Point::new(line.x2, line.y2);
        if !from.is_finite()
            || !to.is_finite()
            || !line.stroke_width.is_finite()
            || line.stroke_width < 0.0
        {
            return Err(unsupported("quadrant chart border geometry"));
        }
        if let Some(color) = fill(&line.stroke_fill)? {
            borders.line(
                [from.x, from.y],
                [to.x, to.y],
                SceneStroke::new(color, line.stroke_width),
            );
            bounds = bounds.union(
                Rect::from_points(from, to)
                    .inflate(line.stroke_width / 2.0, line.stroke_width / 2.0),
            );
        }
    }
    groups.push(borders);

    for (index, (point, source)) in layout.points.iter().zip(&model.points).enumerate() {
        meter.charge_emit_work(1)?;
        if ![source.x, source.y, point.x, point.y, point.radius]
            .into_iter()
            .all(f64::is_finite)
            || point.radius < 0.0
        {
            return Err(unsupported("quadrant chart non-finite point geometry"));
        }
        let width = parse_svg_number_or_px(&point.stroke_width)
            .or_else(|| resolve_explicit_css_absolute_font_size_px(&point.stroke_width))
            .ok_or_else(|| unsupported("quadrant chart point stroke width"))?;
        if width < 0.0 || !width.is_finite() {
            return Err(unsupported("quadrant chart point stroke width"));
        }
        // Upstream's generated Khroma point color has NaN lightness when no explicit
        // point paint is supplied. The invalid presentation attribute inherits root fill.
        // An invalid stroke attribute falls back to SVG's initial `none`.
        let class = source
            .class_name
            .as_ref()
            .and_then(|name| model.classes.get(name));
        let generated = theme.native_title_style().is_none()
            && !config.explicit_config_owns_path("themeVariables.quadrantPointFill");
        let fallback_fill = generated
            && source.styles.color.is_none()
            && class.is_none_or(|class| class.color.is_none())
            && point.fill.contains("NaN%");
        let fallback_stroke = generated
            && source.styles.stroke_color.is_none()
            && class.is_none_or(|class| class.stroke_color.is_none())
            && point.stroke_color.contains("NaN%");
        let color = if fallback_fill {
            theme.common_css().text_color()
        } else {
            &point.fill
        };
        let stroke = if fallback_stroke {
            "none"
        } else {
            &point.stroke_color
        };
        let paint = paint(color, stroke, width)?;
        let extent = point.radius + paint.stroke.map_or(0.0, |stroke| stroke.width / 2.0);
        let mut group = PositionedGroup::new(format!("point-{index}"), SceneRole::Node);
        if point.radius > 0.0 {
            group.push(SceneItem::Circle(SceneCircle {
                center: [point.x, point.y],
                radius: point.radius,
                paint,
            }));
            bounds = bounds.union(rect(
                point.x - extent,
                point.y - extent,
                2.0 * extent,
                2.0 * extent,
            )?);
        }
        add_label(
            &mut group,
            &mut bounds,
            &point.text,
            theme,
            false,
            measurer,
            meter,
        )?;
        groups.push(group);
    }
    for (index, axis) in layout.axis_labels.iter().enumerate() {
        let mut group = PositionedGroup::new(format!("axis-label-{index}"), SceneRole::Annotation);
        add_label(&mut group, &mut bounds, axis, theme, false, measurer, meter)?;
        groups.push(group);
    }
    if let Some(title) = &layout.title {
        let mut group = PositionedGroup::new("title", SceneRole::Annotation);
        add_label(&mut group, &mut bounds, title, theme, true, measurer, meter)?;
        groups.push(group);
    }
    with_scene(
        &groups,
        viewport(bounds, context, canvas)?,
        SceneMetadata {
            title: model
                .acc_title
                .as_deref()
                .or(layout.title.as_ref().map(|title| title.text.as_str())),
            description: model.acc_descr.as_deref(),
        },
        meter,
        visit,
    )
}

fn add_label<'a>(
    group: &mut PositionedGroup<'a>,
    bounds: &mut Rect,
    data: &'a QuadrantChartTextData,
    theme: &'a QuadrantChartPointThemePlan,
    is_title: bool,
    measurer: &dyn TextMeasurer,
    meter: &OperationWorkMeter,
) -> Result<()> {
    meter.charge_emit_work(1 + data.text.len().div_ceil(32))?;
    let (family, weight) = match theme.native_title_style() {
        Some((family, weight, _)) if is_title => (family, Some(weight)),
        Some((_, _, weight)) => (theme.common_css().font_family(), Some(weight)),
        None => (theme.common_css().font_family(), None),
    };
    let style = LabelStyle {
        family,
        size: data.font_size,
        weight,
        fill: ink(&data.fill)?,
    };
    let anchor = if data.vertical_pos == "left" {
        SceneTextAnchor::Start
    } else {
        SceneTextAnchor::Middle
    };
    let baseline = match data.horizontal_pos.as_str() {
        "top" => LabelBaseline::Hanging,
        "bottom" => LabelBaseline::Bottom,
        _ => LabelBaseline::Middle,
    };
    let at = Point::new(data.x, data.y);
    let position = if data.rotation == 0.0 {
        at
    } else {
        Point::ORIGIN
    };
    if let Some(label) = label(&data.text, position, anchor, baseline, style, measurer)? {
        let reserved = label.bounds();
        let reserved = if data.rotation == 0.0 {
            reserved
        } else {
            let (effects, transform) = rotation(at, data.rotation)?;
            group.effects = Some(effects);
            transform.transform_rect_bbox(reserved)
        };
        *bounds = bounds.union(reserved);
        group.push_label(label);
    }
    Ok(())
}
