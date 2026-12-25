use std::{borrow::Cow, collections::HashMap, f64::consts::FRAC_1_SQRT_2};

use merman_model::{
    OperationPhase,
    families::gantt::{GanttDiagramRenderModel, GanttRenderTask},
};
use merman_render_core::{
    Error, Result,
    config::ConfigLookup,
    number_format::canonicalize_number as svg_number,
    paint_scene::{positioned::*, *},
    resources::OperationWorkMeter,
    text::{FontStyle, TextMeasurer, parse_css_font_stack, resolve_css_font_weight},
};
use merman_theme_contract::v2::Color;

use crate::compact::{
    check_presentation, contains_markup, normalize_metadata, normalize_svg_text,
    resolve_host_independent_font_size_px, scene_viewport,
};

use super::{
    GanttAxisTickLayout, GanttCssBinding, GanttDiagramLayout, GanttRowLayout, GanttStyle,
    GanttSvgContext, GanttTaskBarState, GanttTaskLayout, scale_time,
    svg::{legacy_outside_ink, root_viewport_spec},
};

mod today_marker;

#[cfg(test)]
mod tests;

/// Projects the prepared, localized schedule with the same clock and source occurrences as SVG.
#[allow(clippy::too_many_arguments)]
pub fn with_gantt_compact_scene<T>(
    layout: &GanttDiagramLayout,
    model: &GanttDiagramRenderModel,
    style: &GanttStyle,
    task_source_indices: &[usize],
    effective_config: &dyn ConfigLookup,
    context: &GanttSvgContext<'_>,
    canvas: Option<SceneColor>,
    trusted_theme_css: bool,
    measurer: &dyn TextMeasurer,
    visit: impl FnOnce(&PaintScene<'_>) -> Result<T>,
) -> Result<T> {
    let meter = context.work_meter;
    meter.checkpoint(OperationPhase::Emit)?;
    check_presentation(effective_config, trusted_theme_css, meter)?;
    if !model.links.is_empty() || !model.click_events.is_empty() {
        return Err(unsupported("gantt task interactions"));
    }
    if layout.tasks.len() != task_source_indices.len() {
        return Err(invalid_task_indices());
    }
    let mut tasks = [Vec::new(), Vec::new()];
    for (task, &source) in layout.tasks.iter().zip(task_source_indices) {
        meter.charge_emit_work(
            1 + task.bar.class.len().div_ceil(32) + task.label.class.len().div_ceil(32),
        )?;
        let source = model.tasks.get(source).ok_or_else(invalid_task_indices)?;
        if !source.classes.is_empty()
            || [&task.bar.class, &task.label.class]
                .into_iter()
                .any(|class| has_class(class, "clickable"))
        {
            return Err(unsupported("gantt task classes or interactions"));
        }
        tasks[usize::from(task.vert)].push((task, source));
    }

    let viewport = scene_viewport(
        &context.viewport,
        root_viewport_spec(layout, effective_config),
        canvas,
    )?;
    let css = style.css_binding();
    let native = style.native();
    let parent_size = resolve_host_independent_font_size_px(css.common.font_size_css(), None)
        .ok_or_else(|| unsupported("gantt root font size"))?;
    let weight = native
        .map(|style| {
            resolve_css_font_weight(&style.label_weight, 400)
                .ok_or_else(|| unsupported("gantt font weight"))
        })
        .transpose()?;
    let section_font = if layout.section_titles.is_empty() {
        None
    } else {
        let family = style.font_family_css();
        meter.charge_emit_work(1 + family.len().div_ceil(32))?;
        Some(parse_css_font_stack(family).ok_or_else(|| unsupported("gantt font stack"))?)
    };
    let section_families: Vec<_> = section_font
        .iter()
        .flat_map(|stack| stack.resolved_families())
        .map(|(name, generic)| {
            generic.map_or(SceneFontFamily::Named(name), SceneFontFamily::Generic)
        })
        .collect();
    let bottom_tick_labels = normalize_ticks(&layout.bottom_ticks, style, meter)?;
    let top_tick_labels = if layout.top_axis {
        normalize_ticks(&layout.top_ticks, style, meter)?
    } else {
        Vec::new()
    };
    let task_labels: Vec<Cow<'_, str>> = tasks
        .iter()
        .flatten()
        .map(|(task, _)| normalize_svg_text(&task.label.text, meter))
        .collect::<Result<_>>()?;
    let section_title_lines: Vec<Vec<Cow<'_, str>>> = layout
        .section_titles
        .iter()
        .map(|title| {
            let multi = title.lines.len() > 1;
            title
                .lines
                .iter()
                .enumerate()
                .map(|(index, line)| {
                    if multi
                        && ((index > 0 && line.starts_with(' '))
                            || (index + 1 < title.lines.len() && line.ends_with(' ')))
                    {
                        return Err(unsupported("family SVG text whitespace normalization"));
                    }
                    normalize_svg_text(line, meter)
                })
                .collect::<Result<Vec<_>>>()
        })
        .collect::<Result<_>>()?;
    let normalized_title = layout
        .title
        .as_deref()
        .map(|title| normalize_svg_text(title, meter))
        .transpose()?;

    let mut scene = GanttScene {
        groups: Vec::new(),
        style,
        weight,
        measurer,
        meter,
    };

    let mut rows = HashMap::new();
    if native.is_some() {
        scene.rows(&layout.rows)?;
        for row in &layout.rows {
            meter.charge_emit_work(1)?;
            rows.insert(row.index, row);
        }
    }
    if layout.has_excludes_layer {
        scene.excludes(layout)?;
    }
    scene.axis(layout, &layout.bottom_ticks, &bottom_tick_labels, true)?;
    if layout.top_axis {
        scene.axis(layout, &layout.top_ticks, &top_tick_labels, false)?;
    }
    if native.is_none() {
        scene.rows(&layout.rows)?;
    }

    let legacy_outside = native
        .is_none()
        .then(|| legacy_outside_ink(css, effective_config, style.canvas_background()))
        .flatten();
    for &(task, source) in tasks.iter().flatten() {
        scene.bar(task, source)?;
    }
    let task_size = css
        .task_font_size
        .used_px()
        .or_else(|| {
            resolve_host_independent_font_size_px(css.task_font_size.css(), Some(parent_size))
        })
        .ok_or_else(|| unsupported("gantt task font size"))?;
    for (&(task, source), normalized) in tasks.iter().flatten().zip(&task_labels) {
        scene.task_label(
            task,
            source,
            normalized.as_ref(),
            task_size,
            rows.get(&task.order).copied(),
            legacy_outside,
        )?;
    }
    if !layout.section_titles.is_empty() {
        let size = css
            .section_font_size
            .used_px()
            .or_else(|| {
                resolve_host_independent_font_size_px(
                    css.section_font_size.css(),
                    Some(parent_size),
                )
            })
            .ok_or_else(|| unsupported("gantt section font size"))?;
        let mut group = PositionedGroup::new("section-titles", SceneRole::Cluster);
        scene.section_titles(
            layout,
            &section_title_lines,
            size,
            &section_families,
            &mut group,
        )?;
        scene.groups.push(group);
    }
    scene.today(layout, &model.today_marker, context.unix_ms)?;
    if let Some(title) = normalized_title
        .as_deref()
        .filter(|title| !title.is_empty())
    {
        scene.title(layout, title)?;
    }
    let acc_title = normalize_metadata(model.acc_title.as_deref(), meter)?;
    let acc_descr = normalize_metadata(model.acc_descr.as_deref(), meter)?;
    let metadata = SceneMetadata {
        title: acc_title.as_deref(),
        description: acc_descr.as_deref(),
    };
    with_scene(&scene.groups, viewport, metadata, meter, visit)
}

fn normalize_ticks<'a>(
    ticks: &'a [GanttAxisTickLayout],
    style: &GanttStyle,
    meter: &OperationWorkMeter,
) -> Result<Vec<Option<Cow<'a, str>>>> {
    ticks
        .iter()
        .enumerate()
        .map(|(index, tick)| {
            if style.axis_label_visibility().get(index) == Some(&false) {
                Ok(None)
            } else {
                normalize_svg_text(&tick.label, meter).map(Some)
            }
        })
        .collect()
}

fn invalid_task_indices() -> Error {
    Error::InvalidModel {
        message: "gantt layout and source task indices do not match".into(),
    }
}

struct GanttScene<'a> {
    groups: Vec<PositionedGroup<'a>>,
    style: &'a GanttStyle,
    weight: Option<u16>,
    measurer: &'a dyn TextMeasurer,
    meter: &'a OperationWorkMeter,
}

impl<'a> GanttScene<'a> {
    fn rows(&mut self, rows: &[GanttRowLayout]) -> Result<()> {
        let css = self.style.css_binding();
        let mut group = PositionedGroup::new("rows", SceneRole::Depth);
        for row in rows {
            self.meter
                .charge_emit_work(1 + row.class.len().div_ceil(32))?;
            let (color, opacity) = if let Some(native) = self.style.native() {
                (native.row_fill(&row.class), 1.0)
            } else {
                let color = match legacy_slot(&row.class, "section section") {
                    Some(0) => &css.section_bkg_color,
                    Some(2) => &css.section_bkg_color2,
                    Some(_) => &css.alt_section_bkg_color,
                    None => &css.text_color,
                };
                (color.as_str(), 0.2)
            };
            push_rect(
                &mut group,
                rect(row.x, row.y, row.width, row.height)?,
                0.0,
                surface(color, opacity)?,
            );
        }
        self.groups.push(group);
        Ok(())
    }

    fn excludes(&mut self, layout: &GanttDiagramLayout) -> Result<()> {
        let css = self.style.css_binding();
        let (color, opacity) = self
            .style
            .native()
            .map_or((css.exclude_bkg_color.as_str(), 1.0), |native| {
                (native.excluded_fill.as_str(), native.excluded_opacity)
            });
        let paint = surface(color, opacity)?;
        let mut group = PositionedGroup::new("excluded-dates", SceneRole::Depth);
        for range in &layout.excludes {
            self.meter.charge_emit_work(1)?;
            push_rect(
                &mut group,
                rect(range.x, range.y, range.width, range.height)?,
                0.0,
                paint,
            );
        }
        self.groups.push(group);
        Ok(())
    }

    fn axis(
        &mut self,
        layout: &GanttDiagramLayout,
        ticks: &'a [GanttAxisTickLayout],
        tick_labels: &'a [Option<Cow<'a, str>>],
        bottom: bool,
    ) -> Result<()> {
        let css = self.style.css_binding();
        let native = self.style.native();
        let (grid_color, size, text_fill) = native.map_or(
            (
                css.axis_color.as_deref().unwrap_or("black"),
                10.0,
                css.text_color.as_str(),
            ),
            |style| {
                (
                    if style.show_grid {
                        &style.guide
                    } else {
                        "none"
                    },
                    style.tick_size,
                    &style.text,
                )
            },
        );
        let stroke = fill(grid_color)?.map(|color| SceneStroke::new(color, 1.0));
        let label_style = LabelStyle {
            family: self.style.font_family_css(),
            size: svg_number(size),
            weight: self.weight,
            fill: ink(text_fill)?,
        };
        let (axis_y, tick_size, label_offset, name) = if bottom {
            (
                layout.height.max(1.0) - layout.top_padding,
                -layout.height + layout.top_padding + layout.grid_line_start_padding,
                3.0 + label_style.size,
                "bottom",
            )
        } else {
            (
                layout.top_padding,
                layout.height - layout.top_padding - layout.grid_line_start_padding,
                -3.0,
                "top",
            )
        };
        check_coordinates([layout.left_padding, axis_y, tick_size, size])?;
        let y = svg_number(axis_y);
        for (index, tick) in ticks.iter().enumerate() {
            self.meter.charge_emit_work(1)?;
            check_coordinates([tick.x])?;
            let x =
                svg_number(layout.left_padding) + svg_number(tick.x - layout.left_padding + 0.5);
            let mut group =
                PositionedGroup::new(format!("{name}-tick-{index}"), SceneRole::Annotation);
            if native.is_none() {
                group.effects = Some(SceneGroupEffects {
                    opacity: Some(0.8),
                    ..Default::default()
                });
            }
            if let Some(stroke) = stroke {
                group.line([x, y], [x, y + svg_number(tick_size)], stroke);
            }
            if let Some(tick_text) = tick_labels.get(index).and_then(|label| label.as_deref())
                && let Some(label) = label(
                    tick_text,
                    Point::new(x, y + label_offset),
                    SceneTextAnchor::Middle,
                    LabelBaseline::Alphabetic,
                    label_style,
                    self.measurer,
                )?
            {
                group.push_label(label);
            }
            self.groups.push(group);
        }
        Ok(())
    }

    fn bar(&mut self, task: &'a GanttTaskLayout, source: &GanttRenderTask) -> Result<()> {
        self.meter
            .charge_emit_work(1 + task.bar.id.len().div_ceil(32))?;
        let bar = &task.bar;
        if !bar.rx.is_finite() || bar.rx < 0.0 || bar.rx != bar.ry {
            return Err(unsupported("gantt bar radius"));
        }
        rect(bar.x, bar.y, bar.width, bar.height)?;
        let bounds = rect(
            svg_number(bar.x),
            svg_number(bar.y),
            svg_number(bar.width),
            svg_number(bar.height),
        )?;
        let mut group = PositionedGroup::new(bar.id.as_str(), SceneRole::Node);
        let paint = if let Some(native) = self.style.native() {
            let (fill, stroke) = native.task_paint(source);
            let mut paint = paint(fill, stroke, svg_number(native.bar_stroke_width))?;
            if let Some(fill) = &mut paint.fill {
                *fill = opacity_color(*fill, svg_number(native.task_opacity(source)))?;
            }
            paint
        } else {
            legacy_bar_paint(self.style.css_binding(), task, source)?
        };
        if task.milestone {
            let center = [
                svg_number(bar.x + bar.width / 2.0),
                svg_number(bar.y + bar.height / 2.0),
            ];
            let scale = 0.8 * FRAC_1_SQRT_2;
            group.effects = Some(SceneGroupEffects {
                transform: Some(SceneGroupTransform {
                    columns: [[scale, scale], [-scale, scale]],
                    translation: [
                        center[0] - scale * (center[0] - center[1]),
                        center[1] - scale * (center[0] + center[1]),
                    ],
                }),
                ..Default::default()
            });
        }
        push_rect(&mut group, bounds, svg_number(bar.rx), paint);
        self.groups.push(group);
        Ok(())
    }

    fn task_label(
        &mut self,
        task: &'a GanttTaskLayout,
        source: &GanttRenderTask,
        label_text: &'a str,
        size: f64,
        row: Option<&GanttRowLayout>,
        legacy_outside: Option<Color>,
    ) -> Result<()> {
        let label = &task.label;
        if contains_markup(label_text, false) {
            return Err(unsupported("gantt HTML task label"));
        }
        let outside_left = has_class(&label.class, "taskTextOutsideLeft");
        let outside_right = has_class(&label.class, "taskTextOutsideRight");
        let outside = outside_left || outside_right;
        let anchor = match (source.vert, outside_left, outside_right) {
            (true, _, _) => SceneTextAnchor::Middle,
            (_, true, _) => SceneTextAnchor::End,
            (_, _, true) => SceneTextAnchor::Start,
            _ => SceneTextAnchor::Middle,
        };
        let (fill, size) = if let Some(native) = self.style.native() {
            let row_fill = row
                .filter(|row| label.x >= row.x && label.x <= row.x + row.width)
                .map(|row| native.row_fill(&row.class));
            (
                ink(&native.task_ink(
                    source,
                    &label.class,
                    row_fill,
                    self.style.canvas_background(),
                    self.style.export_backdrop(),
                ))?,
                size,
            )
        } else {
            let fill = if outside
                && source.active
                && !source.done
                && !source.vert
                && let Some(ink) = legacy_outside
            {
                let [red, green, blue, alpha] = ink.channels();
                SceneColor {
                    red: red.into(),
                    green: green.into(),
                    blue: blue.into(),
                    alpha: f64::from(alpha) / 255.0,
                }
            } else {
                ink(legacy_label_fill(
                    self.style.css_binding(),
                    task,
                    source,
                    outside,
                ))?
            };
            (fill, if source.vert { 15.0 } else { size })
        };
        check_coordinates([label.x, label.y, size])?;
        let style = LabelStyle {
            family: self.style.font_family_css(),
            size,
            weight: self.weight,
            fill,
        };
        if let Some(text) = label_styled(
            label_text,
            Point::new(svg_number(label.x), svg_number(label.y)),
            anchor,
            LabelBaseline::Alphabetic,
            style.with_font_style(if source.milestone {
                FontStyle::Italic
            } else {
                FontStyle::Normal
            }),
            self.measurer,
        )? {
            self.meter.charge_emit_work(label.id.len().div_ceil(32))?;
            let mut group = PositionedGroup::new(label.id.as_str(), SceneRole::Annotation);
            group.push_label(text);
            self.groups.push(group);
        }
        Ok(())
    }

    fn section_titles(
        &self,
        layout: &'a GanttDiagramLayout,
        normalized_lines: &'a [Vec<Cow<'a, str>>],
        size: f64,
        families: &'a [SceneFontFamily<'a>],
        group: &mut PositionedGroup<'a>,
    ) -> Result<()> {
        let css = self.style.css_binding();
        for (title, lines) in layout.section_titles.iter().zip(normalized_lines) {
            self.meter
                .charge_emit_work(1 + title.class.len().div_ceil(32))?;
            check_coordinates([title.x, title.y, title.dy_em, size])?;
            let color = self.style.native().map_or_else(
                || {
                    if legacy_slot(&title.class, "sectionTitle sectionTitle").is_some()
                        && !css.title_color.trim().is_empty()
                    {
                        &css.title_color
                    } else {
                        &css.text_color
                    }
                },
                |native| &native.title_color,
            );
            let style = SceneTextStyle {
                families,
                size,
                weight: self.weight,
                style: FontStyle::Normal,
                fill: ink(color)?,
            };
            let mut y = svg_number(title.y);
            for (index, line) in lines.iter().enumerate() {
                let line = line.as_ref();
                if contains_markup(line, false) {
                    return Err(unsupported("gantt HTML section title"));
                }
                if !line.is_empty() && size > 0.0 {
                    let dy = if index == 0 {
                        svg_number(title.dy_em)
                    } else {
                        1.0
                    };
                    y += dy * size;
                    let position = [svg_number(title.x), y];
                    check_coordinates(position)?;
                    group.push(SceneItem::Text(SceneText {
                        text: line,
                        position,
                        dy: 0.0,
                        anchor: SceneTextAnchor::Start,
                        baseline: SceneTextBaseline::Central,
                        style,
                        reserved_bounds: None,
                    }));
                }
            }
        }
        Ok(())
    }

    fn today(&mut self, layout: &GanttDiagramLayout, marker: &str, now: i64) -> Result<()> {
        if layout.tasks.is_empty() {
            return Ok(());
        }
        self.meter.charge_emit_work(1 + marker.len())?;
        let marker = marker.trim();
        if marker == "off" {
            return Ok(());
        }
        let default_color = self.style.native().map_or(
            self.style.css_binding().today_line_color.as_str(),
            |native| &native.today,
        );
        let Some(stroke) = today_marker::stroke(default_color, marker, self.meter)? else {
            return Ok(());
        };
        let mut min_ms = i64::MAX;
        let mut max_ms = i64::MIN;
        for task in &layout.tasks {
            self.meter.charge_emit_work(1)?;
            min_ms = min_ms.min(task.start_ms);
            max_ms = max_ms.max(task.end_ms);
        }
        let width = layout.width.max(1.0);
        let height = layout.height.max(1.0);
        let range = (width - layout.left_padding - layout.right_padding).max(1.0);
        let x = scale_time(now, min_ms, max_ms, range) + layout.left_padding;
        check_coordinates([x, layout.title_top_margin, height])?;
        let mut group = PositionedGroup::new("today", SceneRole::Annotation);
        group.line(
            [svg_number(x), svg_number(layout.title_top_margin)],
            [svg_number(x), svg_number(height - layout.title_top_margin)],
            stroke,
        );
        self.groups.push(group);
        Ok(())
    }

    fn title(&mut self, layout: &GanttDiagramLayout, title: &'a str) -> Result<()> {
        if contains_markup(title, false) {
            return Err(unsupported("gantt HTML title"));
        }
        let css = self.style.css_binding();
        let (family, size, weight, fill) = self.style.native().map_or(
            (
                self.style.font_family_css(),
                18.0,
                None,
                css.title_text_color.as_str(),
            ),
            |native| {
                (
                    &native.title_family,
                    native.title_size,
                    Some(native.title_weight),
                    &native.title_color,
                )
            },
        );
        check_coordinates([layout.title_x, layout.title_y, size])?;
        if let Some(label) = label(
            title,
            Point::new(svg_number(layout.title_x), svg_number(layout.title_y)),
            SceneTextAnchor::Middle,
            LabelBaseline::Alphabetic,
            LabelStyle {
                family,
                size: svg_number(size),
                weight,
                fill: ink(fill)?,
            },
            self.measurer,
        )? {
            let mut group = PositionedGroup::new("title", SceneRole::Annotation);
            group.push_label(label);
            self.groups.push(group);
        }
        Ok(())
    }
}

fn has_class(class: &str, name: &str) -> bool {
    class.split_ascii_whitespace().any(|token| token == name)
}

fn legacy_slot(class: &str, prefix: &str) -> Option<usize> {
    match class.strip_prefix(prefix)? {
        "0" => Some(0),
        "1" => Some(1),
        "2" => Some(2),
        "3" => Some(3),
        _ => None,
    }
}

fn legacy_bar_paint(
    css: &GanttCssBinding,
    task: &GanttTaskLayout,
    source: &GanttRenderTask,
) -> Result<ScenePaint> {
    let state = GanttTaskBarState::from_task(source);
    let prefix = state.bar_class_prefix();
    let matched = task
        .bar
        .class
        .split_ascii_whitespace()
        .any(|class| legacy_slot(class, prefix).is_some());
    let (color, stroke) = if !matched {
        (css.text_color.as_str(), "none")
    } else {
        let (color, stroke) = match state {
            GanttTaskBarState::Default => (&css.task_bkg_color, &css.task_border_color),
            GanttTaskBarState::Active => {
                (&css.active_task_bkg_color, &css.active_task_border_color)
            }
            GanttTaskBarState::Done => (&css.done_task_bkg_color, &css.done_task_border_color),
            GanttTaskBarState::Crit => (&css.crit_bkg_color, &css.crit_border_color),
            GanttTaskBarState::ActiveCrit => (&css.active_task_bkg_color, &css.crit_border_color),
            GanttTaskBarState::DoneCrit => (&css.done_task_bkg_color, &css.crit_border_color),
        };
        (color.as_str(), stroke.as_str())
    };
    paint(
        color,
        if task.vert {
            &css.vert_line_color
        } else {
            stroke
        },
        2.0,
    )
}

fn legacy_label_fill<'a>(
    css: &'a GanttCssBinding,
    task: &GanttTaskLayout,
    source: &GanttRenderTask,
    outside: bool,
) -> &'a str {
    let prefix = if outside {
        "taskTextOutside"
    } else {
        "taskText"
    };
    let matched = task
        .label
        .class
        .split_ascii_whitespace()
        .any(|class| legacy_slot(class, prefix).is_some());
    if matched && outside && source.done {
        &css.task_text_outside_color
    } else if source.vert && !(matched && source.active && source.crit) {
        &css.vert_line_color
    } else if matched && (source.active || source.done) {
        &css.task_text_dark_color
    } else if matched && outside {
        &css.task_text_outside_color
    } else if matched {
        &css.task_text_color
    } else if outside {
        &css.task_text_dark_color
    } else {
        &css.text_color
    }
}

fn surface(color: &str, opacity: f64) -> Result<ScenePaint> {
    Ok(ScenePaint {
        fill: fill(color)?
            .map(|color| opacity_color(color, opacity))
            .transpose()?,
        stroke: None,
    })
}

fn push_rect(group: &mut PositionedGroup<'_>, body: Rect, radius: f64, paint: ScenePaint) {
    if body.width() > 0.0 && body.height() > 0.0 {
        group.push(SceneItem::Rect(SceneRect {
            bounds: scene_box(body),
            radius,
            paint,
        }));
    }
}

fn check_coordinates<const N: usize>(values: [f64; N]) -> Result<()> {
    if values.into_iter().all(f64::is_finite) {
        Ok(())
    } else {
        Err(unsupported("gantt scene geometry"))
    }
}
