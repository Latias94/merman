use merman_model::text::{DecodedHtmlEntity, decoded_html_entity_matches};
use std::ops::Range;

#[cfg(feature = "test-support")]
thread_local! {
    static SCAN_BYTES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(feature = "test-support")]
pub fn html_word_entity_scan_bytes() -> usize {
    SCAN_BYTES.get()
}

struct EntityPosition<'a> {
    source: Range<usize>,
    decoded: Range<usize>,
    entity: DecodedHtmlEntity<'a>,
}

/// A decoded word for probes whose source starts advance monotonically.
///
/// A left cut through an entity exposes its literal suffix once, using bytes before the
/// decoded entity's end that future probes no longer need. A right cut is temporary and
/// only replaces the truncated reference; even arbitrarily long numeric prefixes expand
/// to at most one scalar after the introducer.
pub(crate) struct HtmlWordEntityView<'a> {
    source: &'a str,
    decoded: String,
    entities: Vec<EntityPosition<'a>>,
    padding: usize,
    left_patch: Option<usize>,
    patch: String,
    saved_right: String,
    #[cfg(debug_assertions)]
    last_start: usize,
}

impl<'a> HtmlWordEntityView<'a> {
    pub(crate) fn new(source: &'a str) -> Self {
        #[cfg(feature = "test-support")]
        SCAN_BYTES.with(|bytes| bytes.set(bytes.get() + source.len()));
        let mut view = Self {
            source,
            decoded: String::new(),
            entities: Vec::new(),
            padding: 0,
            left_patch: None,
            patch: String::new(),
            saved_right: String::new(),
            #[cfg(debug_assertions)]
            last_start: 0,
        };
        let mut cursor = 0;
        let mut right_padding = 0;
        for (start, entity) in decoded_html_entity_matches(source) {
            view.decoded.push_str(&source[cursor..start]);
            let decoded_start = view.decoded.len();
            entity.push_decoded(&mut view.decoded);
            let decoded_end = view.decoded.len();
            let len = entity.source_len();
            cursor = start + len;
            view.padding = view.padding.max(len.saturating_sub(decoded_end));
            right_padding = right_padding.max(len);
            view.entities.push(EntityPosition {
                source: start..cursor,
                decoded: decoded_start..decoded_end,
                entity,
            });
        }
        if !view.entities.is_empty() {
            view.decoded.push_str(&source[cursor..]);
            view.decoded.insert_str(0, &" ".repeat(view.padding));
            view.decoded.extend(std::iter::repeat_n(' ', right_padding));
        }
        view
    }

    fn map_offset(&self, offset: usize) -> (usize, Option<usize>) {
        let next = self
            .entities
            .partition_point(|position| position.source.end <= offset);
        if self
            .entities
            .get(next)
            .is_some_and(|position| position.source.start < offset)
        {
            return (self.padding + self.entities[next].decoded.end, Some(next));
        }
        let mapped = if next == 0 {
            offset
        } else {
            let previous = &self.entities[next - 1];
            previous.decoded.end + (offset - previous.source.end)
        };
        (self.padding + mapped, None)
    }

    pub(crate) fn with_visible<T>(
        &mut self,
        range: Range<usize>,
        measure: impl FnOnce(&str) -> T,
    ) -> T {
        #[cfg(debug_assertions)]
        {
            debug_assert!(range.start >= self.last_start);
            self.last_start = range.start;
        }
        if self.entities.is_empty() {
            return measure(&self.source[range]);
        }
        let (mut start, left) = self.map_offset(range.start);
        let (end, right) = self.map_offset(range.end);
        if left.is_some() && left == right {
            return measure(&self.source[range]);
        }

        if let Some(index) = left {
            let entity = &self.entities[index];
            let literal = &self.source[entity.source.start + 1..entity.source.end];
            let literal_start = start - literal.len();
            if self.left_patch != left {
                let patch_start = self.decoded.floor_char_boundary(literal_start);
                self.patch.clear();
                self.patch
                    .extend(std::iter::repeat_n(' ', literal_start - patch_start));
                self.patch.push_str(literal);
                self.decoded.replace_range(patch_start..start, &self.patch);
                self.left_patch = left;
            }
            start -= entity.source.end - range.start;
        }

        let Some(index) = right else {
            return measure(&self.decoded[start..end]);
        };
        let entity = &self.entities[index];
        let right_start = self.padding + entity.decoded.start;
        self.patch.clear();
        entity
            .entity
            .push_decoded_prefix(range.end - entity.source.start, &mut self.patch);
        let visible_end = right_start + self.patch.len();
        let patch_end = self.decoded.ceil_char_boundary(visible_end);
        self.saved_right.clear();
        self.saved_right
            .push_str(&self.decoded[right_start..patch_end]);
        self.patch
            .extend(std::iter::repeat_n(' ', patch_end - visible_end));
        self.decoded
            .replace_range(right_start..patch_end, &self.patch);
        let value = measure(&self.decoded[start..visible_end]);
        self.decoded
            .replace_range(right_start..patch_end, &self.saved_right);
        value
    }
}

#[cfg(test)]
mod tests {
    use super::HtmlWordEntityView;
    use merman_model::text::decode_html_entities_to_unicode;

    #[test]
    fn html_word_ranges_decode_like_standalone_text() {
        let leading_zero = "0".repeat(128);
        let large_value = "9".repeat(128);
        let long_numeric = format!("&#x{leading_zero}80;字&#{large_value};👩‍🚀&notin;");
        for word in [
            "&NotEqualTilde;&notin;&timesbar;🧾&amp;&unknown;字",
            "&#128;&#4294967296;&#X80;&#xD800;&amp;amp;&&lt;&amp",
            long_numeric.as_str(),
        ] {
            let boundaries = word
                .char_indices()
                .map(|(offset, _)| offset)
                .chain(std::iter::once(word.len()))
                .collect::<Vec<_>>();
            let mut view = HtmlWordEntityView::new(word);
            for (index, &start) in boundaries.iter().enumerate() {
                for &end in boundaries[index..].iter().rev() {
                    let candidate = &word[start..end];
                    view.with_visible(start..end, |visible| {
                        assert_eq!(
                            visible,
                            decode_html_entities_to_unicode(candidate),
                            "{candidate:?}"
                        );
                    });
                }
            }
        }
    }
}
