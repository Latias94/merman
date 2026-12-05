use merman_model::families::packet::PacketDiagramModel;
use merman_render_core::{
    Result,
    entities::decode_mermaid_entities_for_render_text,
    mermaid_style::{CssFontSizeContext, parse_svg_number_or_px, resolve_mermaid_font_size_px},
    paint_scene::{positioned::*, *},
    resources::OperationWorkMeter,
    root_svg::RootViewportContext,
    text::TextMeasurer,
};

use super::{PacketDiagramLayout, PacketStyle, config::PacketBitOrder, terminal_title};

/// Projects the prepared packet grid and its typography directly into native paint.
#[allow(clippy::too_many_arguments)]
pub fn with_packet_compact_scene<T>(
    layout: &PacketDiagramLayout,
    model: &PacketDiagramModel,
    style: &PacketStyle,
    title: Option<&str>,
    measurer: &dyn TextMeasurer,
    context: &RootViewportContext<'_>,
    canvas: Option<SceneColor>,
    meter: &OperationWorkMeter,
    visit: impl FnOnce(&PaintScene<'_>) -> Result<T>,
) -> Result<T> {
    let css = &style.css_binding;
    // CSS-dependent sizes have no resolved native equivalent.
    for size in [
        &css.byte_font_size,
        &css.label_font_size,
        &css.title_font_size,
    ] {
        if resolve_mermaid_font_size_px(size, CssFontSizeContext::uniform(style.root_font_size_px))
            .is_none()
        {
            return Err(unsupported("packet font size"));
        }
    }
    let stroke_width = parse_svg_number_or_px(&css.block_stroke_width)
        .ok_or_else(|| unsupported("packet stroke width"))?;
    let field_paint = paint(&css.block_fill_color, &css.block_stroke_color, stroke_width)?;
    let fonts = style.text_styles();
    let field_style = LabelStyle::from_text_style(&fonts.label, ink(&css.label_color)?)?;
    let leading_style = LabelStyle::from_text_style(&fonts.byte, ink(&css.start_byte_color)?)?;
    let trailing_style = LabelStyle {
        fill: ink(&css.end_byte_color)?,
        ..leading_style
    };
    let title_style = LabelStyle::from_text_style(&fonts.title, ink(&css.title_color)?)?;
    let mut bounds = rect(0.0, 0.0, layout.width, layout.height)?;

    // Retain decoded field text and exact JS number spellings until the scene is consumed.
    let mut labels = Vec::new();
    for block in layout.words.iter().flat_map(|word| &word.blocks) {
        meter.charge_emit_work(1 + block.label.len().div_ceil(32))?;
        let (first, last) = match style.bit_order {
            PacketBitOrder::Ascending => (block.start, block.end),
            PacketBitOrder::Descending => (block.end, block.start),
        };
        labels.push((
            decode_mermaid_entities_for_render_text(&block.label),
            ryu_js::Buffer::new().format(first).to_owned(),
            ryu_js::Buffer::new().format(last).to_owned(),
        ));
    }

    let mut groups = Vec::new();
    let mut labels = labels.iter();
    for (row, word) in layout.words.iter().enumerate() {
        for (index, block) in word.blocks.iter().enumerate() {
            meter.charge_emit_work(1)?;
            let (text, leading, trailing) = labels.next().expect("one terminal per field");
            let field = rect(block.x, block.y, block.width, block.height)?;
            let id = format!("row-{row}-field-{index}");
            let mut group = PositionedGroup::new(id.clone(), SceneRole::Node);
            group.push(SceneItem::Rect(SceneRect {
                bounds: scene_box(field),
                radius: 0.0,
                paint: field_paint,
            }));
            if let Some(stroke) = field_paint.stroke {
                bounds = bounds.union(field.inflate(stroke.width / 2.0, stroke.width / 2.0));
            }
            if layout.show_bits {
                let single = block.end - block.start + 1.0 == 1.0;
                let left = if single { field.center().x } else { field.x0 };
                let anchor = if single {
                    SceneTextAnchor::Middle
                } else {
                    SceneTextAnchor::Start
                };
                let y = field.y0 - 2.0;
                for (value, at, anchor, style) in [
                    (leading.as_str(), Point::new(left, y), anchor, leading_style),
                    (
                        if single { "" } else { trailing.as_str() },
                        Point::new(field.x1, y),
                        SceneTextAnchor::End,
                        trailing_style,
                    ),
                ] {
                    if let Some(label) = label(
                        value,
                        at,
                        anchor,
                        LabelBaseline::Alphabetic,
                        style,
                        measurer,
                    )? {
                        let label = if context.fit_ink_width(0.0).is_some() {
                            let width = if single {
                                field.width()
                            } else {
                                field.width() / 2.0
                            };
                            label.fit_width(width - (width / 4.0).min(1.0))?
                        } else {
                            label
                        };
                        bounds = bounds.union(label.bounds());
                        group.push_label(label);
                    }
                }
            }
            groups.push(group);

            // Fit the full field label using v1's glyph-and-spacing length adjustment.
            // The field clip also contains any fallback-font overhang during host replay.
            let available = field.width() - 2.0 * (field.width() / 4.0).min(1.0);
            if let Some(label) = label(
                text,
                field.center(),
                SceneTextAnchor::Middle,
                LabelBaseline::Middle,
                field_style,
                measurer,
            )? {
                let mut group = PositionedGroup::new(format!("{id}-label"), SceneRole::Annotation);
                group.effects = Some(SceneGroupEffects {
                    clip: Some(scene_box(field)),
                    ..Default::default()
                });
                group.push_label(label.fit_width(available)?);
                groups.push(group);
            }
        }
    }
    if let Some(title) = terminal_title(model, title) {
        let at = Point::new(
            layout.width / 2.0,
            layout.height - (layout.row_height + layout.padding_y) / 2.0,
        );
        if let Some(label) = label(
            title,
            at,
            SceneTextAnchor::Middle,
            LabelBaseline::Middle,
            title_style,
            measurer,
        )? {
            let label = if context.fit_ink_width(0.0).is_some() {
                label.fit_width((layout.width - 2.0).max(1.0))?
            } else {
                label
            };
            let mut group = PositionedGroup::new("title", SceneRole::Annotation);
            bounds = bounds.union(label.bounds());
            group.push_label(label);
            groups.push(group);
        }
    }
    with_scene(
        &groups,
        viewport(bounds, context, canvas)?,
        SceneMetadata {
            title: model.acc_title.as_deref().or(terminal_title(model, title)),
            description: model.acc_descr.as_deref(),
        },
        meter,
        visit,
    )
}
