use std::collections::HashMap;

use merman_model::{OperationPhase, families::event_modeling::EventModelingDiagramModel};
use merman_render_core::{
    Error, Result,
    mermaid_style::{CssFontSizeContext, resolve_mermaid_font_size_px},
    number_format::canonicalize_number,
    paint_scene::{positioned::*, *},
    resources::OperationWorkMeter,
    root_svg::RootViewportContext,
    text::{TextMeasurer, line_break::split_mermaid_common_br_lines},
};
use merman_theme_contract::v2::Color;

use super::{
    BOX_TEXT_PADDING, EventModelingDiagramLayout, EventModelingPrepared, FrameBody, TEXT_FONT_SIZE,
    extract_name, resolve_frame_body,
};

struct BoxText {
    title_lines: Vec<String>,
    code_lines: Option<Vec<String>>,
    blank_lines_before_code: usize,
}

/// Projects the prepared Event Modeling swimlanes, boxes, plain-text labels, and connectors into
/// native paint, rejecting boxes that contain rich HTML markup or unresolved CSS values.
#[allow(clippy::too_many_arguments)]
pub fn with_eventmodeling_compact_scene<T>(
    layout: &EventModelingDiagramLayout,
    model: &EventModelingDiagramModel,
    prepared: &EventModelingPrepared,
    measurer: &dyn TextMeasurer,
    root_viewport: &RootViewportContext<'_>,
    canvas: Option<SceneColor>,
    work_meter: &OperationWorkMeter,
    visit: impl FnOnce(&PaintScene<'_>) -> Result<T>,
) -> Result<T> {
    work_meter.checkpoint(OperationPhase::Emit)?;

    let bounds = rect(
        layout.viewbox_x,
        layout.viewbox_y,
        layout.total_width,
        layout.total_height,
    )?;
    if canonicalize_number(bounds.width()) <= 0.0 || canonicalize_number(bounds.height()) <= 0.0 {
        return Err(unsupported("eventmodeling viewport has zero size"));
    }
    let scene_viewport = viewport(bounds, root_viewport, canvas)?;

    let style = &prepared.style;
    let theme = style.css_binding();
    let native = style.native();
    let radius = native.map_or(3.0, |native| native.form.radius);
    let lane_radius = native.map_or(3.0, |native| native.form.container_radius);
    let connector_width = native.map_or(1.0, |native| native.form.connector_width);
    let stroke_width = native.map_or(1.0, |native| native.form.stroke_width);
    let heading_baseline =
        native.map_or(30.0, |native| (native.heading.font_size + 15.0).max(30.0));
    let arrow_len = 10.0 * connector_width;
    let arrow_half_width = 3.5 * connector_width;
    if !is_nonnegative_finite(radius)
        || !is_nonnegative_finite(lane_radius)
        || !is_nonnegative_finite(connector_width)
        || !is_nonnegative_finite(stroke_width)
        || !heading_baseline.is_finite()
        || !arrow_len.is_finite()
        || !arrow_half_width.is_finite()
    {
        return Err(unsupported("invalid eventmodeling geometry"));
    }

    let text_color = ink(&theme.text_color)?;
    let (heading_style, base_title_style, base_code_style, title_line_height, code_line_height) =
        if let Some(native) = native {
            let heading = LabelStyle::from_text_style(&native.heading, text_color)?;
            let title = LabelStyle::from_text_style(&native.label, text_color)?;
            let code = LabelStyle::from_text_style(&native.code, text_color)?;
            (
                heading,
                title,
                code,
                native.label.font_size * 1.2,
                native.code.font_size * 1.2,
            )
        } else {
            let base_font_size = match style.font_size_css() {
                Some(css) => {
                    resolve_mermaid_font_size_px(css, CssFontSizeContext::uniform(TEXT_FONT_SIZE))
                        .ok_or_else(|| unsupported("unresolved eventmodeling font size"))?
                }
                None => TEXT_FONT_SIZE,
            };
            let family = style.font_family_css();
            let line_height = base_font_size * 1.2;
            (
                LabelStyle {
                    family,
                    size: base_font_size,
                    weight: Some(700),
                    fill: text_color,
                },
                LabelStyle {
                    family,
                    size: base_font_size,
                    weight: Some(700),
                    fill: text_color,
                },
                LabelStyle {
                    family: "monospace",
                    size: base_font_size,
                    weight: None,
                    fill: text_color,
                },
                line_height,
                line_height,
            )
        };
    if !title_line_height.is_finite() || !code_line_height.is_finite() {
        return Err(unsupported("non-finite eventmodeling line height"));
    }

    let mut data_entities = HashMap::with_capacity(model.data_entities.len());
    for entity in &model.data_entities {
        work_meter.charge_emit_work(1)?;
        data_entities.entry(entity.name.as_str()).or_insert(entity);
    }

    let mut box_texts = Vec::with_capacity(layout.boxes.len());
    for box_layout in &layout.boxes {
        work_meter.charge_emit_work(1)?;
        let xhtml = prepared.labels.box_xhtml(box_layout.index)?;
        let frame = model
            .frames
            .get(box_layout.index)
            .ok_or_else(|| Error::InvalidModel {
                message: format!(
                    "missing Event Modeling frame for box `{}`",
                    box_layout.index
                ),
            })?;
        check_authored_text(extract_name(&frame.entity_identifier), work_meter)?;
        if let Some(body) = resolve_frame_body(frame, &data_entities).map(FrameBody::text) {
            check_authored_text(body, work_meter)?;
        }
        work_meter.charge_emit_work(1 + xhtml.len().div_ceil(32))?;
        box_texts.push(parse_box_xhtml(xhtml)?);
    }

    let lane_paint = if layout.swimlanes.is_empty() {
        None
    } else {
        Some(paint(
            &theme.swimlane_background_fill,
            &theme.swimlane_background_stroke,
            stroke_width,
        )?)
    };
    let arrow_fill = if layout.relations.is_empty() {
        None
    } else {
        fill(&theme.arrowhead_fill)?
    };

    let mut groups = Vec::new();

    if let Some(lane_paint) = lane_paint {
        for (index, swimlane) in layout.swimlanes.iter().enumerate() {
            work_meter.charge_emit_work(1)?;
            let lane_rect = rect(swimlane.x, swimlane.y, swimlane.width, swimlane.height)?;
            let mut group = PositionedGroup::new(format!("swimlane-{index}"), SceneRole::Cluster);
            group.push(SceneItem::Rect(SceneRect {
                bounds: scene_box(lane_rect),
                radius: lane_radius,
                paint: lane_paint,
            }));
            let heading_at = Point::new(swimlane.x + 30.0, swimlane.y + heading_baseline);
            if let Some(heading_label) = label(
                &swimlane.label,
                heading_at,
                SceneTextAnchor::Start,
                LabelBaseline::Alphabetic,
                heading_style,
                measurer,
            )? {
                group.push_label(heading_label);
            }
            groups.push(group);
        }
    }

    for (index, (box_layout, box_text)) in layout.boxes.iter().zip(&box_texts).enumerate() {
        work_meter.charge_emit_work(1)?;
        let box_rect = rect(
            box_layout.x,
            box_layout.y,
            box_layout.width,
            box_layout.height,
        )?;
        let box_paint = paint(&box_layout.fill, &box_layout.stroke, stroke_width)?;
        let mut box_group = PositionedGroup::new(format!("box-{index}"), SceneRole::Node);
        box_group.push(SceneItem::Rect(SceneRect {
            bounds: scene_box(box_rect),
            radius,
            paint: box_paint,
        }));
        groups.push(box_group);

        let inner_w = (box_layout.width - 2.0 * BOX_TEXT_PADDING).max(1.0);
        let inner_h = (box_layout.height - 2.0 * BOX_TEXT_PADDING).max(1.0);
        let inner_rect = rect(
            box_layout.x + BOX_TEXT_PADDING,
            box_layout.y + BOX_TEXT_PADDING,
            inner_w,
            inner_h,
        )?;
        let box_ink = native.map_or(text_color, |native| {
            color_to_scene(native.box_ink(&box_layout.model_entity_type))
        });
        let title_style = LabelStyle {
            fill: box_ink,
            ..base_title_style
        };
        let code_style = LabelStyle {
            fill: box_ink,
            ..base_code_style
        };
        let gap_height = box_text.blank_lines_before_code as f64 * title_line_height;
        let code_height = box_text
            .code_lines
            .as_ref()
            .map_or(0.0, |lines| lines.len() as f64 * code_line_height);
        let total_text_height =
            box_text.title_lines.len() as f64 * title_line_height + gap_height + code_height;
        let mut cursor_y = inner_rect.y0 + (inner_h - total_text_height) / 2.0;
        let center_x = inner_rect.center().x;

        let mut label_group =
            PositionedGroup::new(format!("box-{index}-label"), SceneRole::Annotation);
        if let Some(clip) = non_zero_clip(inner_rect) {
            label_group.effects = Some(SceneGroupEffects {
                clip: Some(clip),
                ..Default::default()
            });
        }
        let mut has_label = false;
        for line in &box_text.title_lines {
            work_meter.charge_emit_work(1)?;
            let line_y = cursor_y + title_line_height / 2.0;
            cursor_y += title_line_height;
            if let Some(positioned) = label(
                line,
                Point::new(center_x, line_y),
                SceneTextAnchor::Middle,
                LabelBaseline::Middle,
                title_style,
                measurer,
            )? {
                label_group.push_label(positioned);
                has_label = true;
            }
        }
        if let Some(code_lines) = &box_text.code_lines {
            cursor_y += gap_height;
            for line in code_lines {
                work_meter.charge_emit_work(1)?;
                let line_y = cursor_y + code_line_height / 2.0;
                cursor_y += code_line_height;
                if let Some(positioned) = label(
                    line,
                    Point::new(inner_rect.x0, line_y),
                    SceneTextAnchor::Start,
                    LabelBaseline::Middle,
                    code_style,
                    measurer,
                )? {
                    label_group.push_label(positioned);
                    has_label = true;
                }
            }
        }
        if has_label {
            groups.push(label_group);
        }
    }

    for (index, relation) in layout.relations.iter().enumerate() {
        work_meter.charge_emit_work(1)?;
        if relation.points.len() >= 2 {
            let mut points = Vec::new();
            for &[x, y] in &relation.points {
                work_meter.charge_emit_work(1)?;
                if !x.is_finite() || !y.is_finite() {
                    return Err(unsupported("non-finite eventmodeling relation geometry"));
                }
                points.push([canonicalize_number(x), canonicalize_number(y)]);
            }
            let stroke =
                fill(&relation.stroke)?.map(|color| SceneStroke::new(color, connector_width));
            let Some(&tip) = points.last() else {
                continue;
            };
            let mut last_segment = None;
            for (prev_idx, &prev) in points[..points.len() - 1].iter().enumerate().rev() {
                let dx = tip[0] - prev[0];
                let dy = tip[1] - prev[1];
                let len = dx.hypot(dy);
                if !dx.is_finite() || !dy.is_finite() || !len.is_finite() {
                    return Err(unsupported("non-finite eventmodeling relation geometry"));
                }
                if len > 1e-6 {
                    last_segment = Some((prev_idx, dx, dy, len));
                    break;
                }
            }
            let (shaft_end, arrow_polygon) = if let Some((prev_idx, dx, dy, len)) = last_segment
                && let Some(arrow_color) = arrow_fill
                && canonicalize_number(arrow_len) > 0.0
                && canonicalize_number(arrow_half_width) > 0.0
            {
                let (end_pt, polygon) = arrowhead_for_segment(
                    tip,
                    dx,
                    dy,
                    len,
                    (arrow_color, arrow_len, arrow_half_width),
                )?;
                (Some((prev_idx, end_pt)), Some((polygon, arrow_color)))
            } else {
                (None, None)
            };
            if stroke.is_none() && arrow_polygon.is_none() {
                continue;
            }
            let mut group = PositionedGroup::new(format!("relation-{index}"), SceneRole::Edge);
            if let Some(stroke) = stroke {
                let (prefix, final_pt) = match shaft_end {
                    Some((prev_idx, end_pt)) => (&points[..=prev_idx], end_pt),
                    None => (&points[..points.len() - 1], tip),
                };
                let mut commands = Vec::with_capacity(prefix.len() + 1);
                commands.push(ScenePathCommand::MoveTo(prefix[0]));
                for &pt in &prefix[1..] {
                    commands.push(ScenePathCommand::LineTo(pt));
                }
                commands.push(ScenePathCommand::LineTo(final_pt));
                group.path(
                    commands,
                    ScenePaint {
                        fill: None,
                        stroke: Some(stroke),
                    },
                );
            }
            if let Some((arrow_points, color)) = arrow_polygon {
                group.polygon(
                    arrow_points,
                    ScenePaint {
                        fill: Some(color),
                        stroke: None,
                    },
                );
            }
            groups.push(group);
            continue;
        }
        if !relation.x1.is_finite()
            || !relation.y1.is_finite()
            || !relation.x2.is_finite()
            || !relation.y2.is_finite()
        {
            return Err(unsupported("non-finite eventmodeling relation geometry"));
        }
        let stroke = fill(&relation.stroke)?.map(|color| SceneStroke::new(color, connector_width));
        let dx = relation.x2 - relation.x1;
        let dy = relation.y2 - relation.y1;
        let len = dx.hypot(dy);
        if !dx.is_finite() || !dy.is_finite() || !len.is_finite() {
            return Err(unsupported("non-finite eventmodeling relation geometry"));
        }
        let (shaft_end_x, shaft_end_y, arrow_polygon) = if let Some(arrow_color) = arrow_fill
            && canonicalize_number(arrow_len) > 0.0
            && canonicalize_number(arrow_half_width) > 0.0
            && len > 0.0
        {
            let ux = dx / len;
            let uy = dy / len;
            let base_x = relation.x2 - ux * arrow_len;
            let base_y = relation.y2 - uy * arrow_len;
            let left = [
                base_x - uy * arrow_half_width,
                base_y + ux * arrow_half_width,
            ];
            let right = [
                base_x + uy * arrow_half_width,
                base_y - ux * arrow_half_width,
            ];
            if !left[0].is_finite()
                || !left[1].is_finite()
                || !right[0].is_finite()
                || !right[1].is_finite()
            {
                return Err(unsupported("non-finite eventmodeling arrowhead geometry"));
            }
            let trim = if arrow_color.alpha == 1.0 && len > arrow_len {
                arrow_len * 0.5
            } else {
                0.0
            };
            (
                relation.x2 - ux * trim,
                relation.y2 - uy * trim,
                Some((vec![[relation.x2, relation.y2], left, right], arrow_color)),
            )
        } else {
            (relation.x2, relation.y2, None)
        };
        if stroke.is_none() && arrow_polygon.is_none() {
            continue;
        }
        let mut group = PositionedGroup::new(format!("relation-{index}"), SceneRole::Edge);
        if let Some(stroke) = stroke {
            group.line(
                [relation.x1, relation.y1],
                [shaft_end_x, shaft_end_y],
                stroke,
            );
        }
        if let Some((points, color)) = arrow_polygon {
            group.polygon(
                points,
                ScenePaint {
                    fill: Some(color),
                    stroke: None,
                },
            );
        }
        groups.push(group);
    }

    with_scene(
        &groups,
        scene_viewport,
        SceneMetadata {
            title: model.acc_title.as_deref().filter(|title| !title.is_empty()),
            description: model
                .acc_descr
                .as_deref()
                .filter(|description| !description.is_empty()),
        },
        work_meter,
        visit,
    )
}

fn arrowhead_for_segment(
    tip: [f64; 2],
    dx: f64,
    dy: f64,
    len: f64,
    (arrow_color, arrow_len, arrow_half_width): (SceneColor, f64, f64),
) -> Result<([f64; 2], Vec<[f64; 2]>)> {
    let ux = dx / len;
    let uy = dy / len;
    let base_x = tip[0] - ux * arrow_len;
    let base_y = tip[1] - uy * arrow_len;
    let left = [
        base_x - uy * arrow_half_width,
        base_y + ux * arrow_half_width,
    ];
    let right = [
        base_x + uy * arrow_half_width,
        base_y - ux * arrow_half_width,
    ];
    if !left[0].is_finite()
        || !left[1].is_finite()
        || !right[0].is_finite()
        || !right[1].is_finite()
    {
        return Err(unsupported("non-finite eventmodeling arrowhead geometry"));
    }
    let trim = if arrow_color.alpha == 1.0 && len > arrow_len {
        arrow_len * 0.5
    } else {
        0.0
    };
    Ok((
        [tip[0] - ux * trim, tip[1] - uy * trim],
        vec![tip, left, right],
    ))
}

fn is_nonnegative_finite(value: f64) -> bool {
    value.is_finite() && value >= 0.0
}

fn color_to_scene(color: Color) -> SceneColor {
    let [red, green, blue, alpha] = color.channels();
    SceneColor {
        red: f64::from(red),
        green: f64::from(green),
        blue: f64::from(blue),
        alpha: f64::from(alpha) / 255.0,
    }
}

fn check_authored_text(raw: &str, work_meter: &OperationWorkMeter) -> Result<()> {
    work_meter.charge_emit_work(1 + raw.len().div_ceil(32))?;
    if split_mermaid_common_br_lines(raw)
        .into_iter()
        .any(|segment| segment.contains('<'))
    {
        return Err(unsupported("eventmodeling rich html markup"));
    }
    Ok(())
}

fn parse_box_xhtml(xhtml: &str) -> Result<BoxText> {
    let trimmed = xhtml.trim();
    let (title_lines, mut rest) = if let Some(after) = strip_tag(trimmed, is_self_closing_b_tag) {
        (vec![String::new()], after)
    } else {
        let after = strip_tag(trimmed, |inner| inner.eq_ignore_ascii_case("b"))
            .ok_or_else(|| unsupported("eventmodeling rich html markup"))?;
        read_until_close_tag(after, "/b")?
    };
    rest = rest.trim_start();
    if rest.is_empty() {
        return Ok(BoxText {
            title_lines,
            code_lines: None,
            blank_lines_before_code: 0,
        });
    }
    let mut br_count = 0usize;
    while let Some(after_br) = strip_tag(rest, is_br_tag) {
        br_count += 1;
        rest = after_br.trim_start();
    }
    let (code_lines, rest) = if let Some(after) = strip_tag(rest, |inner| is_code_tag(inner, true))
    {
        (vec![String::new()], after)
    } else {
        let after = strip_tag(rest, |inner| is_code_tag(inner, false))
            .ok_or_else(|| unsupported("eventmodeling rich html markup"))?;
        read_until_close_tag(after, "/code")?
    };
    if !rest.trim().is_empty() {
        return Err(unsupported("eventmodeling rich html markup"));
    }
    Ok(BoxText {
        title_lines,
        code_lines: Some(code_lines),
        blank_lines_before_code: br_count.saturating_sub(1),
    })
}

fn strip_tag(input: &str, predicate: impl FnOnce(&str) -> bool) -> Option<&str> {
    let after_lt = input.strip_prefix('<')?;
    let gt = after_lt.find('>')?;
    let inner = after_lt[..gt].trim();
    predicate(inner).then_some(&after_lt[gt + 1..])
}

fn is_br_tag(inner: &str) -> bool {
    let head = inner.strip_suffix('/').map_or(inner, str::trim_end);
    head.eq_ignore_ascii_case("br")
}

fn is_self_closing_b_tag(inner: &str) -> bool {
    inner
        .strip_suffix('/')
        .is_some_and(|head| head.trim_end().eq_ignore_ascii_case("b"))
}

fn is_code_tag(inner: &str, self_closing: bool) -> bool {
    let body = match inner.strip_suffix('/') {
        Some(head) if self_closing => head.trim_end(),
        None if !self_closing => inner,
        _ => return false,
    };
    body.get(..4)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("code"))
        && (body.len() == 4 || body[4..].starts_with(char::is_whitespace))
}

fn read_until_close_tag<'a>(mut input: &'a str, close_tag: &str) -> Result<(Vec<String>, &'a str)> {
    let mut lines = vec![String::new()];
    loop {
        let Some(lt) = input.find('<') else {
            return Err(unsupported("eventmodeling rich html markup"));
        };
        if lt > 0 {
            decode_xhtml_text(&input[..lt], lines.last_mut().expect("at least one line"))?;
        }
        let after_lt = &input[lt + 1..];
        let Some(gt) = after_lt.find('>') else {
            return Err(unsupported("eventmodeling rich html markup"));
        };
        let inner = after_lt[..gt].trim();
        input = &after_lt[gt + 1..];
        if inner.eq_ignore_ascii_case(close_tag) {
            return Ok((lines, input));
        }
        if is_br_tag(inner) {
            lines.push(String::new());
            continue;
        }
        return Err(unsupported("eventmodeling rich html markup"));
    }
}

fn decode_xhtml_text(mut input: &str, out: &mut String) -> Result<()> {
    while let Some(amp) = input.find('&') {
        out.push_str(&input[..amp]);
        let tail = &input[amp..];
        let (decoded, len) = if tail.starts_with("&lt;") {
            ('<', 4)
        } else if tail.starts_with("&gt;") {
            ('>', 4)
        } else if tail.starts_with("&amp;") {
            ('&', 5)
        } else if tail.starts_with("&quot;") {
            ('"', 6)
        } else if tail.starts_with("&apos;") {
            ('\'', 6)
        } else if tail.starts_with("&#39;") {
            ('\'', 5)
        } else if tail.starts_with("&nbsp;")
            || tail.starts_with("&#160;")
            || tail
                .get(..6)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("&#xa0;"))
        {
            ('\u{00a0}', 6)
        } else {
            return Err(unsupported("eventmodeling html entity"));
        };
        out.push(decoded);
        input = &tail[len..];
    }
    out.push_str(input);
    Ok(())
}
