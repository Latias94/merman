#![forbid(unsafe_code)]

use std::collections::HashMap;

use merman_model::{OperationPhase, families::venn::VennDiagramModel, text::is_xml_1_0_char};
use merman_render_core::{
    Result,
    mermaid_style::parse_css_absolute_length_px,
    number_format::canonicalize_number,
    paint_scene::{positioned::*, *},
    resources::OperationWorkMeter,
    root_svg::{DiagramBounds, RootViewportContext, RootViewportSpec},
    text::{TextMeasurer, parse_css_font_stack},
};
use svgtypes::{PathParser, PathSegment};

use super::{
    VennDiagramLayout, VennStyle, VennTextNodeLayout, rendered_area_label,
    rendered_text_node_label, theme::VennAreaPaintBinding,
};

const TEXT_NODE_LINE_HEIGHT_FACTOR: f64 = 1.2;

/// Projects the prepared Venn diagram into a borrowed native-compact paint scene.
#[allow(clippy::too_many_arguments)]
pub fn with_venn_compact_scene<T>(
    layout: &VennDiagramLayout,
    model: &VennDiagramModel,
    style: &VennStyle,
    diagram_title: Option<&str>,
    measurer: &dyn TextMeasurer,
    root_viewport: &RootViewportContext<'_>,
    canvas: Option<SceneColor>,
    work_meter: &OperationWorkMeter,
    visit: impl FnOnce(&PaintScene<'_>) -> Result<T>,
) -> Result<T> {
    work_meter.checkpoint(OperationPhase::Emit)?;
    let theme = style.css_binding();
    if theme.is_hand_drawn {
        #[cfg(not(feature = "rough-svg"))]
        return Err(super::missing_rough_svg());
        #[cfg(feature = "rough-svg")]
        return Err(unsupported("venn hand-drawn look"));
    }
    if theme.areas.len() != layout.areas.len() {
        return Err(unsupported("venn area paint mismatch"));
    }
    if !positive_svg_number(layout.width)
        || !positive_svg_number(layout.height)
        || !svg_number(layout.title_height)
        || !nonnegative_svg_number(layout.scale)
    {
        return Err(unsupported("venn viewport geometry"));
    }
    let view_box = root_viewport
        .plan(RootViewportSpec::mermaid(
            DiagramBounds::from_view_box(0.0, 0.0, layout.width, layout.height),
            layout.use_max_width,
        ))
        .map_err(|_| unsupported("venn viewport geometry"))?
        .view_box()
        .ok_or_else(|| unsupported("venn scene requires a viewBox"))?;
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
        return Err(unsupported("venn viewport geometry"));
    }
    let scene_viewport = SceneViewport {
        view_box: scene_box(view),
        width: view_box.width,
        height: view_box.height,
        canvas: canvas.map(checked_color).transpose()?,
    };

    if has_important(theme.set_text_color.as_deref())
        || has_important(theme.text_node_color.as_deref())
        || has_important(theme.inherited_text_fill.as_deref())
    {
        return Err(unsupported("venn important CSS override"));
    }

    let body_family = style.font_family_css();
    let (title_family, title_weight, label_weight) = match style.native_text_style() {
        Some((title_family, title_weight, label_weight)) => {
            if !(1..=1000).contains(&title_weight) || !(1..=1000).contains(&label_weight) {
                return Err(unsupported("venn font weight"));
            }
            (title_family, Some(title_weight), Some(label_weight))
        }
        None => (body_family, None, None),
    };

    let title = model
        .title
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .or_else(|| {
            diagram_title
                .map(str::trim)
                .filter(|value| !value.is_empty())
        });
    let title_size = if title.is_some() {
        let size = style.title_font_size(layout.scale);
        if !nonnegative_svg_number(size) || (size > 0.0 && canonicalize_number(size) <= 0.0) {
            return Err(unsupported("venn title font size"));
        }
        size
    } else {
        0.0
    };
    if title.is_some() && title_size > 0.0 {
        validate_font_stack(title_family, work_meter)?;
    }

    let area_font_size = style.area_font_size(layout.scale);
    if !nonnegative_svg_number(area_font_size)
        || (area_font_size > 0.0 && canonicalize_number(area_font_size) <= 0.0)
    {
        return Err(unsupported("venn area font size"));
    }

    let mut body_font_validated = false;
    let mut ensure_body_font = |meter: &OperationWorkMeter| -> Result<()> {
        if !body_font_validated {
            validate_font_stack(body_family, meter)?;
            body_font_validated = true;
        }
        Ok(())
    };

    // Prepare wrapped text nodes before creating groups so PositionedLabel borrows stay valid.
    let prepared_text_areas = if layout.text_areas.is_empty() {
        Vec::new()
    } else {
        let mut nodes_by_sets: HashMap<&[String], Vec<&VennTextNodeLayout>> = HashMap::new();
        for node in &layout.text_nodes {
            work_meter.charge_emit_work(1 + node.sets.len())?;
            nodes_by_sets
                .entry(node.sets.as_slice())
                .or_default()
                .push(node);
        }
        let mut areas = Vec::with_capacity(layout.text_areas.len());
        for (area_index, text_area) in layout.text_areas.iter().enumerate() {
            work_meter.charge_emit_work(1 + text_area.sets.len())?;
            let font_size = text_area.font_size;
            if !nonnegative_svg_number(font_size)
                || (font_size > 0.0 && canonicalize_number(font_size) <= 0.0)
            {
                return Err(unsupported("venn text node font size"));
            }
            let nodes = nodes_by_sets
                .get(text_area.sets.as_slice())
                .map_or(&[][..], Vec::as_slice);
            let mut prepared_nodes = Vec::with_capacity(nodes.len());
            for (node_index, node) in nodes.iter().enumerate() {
                work_meter.charge_emit_work(1)?;
                let bounds = rect(node.x, node.y, node.width, node.height)?;
                if ![bounds.x0, bounds.y0, bounds.x1, bounds.y1]
                    .into_iter()
                    .all(svg_number)
                {
                    return Err(unsupported("venn text node geometry"));
                }
                let text = rendered_text_node_label(node);
                if contains_html_markup(text) {
                    return Err(unsupported("venn raw html text"));
                }
                if font_size == 0.0 || text.trim().is_empty() {
                    continue;
                }
                ensure_body_font(work_meter)?;
                let color_css = theme
                    .text_node_colors
                    .get(&node.id)
                    .map(String::as_str)
                    .or(theme.text_node_color.as_deref())
                    .or(theme.inherited_text_fill.as_deref())
                    .unwrap_or("#000");
                let fill_color = checked_color(ink(color_css)?)?;
                let label_style = LabelStyle {
                    family: body_family,
                    size: font_size,
                    weight: label_weight,
                    fill: fill_color,
                };
                let lines = wrap_text_words(text, node.width, label_style, measurer, work_meter)?;
                if !lines.is_empty() {
                    prepared_nodes.push(PreparedTextNode {
                        group_id: format!("text-node-{area_index}-{node_index}"),
                        center_x: node.x + node.width / 2.0,
                        center_y: node.y + node.height / 2.0,
                        font_size,
                        fill: fill_color,
                        lines,
                    });
                }
            }
            areas.push(prepared_nodes);
        }
        areas
    };

    let body_effects = (layout.title_height != 0.0).then_some(SceneGroupEffects {
        transform: Some(SceneGroupTransform {
            columns: [[1.0, 0.0], [0.0, 1.0]],
            translation: [0.0, layout.title_height],
        }),
        ..Default::default()
    });

    let mut groups: Vec<PositionedGroup<'_>> = Vec::new();

    if let Some(title_text) = title
        && title_size > 0.0
    {
        if contains_html_markup(title_text) {
            return Err(unsupported("venn raw html text"));
        }
        work_meter.charge_emit_work(1 + title_text.len().div_ceil(32))?;
        let title_fill = checked_color(ink(&theme.title_color)?)?;
        let title_style = LabelStyle {
            family: title_family,
            size: title_size,
            weight: title_weight,
            fill: title_fill,
        };
        let title_x = layout.width / 2.0;
        if let Some(positioned) = label(
            title_text,
            Point::new(title_x, title_size),
            SceneTextAnchor::Middle,
            LabelBaseline::Middle,
            title_style,
            measurer,
        )? {
            let mut group = PositionedGroup::new("title", SceneRole::Annotation);
            group.push_label(positioned);
            groups.push(group);
        }
    }

    for (area_index, (area, paint_binding)) in layout.areas.iter().zip(&theme.areas).enumerate() {
        work_meter.charge_emit_work(1)?;
        let mut group = PositionedGroup::new(format!("area-{area_index}"), SceneRole::Node);
        if let Some(effects) = body_effects {
            group = group.with_effects(effects);
        }
        let mut has_items = false;
        let label_text = rendered_area_label(area);
        let label_color_css = match paint_binding {
            VennAreaPaintBinding::Circle(circle_paint) => {
                let fill_opacity = parse_css_opacity(&circle_paint.fill_opacity)?;
                let fill_color = fill(&circle_paint.fill)?
                    .map(|color| opacity_color(checked_color(color)?, fill_opacity))
                    .transpose()?;
                let stroke_width = parse_css_absolute_length_px(&circle_paint.stroke_width)
                    .filter(|&width| nonnegative_svg_number(width))
                    .ok_or_else(|| unsupported("venn stroke width"))?;
                let stroke_color = fill(&circle_paint.stroke)?
                    .map(|color| opacity_color(checked_color(color)?, 0.95))
                    .transpose()?;
                let shape_paint = ScenePaint {
                    fill: fill_color,
                    stroke: stroke_color.map(|color| SceneStroke::new(color, stroke_width)),
                };
                if area.circles.len() == 1 {
                    let circle = &area.circles[0];
                    if !svg_number(circle.x)
                        || !svg_number(circle.y)
                        || !nonnegative_svg_number(circle.radius)
                    {
                        return Err(unsupported("venn circle geometry"));
                    }
                    if circle.radius > 0.0
                        && (shape_paint.fill.is_some() || shape_paint.stroke.is_some())
                    {
                        if canonicalize_number(circle.radius) <= 0.0 {
                            return Err(unsupported("venn circle radius"));
                        }
                        group.push(SceneItem::Circle(SceneCircle {
                            center: [circle.x, circle.y],
                            radius: circle.radius,
                            paint: shape_paint,
                        }));
                        has_items = true;
                    }
                } else if !area.path.trim().is_empty()
                    && (shape_paint.fill.is_some() || shape_paint.stroke.is_some())
                {
                    let commands = parse_svg_path(&area.path, work_meter)?;
                    if commands.len() > 1 {
                        group.path(commands, shape_paint);
                        has_items = true;
                    }
                }
                circle_paint.text.as_str()
            }
            VennAreaPaintBinding::Intersection {
                fill: custom_fill,
                text,
                ..
            } => {
                if let Some(fill_css) = custom_fill.as_deref() {
                    let fill_color = fill(fill_css)?.map(checked_color).transpose()?;
                    if fill_color.is_some() && !area.path.trim().is_empty() {
                        let commands = parse_svg_path(&area.path, work_meter)?;
                        if commands.len() > 1 {
                            group.path(
                                commands,
                                ScenePaint {
                                    fill: fill_color,
                                    stroke: None,
                                },
                            );
                            has_items = true;
                        }
                    }
                }
                text.as_deref()
                    .or(theme.set_text_color.as_deref())
                    .or(theme.inherited_text_fill.as_deref())
                    .unwrap_or("#000")
            }
        };

        if !label_text.is_empty() && area_font_size > 0.0 {
            if contains_html_markup(label_text) {
                return Err(unsupported("venn raw html text"));
            }
            ensure_body_font(work_meter)?;
            work_meter.charge_emit_work(1 + label_text.len().div_ceil(32))?;
            let baseline_y = area.text_y + 0.35 * area_font_size;
            if !svg_number(area.text_x) || !svg_number(baseline_y) {
                return Err(unsupported("venn area label geometry"));
            }
            let text_fill = checked_color(ink(label_color_css)?)?;
            let label_style = LabelStyle {
                family: body_family,
                size: area_font_size,
                weight: label_weight,
                fill: text_fill,
            };
            if let Some(positioned) = label(
                label_text,
                Point::new(area.text_x, baseline_y),
                SceneTextAnchor::Middle,
                LabelBaseline::Alphabetic,
                label_style,
                measurer,
            )? {
                group.push_label(positioned);
                has_items = true;
            }
        }

        if has_items {
            groups.push(group);
        }
    }

    for (area_index, (text_area, prepared_nodes)) in layout
        .text_areas
        .iter()
        .zip(&prepared_text_areas)
        .enumerate()
    {
        work_meter.charge_emit_work(1)?;
        if layout.use_debug_layout {
            if !svg_number(6.0 * layout.scale) {
                return Err(unsupported("venn debug stroke geometry"));
            }
            let mut debug_group = PositionedGroup::new(
                format!("text-area-{area_index}-debug"),
                SceneRole::Annotation,
            );
            if let Some(effects) = body_effects {
                debug_group = debug_group.with_effects(effects);
            }
            let mut has_debug = false;
            if !svg_number(text_area.center_x)
                || !svg_number(text_area.center_y)
                || !nonnegative_svg_number(text_area.inner_radius)
            {
                return Err(unsupported("venn debug circle geometry"));
            }
            if text_area.inner_radius > 0.0 {
                if canonicalize_number(text_area.inner_radius) <= 0.0 {
                    return Err(unsupported("venn debug circle radius"));
                }
                let mut stroke = SceneStroke::new(ink("purple")?, 1.5 * layout.scale);
                stroke.dash = Some([6.0 * layout.scale, 4.0 * layout.scale]);
                debug_group.push(SceneItem::Circle(SceneCircle {
                    center: [text_area.center_x, text_area.center_y],
                    radius: text_area.inner_radius,
                    paint: ScenePaint {
                        fill: None,
                        stroke: Some(stroke),
                    },
                }));
                has_debug = true;
            }
            if !text_area.debug_cells.is_empty() {
                let mut stroke = SceneStroke::new(ink("teal")?, layout.scale);
                stroke.dash = Some([4.0 * layout.scale, 3.0 * layout.scale]);
                let cell_paint = ScenePaint {
                    fill: None,
                    stroke: Some(stroke),
                };
                for cell in &text_area.debug_cells {
                    work_meter.charge_emit_work(1)?;
                    let bounds = rect(cell.x, cell.y, cell.width, cell.height)?;
                    if ![bounds.x0, bounds.y0, bounds.x1, bounds.y1]
                        .into_iter()
                        .all(svg_number)
                    {
                        return Err(unsupported("venn debug cell geometry"));
                    }
                    debug_group.push(SceneItem::Rect(SceneRect {
                        bounds: scene_box(bounds),
                        radius: 0.0,
                        paint: cell_paint,
                    }));
                    has_debug = true;
                }
            }
            if has_debug {
                groups.push(debug_group);
            }
        }

        for node in prepared_nodes {
            work_meter.charge_emit_work(1)?;
            let mut node_group =
                PositionedGroup::new(node.group_id.as_str(), SceneRole::Annotation);
            if let Some(effects) = body_effects {
                node_group = node_group.with_effects(effects);
            }
            let label_style = LabelStyle {
                family: body_family,
                size: node.font_size,
                weight: label_weight,
                fill: node.fill,
            };
            let line_height = node.font_size * TEXT_NODE_LINE_HEIGHT_FACTOR;
            let first_y = node.center_y - ((node.lines.len() - 1) as f64 * line_height) / 2.0;
            let mut has_lines = false;
            for (line_index, line) in node.lines.iter().enumerate() {
                work_meter.charge_emit_work(1)?;
                let y = first_y + line_index as f64 * line_height;
                if !svg_number(node.center_x) || !svg_number(y) {
                    return Err(unsupported("venn text node geometry"));
                }
                if let Some(positioned) = label(
                    line.as_str(),
                    Point::new(node.center_x, y),
                    SceneTextAnchor::Middle,
                    LabelBaseline::Middle,
                    label_style,
                    measurer,
                )? {
                    node_group.push_label(positioned);
                    has_lines = true;
                }
            }
            if has_lines {
                groups.push(node_group);
            }
        }
    }

    with_scene(
        &groups,
        scene_viewport,
        SceneMetadata {
            title: model
                .acc_title
                .as_deref()
                .filter(|value| !value.trim().is_empty()),
            description: model
                .acc_descr
                .as_deref()
                .filter(|value| !value.trim().is_empty()),
        },
        work_meter,
        visit,
    )
}

struct PreparedTextNode {
    group_id: String,
    center_x: f64,
    center_y: f64,
    font_size: f64,
    fill: SceneColor,
    lines: Vec<String>,
}

fn wrap_text_words(
    text: &str,
    max_width: f64,
    style: LabelStyle<'_>,
    measurer: &dyn TextMeasurer,
    work_meter: &OperationWorkMeter,
) -> Result<Vec<String>> {
    let measured = style.measurement_style();
    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        work_meter.charge_emit_work(1 + word.len().div_ceil(32))?;
        if current.is_empty() {
            current.push_str(word);
            continue;
        }
        let prev_len = current.len();
        current.push(' ');
        current.push_str(word);
        work_meter.charge_emit_work(1 + current.len().div_ceil(32))?;
        let width = measurer.measure_svg_text_computed_length_px(&current, &measured);
        if max_width > 0.0 && width.is_finite() && width <= max_width {
            continue;
        }
        current.truncate(prev_len);
        lines.push(std::mem::take(&mut current));
        current.push_str(word);
    }
    if !current.is_empty() {
        lines.push(current);
    }
    Ok(lines)
}

fn parse_svg_path(path: &str, work_meter: &OperationWorkMeter) -> Result<Vec<ScenePathCommand>> {
    let mut commands = Vec::new();
    let mut pen = [0.0; 2];
    let mut subpath = [0.0; 2];
    for segment in PathParser::from(path) {
        work_meter.charge_emit_work(1)?;
        let segment = segment.map_err(|_| unsupported("venn invalid SVG path"))?;
        match segment {
            PathSegment::MoveTo { abs, x, y } => {
                let end = if abs {
                    [x, y]
                } else {
                    [pen[0] + x, pen[1] + y]
                };
                check_point(end)?;
                pen = end;
                subpath = end;
                commands.push(ScenePathCommand::MoveTo(end));
            }
            PathSegment::LineTo { abs, x, y } => {
                let end = if abs {
                    [x, y]
                } else {
                    [pen[0] + x, pen[1] + y]
                };
                check_point(end)?;
                pen = end;
                commands.push(ScenePathCommand::LineTo(end));
            }
            PathSegment::HorizontalLineTo { abs, x } => {
                let end = [if abs { x } else { pen[0] + x }, pen[1]];
                check_point(end)?;
                pen = end;
                commands.push(ScenePathCommand::LineTo(end));
            }
            PathSegment::VerticalLineTo { abs, y } => {
                let end = [pen[0], if abs { y } else { pen[1] + y }];
                check_point(end)?;
                pen = end;
                commands.push(ScenePathCommand::LineTo(end));
            }
            PathSegment::CurveTo {
                abs,
                x1,
                y1,
                x2,
                y2,
                x,
                y,
            } => {
                let (control1, control2, end) = if abs {
                    ([x1, y1], [x2, y2], [x, y])
                } else {
                    (
                        [pen[0] + x1, pen[1] + y1],
                        [pen[0] + x2, pen[1] + y2],
                        [pen[0] + x, pen[1] + y],
                    )
                };
                check_point(control1)?;
                check_point(control2)?;
                check_point(end)?;
                pen = end;
                commands.push(ScenePathCommand::CubicTo {
                    control1,
                    control2,
                    end,
                });
            }
            PathSegment::Quadratic { abs, x1, y1, x, y } => {
                let (control, end) = if abs {
                    ([x1, y1], [x, y])
                } else {
                    ([pen[0] + x1, pen[1] + y1], [pen[0] + x, pen[1] + y])
                };
                check_point(control)?;
                check_point(end)?;
                pen = end;
                commands.push(ScenePathCommand::QuadTo { control, end });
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
                let end = if abs {
                    [x, y]
                } else {
                    [pen[0] + x, pen[1] + y]
                };
                if ![rx, ry, x_axis_rotation].into_iter().all(svg_number) {
                    return Err(unsupported("venn arc geometry"));
                }
                check_point(end)?;
                pen = end;
                commands.push(ScenePathCommand::ArcTo {
                    radii: [rx.abs(), ry.abs()],
                    x_axis_rotation_deg: x_axis_rotation,
                    large_arc,
                    clockwise: sweep,
                    end,
                });
            }
            PathSegment::ClosePath { .. } => {
                pen = subpath;
                commands.push(ScenePathCommand::Close);
            }
            PathSegment::SmoothCurveTo { .. } | PathSegment::SmoothQuadratic { .. } => {
                return Err(unsupported("venn unsupported SVG path command"));
            }
        }
    }
    if !commands.is_empty() && !matches!(commands.first(), Some(ScenePathCommand::MoveTo(_))) {
        return Err(unsupported("venn path must start with moveto"));
    }
    Ok(commands)
}

fn check_point([x, y]: [f64; 2]) -> Result<()> {
    if !svg_number(x) || !svg_number(y) {
        return Err(unsupported("venn path geometry"));
    }
    Ok(())
}

fn contains_html_markup(text: &str) -> bool {
    let bytes = text.as_bytes();
    let Some(last_gt) = bytes.iter().rposition(|&byte| byte == b'>') else {
        return false;
    };
    bytes[..last_gt].iter().enumerate().any(|(index, &byte)| {
        byte == b'<'
            && index + 1 < last_gt
            && (bytes[index + 1].is_ascii_alphabetic() || bytes[index + 1] == b'/')
    })
}

fn has_important(value: Option<&str>) -> bool {
    value.is_some_and(|css| {
        css.match_indices('!').any(|(index, _)| {
            css[index + 1..]
                .trim_start()
                .as_bytes()
                .get(..9)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"important"))
        })
    })
}

fn parse_css_opacity(raw: &str) -> Result<f64> {
    let value = raw.trim();
    let (number, scale) = value
        .strip_suffix('%')
        .map_or((value, 1.0), |number| (number, 100.0));
    let parsed = number
        .parse::<f64>()
        .map_err(|_| unsupported("venn fill opacity"))?;
    let opacity = parsed / scale;
    if !(0.0..=1.0).contains(&opacity) {
        return Err(unsupported("venn fill opacity"));
    }
    Ok(opacity)
}

fn validate_font_stack(family: &str, work_meter: &OperationWorkMeter) -> Result<()> {
    work_meter.charge_emit_work(1 + family.len().div_ceil(32))?;
    let stack = parse_css_font_stack(family).ok_or_else(|| unsupported("venn font stack"))?;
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
            return Err(unsupported("venn font stack"));
        }
    }
    if count == 0 {
        return Err(unsupported("venn font stack"));
    }
    Ok(())
}

fn checked_color(color: SceneColor) -> Result<SceneColor> {
    if ![color.red, color.green, color.blue]
        .into_iter()
        .all(|channel| (0.0..=255.0).contains(&channel))
        || !(0.0..=1.0).contains(&color.alpha)
    {
        return Err(unsupported("venn color channels"));
    }
    Ok(color)
}

fn svg_number(value: f64) -> bool {
    value.is_finite() && value.abs() <= f64::from(f32::MAX)
}

fn nonnegative_svg_number(value: f64) -> bool {
    value >= 0.0 && svg_number(value)
}

fn positive_svg_number(value: f64) -> bool {
    svg_number(value) && canonicalize_number(value) > 0.0
}
