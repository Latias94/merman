use std::borrow::Cow;

use merman_model::presentation::PresentationConfig;
use merman_render_core::{
    Bounds, Result,
    config::ResolvedRootConfig,
    paint_scene::{positioned::*, *},
    resources::OperationWorkMeter,
    root_svg::RootViewportContext,
    svg_xml::prepared_fragment::{FragmentEvent, visit},
    text::{TextMeasurer, TextStyle, svg_title_bbox_vertical_extents_px},
};
use merman_theme_contract::v2::Elevation;

use super::{
    KANBAN_NATIVE_COLUMN_ACCENT_WIDTH_PX, KANBAN_NATIVE_COLUMN_TITLE_INSET_PX,
    KANBAN_SECTION_PADDING_PX, KanbanAppearance, KanbanLabelContent, KanbanPreparedArtifact,
    KanbanPreparedLabel, config::common_label_style, prepare_kanban_native_svg_label, task_body,
};

/// Only the block and break elements already handled by Kanban's native text projector
/// can be represented as plain rows. Retain this fact before native preparation drops tags.
pub(super) fn plain_fragment(html: &str) -> bool {
    let xml = format!("<merman-fragment>{html}</merman-fragment>");
    let mut plain = true;
    visit(&xml, None, &mut |_, event| {
        if let FragmentEvent::Start(tag) = event {
            let attrs = xml[tag.name_end..tag.end]
                .trim_end_matches('>')
                .trim_end_matches('/')
                .trim();
            plain &= matches!(
                tag.local_name,
                "merman-fragment" | "p" | "div" | "br" | "span"
            ) && attrs.is_empty();
        }
        Ok(())
    })
    .is_ok()
        && plain
}

fn lines<'a>(
    label: &'a KanbanPreparedLabel,
    style: &TextStyle,
    max_width: f64,
    measurer: &dyn TextMeasurer,
    meter: &OperationWorkMeter,
) -> Result<Cow<'a, [String]>> {
    match &label.content {
        KanbanLabelContent::Svg(lines) if label.compact_plain => Ok(Cow::Borrowed(lines)),
        KanbanLabelContent::Html(html) => {
            meter.charge_emit_work(1 + html.len().div_ceil(32))?;
            if !plain_fragment(html) {
                return Err(unsupported("kanban rich HTML or Markdown label"));
            }
            let (_, lines) = prepare_kanban_native_svg_label(html, measurer, style, max_width)?;
            Ok(Cow::Owned(lines))
        }
        _ => Err(unsupported("kanban rich HTML or Markdown label")),
    }
}

#[allow(clippy::too_many_arguments)]
pub fn with_kanban_compact_scene<T>(
    prepared: &KanbanPreparedArtifact,
    config: &PresentationConfig,
    measurer: &dyn TextMeasurer,
    context: &RootViewportContext<'_>,
    canvas: Option<SceneColor>,
    include_interactions: bool,
    meter: &OperationWorkMeter,
    visit: impl FnOnce(&PaintScene<'_>) -> Result<T>,
) -> Result<T> {
    let (layout, sections, items) = prepared.render_parts();
    let legacy_style;
    let (body, heading, native) = match prepared.appearance() {
        KanbanAppearance::Native(theme) => {
            if theme.elevation != Elevation::Flat {
                return Err(unsupported("kanban elevation"));
            }
            (&theme.body, &theme.heading, Some(theme.as_ref()))
        }
        KanbanAppearance::Mermaid(css) => {
            legacy_style = common_label_style(&css.common);
            (&legacy_style, &legacy_style, None)
        }
    };
    let mut section_lines = Vec::with_capacity(sections.len());
    for (section, prepared) in layout.sections.iter().zip(sections) {
        section_lines.push(lines(prepared, heading, section.width, measurer, meter)?);
    }
    let mut card_lines = Vec::with_capacity(items.len());
    for (card, prepared) in layout.items.iter().zip(items) {
        meter.charge_emit_work(1)?;
        if card.icon.as_deref().is_some_and(|icon| !icon.is_empty()) {
            return Err(unsupported("kanban card icon"));
        }
        let max_width = (card.width - KANBAN_SECTION_PADDING_PX).max(1.0);
        card_lines.push([
            lines(&prepared.title, body, max_width, measurer, meter)?,
            lines(&prepared.ticket, body, max_width, measurer, meter)?,
            lines(&prepared.assigned, body, max_width, measurer, meter)?,
        ]);
    }
    let hrefs = items
        .iter()
        .map(|item| {
            item.ticket_link
                .as_ref()
                .and_then(|link| link.href.as_ref())
                .map(|href| {
                    merman_markup::sanitize::decode_attr_html_entities(href.as_serialized_str())
                })
        })
        .collect::<Vec<_>>();

    let initial = layout.bounds.as_ref().cloned().unwrap_or(Bounds {
        min_x: 0.0,
        min_y: 0.0,
        max_x: 100.0,
        max_y: 100.0,
    });
    let mut bounds = rect(
        initial.min_x,
        initial.min_y,
        (initial.max_x - initial.min_x).max(1.0),
        (initial.max_y - initial.min_y).max(1.0),
    )?;
    let mut groups = Vec::new();
    for (index, (section, lines)) in layout.sections.iter().zip(&section_lines).enumerate() {
        meter.charge_emit_work(1)?;
        let body = rect(
            section.center_x - section.width / 2.0,
            section.rect_y,
            section.width,
            section.rect_height,
        )?;
        let mut group = owner(
            &section.id,
            format!("section-{index}"),
            SceneRole::Cluster,
            include_interactions,
        );
        let (surface, text_ink) = match prepared.appearance() {
            KanbanAppearance::Native(theme) => (
                paint(
                    &theme.container.to_string(),
                    &theme.border.to_string(),
                    theme.form.stroke_width,
                )?,
                ink(&theme.title.to_string())?,
            ),
            KanbanAppearance::Mermaid(css) => {
                let section_fill = css
                    .sections
                    .get((section.index + 1) as usize)
                    .map_or(css.common.text_color(), |binding| {
                        binding.section_fill.as_str()
                    });
                (
                    paint(section_fill, section_fill, 1.0)?,
                    ink(css.common.text_color())?,
                )
            }
        };
        add_rect(
            &mut group,
            &mut bounds,
            body,
            section.rx,
            section.ry,
            surface,
        )?;
        if let Some(theme) = native {
            let inset = section.rx.max(2.0).min(section.width / 2.0);
            let y = section.rect_y + KANBAN_NATIVE_COLUMN_ACCENT_WIDTH_PX / 2.0;
            group.line(
                [body.x0 + inset, y],
                [body.x1 - inset, y],
                SceneStroke {
                    line_cap: SceneLineCap::Round,
                    ..SceneStroke::new(
                        ink(&theme.data.ink(index).to_string())?,
                        KANBAN_NATIVE_COLUMN_ACCENT_WIDTH_PX,
                    )
                },
            );
        }
        let top = section.rect_y + native.map_or(0.0, |_| KANBAN_NATIVE_COLUMN_TITLE_INSET_PX);
        add_rows(
            &mut group,
            &mut bounds,
            lines,
            Point::new(section.center_x, top),
            SceneTextAnchor::Middle,
            heading,
            text_ink,
            measurer,
            meter,
        )?;
        groups.push(group);
    }

    let loose = ResolvedRootConfig::from_presentation(config).is_security_level_loose();
    for (index, ((card, prepared_item), lines)) in
        layout.items.iter().zip(items).zip(&card_lines).enumerate()
    {
        meter.charge_emit_work(1)?;
        let body_rect = task_body(card);
        let mut group = owner(
            &card.id,
            format!("card-{index}"),
            SceneRole::Node,
            include_interactions,
        );
        if let Some(interaction) = &mut group.interaction {
            interaction.href = hrefs[index].as_deref();
            interaction.target = interaction.href.and(loose.then_some("_blank"));
        }
        let (surface, text_ink) = match prepared.appearance() {
            KanbanAppearance::Native(theme) => {
                let (fill, stroke, text) = if theme.node_ordinal_palette {
                    (
                        theme.data.fill(index),
                        theme.data.ink(index),
                        theme.data.fill_ink(index),
                    )
                } else {
                    (theme.node, theme.border, theme.primary)
                };
                (
                    paint(
                        &fill.to_string(),
                        &stroke.to_string(),
                        theme.form.stroke_width,
                    )?,
                    ink(&text.to_string())?,
                )
            }
            KanbanAppearance::Mermaid(css) => (
                paint(&css.background, &css.node_border, 1.0)?,
                ink(css.common.text_color())?,
            ),
        };
        add_rect(
            &mut group,
            &mut bounds,
            body_rect,
            card.rx,
            card.ry,
            surface,
        )?;
        let positions = prepared_item.label_positions(card);
        for (rows, x, y) in [
            (&lines[0], positions.left_x, positions.title_y),
            (&lines[1], positions.left_x, positions.details_y),
            (&lines[2], positions.right_x, positions.details_y),
        ] {
            add_rows(
                &mut group,
                &mut bounds,
                rows,
                Point::new(card.center_x + x, card.center_y + y),
                SceneTextAnchor::Start,
                body,
                text_ink,
                measurer,
                meter,
            )?;
        }
        if let Some(priority) = card.priority.as_deref() {
            let color = if let Some(theme) = native {
                theme.priority(priority).map(|color| color.to_string())
            } else {
                super::svg::kanban_priority_stroke(priority).map(str::to_owned)
            };
            if let Some(color) = color {
                let inset = (card.rx.min(card.height / 2.0) / 2.0).floor();
                let x = body_rect.x0 + 2.0;
                group.line(
                    [x, body_rect.y0 + inset],
                    [x, body_rect.y1 - inset],
                    SceneStroke::new(ink(&color)?, 4.0),
                );
            }
        }
        groups.push(group);
    }
    with_scene(
        &groups,
        viewport(bounds, context, canvas)?,
        SceneMetadata::default(),
        meter,
        visit,
    )
}

fn owner<'a>(
    id: &'a str,
    fallback: String,
    role: SceneRole,
    include_interactions: bool,
) -> PositionedGroup<'a> {
    let svg_id = if merman_render_core::svg_css::SvgId::new(id).is_some() {
        Cow::Borrowed(id)
    } else {
        Cow::Owned(fallback)
    };
    let mut group = PositionedGroup::new(svg_id, role);
    if include_interactions {
        group.interaction = Some(SceneInteraction {
            owner_id: id,
            href: None,
            target: None,
            tooltip: None,
        });
    }
    group
}

fn add_rect(
    group: &mut PositionedGroup<'_>,
    bounds: &mut Rect,
    body: Rect,
    rx: f64,
    ry: f64,
    paint: ScenePaint,
) -> Result<()> {
    if !body.is_finite()
        || body.width() <= 0.0
        || body.height() <= 0.0
        || !rx.is_finite()
        || rx != ry
        || rx < 0.0
    {
        return Err(unsupported("kanban rectangle geometry"));
    }
    let radius = rx.min(body.width() / 2.0).min(body.height() / 2.0);
    group.push(SceneItem::Rect(SceneRect {
        bounds: scene_box(body),
        radius,
        paint,
    }));
    if let Some(stroke) = paint.stroke {
        *bounds = bounds.union(body.inflate(stroke.width / 2.0, stroke.width / 2.0));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn add_rows<'a>(
    group: &mut PositionedGroup<'a>,
    bounds: &mut Rect,
    rows: &'a [String],
    at: Point,
    anchor: SceneTextAnchor,
    style: &'a TextStyle,
    color: SceneColor,
    measurer: &dyn TextMeasurer,
    meter: &OperationWorkMeter,
) -> Result<()> {
    let (ascent, _) = svg_title_bbox_vertical_extents_px(style);
    let line_height = style.font_size.max(0.0) * 1.5;
    let label_style = LabelStyle::from_text_style(style, color)?;
    for (index, row) in rows.iter().enumerate() {
        meter.charge_emit_work(1 + row.len().div_ceil(32))?;
        let at = Point::new(at.x, at.y + ascent + index as f64 * line_height);
        if let Some(label) = label(
            row,
            at,
            anchor,
            LabelBaseline::Alphabetic,
            label_style,
            measurer,
        )? {
            *bounds = bounds.union(label.bounds());
            group.push_label(label);
        }
    }
    Ok(())
}
