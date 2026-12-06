use merman_model::OperationPhase;
use merman_render_core::{
    Error, Result,
    number_format::canonicalize_number,
    paint_scene::{positioned::*, *},
    resources::OperationWorkMeter,
    root_svg::RootViewportContext,
    text::{FontStyle, TextStyle, parse_css_font_stack, svg_title_bbox_vertical_extents_px},
};

use super::{
    PreparedRailroadRender, RailroadElementLayout, RailroadStyle, RailroadWork,
    layout::{
        RailroadOffset, RailroadPathCommand, RailroadRenderNode, check_finite, round_path_number,
        validate_rule_geometry, validate_style_geometry,
    },
};

#[cfg(test)]
mod tests;

/// Projects the paired Railroad layout and rule definitions into native paint
/// without calling `TextMeasurer` during Emit.
pub fn with_railroad_compact_scene<T>(
    prepared: &PreparedRailroadRender,
    root_viewport: &RootViewportContext<'_>,
    canvas: Option<SceneColor>,
    work_meter: &OperationWorkMeter,
    visit: impl FnOnce(&PaintScene<'_>) -> Result<T>,
) -> Result<T> {
    let work = RailroadWork {
        meter: work_meter,
        measurer: None,
        phase: OperationPhase::Emit,
    };
    work.charge(0)?;
    let font_stacks = RailroadFontStacks::parse(&prepared.style, &work)?;
    let font_families = font_stacks.scene_families();
    let style = RailroadPaint::new(&prepared.style, &font_families)?;
    let layout = &prepared.layout;
    check_finite([layout.width, layout.height])?;
    let viewport = viewport(
        rect(0.0, 0.0, layout.width, layout.height)?,
        root_viewport,
        canvas,
    )?;
    if layout.rules.len() != prepared.definitions.len() {
        return Err(Error::InvalidModel {
            message: "railroad layout and prepared definitions have different rule counts".into(),
        });
    }

    let mut names = Vec::new();
    for rule in &layout.rules {
        work.charge(1 + rule.name.len().div_ceil(32))?;
        names.push(format!("{} =", rule.name));
    }

    let mut groups = Vec::new();
    for (index, ((rule, definition), name)) in layout
        .rules
        .iter()
        .zip(&prepared.definitions)
        .zip(&names)
        .enumerate()
    {
        work.charge(1)?;
        validate_rule_geometry(rule)?;
        let offset = svg_offset(RailroadOffset::default(), (rule.x, rule.y))?;
        let definition_offset =
            svg_offset(offset, (rule.definition_x, rule.baseline_y - definition.up))?;
        let mut group = PositionedGroup::new(format!("rule-{index}"), SceneRole::Node);
        push_definition(
            &mut group,
            &definition.node,
            definition_offset,
            &style,
            &work,
        )?;
        push_label(
            &mut group,
            name,
            svg_offset(offset, (0.0, rule.baseline_y))?,
            definition.rule_name_metrics,
            SceneTextAnchor::Start,
            SceneTextBaseline::Alphabetic,
            style.rule_name,
            &work,
        )?;

        if rule.marker_radius < 0.0 {
            return Err(Error::InvalidModel {
                message: "railroad rule marker radius must be nonnegative".into(),
            });
        }
        let radius = canonicalize_number(rule.marker_radius);
        if radius > 0.0 {
            for x in [rule.start_marker_x, rule.end_marker_x] {
                work.charge(1)?;
                let (x, y) = svg_offset(offset, (x, rule.baseline_y))?.coordinates();
                group.push(SceneItem::Circle(SceneCircle {
                    center: [x, y],
                    radius,
                    paint: style.marker,
                }));
            }
        }

        let paths = rule
            .paths
            .last_chunk::<2>()
            .ok_or_else(|| Error::InvalidModel {
                message: "railroad rule is missing the start or end connector".into(),
            })?;
        for (path, commands) in paths.iter().zip(&definition.connector_commands) {
            work.charge(1)?;
            let offset = svg_offset(offset, (path.x, path.y))?;
            push_path(&mut group, commands, offset, style.connector, &work)?;
        }
        groups.push(group);
    }
    with_scene(
        &groups,
        viewport,
        SceneMetadata {
            title: prepared
                .acc_title
                .as_deref()
                .filter(|text| !text.is_empty()),
            description: prepared
                .acc_descr
                .as_deref()
                .filter(|text| !text.is_empty()),
        },
        work_meter,
        visit,
    )
}

struct RailroadFontStacks {
    terminal: merman_render_core::text::ParsedCssFontStack,
    nonterminal: merman_render_core::text::ParsedCssFontStack,
    rule_name: merman_render_core::text::ParsedCssFontStack,
}

struct RailroadFontFamilies<'a> {
    terminal: Vec<SceneFontFamily<'a>>,
    nonterminal: Vec<SceneFontFamily<'a>>,
    rule_name: Vec<SceneFontFamily<'a>>,
}

impl RailroadFontStacks {
    fn parse(style: &RailroadStyle, work: &RailroadWork<'_>) -> Result<Self> {
        let parse = |raw: &str| {
            work.charge(1 + raw.len().div_ceil(32))?;
            parse_css_font_stack(raw).ok_or_else(|| unsupported("railroad font stack"))
        };
        Ok(Self {
            terminal: parse(style.terminal_font_family())?,
            nonterminal: parse(&style.font_family)?,
            rule_name: parse(style.rule_name_font_family())?,
        })
    }

    fn scene_families(&self) -> RailroadFontFamilies<'_> {
        fn collect(
            stack: &merman_render_core::text::ParsedCssFontStack,
        ) -> Vec<SceneFontFamily<'_>> {
            stack
                .resolved_families()
                .map(|(name, generic)| {
                    generic.map_or(SceneFontFamily::Named(name), SceneFontFamily::Generic)
                })
                .collect()
        }
        RailroadFontFamilies {
            terminal: collect(&self.terminal),
            nonterminal: collect(&self.nonterminal),
            rule_name: collect(&self.rule_name),
        }
    }
}

#[derive(Clone, Copy)]
struct RailroadLabelStyle<'a> {
    family: &'a str,
    families: &'a [SceneFontFamily<'a>],
    size: f64,
    weight: Option<u16>,
    fill: SceneColor,
}

struct RailroadPaint<'a> {
    terminal: (ScenePaint, RailroadLabelStyle<'a>),
    nonterminal: (ScenePaint, RailroadLabelStyle<'a>),
    special: ScenePaint,
    rule_name: RailroadLabelStyle<'a>,
    terminal_radius: f64,
    connector: ScenePaint,
    marker: ScenePaint,
}

impl<'a> RailroadPaint<'a> {
    fn new(style: &'a RailroadStyle, fonts: &'a RailroadFontFamilies<'a>) -> Result<Self> {
        validate_style_geometry(style).map_err(|_| unsupported("railroad style geometry"))?;
        let rule_weight = style.rule_name_weight().unwrap_or(700);
        let connector_width = style.connector_width.unwrap_or(style.stroke_width);
        if [
            style.terminal_radius,
            style.marker_radius,
            style.font_size,
            style.stroke_width,
            connector_width,
        ]
        .into_iter()
        .any(|value| value < 0.0)
            || !(1..=1000).contains(&rule_weight)
        {
            return Err(unsupported("railroad style geometry or typography"));
        }
        let size = canonicalize_number(style.font_size);
        let stroke_width = canonicalize_number(style.stroke_width);
        let mut special = paint(&style.special_fill, &style.special_stroke, stroke_width)?;
        if let Some(stroke) = &mut special.stroke {
            stroke.dash = Some([5.0, 3.0]);
        }
        Ok(Self {
            terminal: (
                paint(&style.terminal_fill, &style.terminal_stroke, stroke_width)?,
                RailroadLabelStyle {
                    family: style.terminal_font_family(),
                    families: &fonts.terminal,
                    size,
                    weight: None,
                    fill: ink(&style.terminal_text_color)?,
                },
            ),
            nonterminal: (
                paint(
                    &style.non_terminal_fill,
                    &style.non_terminal_stroke,
                    stroke_width,
                )?,
                RailroadLabelStyle {
                    family: &style.font_family,
                    families: &fonts.nonterminal,
                    size,
                    weight: None,
                    fill: ink(&style.non_terminal_text_color)?,
                },
            ),
            special,
            rule_name: RailroadLabelStyle {
                family: style.rule_name_font_family(),
                families: &fonts.rule_name,
                size,
                weight: Some(rule_weight),
                fill: ink(&style.rule_name_color)?,
            },
            terminal_radius: canonicalize_number(style.terminal_radius),
            connector: paint(
                "none",
                &style.line_color,
                canonicalize_number(connector_width),
            )?,
            marker: paint(&style.marker_fill, "none", 0.0)?,
        })
    }
}

fn svg_offset(offset: RailroadOffset, (x, y): (f64, f64)) -> Result<RailroadOffset> {
    check_finite([x, y])?;
    offset.translated((canonicalize_number(x), canonicalize_number(y)))
}

fn push_definition<'a>(
    group: &mut PositionedGroup<'a>,
    node: &'a RailroadRenderNode,
    offset: RailroadOffset,
    style: &RailroadPaint<'a>,
    work: &RailroadWork<'_>,
) -> Result<()> {
    // Keep pending siblings borrowed so even wide groups expand one charged node at a time.
    let mut stack = vec![(std::slice::from_ref(node).iter(), offset)];
    while let Some((children, offset)) = stack.last_mut() {
        let Some(node) = children.next() else {
            stack.pop();
            continue;
        };
        work.charge(1)?;
        match node {
            RailroadRenderNode::Group {
                transform,
                children,
                ..
            } => {
                let offset = svg_offset(*offset, transform.unwrap_or_default())?;
                stack.push((children.iter(), offset));
            }
            RailroadRenderNode::Element {
                layout,
                transform,
                text_metrics,
            } => {
                let offset = svg_offset(*offset, transform.unwrap_or_default())?;
                push_element(group, layout, *text_metrics, offset, style, work)?;
            }
            RailroadRenderNode::Path(path) => {
                let offset = svg_offset(*offset, (path.layout.x, path.layout.y))?;
                push_path(group, &path.commands, offset, style.connector, work)?;
            }
        }
    }
    Ok(())
}

fn push_element<'a>(
    group: &mut PositionedGroup<'a>,
    element: &'a RailroadElementLayout,
    text_metrics: (f64, f64),
    offset: RailroadOffset,
    style: &RailroadPaint<'a>,
    work: &RailroadWork<'_>,
) -> Result<()> {
    check_finite([element.width, element.height])?;
    let (surface, radius, label_style) = match element.kind.as_str() {
        "terminal" => (
            Some(style.terminal.0),
            style.terminal_radius,
            style.terminal.1,
        ),
        "nonterminal" => (Some(style.nonterminal.0), 0.0, style.nonterminal.1),
        "special" => (Some(style.special), 0.0, style.nonterminal.1),
        "repeat-count" => (None, 0.0, style.nonterminal.1),
        _ => {
            return Err(Error::InvalidModel {
                message: "railroad definition contains an unknown element kind".into(),
            });
        }
    };
    if let Some(paint) = surface {
        let (x, y) = offset.coordinates();
        let width = canonicalize_number(element.width);
        let height = canonicalize_number(element.height);
        check_finite([x + width, y + height])?;
        if width < 0.0 || height < 0.0 {
            return Err(Error::InvalidModel {
                message: "railroad element dimensions must be nonnegative".into(),
            });
        }
        if width > 0.0 && height > 0.0 {
            group.push(SceneItem::Rect(SceneRect {
                bounds: SceneBox {
                    x,
                    y,
                    width,
                    height,
                },
                radius,
                paint,
            }));
        }
    }
    push_label(
        group,
        &element.label,
        svg_offset(offset, (element.text_x, element.text_y))?,
        text_metrics,
        SceneTextAnchor::Middle,
        SceneTextBaseline::Middle,
        label_style,
        work,
    )
}

fn requires_svg_text_normalization(text: &str) -> bool {
    text.starts_with(' ')
        || text.ends_with(' ')
        || text.contains("  ")
        || text
            .chars()
            .any(|ch| matches!(ch, '\0'..='\u{1f}' | '\u{fffe}' | '\u{ffff}'))
}

#[allow(clippy::too_many_arguments)]
fn push_label<'a>(
    group: &mut PositionedGroup<'a>,
    text: &'a str,
    at: RailroadOffset,
    (text_width, text_height): (f64, f64),
    anchor: SceneTextAnchor,
    baseline: SceneTextBaseline,
    style: RailroadLabelStyle<'a>,
    work: &RailroadWork<'_>,
) -> Result<()> {
    work.charge(1 + text.len().div_ceil(32))?;
    if requires_svg_text_normalization(text) {
        return Err(unsupported("railroad whitespace normalization"));
    }
    if text.is_empty() || style.size == 0.0 {
        return Ok(());
    }
    let (x, y) = at.coordinates();
    if ![x, y, style.size, text_width, text_height]
        .into_iter()
        .all(f64::is_finite)
        || text_width < 0.0
        || text_height < 0.0
        || canonicalize_number(style.size) <= 0.0
    {
        return Err(unsupported("unresolved family text geometry"));
    }
    let (x0, x1) = match anchor {
        SceneTextAnchor::Start => (x, x + text_width),
        SceneTextAnchor::Middle => (x - text_width / 2.0, x + text_width / 2.0),
        SceneTextAnchor::End => (x - text_width, x),
    };
    let (y0, y1) = match baseline {
        SceneTextBaseline::Middle => (y - text_height / 2.0, y + text_height / 2.0),
        SceneTextBaseline::Alphabetic => {
            let measured = TextStyle {
                font_family: Some(style.family.to_owned()),
                font_size: style.size,
                font_weight: style.weight.map(|weight| weight.to_string()),
                font_style: None,
            };
            let (ascent, descent) = svg_title_bbox_vertical_extents_px(&measured);
            (y - ascent, y + descent)
        }
        _ => (y - text_height / 2.0, y + text_height / 2.0),
    };
    let bounds = Rect::new(x0, y0, x1, y1);
    if !bounds.is_finite() || bounds.width() < 0.0 || bounds.height() < 0.0 {
        return Err(unsupported("non-finite family text bounds"));
    }
    group.push(SceneItem::Text(SceneText {
        text,
        position: [x, y],
        dy: 0.0,
        anchor,
        baseline,
        style: SceneTextStyle {
            families: style.families,
            size: style.size,
            weight: style.weight,
            style: FontStyle::Normal,
            fill: style.fill,
        },
        reserved_bounds: Some(scene_box(bounds)),
    }));
    Ok(())
}

fn push_path(
    group: &mut PositionedGroup<'_>,
    commands: &[RailroadPathCommand],
    offset: RailroadOffset,
    paint: ScenePaint,
    work: &RailroadWork<'_>,
) -> Result<()> {
    let point = |point: [f64; 2]| -> Result<[f64; 2]> {
        check_finite(point)?;
        let [x, y] = point.map(round_path_number);
        let (x, y) = offset.translated((x, y))?.coordinates();
        Ok([x, y])
    };
    let mut placed = Vec::new();
    for &command in commands {
        work.charge(1)?;
        placed.push(match command {
            RailroadPathCommand::Move(at) => ScenePathCommand::MoveTo(point(at)?),
            RailroadPathCommand::Line(at) => ScenePathCommand::LineTo(point(at)?),
            RailroadPathCommand::Arc {
                radii,
                rotation,
                large_arc,
                sweep,
                end,
            } => {
                let [rx, ry] = radii;
                check_finite([rx, ry, rotation])?;
                ScenePathCommand::ArcTo {
                    radii: radii.map(round_path_number),
                    x_axis_rotation_deg: round_path_number(rotation),
                    large_arc,
                    clockwise: sweep,
                    end: point(end)?,
                }
            }
        });
    }
    group.path(placed, paint);
    Ok(())
}
