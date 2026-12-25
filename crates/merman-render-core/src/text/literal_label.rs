//! Mermaid createText projection of literal graph labels.

use super::{
    TextMeasurer, TextStyle, flowchart_wrap_svg_source_word_lines, is_ecmascript_whitespace,
    trim_html_collapsible_ascii_whitespace,
};
use std::borrow::Cow;

fn normalize_flowchart_svg_line_breaks(input: &str) -> Cow<'_, str> {
    if !input.contains(['\\', '<']) {
        return Cow::Borrowed(input);
    }
    let mut out = String::with_capacity(input.len());
    let mut pos = 0usize;
    while pos < input.len() {
        let rest = &input[pos..];
        if rest.starts_with("\\n") {
            out.push('\n');
            pos += 2;
            continue;
        }

        if rest.starts_with('<') && rest.len() >= 3 {
            let mut cursor = 1usize;
            if rest[cursor..].starts_with('/') {
                cursor += 1;
            }
            let mut chars = rest[cursor..].char_indices();
            if let Some((_, b)) = chars.next()
                && let Some((r_offset, r)) = chars.next()
                && b.eq_ignore_ascii_case(&'b')
                && r.eq_ignore_ascii_case(&'r')
            {
                let mut end = cursor + r_offset + r.len_utf8();
                while end < rest.len() {
                    let ch = rest[end..]
                        .chars()
                        .next()
                        .expect("position before input end has a character");
                    if !is_ecmascript_whitespace(ch) {
                        break;
                    }
                    end += ch.len_utf8();
                }
                if rest[end..].starts_with('/') {
                    end += 1;
                }
                if rest[end..].starts_with('>') {
                    out.push('\n');
                    pos += end + 1;
                    continue;
                }
            }
        }

        let ch = rest
            .chars()
            .next()
            .expect("position before input end has a character");
        out.push(ch);
        pos += ch.len_utf8();
    }
    Cow::Owned(out)
}

/// Preserves Mermaid `nonMarkdownToLines()` word provenance for SVG labels.
///
/// Tokenization intentionally runs before the sanitizer entities are decoded. A literal
/// `<span class="a b">` is therefore one source word, while an entity-authored
/// `&lt;span class="a b"&gt;` keeps the ordinary whitespace boundaries it had in the source.
pub fn flowchart_non_markdown_svg_source_word_lines(label: &str) -> Vec<Vec<String>> {
    if !label.is_empty() && label.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        return vec![vec![label.to_owned()]];
    }
    let normalized = if label.contains("\r\n") {
        Cow::Owned(label.replace("\r\n", "\n"))
    } else {
        Cow::Borrowed(label)
    };
    let normalized = flowchart_decode_label_escapes(&normalized);
    let normalized = normalize_flowchart_svg_line_breaks(&normalized);

    normalized
        .split('\n')
        .map(|line| {
            crate::text::non_markdown_svg_words(line)
                .map(str::to_string)
                .collect()
        })
        .collect()
}

fn flowchart_svg_source_word_lines_plain_text(lines: &[Vec<String>]) -> Cow<'_, str> {
    if let [row] = lines
        && let [word] = row.as_slice()
    {
        return crate::entities::decode_svg_text_content_entities(word);
    }
    let capacity = lines
        .iter()
        .flatten()
        .map(String::len)
        .sum::<usize>()
        .saturating_add(
            lines
                .iter()
                .map(|line| line.len().saturating_sub(1))
                .sum::<usize>(),
        )
        .saturating_add(lines.len().saturating_sub(1));
    let mut out = String::with_capacity(capacity);
    for (line_index, line) in lines.iter().enumerate() {
        if line_index > 0 {
            out.push('\n');
        }
        for (word_index, word) in line.iter().enumerate() {
            if word_index > 0 {
                out.push(' ');
            }
            let visible = crate::entities::decode_svg_text_content_entities(word);
            out.push_str(visible.as_ref());
        }
    }
    Cow::Owned(out)
}

pub fn flowchart_non_markdown_svg_plain_text(label: &str) -> String {
    let word_lines = flowchart_non_markdown_svg_source_word_lines(label);
    flowchart_svg_source_word_lines_plain_text(&word_lines).into_owned()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FlowchartSvgWidthMode {
    Bbox,
    ComputedLength,
}

#[inline]
fn is_plain_single_line_svg_literal(label: &str) -> bool {
    let bytes = label.as_bytes();
    if bytes.is_empty() || bytes[0] == b' ' || bytes[bytes.len() - 1] == b' ' {
        return false;
    }
    let mut prev_space = false;
    for &byte in bytes {
        if !(b' '..=b'~').contains(&byte) || matches!(byte, b'<' | b'>' | b'\\' | b'&') {
            return false;
        }
        let is_space = byte == b' ';
        if is_space && prev_space {
            return false;
        }
        prev_space = is_space;
    }
    true
}

/// Wrapped SVG rows returned by [`FlowchartSvgLabelSource::wrap_uax14_rows`].
#[doc(hidden)]
pub enum WrappedSvgLabelRows<'a> {
    /// Single-line printable ASCII literal with single-space word boundaries and no `<>&\`.
    PlainLine(&'a str),
    /// General wrapped source-word rows.
    Lines(Vec<Vec<String>>),
}

#[derive(Debug, Clone)]
enum FlowchartSvgLabelSourceRepr {
    PlainLine(Box<str>),
    Lines {
        source_lines: Vec<Vec<String>>,
        plain_text: Option<String>,
    },
}

/// Pure source projection of Mermaid's non-Markdown SVG createText payload.
///
/// The source rows retain authored entity and tag boundaries while `plain_text` is the exact
/// visible projection used for emptiness and metrics. This state is independent of style, width,
/// and text-measurement routing; measured preparation lives in the private Flowchart sidecar.
#[derive(Debug, Clone)]
pub struct FlowchartSvgLabelSource {
    repr: FlowchartSvgLabelSourceRepr,
}

/// Heap storage held by the SVG word rows after their producer returns.
#[doc(hidden)]
pub fn flowchart_svg_label_rows_heap_bytes(lines: &Vec<Vec<String>>) -> usize {
    let rows = lines
        .capacity()
        .saturating_mul(std::mem::size_of::<Vec<String>>());
    lines.iter().fold(rows, |bytes, line| {
        let words = line
            .capacity()
            .saturating_mul(std::mem::size_of::<String>());
        line.iter()
            .fold(bytes.saturating_add(words), |bytes, word| {
                bytes.saturating_add(word.capacity())
            })
    })
}

fn flowchart_source_plain_projection(source_lines: &[Vec<String>]) -> String {
    let mut plain_text = String::new();
    for (line_index, line) in source_lines.iter().enumerate() {
        if line_index > 0 {
            plain_text.push('\n');
        }
        for (word_index, source_word) in line.iter().enumerate() {
            if word_index > 0 {
                plain_text.push(' ');
            }
            let mut rest = source_word.as_str();
            while !rest.is_empty() {
                if let Some(entity_len) = authored_entity_len(rest) {
                    let entity = &rest[..entity_len];
                    plain_text.push_str(match entity {
                        "&lt;" => "<",
                        "&gt;" => ">",
                        "&amp;" => "&",
                        _ => entity,
                    });
                    rest = &rest[entity_len..];
                } else {
                    let character = rest.chars().next().expect("nonempty source word");
                    plain_text.push(character);
                    rest = &rest[character.len_utf8()..];
                }
            }
        }
    }
    plain_text
}

fn authored_entity_len(text: &str) -> Option<usize> {
    const MAX_AUTHORED_ENTITY_BYTES: usize = 64;

    let bytes = text.as_bytes();
    if bytes.first() != Some(&b'&') {
        return None;
    }
    let scan = &bytes[..bytes.len().min(MAX_AUTHORED_ENTITY_BYTES)];
    let end = scan.iter().position(|byte| *byte == b';')?.checked_add(1)?;
    let body = text.get(1..end - 1)?;
    (!body.is_empty() && body.chars().all(|character| !character.is_whitespace())).then_some(end)
}

impl FlowchartSvgLabelSource {
    pub fn new(source: &str) -> Self {
        if is_plain_single_line_svg_literal(source) {
            return Self {
                repr: FlowchartSvgLabelSourceRepr::PlainLine(source.into()),
            };
        }
        let source_lines = flowchart_non_markdown_svg_source_word_lines(source);
        let literal_word = matches!(source_lines.as_slice(), [row]
            if matches!(row.as_slice(), [word] if !word.as_bytes().contains(&b'&')));
        let plain_text = (!literal_word).then(|| flowchart_source_plain_projection(&source_lines));
        Self {
            repr: FlowchartSvgLabelSourceRepr::Lines {
                source_lines,
                plain_text,
            },
        }
    }

    pub fn plain_text(&self) -> &str {
        match &self.repr {
            FlowchartSvgLabelSourceRepr::PlainLine(text) => text,
            FlowchartSvgLabelSourceRepr::Lines {
                source_lines,
                plain_text,
            } => plain_text.as_deref().unwrap_or_else(|| &source_lines[0][0]),
        }
    }

    #[doc(hidden)]
    pub fn plain_single_line(&self) -> Option<&str> {
        match &self.repr {
            FlowchartSvgLabelSourceRepr::PlainLine(text) => Some(text),
            FlowchartSvgLabelSourceRepr::Lines { .. } => None,
        }
    }

    #[doc(hidden)]
    pub fn retained_heap_bytes(&self) -> usize {
        match &self.repr {
            FlowchartSvgLabelSourceRepr::PlainLine(text) => text.len(),
            FlowchartSvgLabelSourceRepr::Lines {
                source_lines,
                plain_text,
            } => flowchart_svg_label_rows_heap_bytes(source_lines)
                .saturating_add(plain_text.as_ref().map_or(0, String::capacity)),
        }
    }

    fn plain_line_to_source_words(text: &str) -> Vec<Vec<String>> {
        vec![text.split(' ').map(str::to_owned).collect()]
    }

    pub fn wrapped_lines(
        &self,
        measurer: &dyn TextMeasurer,
        style: &TextStyle,
        max_width_px: Option<f64>,
        break_long_words: bool,
    ) -> Vec<Vec<String>> {
        match &self.repr {
            FlowchartSvgLabelSourceRepr::PlainLine(text) => {
                let source_lines = Self::plain_line_to_source_words(text);
                flowchart_wrap_svg_source_word_lines(
                    measurer,
                    &source_lines,
                    style,
                    max_width_px,
                    break_long_words,
                )
            }
            FlowchartSvgLabelSourceRepr::Lines { source_lines, .. } => {
                flowchart_wrap_svg_source_word_lines(
                    measurer,
                    source_lines,
                    style,
                    max_width_px,
                    break_long_words,
                )
            }
        }
    }

    /// Use UAX #14 soft breaks for literal SVG labels, keeping plain single-line labels on a
    /// zero-allocation borrowed path when they fit without wrapping.
    #[doc(hidden)]
    pub fn wrap_uax14_rows(
        &self,
        measurer: &dyn TextMeasurer,
        style: &TextStyle,
        max_width_px: Option<f64>,
    ) -> WrappedSvgLabelRows<'_> {
        if measurer.cancellation_requested() {
            return WrappedSvgLabelRows::Lines(Vec::new());
        }
        match &self.repr {
            FlowchartSvgLabelSourceRepr::PlainLine(text) => {
                let Some(limit) = max_width_px.filter(|width| width.is_finite() && *width > 0.0)
                else {
                    return WrappedSvgLabelRows::PlainLine(text);
                };
                use super::svg_word_wrap::{SvgWrappedLine, wrap_svg_line_uax14};
                match wrap_svg_line_uax14(measurer, style, text, limit) {
                    None => WrappedSvgLabelRows::Lines(Vec::new()),
                    Some(SvgWrappedLine::Unchanged) => {
                        if measurer.cancellation_requested() {
                            WrappedSvgLabelRows::Lines(Vec::new())
                        } else {
                            WrappedSvgLabelRows::PlainLine(text)
                        }
                    }
                    Some(SvgWrappedLine::Split(lines)) => {
                        if measurer.cancellation_requested() {
                            return WrappedSvgLabelRows::Lines(Vec::new());
                        }
                        WrappedSvgLabelRows::Lines(
                            lines
                                .into_iter()
                                .map(|line| {
                                    if line.contains(' ') && !line.contains(['&', '<', '>']) {
                                        line.split(' ').map(str::to_owned).collect()
                                    } else if line.contains('&') {
                                        vec![line.replace('&', "&amp;")]
                                    } else {
                                        vec![line.into_owned()]
                                    }
                                })
                                .collect(),
                        )
                    }
                }
            }
            FlowchartSvgLabelSourceRepr::Lines { .. } => {
                let mut rows = self.wrapped_lines_uax14(measurer, style, max_width_px);
                for row in &mut rows {
                    if let [text] = row.as_slice()
                        && text.contains(' ')
                        && !text.contains(['&', '<', '>'])
                    {
                        *row = text.split(' ').map(str::to_owned).collect();
                    }
                }
                WrappedSvgLabelRows::Lines(rows)
            }
        }
    }

    /// Use UAX #14 soft breaks for literal SVG labels. The caller can reuse these rows for
    /// both `metrics_from_wrapped` and SVG emission. Explicit source rows are preserved.
    #[doc(hidden)]
    pub fn wrapped_lines_uax14(
        &self,
        measurer: &dyn TextMeasurer,
        style: &TextStyle,
        max_width_px: Option<f64>,
    ) -> Vec<Vec<String>> {
        if measurer.cancellation_requested() {
            return Vec::new();
        }
        match &self.repr {
            FlowchartSvgLabelSourceRepr::PlainLine(text) => {
                let Some(limit) = max_width_px.filter(|width| width.is_finite() && *width > 0.0)
                else {
                    return Self::plain_line_to_source_words(text);
                };
                use super::svg_word_wrap::{SvgWrappedLine, wrap_svg_line_uax14};
                match wrap_svg_line_uax14(measurer, style, text, limit) {
                    None => Vec::new(),
                    Some(SvgWrappedLine::Unchanged) => {
                        if measurer.cancellation_requested() {
                            Vec::new()
                        } else {
                            Self::plain_line_to_source_words(text)
                        }
                    }
                    Some(SvgWrappedLine::Split(lines)) => {
                        if measurer.cancellation_requested() {
                            return Vec::new();
                        }
                        lines
                            .into_iter()
                            .map(|line| vec![line.replace('&', "&amp;")])
                            .collect()
                    }
                }
            }
            FlowchartSvgLabelSourceRepr::Lines { source_lines, .. } => {
                let Some(limit) = max_width_px.filter(|width| width.is_finite() && *width > 0.0)
                else {
                    return source_lines.clone();
                };

                use super::svg_word_wrap::{SvgWrappedLine, wrap_svg_line_uax14};
                let mut wrapped = Vec::new();
                for row in source_lines {
                    if measurer.cancellation_requested() {
                        return Vec::new();
                    }
                    let visible =
                        flowchart_svg_source_word_lines_plain_text(std::slice::from_ref(row));
                    match wrap_svg_line_uax14(measurer, style, &visible, limit) {
                        None => return Vec::new(),
                        Some(SvgWrappedLine::Unchanged) => wrapped.push(row.clone()),
                        Some(SvgWrappedLine::Split(lines)) => {
                            // The source-word writer and metrics both decode once.
                            wrapped.extend(
                                lines
                                    .into_iter()
                                    .map(|line| vec![line.replace('&', "&amp;")]),
                            );
                        }
                    }
                }
                if measurer.cancellation_requested() {
                    return Vec::new();
                }
                wrapped
            }
        }
    }

    #[doc(hidden)]
    pub fn metrics_from_plain_line(
        measurer: &dyn TextMeasurer,
        style: &TextStyle,
        line: &str,
        width_mode: FlowchartSvgWidthMode,
    ) -> crate::text::TextMetrics {
        if measurer.cancellation_requested() {
            return crate::text::TextMetrics {
                width: 0.0,
                height: 0.0,
                line_count: 0,
            };
        }
        let width = match width_mode {
            FlowchartSvgWidthMode::Bbox => {
                measurer.measure_svg_tspan_text_bbox_width_px(line, style)
            }
            FlowchartSvgWidthMode::ComputedLength => {
                measurer.measure_svg_text_computed_length_px(line, style)
            }
        };
        let top = measurer.measure_svg_create_text_bbox_y_offset_px(line, style);
        let bottom = top + measurer.measure_svg_tspan_text_bbox_height_px(line, style);
        crate::text::TextMetrics {
            width,
            height: (bottom - top).max(0.0),
            line_count: 1,
        }
    }

    pub fn metrics(
        &self,
        measurer: &dyn TextMeasurer,
        style: &TextStyle,
        max_width_px: Option<f64>,
        width_mode: FlowchartSvgWidthMode,
    ) -> crate::text::TextMetrics {
        if measurer.cancellation_requested() {
            return crate::text::TextMetrics {
                width: 0.0,
                height: 0.0,
                line_count: 0,
            };
        }
        let wrapped = self.wrapped_lines(measurer, style, max_width_px, true);
        self.metrics_from_wrapped(measurer, style, &wrapped, width_mode)
    }

    pub fn metrics_from_wrapped(
        &self,
        measurer: &dyn TextMeasurer,
        style: &TextStyle,
        wrapped: &[Vec<String>],
        width_mode: FlowchartSvgWidthMode,
    ) -> crate::text::TextMetrics {
        if measurer.cancellation_requested() {
            return crate::text::TextMetrics {
                width: 0.0,
                height: 0.0,
                line_count: 0,
            };
        }
        if trim_html_collapsible_ascii_whitespace(self.plain_text()).is_empty() {
            return crate::text::TextMetrics {
                width: 0.0,
                height: 0.0,
                line_count: 0,
            };
        }

        let mut width = 0.0_f64;
        let mut ink: Option<(f64, f64)> = None;
        for (row_index, row) in wrapped.iter().enumerate() {
            let visible = flowchart_svg_source_word_lines_plain_text(std::slice::from_ref(row));
            if trim_html_collapsible_ascii_whitespace(&visible).is_empty() {
                continue;
            }
            let row_width = match width_mode {
                FlowchartSvgWidthMode::Bbox => {
                    measurer.measure_svg_tspan_text_bbox_width_px(&visible, style)
                }
                FlowchartSvgWidthMode::ComputedLength => {
                    measurer.measure_svg_text_computed_length_px(&visible, style)
                }
            };
            width = width.max(row_width);
            let top = measurer.measure_svg_create_text_bbox_y_offset_px(&visible, style)
                + row_index as f64 * style.font_size * 1.1;
            let bottom = top + measurer.measure_svg_tspan_text_bbox_height_px(&visible, style);
            ink = Some(ink.map_or((top, bottom), |(min, max)| (min.min(top), max.max(bottom))));
        }
        crate::text::TextMetrics {
            width,
            height: ink.map_or(0.0, |(top, bottom)| (bottom - top).max(0.0)),
            line_count: wrapped.len(),
        }
    }
}

pub fn flowchart_decode_label_escapes(label: &str) -> Cow<'_, str> {
    if !label.contains('\\') {
        return Cow::Borrowed(label);
    }

    let mut out = String::with_capacity(label.len());
    let mut chars = label.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }

        match chars.peek().copied() {
            Some('\\') => {
                out.push('\\');
                chars.next();
            }
            Some(':') => {
                out.push(':');
                chars.next();
            }
            _ => out.push('\\'),
        }
    }
    Cow::Owned(out)
}

pub fn flowchart_non_markdown_label_for_html<'a>(label: &'a str, label_type: &str) -> Cow<'a, str> {
    if !label.contains(['\\', '\n']) {
        return Cow::Borrowed(if label_type == "string" {
            trim_html_collapsible_ascii_whitespace(label)
        } else {
            label
        });
    }
    let normalized = label.replace("\r\n", "\n");
    let label = flowchart_decode_label_escapes(&normalized);
    let label = if label_type == "string" {
        trim_html_collapsible_ascii_whitespace(&label)
    } else {
        &label
    };
    let label = label.trim_end_matches('\n');
    if !label.contains("\\n") && !label.contains('\n') {
        return Cow::Owned(label.to_owned());
    }

    let mut out = String::with_capacity(label.len());
    let mut offset = 0usize;
    while offset < label.len() {
        let rest = &label[offset..];
        if rest.starts_with("\\n") {
            out.push_str("<br />");
            offset += 2;
            continue;
        }
        let ch = rest
            .chars()
            .next()
            .expect("offset before label end has a character");
        if ch == '\n' {
            out.push_str("<br />");
        } else {
            out.push(ch);
        }
        offset += ch.len_utf8();
    }
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::{DeterministicTextMeasurer, TextMetrics};

    #[test]
    fn svg_uax14_wraps_cjk_and_soft_hyphens_without_changing_mermaid_rows() {
        let measurer = DeterministicTextMeasurer::default();
        let style = TextStyle::default();
        for (text, classic, unicode) in [
            (
                "甲乙丙、丁戊己。",
                &["甲乙丙", "、丁戊", "己。"][..],
                &["甲乙", "丙、丁", "戊己。"][..],
            ),
            (
                "甲乙（丙丁）戊",
                &["甲乙（", "丙丁）", "戊"][..],
                &["甲乙", "（丙", "丁）戊"][..],
            ),
            (
                "inter\u{00ad}face",
                &["inter\u{00ad}fa", "ce"][..],
                &["inter-", "face"][..],
            ),
            (
                "甲乙 、丙",
                &["甲乙", "、丙"][..],
                &["甲", "乙 、", "丙"][..],
            ),
        ] {
            let source = FlowchartSvgLabelSource::new(text);
            let limit = 48.0;
            let old_rows = source.wrapped_lines(&measurer, &style, Some(limit), true);
            assert_eq!(
                flowchart_svg_source_word_lines_plain_text(&old_rows),
                classic.join("\n")
            );

            let rows = source.wrapped_lines_uax14(&measurer, &style, Some(limit));
            assert_eq!(
                flowchart_svg_source_word_lines_plain_text(&rows),
                unicode.join("\n")
            );
            let metrics = source.metrics_from_wrapped(
                &measurer,
                &style,
                &rows,
                FlowchartSvgWidthMode::ComputedLength,
            );
            assert_eq!(metrics.line_count, unicode.len());
            assert!(metrics.width <= limit);

            let unwrapped = source.wrapped_lines_uax14(&measurer, &style, Some(256.0));
            assert_eq!(flowchart_svg_source_word_lines_plain_text(&unwrapped), text);
        }
    }

    #[test]
    fn svg_uax14_probes_the_visible_hyphen_and_preserves_unselected_controls() {
        #[derive(Default)]
        struct Measurer {
            requests: std::cell::RefCell<Vec<String>>,
            cancel_on_hyphen: bool,
            cancelled: std::cell::Cell<bool>,
        }

        impl TextMeasurer for Measurer {
            fn cancellation_requested(&self) -> bool {
                self.cancelled.get()
            }

            fn measure(&self, _: &str, _: &TextStyle) -> TextMetrics {
                panic!("SVG wrapping must use computed length")
            }

            fn measure_svg_text_computed_length_px(&self, text: &str, _: &TextStyle) -> f64 {
                self.requests.borrow_mut().push(text.to_owned());
                if self.cancel_on_hyphen && text.ends_with('-') {
                    self.cancelled.set(true);
                }
                text.chars()
                    .map(|ch| match ch {
                        '\u{00ad}' => 0.0,
                        '-' => 4.0,
                        _ => 1.0,
                    })
                    .sum()
            }
        }

        let measurer = Measurer::default();
        let style = TextStyle::default();
        let source = FlowchartSvgLabelSource::new("p W\u{00ad}ide xxx");
        let rows = source.wrapped_lines_uax14(&measurer, &style, Some(6.0));
        assert_eq!(
            flowchart_svg_source_word_lines_plain_text(&rows),
            "p W\u{00ad}ide\nxxx"
        );
        assert!(measurer.requests.borrow().iter().any(|text| text == "p W-"));

        let source = FlowchartSvgLabelSource::new("p W\u{00ad}id\u{00ad}text");
        let rows = source.wrapped_lines_uax14(&measurer, &style, Some(6.0));
        assert_eq!(
            flowchart_svg_source_word_lines_plain_text(&rows),
            "p\nW-\nid\u{00ad}text"
        );

        let source = FlowchartSvgLabelSource::new("inter\u{00ad}<br>face\u{00ad}");
        let rows = source.wrapped_lines_uax14(&measurer, &style, Some(1.0));
        assert_eq!(
            flowchart_svg_source_word_lines_plain_text(&rows),
            "inter\u{00ad}\nface\u{00ad}"
        );

        let measurer = Measurer {
            cancel_on_hyphen: true,
            ..Measurer::default()
        };
        let source = FlowchartSvgLabelSource::new("first<br>inter\u{00ad}face");
        assert!(
            source
                .wrapped_lines_uax14(&measurer, &style, Some(8.0))
                .is_empty()
        );
        assert_eq!(measurer.requests.borrow().last().unwrap(), "inter-");
    }

    #[cfg(feature = "svg-parse")]
    #[test]
    fn svg_uax14_emits_whole_graphemes_entities_and_explicit_blank_rows() {
        let source = FlowchartSvgLabelSource::new("甲（乙）丙<br><br>👩‍👩‍👧‍👦丁&amp;lt;戊<br>");
        let rows = source.wrapped_lines_uax14(
            &DeterministicTextMeasurer::default(),
            &TextStyle::default(),
            Some(1.0),
        );
        let mut svg = String::new();
        crate::text::svg_label::write_svg_text_source_word_lines(&mut svg, &rows, false, true);
        let doc = roxmltree::Document::parse(&svg).unwrap();
        let rendered: Vec<_> = doc
            .root_element()
            .children()
            .filter(roxmltree::Node::is_element)
            .map(|row| {
                row.descendants()
                    .filter(roxmltree::Node::is_text)
                    .filter_map(|node| node.text())
                    .collect::<String>()
            })
            .collect();
        assert_eq!(&rendered[..4], ["甲", "（乙）", "丙", ""]);
        assert_eq!(rendered[4], "👩‍👩‍👧‍👦");
        assert_eq!(rendered[5..].concat(), "丁&lt;戊");
        assert_eq!(rendered.last().map(String::as_str), Some(""));
    }

    #[test]
    fn authored_entity_scan_is_bounded_to_sixty_four_bytes() {
        let longest_admitted = format!("&{};", "a".repeat(62));
        let first_rejected = format!("&{};", "a".repeat(63));
        let amplified = format!("{};", "&".repeat(16_384));

        assert_eq!(authored_entity_len(&longest_admitted), Some(64));
        assert_eq!(authored_entity_len(&first_rejected), None);
        assert_eq!(authored_entity_len(&amplified), None);
        assert_eq!(
            FlowchartSvgLabelSource::new(&amplified).plain_text(),
            amplified
        );
    }

    #[test]
    fn authored_entity_scan_preserves_unicode_entity_semantics() {
        assert_eq!(authored_entity_len("&é;"), Some(4));
        assert_eq!(authored_entity_len("&\u{2003};"), None);

        let split_at_scan_boundary = format!("&{};", "é".repeat(32));
        assert_eq!(authored_entity_len(&split_at_scan_boundary), None);
        assert_eq!(
            FlowchartSvgLabelSource::new(&split_at_scan_boundary).plain_text(),
            split_at_scan_boundary
        );
    }

    #[test]
    fn source_plain_projection_preserves_unknown_entities_and_source_breaks() {
        let source = FlowchartSvgLabelSource::new("alpha &amp; &bad&amp; &unknown;\nbeta");
        assert_eq!(source.plain_text(), "alpha & &bad&amp; &unknown;\nbeta");
    }

    #[test]
    fn svg_non_markdown_words_preserve_source_tag_provenance() {
        let raw = flowchart_non_markdown_svg_source_word_lines("<span class='foo bar'>X</span>");
        assert_eq!(
            raw,
            vec![vec![
                "<span class='foo bar'>".to_string(),
                "X".to_string(),
                "</span>".to_string(),
            ]],
        );
        assert_eq!(
            flowchart_svg_source_word_lines_plain_text(&raw),
            "<span class='foo bar'> X </span>"
        );

        let encoded = flowchart_non_markdown_svg_source_word_lines(
            "&lt;span class='foo bar'&gt;X&lt;/span&gt;",
        );
        assert_eq!(
            encoded,
            vec![vec![
                "&lt;span".to_string(),
                "class='foo".to_string(),
                "bar'&gt;X&lt;/span&gt;".to_string(),
            ]],
        );
        assert_eq!(
            flowchart_svg_source_word_lines_plain_text(&encoded),
            "<span class='foo bar'>X</span>"
        );

        let decoded_angle = flowchart_non_markdown_svg_source_word_lines("&lt;Less&lt;");
        assert_eq!(decoded_angle, vec![vec!["&lt;Less&lt;".to_string()]]);
        assert_eq!(
            flowchart_svg_source_word_lines_plain_text(&decoded_angle),
            "<Less<"
        );

        let short_non_ascii = flowchart_non_markdown_svg_source_word_lines("<é");
        assert_eq!(short_non_ascii, vec![vec!["é".to_string()]]);
    }

    #[test]
    fn non_markdown_html_preserves_internal_line_boundary_whitespace() {
        assert_eq!(
            flowchart_non_markdown_label_for_html("A\n  B  \nC", "text"),
            "A<br />  B  <br />C"
        );
        assert_eq!(
            flowchart_non_markdown_label_for_html("  A\n  B  \nC  ", "string"),
            "A<br />  B  <br />C"
        );
    }
}
