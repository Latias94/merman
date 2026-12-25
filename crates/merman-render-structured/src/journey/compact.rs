use std::borrow::Cow;

use merman_model::{
    OperationPhase, families::journey::JourneyDiagramModel, presentation::PresentationConfig,
};
use merman_render_core::{
    Error, Result,
    config::{config_f64_css_absolute_px, value_at},
    entities::decode_mermaid_entities_for_render_text,
    number_format::canonicalize_number as svg_number,
    paint_scene::{positioned::*, *},
    resources::OperationWorkMeter,
    root_svg::RootViewportContext,
    text::{
        FontStyle, TextMeasurer, iter_html_br_lines, parse_css_font_stack, starts_with_html_br_tag,
    },
    xml::is_xml_1_0_char,
};

use crate::compact::{
    check_presentation, contains_markup, normalize_metadata, resolve_host_independent_font_size_px,
    scene_viewport,
};

use super::{
    JOURNEY_FACE_RADIUS_PX, JOURNEY_VIEWBOX_TOP_PAD_PX, JourneyDiagramLayout, JourneyLineLayout,
    JourneyMouthKind, JourneyStyle, JourneyTaskLayout, JourneyTextPlacement,
    svg::{root_viewport_spec, terminal_title},
};

#[cfg(test)]
mod tests;

/// Projects the prepared Journey diagram, including its plain SVG label branches.
/// The visitor runs only after the complete scene passes admission and work checks.
#[allow(clippy::too_many_arguments)]
pub fn with_journey_compact_scene<T>(
    layout: &JourneyDiagramLayout,
    model: &JourneyDiagramModel,
    style: &JourneyStyle,
    config: &PresentationConfig,
    diagram_title: Option<&str>,
    measurer: &dyn TextMeasurer,
    context: &RootViewportContext<'_>,
    canvas: Option<SceneColor>,
    trusted_theme_css: bool,
    meter: &OperationWorkMeter,
    visit: impl FnOnce(&PaintScene<'_>) -> Result<T>,
) -> Result<T> {
    meter.checkpoint(OperationPhase::Emit)?;
    check_presentation(config, trusted_theme_css, meter)?;

    check_coordinates([layout.width])?;
    if let Some(bounds) = &layout.bounds {
        check_coordinates([bounds.max_x - bounds.min_x, bounds.max_y - bounds.min_y])?;
    }
    let title = terminal_title(layout, diagram_title);
    let raw_min_y = layout
        .bounds
        .as_ref()
        .map_or(-JOURNEY_VIEWBOX_TOP_PAD_PX, |bounds| bounds.min_y);
    let extra_bottom = if raw_min_y < 0.0 { -raw_min_y } else { 0.0 };
    let mut viewport = scene_viewport(
        context,
        root_viewport_spec(layout, layout.title.is_none() && title.is_some()),
        canvas,
    )?;
    // Parity sets `height = vb_h - vb_min_y` (when `vb_min_y < 0`) together with
    // `preserveAspectRatio="xMinYMin meet"`, pinning the top of the viewBox at y = 0 and leaving
    // `-vb_min_y` of trailing space at the bottom. Expand `view_box.height` and `viewport.height`
    // identically so `PaintScene` / `DrawList` consumers using default 1:1 `xMidYMid meet` match
    // Parity's dimensions and pixel coordinates without vertical drift.
    if extra_bottom > 0.0 {
        viewport.view_box.height += extra_bottom;
        viewport.height += extra_bottom;
    }
    let title = title
        .map(|title| normalize_label(title, meter))
        .transpose()?;
    let acc_title = normalize_metadata(model.acc_title.as_deref(), meter)?;
    let acc_descr = normalize_metadata(model.acc_descr.as_deref(), meter)?;
    let metadata = SceneMetadata {
        title: acc_title.as_deref(),
        description: acc_descr.as_deref(),
    };

    let settings = style.render_settings();
    let native = style.native();
    let native_text = style.native_text();
    let placement = settings.text_placement;
    let root_font = root_label_style(style, config, meter)?;
    if native.is_none()
        && placement != JourneyTextPlacement::Old
        && let Some(raw) =
            value_at(config, &["journey", "taskFontSize"]).and_then(serde_json::Value::as_str)
    {
        meter.charge_emit_work(1 + raw.len().div_ceil(32))?;
        if raw.trim().parse::<f64>().is_err() {
            resolve_host_independent_font_size_px(raw, Some(root_font.size))
                .ok_or_else(|| unsupported("journey task font size"))?;
        }
    }
    let line_step = settings.task_text_style.font_size;
    check_coordinates([line_step])?;
    let caption_font = if native.is_none() && placement == JourneyTextPlacement::Old {
        root_font
    } else {
        LabelStyle {
            family: settings.task_font_family(),
            size: if line_step < 0.0 {
                root_font.size
            } else {
                svg_number(line_step)
            },
            ..root_font
        }
    };
    let caption_stack = if !layout.tasks.is_empty() && placement != JourneyTextPlacement::Old {
        meter.charge_emit_work(1 + caption_font.family.len().div_ceil(32))?;
        Some(
            parse_css_font_stack(caption_font.family)
                .ok_or_else(|| unsupported("unresolved family font stack"))?,
        )
    } else {
        None
    };
    let caption_families: Vec<_> = caption_stack
        .iter()
        .flat_map(|stack| stack.resolved_families())
        .map(|(name, generic)| {
            generic.map_or(SceneFontFamily::Named(name), SceneFontFamily::Generic)
        })
        .collect();

    let mut legend_lines = Vec::new();
    for actor in &layout.actor_legend {
        // Check the source name even if wrapping split a tag across the displayed lines.
        normalize_label(&actor.actor, meter)?;
        legend_lines.push(
            actor
                .label_lines
                .iter()
                .map(|line| normalize_label(&line.text, meter))
                .collect::<Result<Vec<_>>>()?,
        );
    }
    let section_lines: Vec<_> = layout
        .sections
        .iter()
        .enumerate()
        .map(|(index, section)| {
            normalize_caption(
                &section.section,
                native_text
                    .and_then(|text| text.section_lines.get(index))
                    .map(Vec::as_slice),
                placement,
                meter,
            )
        })
        .collect::<Result<_>>()?;
    let task_lines: Vec<_> = layout
        .tasks
        .iter()
        .map(|task| {
            normalize_caption(
                &task.task,
                native_text
                    .and_then(|text| slot(&text.tasks, task.index))
                    .map(|task| task.lines.as_slice()),
                placement,
                meter,
            )
        })
        .collect::<Result<_>>()?;

    let task_actor_tooltips: Vec<Vec<(String, Cow<'_, str>)>> = layout
        .tasks
        .iter()
        .map(|task| {
            task.actor_circles
                .iter()
                .enumerate()
                .map(|(actor_index, actor)| {
                    meter.checkpoint(OperationPhase::Emit)?;
                    meter.charge_emit_work(1 + actor.actor.len().div_ceil(32))?;
                    let tooltip = strip_forbidden_xml_1_0_chars(&actor.actor);
                    Ok((format!("task-{}-actor-{actor_index}", task.index), tooltip))
                })
                .collect::<Result<Vec<_>>>()
        })
        .collect::<Result<_>>()?;

    let mut scene = JourneyScene {
        groups: Vec::new(),
        style,
        caption_font,
        caption_families: &caption_families,
        measurer,
        meter,
    };
    for (index, (actor, labels)) in layout.actor_legend.iter().zip(&legend_lines).enumerate() {
        let mut group = PositionedGroup::new(format!("legend-{index}"), SceneRole::Annotation);
        scene.actor(
            &mut group,
            actor.pos,
            &actor.color,
            [actor.circle_cx, actor.circle_cy, actor.circle_r],
        )?;
        for (line, text) in actor.label_lines.iter().zip(labels) {
            meter.charge_emit_work(1)?;
            check_coordinates([line.x])?;
            push_label(
                &mut group,
                text,
                [line.tspan_x, line.y],
                SceneTextAnchor::Start,
                root_font,
                measurer,
            )?;
        }
        scene.groups.push(group);
    }

    let connector = native.map_or(style.text_color(), |theme| theme.connector.as_str());
    let mut drop_stroke = scene.stroke(connector, 1.0)?;
    drop_stroke.dash = Some([4.0, 2.0]);
    let mut sections = layout.sections.iter().zip(&section_lines).enumerate();
    let mut current_section = "";
    let mut section_colour = Some("black");
    let mut has_section = false;
    for ((task, lines), actor_tooltips) in layout
        .tasks
        .iter()
        .zip(&task_lines)
        .zip(&task_actor_tooltips)
    {
        meter.charge_emit_work(
            1 + task.section.len().div_ceil(32) + task.line_id.len().div_ceil(32),
        )?;
        if current_section != task.section {
            let (index, (section, lines)) = sections.next().ok_or_else(|| Error::InvalidModel {
                message: "Journey section layout is missing a task's section header".to_owned(),
            })?;
            section_colour = settings
                .section_colours
                .get(index % settings.section_colours.len().max(1))
                .map(String::as_str);
            let bounds = SceneBox {
                x: section.x,
                y: section.y,
                width: section.width,
                height: section.height,
            };
            let mut group = PositionedGroup::new(format!("section-{index}"), SceneRole::Cluster);
            scene.card(&mut group, bounds, section.num, &section.fill, true)?;
            let native_ink = native.map(|theme| {
                section_colour
                    .filter(|_| theme.section_colors_owned)
                    .map_or_else(|| theme.section_ink(index), Cow::Borrowed)
            });
            // The classic section-type selector also matches the section's text element.
            let label_fill = native_ink.as_deref().unwrap_or_else(|| {
                if placement == JourneyTextPlacement::Fo {
                    style.text_color()
                } else {
                    scene
                        .classic_card_fill(section.num)
                        .unwrap_or_else(|| scene.caption_fill(section_colour))
                }
            });
            scene.caption(&mut group, bounds, lines, label_fill)?;
            scene.groups.push(group);
            current_section = &task.section;
            has_section = true;
        }

        let mut connector_group = PositionedGroup::new(task.line_id.as_str(), SceneRole::Edge);
        push_line(
            &mut connector_group,
            [task.line_x1, task.line_y1, task.line_x2, task.line_y2],
            drop_stroke,
            None,
        )?;
        scene.groups.push(connector_group);
        scene.face(task)?;

        let bounds = SceneBox {
            x: task.x,
            y: task.y,
            width: task.width,
            height: task.height,
        };
        let mut card_group = PositionedGroup::new(format!("task-{}", task.index), SceneRole::Node);
        scene.card(&mut card_group, bounds, task.num, &task.fill, false)?;
        scene.groups.push(card_group);
        for (actor, (actor_id, tooltip)) in task.actor_circles.iter().zip(actor_tooltips) {
            let mut actor_group = PositionedGroup::new(actor_id.as_str(), SceneRole::Annotation);
            scene.actor(
                &mut actor_group,
                actor.pos,
                &actor.color,
                [actor.cx, actor.cy, actor.r],
            )?;
            actor_group.interaction = Some(SceneInteraction {
                owner_id: actor_id.as_str(),
                href: None,
                target: None,
                tooltip: (!tooltip.is_empty()).then_some(tooltip.as_ref()),
            });
            scene.groups.push(actor_group);
        }
        let label_fill = if let Some(theme) = native {
            section_colour
                .filter(|_| has_section && theme.section_colors_owned)
                .unwrap_or(&theme.text)
        } else {
            scene.caption_fill(section_colour)
        };
        let inset = native_text
            .and_then(|text| slot(&text.tasks, task.index))
            .map_or(0.0, |caption| caption.top_inset);
        let mut label_group =
            PositionedGroup::new(format!("task-{}-label", task.index), SceneRole::Annotation);
        scene.caption(
            &mut label_group,
            SceneBox {
                y: bounds.y + inset,
                height: bounds.height - inset,
                ..bounds
            },
            lines,
            label_fill,
        )?;
        scene.groups.push(label_group);
    }

    if let Some(title) = title.as_deref() {
        scene.title(layout, title, root_font.size)?;
    }
    let mut axis = PositionedGroup::new("activity-axis", SceneRole::Edge);
    let JourneyLineLayout { x1, y1, x2, y2 } = layout.activity_line;
    push_line(
        &mut axis,
        [x1, y1, x2, y2],
        scene.stroke(connector, 4.0)?,
        Some(SceneMarkerRef(0)),
    )?;
    scene.groups.push(axis);

    let marker_fill = native.map_or(style.common_css().text_color(), |theme| {
        theme.arrow.as_str()
    });
    meter.charge_emit_work(1 + marker_fill.len().div_ceil(32))?;
    let marker = SceneMarker {
        reference: [5.0, 2.0],
        width: 6.0,
        height: 4.0,
        view_box: None,
        units: SceneMarkerUnits::StrokeWidth,
        orient: SceneMarkerOrient::Auto,
        round_stroke: false,
        commands: &[
            ScenePathCommand::MoveTo([0.0, 0.0]),
            ScenePathCommand::LineTo([0.0, 4.0]),
            ScenePathCommand::LineTo([6.0, 2.0]),
            ScenePathCommand::Close,
        ],
        paint: ScenePaint {
            fill: fill(marker_fill)?,
            stroke: None,
        },
        extra_parts: &[],
        overflow_visible: None,
    };
    with_scene_and_markers(&scene.groups, &[marker], viewport, metadata, meter, visit)
}

fn root_label_style<'a>(
    style: &'a JourneyStyle,
    config: &PresentationConfig,
    meter: &OperationWorkMeter,
) -> Result<LabelStyle<'a>> {
    let common = style.common_css();
    if style.native().is_none() {
        // Preparation resolves `themeVariables.fontSize` before root `fontSize`, so only
        // inspect the winning source (and do not reject an overridden root relative size).
        if let Some(raw) =
            value_at(config, &["themeVariables", "fontSize"]).and_then(serde_json::Value::as_str)
        {
            meter.charge_emit_work(1 + raw.len().div_ceil(32))?;
            resolve_host_independent_font_size_px(raw, None)
                .ok_or_else(|| unsupported("journey root font size"))?;
        }
        let theme_won = config.explicit_config_owns_path("themeVariables.fontSize")
            && config_f64_css_absolute_px(config, &["themeVariables", "fontSize"])
                .is_some_and(|size| size.is_finite() && size >= 0.0);
        if !theme_won && let Some(raw) = config.get("fontSize").and_then(serde_json::Value::as_str)
        {
            meter.charge_emit_work(1 + raw.len().div_ceil(32))?;
            resolve_host_independent_font_size_px(raw, None)
                .ok_or_else(|| unsupported("journey root font size"))?;
        }
    }
    let size = resolve_host_independent_font_size_px(common.font_size_css(), None)
        .ok_or_else(|| unsupported("journey root font size"))?;
    let weight = style.native().map(|theme| theme.label_weight);
    if weight.is_some_and(|weight| !(1..=1000).contains(&weight)) {
        return Err(unsupported("journey font weight"));
    }
    let text_color = common.text_color();
    meter.charge_emit_work(1 + text_color.len().div_ceil(32))?;
    Ok(LabelStyle {
        family: common.font_family(),
        size,
        weight,
        fill: ink(text_color)?,
    })
}

fn strip_forbidden_xml_1_0_chars<'a>(text: &'a str) -> Cow<'a, str> {
    if text.chars().all(is_xml_1_0_char) {
        Cow::Borrowed(text)
    } else {
        Cow::Owned(text.chars().filter(|&ch| is_xml_1_0_char(ch)).collect())
    }
}

fn normalize_journey_svg_text<'a>(
    text: &'a str,
    meter: &OperationWorkMeter,
) -> Result<Cow<'a, str>> {
    meter.checkpoint(OperationPhase::Emit)?;
    meter.charge_emit_work(1 + text.len().div_ceil(32))?;
    // Match Parity's `xml/text.rs` cleaning order: decode Mermaid entities, strip XML 1.0
    // forbidden characters, then normalize SVG default whitespace (`\t`/`\n`/`\r` -> space).
    let decoded = decode_mermaid_entities_for_render_text(text);
    let cleaned = match decoded {
        Cow::Borrowed(borrowed) => strip_forbidden_xml_1_0_chars(borrowed),
        Cow::Owned(owned) => {
            if owned.chars().all(is_xml_1_0_char) {
                Cow::Owned(owned)
            } else {
                Cow::Owned(owned.chars().filter(|&ch| is_xml_1_0_char(ch)).collect())
            }
        }
    };
    let needs_whitespace_norm =
        cleaned.chars().any(|ch| matches!(ch, '\t' | '\n' | '\r')) || cleaned.contains("  ");
    if !needs_whitespace_norm {
        return Ok(match cleaned {
            Cow::Borrowed(borrowed) => Cow::Borrowed(borrowed.trim_matches(' ')),
            Cow::Owned(owned) => {
                let trimmed = owned.trim_matches(' ');
                if trimmed.len() == owned.len() {
                    Cow::Owned(owned)
                } else {
                    Cow::Owned(trimmed.to_owned())
                }
            }
        });
    }
    let mut normalized = String::with_capacity(cleaned.len());
    let mut prev_space = true;
    for ch in cleaned.chars() {
        if matches!(ch, ' ' | '\t' | '\n' | '\r') {
            if !prev_space {
                normalized.push(' ');
                prev_space = true;
            }
        } else {
            normalized.push(ch);
            prev_space = false;
        }
    }
    if normalized.ends_with(' ') {
        normalized.pop();
    }
    Ok(Cow::Owned(normalized))
}

fn contains_non_br_markup(text: &str, meter: &OperationWorkMeter) -> Result<bool> {
    let Some((before_last_close, _)) = text.rsplit_once('>') else {
        return Ok(false);
    };
    for (offset, _) in before_last_close.match_indices('<') {
        meter.checkpoint(OperationPhase::Emit)?;
        let from_lt = &text[offset..];
        if starts_with_html_br_tag(from_lt) {
            continue;
        }
        let rest = &from_lt[1..];
        let tag = rest.strip_prefix('/').unwrap_or(rest);
        if tag.starts_with(|ch: char| ch.is_ascii_alphabetic() || matches!(ch, '!' | '?')) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn normalize_label<'a>(text: &'a str, meter: &OperationWorkMeter) -> Result<Cow<'a, str>> {
    let text = normalize_journey_svg_text(text, meter)?;
    if contains_markup(&text, false) {
        return Err(unsupported("journey HTML label"));
    }
    Ok(text)
}

fn normalize_caption<'a>(
    source: &'a str,
    prepared: Option<&'a [String]>,
    placement: JourneyTextPlacement,
    meter: &OperationWorkMeter,
) -> Result<Vec<Cow<'a, str>>> {
    // ResvgSafe unwraps Journey's unconditional switch and keeps its SVG text rows.
    // Authored HTML in the Fo branch is outside the plain-text projection.
    meter.checkpoint(OperationPhase::Emit)?;
    meter.charge_emit_work(1 + source.len().div_ceil(32))?;
    if placement == JourneyTextPlacement::Tspan {
        // Validate markup on the unsplit source so tags spanning `<br>` (e.g. `<img alt="a<br>b">`)
        // are rejected before line splitting.
        if contains_non_br_markup(source, meter)? {
            return Err(unsupported("journey HTML label"));
        }
        if let Some(lines) = prepared {
            for line in iter_html_br_lines(source) {
                normalize_label(line, meter)?;
            }
            let mut out = Vec::new();
            for line in lines {
                out.push(normalize_label(line, meter)?);
            }
            Ok(out)
        } else {
            let mut out = Vec::new();
            for line in iter_html_br_lines(source) {
                out.push(normalize_label(line, meter)?);
            }
            Ok(out)
        }
    } else if let Some(lines) = prepared.filter(|_| placement != JourneyTextPlacement::Old) {
        normalize_label(source, meter)?;
        let mut out = Vec::new();
        for line in lines {
            out.push(normalize_label(line, meter)?);
        }
        Ok(out)
    } else {
        Ok(vec![normalize_label(source, meter)?])
    }
}

struct JourneyScene<'a> {
    groups: Vec<PositionedGroup<'a>>,
    style: &'a JourneyStyle,
    caption_font: LabelStyle<'a>,
    caption_families: &'a [SceneFontFamily<'a>],
    measurer: &'a dyn TextMeasurer,
    meter: &'a OperationWorkMeter,
}

impl<'a> JourneyScene<'a> {
    fn classic_card_fill(&self, num: i64) -> Option<&'a str> {
        let css = self.style.css_binding()?;
        slot(&css.fill_types, num).map(String::as_str)
    }

    fn caption_fill(&self, section_colour: Option<&'a str>) -> &'a str {
        if self.style.render_settings().text_placement == JourneyTextPlacement::Tspan
            && let Some(colour) = section_colour
        {
            return colour;
        }
        self.style.text_color()
    }

    fn stroke(&self, color: &str, width: f64) -> Result<SceneStroke> {
        self.meter.charge_emit_work(1 + color.len().div_ceil(32))?;
        // Preserve the authored width for strokeWidth marker units, even with invisible ink.
        Ok(SceneStroke::new(ink(color)?, width))
    }

    fn actor(
        &self,
        group: &mut PositionedGroup<'_>,
        pos: i64,
        color: &str,
        circle: [f64; 3],
    ) -> Result<()> {
        let fill = self
            .style
            .css_binding()
            .and_then(|css| slot(&css.actor_colors, pos))
            .and_then(Option::as_deref)
            .unwrap_or(color);
        let stroke = self
            .style
            .native()
            .map_or("#000", |theme| theme.border.as_str());
        self.meter.charge_emit_work(1 + fill.len().div_ceil(32))?;
        push_circle(group, circle, paint(fill, stroke, 1.0)?)
    }

    fn card(
        &self,
        group: &mut PositionedGroup<'_>,
        bounds: SceneBox,
        num: i64,
        color: &str,
        section: bool,
    ) -> Result<()> {
        let fill = self.classic_card_fill(num).unwrap_or(color);
        self.meter.charge_emit_work(1 + fill.len().div_ceil(32))?;
        let (border, width, radius) = self.style.native().map_or(("#666", 1.0, 3.0), |theme| {
            (
                theme.border.as_str(),
                theme.border_width,
                if section {
                    theme.container_radius
                } else {
                    theme.radius
                },
            )
        });
        let SceneBox {
            x,
            y,
            width: w,
            height: h,
        } = bounds;
        rect(x, y, w, h)?;
        check_coordinates([radius, width])?;
        if radius < 0.0 || width < 0.0 {
            return Err(unsupported("journey card form"));
        }
        let paint = paint(fill, border, svg_number(width))?;
        let [x, y, w, h, radius] = [x, y, w, h, radius].map(svg_number);
        if w > 0.0 && h > 0.0 {
            let rx = radius.min(w / 2.0);
            let ry = radius.min(h / 2.0);
            if (rx - ry).abs() <= f64::EPSILON {
                group.push(SceneItem::Rect(SceneRect {
                    bounds: SceneBox {
                        x,
                        y,
                        width: w,
                        height: h,
                    },
                    radius: rx,
                    paint,
                }));
            } else {
                // SVG clamps `rx` and `ry` independently against `width / 2` and `height / 2`.
                const KAPPA: f64 = 0.552_284_749_830_793_6;
                let kx = rx * KAPPA;
                let ky = ry * KAPPA;
                let x1 = x + w;
                let y1 = y + h;
                group.path(
                    vec![
                        ScenePathCommand::MoveTo([x + rx, y]),
                        ScenePathCommand::LineTo([x1 - rx, y]),
                        ScenePathCommand::CubicTo {
                            control1: [x1 - rx + kx, y],
                            control2: [x1, y + ry - ky],
                            end: [x1, y + ry],
                        },
                        ScenePathCommand::LineTo([x1, y1 - ry]),
                        ScenePathCommand::CubicTo {
                            control1: [x1, y1 - ry + ky],
                            control2: [x1 - rx + kx, y1],
                            end: [x1 - rx, y1],
                        },
                        ScenePathCommand::LineTo([x + rx, y1]),
                        ScenePathCommand::CubicTo {
                            control1: [x + rx - kx, y1],
                            control2: [x, y1 - ry + ky],
                            end: [x, y1 - ry],
                        },
                        ScenePathCommand::LineTo([x, y + ry]),
                        ScenePathCommand::CubicTo {
                            control1: [x, y + ry - ky],
                            control2: [x + rx - kx, y],
                            end: [x + rx, y],
                        },
                        ScenePathCommand::Close,
                    ],
                    paint,
                );
            }
        }
        Ok(())
    }

    fn caption(
        &self,
        group: &mut PositionedGroup<'a>,
        bounds: SceneBox,
        lines: &'a [Cow<'a, str>],
        text_fill: &str,
    ) -> Result<()> {
        self.meter
            .charge_emit_work(1 + text_fill.len().div_ceil(32))?;
        let x = bounds.x + bounds.width / 2.0;
        let y = bounds.y + bounds.height / 2.0;
        let font = LabelStyle {
            fill: ink(text_fill)?,
            ..self.caption_font
        };
        let settings = self.style.render_settings();
        if settings.text_placement == JourneyTextPlacement::Old {
            return push_label(
                group,
                &lines[0],
                [x, y + 5.0],
                SceneTextAnchor::Middle,
                font,
                self.measurer,
            );
        }

        let line_step = settings.task_text_style.font_size;
        let half_span = line_step * lines.len().saturating_sub(1) as f64 / 2.0;
        let position = [x, y].map(svg_number);
        check_coordinates([x, y, half_span])?;
        for (index, text) in lines.iter().enumerate() {
            self.meter.charge_emit_work(1)?;
            let dy = index as f64 * line_step - half_span;
            check_coordinates([dy])?;
            let dy = svg_number(dy);
            if let Some(label) = label(
                text,
                Point::new(position[0], position[1] + dy),
                SceneTextAnchor::Middle,
                LabelBaseline::Middle,
                font,
                self.measurer,
            )? {
                // Middle supplies measured bounds. Central is the SVG paint baseline.
                group.push(SceneItem::Text(SceneText {
                    text,
                    position,
                    dy,
                    anchor: SceneTextAnchor::Middle,
                    baseline: SceneTextBaseline::Central,
                    style: SceneTextStyle {
                        families: self.caption_families,
                        size: font.size,
                        weight: font.weight,
                        style: FontStyle::Normal,
                        fill: font.fill,
                    },
                    reserved_bounds: Some(scene_box(label.bounds())),
                }));
            }
        }
        Ok(())
    }

    fn face(&mut self, task: &JourneyTaskLayout) -> Result<()> {
        let x = task.face_cx;
        let y = task
            .face_cy
            .ok_or_else(|| unsupported("journey face geometry"))?;
        if !x.is_finite() || !y.is_finite() {
            return Err(unsupported("journey face geometry"));
        }
        let (face_fill, face_stroke, face_ink) = if let Some(theme) = self.style.native() {
            let (color, ink) = theme.face_paint(&task.mouth);
            (color, ink, ink)
        } else {
            let css = self.style.css_binding().expect("Mermaid Journey binding");
            (Cow::Borrowed(css.face_color.as_str()), "#999", "#666")
        };
        self.meter
            .charge_emit_work(1 + face_fill.len().div_ceil(32))?;
        let mut group = PositionedGroup::new(format!("face-{}", task.index), SceneRole::Annotation);
        push_circle(
            &mut group,
            [x, y, JOURNEY_FACE_RADIUS_PX],
            paint(&face_fill, face_stroke, 2.0)?,
        )?;
        let eye_dx = JOURNEY_FACE_RADIUS_PX / 3.0;
        let eye_paint = paint(face_ink, face_ink, 2.0)?;
        for eye_x in [x - eye_dx, x + eye_dx] {
            push_circle(&mut group, [eye_x, y - eye_dx, 1.5], eye_paint)?;
        }

        let (sign, y) = match task.mouth {
            JourneyMouthKind::Smile => (1.0, y + 2.0),
            JourneyMouthKind::Sad => (-1.0, y + 7.0),
            JourneyMouthKind::Ambivalent => {
                push_line(
                    &mut group,
                    [x - 5.0, y + 7.0, x + 5.0, y + 7.0],
                    self.stroke(face_ink, 1.0)?,
                    None,
                )?;
                self.groups.push(group);
                return Ok(());
            }
        };
        self.groups.push(group);
        check_coordinates([x, y])?;
        let mut mouth =
            PositionedGroup::new(format!("mouth-{}", task.index), SceneRole::Annotation)
                .with_effects(SceneGroupEffects {
                    transform: Some(SceneGroupTransform {
                        columns: [[1.0, 0.0], [0.0, 1.0]],
                        translation: [x, y].map(svg_number),
                    }),
                    ..Default::default()
                });
        let arc = |radius, dx, clockwise| ScenePathCommand::ArcTo {
            radii: [radius, radius],
            x_axis_rotation_deg: 0.0,
            large_arc: true,
            clockwise,
            end: [dx, 0.0],
        };
        let mouth_fill = self
            .style
            .native()
            .map_or(self.style.common_css().text_color(), |_| face_ink);
        self.meter
            .charge_emit_work(1 + mouth_fill.len().div_ceil(32))?;
        mouth.path(
            vec![
                ScenePathCommand::MoveTo([sign * 7.5, 0.0]),
                arc(7.5, -sign * 7.5, true),
                ScenePathCommand::LineTo([-sign * 6.818, 0.0]),
                arc(6.818, sign * 6.818, false),
                ScenePathCommand::Close,
            ],
            paint(mouth_fill, face_ink, 1.0)?,
        );
        self.groups.push(mouth);
        Ok(())
    }

    fn title(
        &mut self,
        layout: &JourneyDiagramLayout,
        title: &'a str,
        root_size: f64,
    ) -> Result<()> {
        let settings = self.style.render_settings();
        let raw = settings.title_font_size.trim();
        self.meter.charge_emit_work(
            1 + raw.len().div_ceil(32) + settings.title_color.len().div_ceil(32),
        )?;
        let size = resolve_title_font_size_px(raw, root_size)
            .ok_or_else(|| unsupported("journey title font size"))?;
        let weight = self.style.native().map_or(700, |theme| theme.title_weight);
        if !(1..=1000).contains(&weight) {
            return Err(unsupported("journey font weight"));
        }
        // An empty legacy `fill=""` attribute is ignored in SVG, so the title inherits the root CSS fill.
        let color = if settings.title_color.trim().is_empty() {
            self.style.common_css().text_color()
        } else {
            &settings.title_color
        };
        // Parity emits `titleColor` verbatim as an SVG `fill` attribute where `usvg`'s `svgtypes`
        // parser rejects CSS Color 4 slash-percentage alpha syntax (falling back to black).
        if color
            .split_once('/')
            .is_some_and(|(_, alpha)| alpha.contains('%'))
        {
            return Err(unsupported("journey title color percentage alpha"));
        }
        let mut group = PositionedGroup::new("title", SceneRole::Annotation);
        push_label(
            &mut group,
            title,
            [layout.title_x, layout.title_y],
            SceneTextAnchor::Start,
            LabelStyle {
                family: &settings.title_font_family,
                size: svg_number(size),
                weight: Some(weight),
                fill: ink(color)?,
            },
            self.measurer,
        )?;
        self.groups.push(group);
        Ok(())
    }
}

fn resolve_title_font_size_px(raw: &str, parent_size: f64) -> Option<f64> {
    // Journey emits this value directly as an SVG attribute. Named sizes and CSS-only
    // length syntax can resolve differently in the terminal SVG consumer.
    let number = raw.trim_end_matches(|ch: char| ch.is_ascii_alphabetic() || ch == '%');
    let coefficient = number.parse::<f64>().ok()?;
    if !coefficient.is_finite() || coefficient < 0.0 {
        return None;
    }
    match &raw[number.len()..] {
        // The SVG export consumer uses half the inherited font size as its x-height.
        "ex" => Some(coefficient * parent_size / 2.0),
        "" | "px" | "em" | "%" | "in" | "cm" | "mm" | "pt" | "pc" => {
            resolve_host_independent_font_size_px(raw, Some(parent_size))
        }
        _ => None,
    }
    .filter(|size| size.is_finite() && *size >= 0.0)
}

fn slot<T>(values: &[T], index: i64) -> Option<&T> {
    values.get(usize::try_from(index).ok()?)
}

fn check_coordinates<const N: usize>(coordinates: [f64; N]) -> Result<()> {
    if coordinates.into_iter().all(f64::is_finite) {
        Ok(())
    } else {
        Err(unsupported("journey scene geometry"))
    }
}

fn push_label<'a>(
    group: &mut PositionedGroup<'a>,
    text: &'a str,
    position: [f64; 2],
    anchor: SceneTextAnchor,
    style: LabelStyle<'a>,
    measurer: &dyn TextMeasurer,
) -> Result<()> {
    check_coordinates(position)?;
    let [x, y] = position.map(svg_number);
    if let Some(label) = label(
        text,
        Point::new(x, y),
        anchor,
        LabelBaseline::Alphabetic,
        style,
        measurer,
    )? {
        group.push_label(label);
    }
    Ok(())
}

fn push_line(
    group: &mut PositionedGroup<'_>,
    coordinates: [f64; 4],
    stroke: SceneStroke,
    marker: Option<SceneMarkerRef>,
) -> Result<()> {
    check_coordinates(coordinates)?;
    let [x1, y1, x2, y2] = coordinates.map(svg_number);
    group.path_with_markers(
        vec![
            ScenePathCommand::MoveTo([x1, y1]),
            ScenePathCommand::LineTo([x2, y2]),
        ],
        ScenePaint {
            fill: None,
            stroke: Some(stroke),
        },
        None,
        marker,
    );
    Ok(())
}

fn push_circle(group: &mut PositionedGroup<'_>, circle: [f64; 3], paint: ScenePaint) -> Result<()> {
    check_coordinates(circle)?;
    if circle[2] < 0.0 {
        return Err(unsupported("journey circle radius"));
    }
    let [x, y, radius] = circle.map(svg_number);
    if radius > 0.0 {
        group.push(SceneItem::Circle(SceneCircle {
            center: [x, y],
            radius,
            paint,
        }));
    }
    Ok(())
}
