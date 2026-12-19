use crate::text::Font;
use crate::text::{GlyphId, KrillaGlyph};
use harfrust::font::Variation;
use harfrust::{Buffer, Direction, ShapeOptions, ShaperFont, Tag};

/// Naively shape some text with a single font.
pub(crate) fn naive_shape(text: &str, font: Font, direction: TextDirection) -> Vec<KrillaGlyph> {
    let data = font.font_data();
    let base = harfrust::Font::new(data.as_ref().to_vec(), font.index()).unwrap();
    let variations = font.variation_coordinates();
    let hf_font =
        if variations.is_empty() {
            base
        } else {
            base.instance_builder()
                .variations(variations.iter().map(|variation| {
                    Variation::new(Tag::new(variation.0.get()), variation.1.get())
                }))
                .build()
        };

    let mut buffer = Buffer::new();
    buffer.push_str(text);
    buffer.guess_segment_properties();

    match direction {
        TextDirection::LeftToRight => buffer.set_direction(Direction::LeftToRight),
        TextDirection::RightToLeft => buffer.set_direction(Direction::RightToLeft),
        TextDirection::TopToBottom => buffer.set_direction(Direction::TopToBottom),
        TextDirection::BottomToTop => buffer.set_direction(Direction::BottomToTop),
        TextDirection::Auto => {}
    }

    let dir = buffer.direction();

    harfrust::shape(&ShaperFont::new(&hf_font), &mut buffer, ShapeOptions::new()).unwrap();

    let positions = buffer.glyph_positions();
    let infos = buffer.glyph_infos();

    let mut glyphs = vec![];

    for i in 0..infos.len() {
        let pos = positions[i];
        let start_info = infos[i];

        let start = start_info.cluster as usize;

        let end = if dir == Direction::LeftToRight || dir == Direction::TopToBottom {
            let mut e = i.checked_add(1);
            loop {
                if let Some(index) = e {
                    if let Some(end_info) = infos.get(index) {
                        if end_info.cluster == start_info.cluster {
                            e = index.checked_add(1);
                            continue;
                        }
                    }
                }

                break;
            }

            e
        } else {
            let mut e = i.checked_sub(1);
            while let Some(index) = e {
                if let Some(end_info) = infos.get(index) {
                    if end_info.cluster == start_info.cluster {
                        e = index.checked_sub(1);
                    } else {
                        break;
                    }
                }
            }

            e
        }
        .and_then(|last| infos.get(last))
        .map_or(text.len(), |info| info.cluster as usize);

        glyphs.push(KrillaGlyph::new(
            GlyphId::new(start_info.glyph_id),
            pos.x_advance as f32 / font.units_per_em(),
            pos.x_offset as f32 / font.units_per_em(),
            pos.y_offset as f32 / font.units_per_em(),
            pos.y_advance as f32 / font.units_per_em(),
            start..end,
            None,
        ));
    }

    glyphs
}

/// The direction of a text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TextDirection {
    /// Determine the direction automatically.
    Auto,
    /// Left to right.
    LeftToRight,
    /// Right to left.
    RightToLeft,
    /// Top to bottom.
    TopToBottom,
    /// Bottom to top.
    BottomToTop,
}
