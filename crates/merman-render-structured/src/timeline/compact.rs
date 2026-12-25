use std::{borrow::Cow, collections::HashMap};

use merman_model::{
    OperationPhase,
    families::timeline::{TimelineDiagramModel, TimelineDirection},
    presentation::PresentationConfig,
};
use merman_render_core::{
    Result,
    config::{evaluate_mermaid_html_labels, value_at},
    mermaid_style::parse_svg_number_or_px,
    number_format::canonicalize_number as svg_number,
    paint_scene::{positioned::*, *},
    resources::OperationWorkMeter,
    root_svg::RootViewportContext,
    text::TextMeasurer,
};

use crate::compact::{
    check_presentation, contains_markup, normalize_metadata, normalize_svg_text,
    resolve_host_independent_font_size_px, scene_viewport,
};

use super::{
    MERMAID_EVENT_RADIUS_PX, TimelineDiagramLayout, TimelineLineLayout, TimelineNodeLayout,
    TimelineStyle, TimelineTaskLayout, svg::root_viewport_spec,
};

#[cfg(test)]
mod tests;

/// Projects the prepared horizontal timeline and its endpoint markers into native paint.
#[allow(clippy::too_many_arguments)]
pub fn with_timeline_compact_scene<T>(
    layout: &TimelineDiagramLayout,
    model: &TimelineDiagramModel,
    style: &TimelineStyle,
    config: &PresentationConfig,
    measurer: &dyn TextMeasurer,
    context: &RootViewportContext<'_>,
    canvas: Option<SceneColor>,
    trusted_theme_css: bool,
    meter: &OperationWorkMeter,
    visit: impl FnOnce(&PaintScene<'_>) -> Result<T>,
) -> Result<T> {
    meter.checkpoint(OperationPhase::Emit)?;
    if layout.direction != TimelineDirection::LeftToRight || model.direction != layout.direction {
        return Err(unsupported("timeline direction"));
    }
    check_presentation(config, trusted_theme_css, meter)?;
    if style.layout_settings().is_neo || style.gradient_stops().is_some() {
        return Err(unsupported("timeline look"));
    }
    if let Some(css) = style.css_binding() {
        if css.is_redux_theme {
            return Err(unsupported("timeline Redux drop shadow"));
        }
        if !matches!(
            config.get_str("theme"),
            None | Some("default" | "base" | "dark" | "forest" | "neutral")
        ) {
            return Err(unsupported("timeline theme"));
        }
    }
    if (config.explicit_config_owns_path("htmlLabels")
        && evaluate_mermaid_html_labels(config.get("htmlLabels")))
        || value_at(config, &["timeline", "htmlLabels"])
            .is_some_and(|value| evaluate_mermaid_html_labels(Some(value)))
    {
        return Err(unsupported("timeline HTML labels"));
    }

    let viewport = scene_viewport(context, root_viewport_spec(layout), canvas)?;
    let common = style.common_css();
    let size = resolve_host_independent_font_size_px(common.font_size_css(), None)
        .ok_or_else(|| unsupported("timeline font size"))?;
    let mut node_style = LabelStyle::from_text_style(
        &style.layout_settings().node_text_style,
        ink(common.text_color())?,
    )?;
    node_style.size = size;
    let (connector_color, drop_width, axis_width, marker_fill) =
        if let Some(native) = style.native() {
            let color = ink(&native.connector)?;
            let width = svg_number(native.connector_width);
            (color, width, width, fill(&native.connector)?)
        } else {
            let sections = &style
                .css_binding()
                .expect("Mermaid timeline binding")
                .sections;
            let color = sections
                .last()
                .map_or("black", |section| section.c_scale_label.as_str());
            (ink(color)?, 2.0, 4.0, fill(common.text_color())?)
        };
    let mut normalized_nodes = Vec::new();
    for section in &layout.sections {
        normalized_nodes.push(normalize_node_lines(&section.node, meter)?);
        for task in &section.tasks {
            normalized_nodes.push(normalize_node_lines(&task.node, meter)?);
            for event in &task.events {
                normalized_nodes.push(normalize_node_lines(event, meter)?);
            }
        }
    }
    for task in &layout.orphan_tasks {
        normalized_nodes.push(normalize_node_lines(&task.node, meter)?);
        for event in &task.events {
            normalized_nodes.push(normalize_node_lines(event, meter)?);
        }
    }
    let normalized_title = layout
        .title
        .as_deref()
        .map(|title| normalize_svg_text(title, meter))
        .transpose()?;

    let mut drop_stroke = SceneStroke::new(connector_color, drop_width);
    drop_stroke.dash = Some([5.0, 5.0]);
    let mut scene = TimelineScene {
        groups: Vec::new(),
        style,
        node_style,
        drop_stroke,
        node_lines: normalized_nodes.iter(),
        palette_cache: HashMap::new(),
        measurer,
        meter,
    };
    for (ordinal, section) in layout.sections.iter().enumerate() {
        scene.node(&section.node, ordinal, SceneRole::Cluster, false)?;
        for task in &section.tasks {
            scene.task(task, ordinal)?;
        }
    }
    for (ordinal, task) in layout.orphan_tasks.iter().enumerate() {
        let ordinal = if style.layout_settings().disable_multicolor {
            0
        } else {
            ordinal
        };
        scene.task(task, ordinal)?;
    }
    if let Some(title) = normalized_title
        .as_deref()
        .filter(|title| !title.is_empty())
    {
        scene.title(layout, title)?;
    }
    scene.line(
        "activity-axis".into(),
        &layout.activity_line,
        SceneStroke::new(connector_color, axis_width),
    )?;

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
            fill: marker_fill,
            stroke: None,
        },
        extra_parts: &[],
        overflow_visible: None,
    };
    let acc_title = normalize_metadata(model.acc_title.as_deref(), meter)?;
    let acc_descr = normalize_metadata(model.acc_descr.as_deref(), meter)?;
    let metadata = SceneMetadata {
        title: acc_title.as_deref(),
        description: acc_descr.as_deref(),
    };
    with_scene_and_markers(&scene.groups, &[marker], viewport, metadata, meter, visit)
}

fn normalize_node_lines<'a>(
    node: &'a TimelineNodeLayout,
    meter: &OperationWorkMeter,
) -> Result<Vec<Cow<'a, str>>> {
    node.label_lines
        .iter()
        .map(|line| normalize_svg_text(line, meter))
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum TimelinePaletteKey {
    Root,
    Section(usize),
    Default,
}

#[derive(Clone, Copy)]
struct CachedTimelinePalette {
    fill: Option<SceneColor>,
    label: SceneColor,
    inv_stroke: Option<SceneColor>,
}

struct TimelineScene<'a> {
    groups: Vec<PositionedGroup<'a>>,
    style: &'a TimelineStyle,
    node_style: LabelStyle<'a>,
    drop_stroke: SceneStroke,
    node_lines: std::slice::Iter<'a, Vec<Cow<'a, str>>>,
    palette_cache: HashMap<TimelinePaletteKey, CachedTimelinePalette>,
    measurer: &'a dyn TextMeasurer,
    meter: &'a OperationWorkMeter,
}

impl<'a> TimelineScene<'a> {
    fn resolve_classic_palette(&mut self, section_class: &str) -> Result<CachedTimelinePalette> {
        let css = self.style.css_binding().expect("Mermaid timeline binding");
        let key = if section_class == "section-root" {
            TimelinePaletteKey::Root
        } else if let Some(index) = section_class
            .strip_prefix("section-")
            .and_then(|value| value.parse::<i64>().ok())
            .and_then(|index| index.checked_add(1))
            .and_then(|index| usize::try_from(index).ok())
            .filter(|&index| index < css.sections.len())
        {
            TimelinePaletteKey::Section(index)
        } else {
            TimelinePaletteKey::Default
        };
        if let Some(&cached) = self.palette_cache.get(&key) {
            return Ok(cached);
        }
        let (fill_css, label_css, inv_css) = match key {
            TimelinePaletteKey::Root => (css.root_fill.as_str(), css.root_label.as_str(), None),
            TimelinePaletteKey::Section(index) => {
                let section = &css.sections[index];
                (
                    section.c_scale.as_str(),
                    section.c_scale_label.as_str(),
                    Some(section.c_scale_inv.as_str()),
                )
            }
            TimelinePaletteKey::Default => (
                self.style.common_css().text_color(),
                self.style.common_css().text_color(),
                None,
            ),
        };
        self.meter.charge_emit_work(
            1 + fill_css.len().div_ceil(32)
                + label_css.len().div_ceil(32)
                + inv_css.map_or(0, |s| s.len().div_ceil(32)),
        )?;
        let parsed = CachedTimelinePalette {
            fill: fill(fill_css)?,
            label: ink(label_css)?,
            inv_stroke: inv_css.map(fill).transpose()?.flatten(),
        };
        self.palette_cache.insert(key, parsed);
        Ok(parsed)
    }
    fn task(&mut self, task: &'a TimelineTaskLayout, ordinal: usize) -> Result<()> {
        self.node(&task.node, ordinal, SceneRole::Node, false)?;
        for connector in &task.connectors {
            self.line(
                format!("drop-{}", self.groups.len()),
                connector,
                self.drop_stroke,
            )?;
        }
        for event in &task.events {
            self.node(event, ordinal, SceneRole::Node, true)?;
        }
        Ok(())
    }

    fn node(
        &mut self,
        node: &'a TimelineNodeLayout,
        ordinal: usize,
        role: SceneRole,
        event: bool,
    ) -> Result<()> {
        self.meter.charge_emit_work(
            1 + node.label.len().div_ceil(32) + node.section_class.len().div_ceil(32),
        )?;
        check_label(&node.label, true)?;
        check_coordinates([node.x, node.y, node.width, node.height, node.padding])?;
        let origin = [svg_number(node.x), svg_number(node.y)];
        let width = node.width.max(1.0);
        let height = node.height.max(1.0);
        let mut group = PositionedGroup::new(format!("node-{}", self.groups.len()), role);
        let mut label_style = self.node_style;
        if let Some(native) = self.style.native() {
            let (fill, text, accent) = native.card_paint(ordinal, event);
            label_style.fill = ink(&text)?;
            let stroke_width = parse_svg_number_or_px(&native.border_width)
                .ok_or_else(|| unsupported("timeline border width"))?;
            let radius = if node.kind == "section" {
                native.container_radius
            } else {
                native.radius
            };
            check_coordinates([radius, native.accent_width])?;
            if radius < 0.0 || native.accent_width < 0.0 {
                return Err(unsupported("timeline node form"));
            }
            let radius = radius.min(width / 2.0).min(height / 2.0);
            group.push(SceneItem::Rect(SceneRect {
                bounds: scene_box(rect(
                    origin[0],
                    origin[1],
                    svg_number(width),
                    svg_number(height),
                )?),
                radius: svg_number(radius),
                paint: paint(&fill, &native.border, stroke_width)?,
            }));
            if let Some(accent) = accent {
                group.line(
                    [origin[0] + svg_number(radius), origin[1]],
                    [origin[0] + svg_number(width - radius), origin[1]],
                    SceneStroke::new(ink(&accent)?, svg_number(native.accent_width)),
                );
            }
        } else {
            let palette = self.resolve_classic_palette(&node.section_class)?;
            if event
                && (palette.label.alpha < 1.0
                    || palette.fill.is_some_and(|color| color.alpha < 1.0)
                    || palette.inv_stroke.is_some_and(|color| color.alpha < 1.0))
            {
                return Err(unsupported("timeline translucent event brightness filter"));
            }
            let event_color = |color| if event { brighter(color) } else { color };
            label_style.fill = event_color(palette.label);
            let color = palette.fill.map(event_color);
            classic_surface(&mut group, origin, width, height, color);
            if let Some(stroke) = palette.inv_stroke {
                let y = origin[1] + svg_number(height);
                group.line(
                    [origin[0], y],
                    [origin[0] + svg_number(width), y],
                    SceneStroke::new(event_color(stroke), 3.0),
                );
            }
        }
        let mut baseline = origin[1] + svg_number(node.padding / 2.0);
        let x = origin[0] + svg_number(width / 2.0);
        let lines = self
            .node_lines
            .next()
            .expect("pre-normalized timeline node lines");
        for (index, text) in lines.iter().enumerate() {
            let text = text.as_ref();
            check_label(text, false)?;
            if text.is_empty() {
                continue;
            }
            baseline += if index == 0 {
                label_style.size
            } else {
                label_style.size * 1.1
            };
            if let Some(label) = label(
                text,
                Point::new(x, baseline),
                SceneTextAnchor::Middle,
                LabelBaseline::Middle,
                label_style,
                self.measurer,
            )? {
                group.push_label(label);
            }
        }
        self.groups.push(group);
        Ok(())
    }

    fn line(&mut self, id: String, line: &TimelineLineLayout, stroke: SceneStroke) -> Result<()> {
        self.meter.charge_emit_work(1)?;
        check_coordinates([line.x1, line.y1, line.x2, line.y2, stroke.width])?;
        if stroke.width < 0.0 {
            return Err(unsupported("timeline connector width"));
        }
        let mut group = PositionedGroup::new(id, SceneRole::Edge);
        group.path_with_markers(
            vec![
                ScenePathCommand::MoveTo([svg_number(line.x1), svg_number(line.y1)]),
                ScenePathCommand::LineTo([svg_number(line.x2), svg_number(line.y2)]),
            ],
            ScenePaint {
                fill: None,
                stroke: Some(stroke),
            },
            None,
            Some(SceneMarkerRef(0)),
        );
        self.groups.push(group);
        Ok(())
    }

    fn title(&mut self, layout: &TimelineDiagramLayout, title: &'a str) -> Result<()> {
        check_label(title, false)?;
        let common = self.style.common_css();
        let style = if let Some(native) = self.style.native() {
            let mut label = LabelStyle::from_text_style(
                self.style
                    .layout_settings()
                    .title_style
                    .as_ref()
                    .expect("native timeline title"),
                ink(&native.title)?,
            )?;
            check_coordinates([label.size])?;
            label.size = svg_number(label.size);
            label
        } else {
            // The terminal SVG consumer resolves 4ex with an x-height of half the parent size.
            LabelStyle {
                family: common.font_family(),
                size: self.node_style.size * 2.0,
                weight: Some(700),
                fill: ink(common.text_color())?,
            }
        };
        check_coordinates([layout.title_x, layout.title_y])?;
        if let Some(label) = label(
            title,
            Point::new(svg_number(layout.title_x), svg_number(layout.title_y)),
            SceneTextAnchor::Start,
            LabelBaseline::Alphabetic,
            style,
            self.measurer,
        )? {
            let mut group = PositionedGroup::new("title", SceneRole::Annotation);
            group.push_label(label);
            self.groups.push(group);
        }
        Ok(())
    }
}

fn classic_surface(
    group: &mut PositionedGroup<'_>,
    origin: [f64; 2],
    width: f64,
    height: f64,
    fill: Option<SceneColor>,
) {
    let radius = MERMAID_EVENT_RADIUS_PX;
    let left = origin[0];
    let start_y = origin[1] + svg_number(height - radius);
    let curve_y = start_y + svg_number(-height + 2.0 * radius);
    let top = curve_y - radius;
    let right_curve = left + radius + svg_number(width - 2.0 * radius);
    let right = right_curve + radius;
    let bottom = curve_y + svg_number(height - radius);
    group.path(
        vec![
            ScenePathCommand::MoveTo([left, start_y]),
            ScenePathCommand::LineTo([left, curve_y]),
            ScenePathCommand::QuadTo {
                control: [left, top],
                end: [left + radius, top],
            },
            ScenePathCommand::LineTo([right_curve, top]),
            ScenePathCommand::QuadTo {
                control: [right, top],
                end: [right, curve_y],
            },
            ScenePathCommand::LineTo([right, bottom]),
            ScenePathCommand::LineTo([left, bottom]),
            ScenePathCommand::Close,
        ],
        ScenePaint { fill, stroke: None },
    );
}

fn brighter(color: SceneColor) -> SceneColor {
    // Mermaid's classic event wrapper applies brightness(120%) in sRGB.
    let channel = |value: f64| (value * 1.2).min(255.0);
    SceneColor {
        red: channel(color.red),
        green: channel(color.green),
        blue: channel(color.blue),
        ..color
    }
}

fn check_label(text: &str, allow_line_breaks: bool) -> Result<()> {
    if [
        "fa:fa-", "fab:fa-", "fak:fa-", "fal:fa-", "far:fa-", "fas:fa-",
    ]
    .iter()
    .any(|icon| text.contains(icon))
    {
        return Err(unsupported("timeline label icons"));
    }
    if contains_markup(text, allow_line_breaks) {
        return Err(unsupported("timeline HTML label"));
    }
    Ok(())
}

fn check_coordinates<const N: usize>(values: [f64; N]) -> Result<()> {
    if values.into_iter().all(f64::is_finite) {
        Ok(())
    } else {
        Err(unsupported("timeline scene geometry"))
    }
}
