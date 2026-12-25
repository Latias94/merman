use std::collections::hash_map::Entry;
use std::collections::HashMap;

use krilla::color::rgb;
use krilla::geom::Point;
use krilla::num::NormalizedF32;
use krilla::paint::{Fill, Stroke};
use krilla::surface::Surface;
use krilla::text::{Font, GlyphId, KrillaGlyph};
use skrifa::{FontRef, MetadataProvider};
use smallvec::SmallVec;
use usvg::layout::{PositionedGlyph, Span};
use usvg::tiny_skia_path::Transform;
use usvg::{FontKey, FontOpticalSizing, FontVariation, PaintOrder, Tree};

use crate::util::{convert_fill, convert_stroke, UsvgTransformExt};
use crate::{path, ProcessContext};

type Run<'a> = Vec<(&'a Span, &'a PositionedGlyph)>;

/// Render a text into a surface.
pub(crate) fn render(
    text: &usvg::Text,
    surface: &mut Surface,
    process_context: &mut ProcessContext,
) {
    let mut run = Run::new();

    for span in text.layouted().iter().filter(|span| span.visible) {
        if span.overline.is_some() || span.underline.is_some() {
            draw_run(&mut run, surface, process_context);
        }

        for decoration in [&span.overline, &span.underline].into_iter().flatten() {
            path::render(decoration, surface, process_context);
        }

        for glyph in &span.positioned_glyphs {
            if run
                .last()
                .is_some_and(|&(prev_span, prev)| !continues_run(prev_span, prev, span, glyph))
            {
                draw_run(&mut run, surface, process_context);
            }

            run.push((span, glyph));
        }

        if let Some(line_through) = &span.line_through {
            draw_run(&mut run, surface, process_context);
            path::render(line_through, surface, process_context);
        }
    }

    draw_run(&mut run, surface, process_context);
}

fn continues_run(
    prev_span: &Span,
    prev: &PositionedGlyph,
    span: &Span,
    glyph: &PositionedGlyph,
) -> bool {
    let (a, b) = (prev.transform(), glyph.transform());

    prev.font == glyph.font
        && prev.font_size().to_bits() == glyph.font_size().to_bits()
        && (a.sx, a.kx, a.ky, a.sy) == (b.sx, b.kx, b.ky, b.sy)
        && (std::ptr::eq(prev_span, span) || same_style(prev_span, span))
}

fn same_style(a: &Span, b: &Span) -> bool {
    let same_fill = match (&a.fill, &b.fill) {
        (Some(a), Some(b)) => {
            a.paint() == b.paint() && a.opacity() == b.opacity() && a.rule() == b.rule()
        }
        (None, None) => true,
        _ => false,
    };

    same_fill
        && a.stroke.is_none()
        && b.stroke.is_none()
        && a.font_size == b.font_size
        && a.variations == b.variations
        && a.font_optical_sizing == b.font_optical_sizing
}

fn draw_run(run: &mut Run, surface: &mut Surface, process_context: &mut ProcessContext) {
    draw_glyphs(run, surface, process_context);
    run.clear();
}

fn draw_glyphs(
    run: &Run,
    surface: &mut Surface,
    process_context: &mut ProcessContext,
) -> Option<()> {
    let &(span, first) = run.first()?;
    let font = process_context.fonts.retrieve(span, first.font)?;
    let size = first.font_size();

    // The glyph transforms contain the scale `font_size / upem`, which krilla already applies
    // by itself.
    let scale = Transform::from_scale(font.units_per_em() / size, font.units_per_em() / size);
    let transform = first.transform().pre_concat(scale);
    let inverted = transform.invert()?;

    // All glyphs of a run only differ by a translation from the first one.
    let position = |glyph: &PositionedGlyph| {
        let offset = inverted.pre_concat(glyph.transform().pre_concat(scale));
        (offset.tx / size, offset.ty / size)
    };

    // The paint must not be affected by the glyph transform. See docs of `convert_paint`.
    let fill = span
        .fill
        .as_ref()
        .map(|f| convert_fill(f, surface.stream_builder(), process_context, inverted));

    let stroke = span
        .stroke
        .as_ref()
        .map(|s| convert_stroke(s, surface.stream_builder(), process_context, inverted));

    let embed_text = process_context.svg_settings.embed_text;

    let glyphs = &mut process_context.scratch_glyphs;
    let text = &mut process_context.scratch_text;
    glyphs.clear();
    text.clear();

    for (i, (_, glyph)) in run.iter().enumerate() {
        let (x, y) = position(glyph);
        let next_x = run.get(i + 1).map_or(x, |(_, next)| position(next).0);
        let start = text.len();
        text.push_str(&glyph.text);

        glyphs.push(KrillaGlyph::new(
            GlyphId::new(glyph.id.0),
            next_x - x,
            0.0,
            -y,
            0.0,
            start..text.len(),
            None,
        ));
    }

    let draw =
        |surface: &mut Surface, fill: Option<Fill>, stroke: Option<Stroke>, embed_text: bool| {
            surface.set_fill(fill);
            surface.set_stroke(stroke);
            surface.draw_glyphs(
                Point::from_xy(0.0, 0.0),
                glyphs,
                font.clone(),
                text,
                size,
                !embed_text,
            );
        };

    surface.push_transform(&transform.to_krilla());

    match (fill, stroke) {
        // Emulate invisible glyph by drawing it with an opacity of zero.
        (None, None) => {
            let fill = Fill {
                paint: rgb::Color::new(0, 0, 0).into(),
                opacity: NormalizedF32::ZERO,
                rule: Default::default(),
            };
            draw(surface, Some(fill), None, embed_text);
        }
        (Some(fill), Some(stroke)) if matches!(span.paint_order, PaintOrder::StrokeAndFill) => {
            // Always outline the stroke, so that the text isn't embedded twice.
            draw(surface, None, Some(stroke), false);
            draw(surface, Some(fill), None, embed_text);
        }
        (fill, stroke) => draw(surface, fill, stroke, embed_text),
    }

    surface.pop();

    Some(())
}

/// Manages the krilla fonts used by an SVG.
pub(crate) struct Fonts<'a> {
    tree: &'a Tree,
    fonts: HashMap<FontInstance, Option<Font>>,
    supported_axes: HashMap<FontKey, SmallVec<[[u8; 4]; 2]>>,
}

/// Identifies a font at specific variation coordinates.
type FontInstance = (FontKey, FontVariations);
type FontVariations = SmallVec<[FontVariation; 2]>;

impl<'a> Fonts<'a> {
    pub(crate) fn new(tree: &'a Tree) -> Self {
        Self {
            tree,
            fonts: HashMap::new(),
            supported_axes: HashMap::new(),
        }
    }

    /// Retrieves the font identified by `key` from the cache or loads it.
    fn retrieve(&mut self, span: &usvg::layout::Span, key: FontKey) -> Option<Font> {
        let variations = self.resolve_variations(span, key);
        match self.fonts.entry((key, variations)) {
            Entry::Occupied(entry) => entry.get().clone(),
            Entry::Vacant(entry) => {
                let font = self.tree.font(key).and_then(|data| {
                    let coords: SmallVec<[_; 2]> = entry
                        .key()
                        .1
                        .iter()
                        .map(|var| (krilla::text::Tag::new(&var.tag), var.value))
                        .collect();
                    Font::new_variable(data.data.clone().into(), data.index, &coords)
                });

                entry.insert(font.clone());
                font
            }
        }
    }

    /// Resolves which variations are applicable for the given font (filtering out undefined axis
    /// values and taking into account optical sizing).
    fn resolve_variations(&mut self, span: &usvg::layout::Span, key: FontKey) -> FontVariations {
        let supported_axes = self.supported_axes.entry(key).or_insert_with(|| {
            self.tree
                .font(key)
                .and_then(|data| FontRef::from_index(data.as_bytes(), data.index).ok())
                .into_iter()
                .flat_map(|font| font.axes().iter())
                .map(|axis| axis.tag().to_be_bytes())
                .collect()
        });
        let is_supported = |tag| supported_axes.contains(tag);

        let mut variations: FontVariations = span
            .variations
            .iter()
            .filter(|var| is_supported(&var.tag))
            .copied()
            .collect();

        // Set the font size for optical sizing if desired, supported, and not manually set.
        const OPSZ: &[u8; 4] = b"opsz";
        if span.font_optical_sizing == FontOpticalSizing::Auto
            && is_supported(OPSZ)
            && !variations.iter().any(|v| v.tag == *OPSZ)
        {
            variations.push(FontVariation {
                tag: *OPSZ,
                value: span.font_size.get(),
            });
        }

        variations
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    #[test]
    fn binary_font_data_keeps_its_backing_bytes() {
        let bytes = Arc::new(vec![1_u8, 2, 3]);
        let font_data = usvg::FontData {
            data: bytes.clone(),
            index: 0,
        };
        let data: krilla::Data = font_data.data.clone().into();

        assert!(std::ptr::eq(data.as_ref(), bytes.as_slice()));
    }
}
