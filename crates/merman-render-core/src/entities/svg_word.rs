use super::svg_text_content_matches;
use std::ops::Range;

const MAX_PARTIAL_ENTITY_BYTES: usize = "&amp;".len() - 1;
const MAX_PATCH_BYTES: usize = MAX_PARTIAL_ENTITY_BYTES + ('\u{10ffff}'.len_utf8() - 1);
const EDGE_PADDING: &str = "    ";

struct EntityPosition {
    source: Range<usize>,
    decoded_end: usize,
}

/// Maps source byte ranges to one decoded word for repeated SVG measurements.
pub(crate) struct SvgWordEntityView<'a> {
    source: &'a str,
    decoded: String,
    entities: Vec<EntityPosition>,
}

impl<'a> SvgWordEntityView<'a> {
    pub(crate) fn new(source: &'a str) -> Self {
        let mut view = Self {
            source,
            decoded: String::new(),
            entities: Vec::new(),
        };
        let mut matches = svg_text_content_matches(source).peekable();
        if matches.peek().is_none() {
            return view;
        }
        view.decoded.push_str(EDGE_PADDING);
        let mut cursor = 0;
        for (range, decoded) in matches {
            view.decoded.push_str(&source[cursor..range.start]);
            view.decoded.push(decoded);
            cursor = range.end;
            view.entities.push(EntityPosition {
                source: range,
                decoded_end: view.decoded.len(),
            });
        }
        view.decoded.push_str(&source[cursor..]);
        view.decoded.push_str(EDGE_PADDING);
        view
    }

    fn map_offset(&self, offset: usize) -> (usize, Option<usize>) {
        let next = self
            .entities
            .partition_point(|entity| entity.source.end <= offset);
        if self
            .entities
            .get(next)
            .is_some_and(|entity| entity.source.start < offset)
        {
            return (self.entities[next].decoded_end, Some(next));
        }
        let mapped = if next == 0 {
            EDGE_PADDING.len() + offset
        } else {
            let previous = &self.entities[next - 1];
            previous.decoded_end + (offset - previous.source.end)
        };
        (mapped, None)
    }

    pub(crate) fn with_visible<T>(
        &mut self,
        range: Range<usize>,
        measure: impl FnOnce(&str) -> T,
    ) -> T {
        if self.entities.is_empty() {
            return measure(&self.source[range]);
        }
        let (start, left_entity) = self.map_offset(range.start);
        let (mut end, right_entity) = self.map_offset(range.end);
        if left_entity.is_some() && left_entity == right_entity {
            return measure(&self.source[range]);
        }

        let mut visible_start = start;
        let mut visible_end = end;
        let left = left_entity.map(|index| {
            let literal = &self.source[range.start..self.entities[index].source.end];
            visible_start -= literal.len();
            EdgePatch::apply(&mut self.decoded, visible_start..start, literal)
        });
        let right = right_entity.map(|index| {
            let literal = &self.source[self.entities[index].source.start..range.end];
            end -= 1;
            visible_end = end + literal.len();
            EdgePatch::apply(&mut self.decoded, end..visible_end, literal)
        });
        let width = measure(&self.decoded[visible_start..visible_end]);
        if let Some(right) = right {
            right.restore(&mut self.decoded);
        }
        if let Some(left) = left {
            left.restore(&mut self.decoded);
        }
        width
    }
}

/// Temporarily substitutes a partial entity using a fixed-size UTF-8 window at a probe edge.
struct EdgePatch {
    range: Range<usize>,
    original: [u8; MAX_PATCH_BYTES],
}

impl EdgePatch {
    fn apply(text: &mut String, literal_range: Range<usize>, literal: &str) -> Self {
        let start = text.floor_char_boundary(literal_range.start);
        let end = text.ceil_char_boundary(literal_range.end);
        let range = start..end;
        let mut original = [0; MAX_PATCH_BYTES];
        original[..range.len()].copy_from_slice(&text.as_bytes()[range.clone()]);

        let mut replacement = [b' '; MAX_PATCH_BYTES];
        replacement[literal_range.start - start..literal_range.end - start]
            .copy_from_slice(literal.as_bytes());
        let replacement = std::str::from_utf8(&replacement[..range.len()]).expect("ASCII entity");
        text.replace_range(range.clone(), replacement);
        Self { range, original }
    }

    fn restore(self, text: &mut String) {
        let original =
            std::str::from_utf8(&self.original[..self.range.len()]).expect("UTF-8 boundary span");
        text.replace_range(self.range, original);
    }
}

#[cfg(test)]
mod tests {
    use super::SvgWordEntityView;
    use crate::entities::decode_svg_text_content_entities;

    #[test]
    fn probe_ranges_match_standalone_decoding_at_every_utf8_boundary() {
        for word in [
            "&amp;&lt;&gt;",
            "🧾&amp;字&unknown;&amp;lt;&lt;👩‍🚀&gt;",
            "no-entities-é",
        ] {
            let boundaries = word
                .char_indices()
                .map(|(offset, _)| offset)
                .chain(std::iter::once(word.len()))
                .collect::<Vec<_>>();
            let mut view = SvgWordEntityView::new(word);
            for (index, &start) in boundaries.iter().enumerate() {
                for &end in &boundaries[index..] {
                    let source = &word[start..end];
                    view.with_visible(start..end, |visible| {
                        assert_eq!(
                            visible,
                            decode_svg_text_content_entities(source),
                            "{source:?}"
                        );
                    });
                }
            }
        }
    }
}
