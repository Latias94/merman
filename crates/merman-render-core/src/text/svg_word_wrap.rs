//! SVG source-word wrapping with private streaming probes.

use super::html_wrap::html_line_text_with_break;
use super::line_break::{HtmlBreakKind, svg_break_segments_with_checkpoints};
use super::measurement::{BuiltinSvgComputedLength, TRUSTED_MEASUREMENT};
use super::{TextMeasurer, TextStyle, trim_end_html_collapsible_ascii_whitespace};
use std::borrow::Cow;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone)]
struct ProbeCheckpoint {
    builtin: Option<BuiltinSvgComputedLength>,
    visible_len: usize,
}

struct ComputedLengthProbe<'a> {
    measurer: &'a dyn TextMeasurer,
    style: &'a TextStyle,
    builtin: Option<BuiltinSvgComputedLength>,
    visible: String,
}

impl<'a> ComputedLengthProbe<'a> {
    fn new(measurer: &'a dyn TextMeasurer, style: &'a TextStyle) -> Self {
        Self {
            measurer,
            style,
            builtin: measurer.begin_svg_text_computed_length(TRUSTED_MEASUREMENT, style),
            visible: String::new(),
        }
    }

    fn has_builtin(&self) -> bool {
        self.builtin.is_some()
    }

    fn reset(&mut self) {
        if let Some(builtin) = self.builtin.as_mut() {
            builtin.reset();
        }
        self.visible.clear();
    }

    fn checkpoint(&self) -> ProbeCheckpoint {
        ProbeCheckpoint {
            builtin: self.builtin.clone(),
            visible_len: self.visible.len(),
        }
    }

    fn restore(&mut self, checkpoint: ProbeCheckpoint) {
        self.builtin = checkpoint.builtin;
        self.visible.truncate(checkpoint.visible_len);
    }

    fn push_visible(&mut self, text: &str) {
        if let Some(builtin) = self.builtin.as_mut() {
            builtin.push_text(text);
        } else {
            self.visible.push_str(text);
        }
    }

    fn push_source_word(&mut self, word: &str, prepend_space: bool) {
        if prepend_space {
            self.push_visible(" ");
        }
        let visible = crate::entities::decode_svg_text_content_entities(word);
        self.push_visible(visible.as_ref());
    }

    fn width_px(&self) -> f64 {
        self.builtin.as_ref().map_or_else(
            || {
                self.measurer
                    .measure_svg_text_computed_length_px(&self.visible, self.style)
            },
            BuiltinSvgComputedLength::width_px,
        )
    }

    fn measure_source(&mut self, source: &str) -> f64 {
        self.reset();
        let visible = crate::entities::decode_svg_text_content_entities(source);
        self.push_visible(visible.as_ref());
        self.width_px()
    }

    fn push_break_candidate(&mut self, tail: &str, kind: HtmlBreakKind) -> Option<(f64, f64)> {
        let selected = if kind == HtmlBreakKind::SoftHyphen {
            let prefix = tail.strip_suffix('\u{00ad}').expect("soft hyphen boundary");
            self.push_visible(prefix);
            if self.has_builtin() {
                // Retain only the extendable grapheme before cloning the probe state.
                self.width_px();
            }
            let checkpoint = self.checkpoint();
            self.push_visible("-");
            let width = self.width_px();
            if self.measurer.cancellation_requested() {
                return None;
            }
            self.restore(checkpoint);
            self.push_visible("\u{00ad}");
            Some(width)
        } else {
            self.push_visible(tail);
            None
        };
        let natural = self.width_px();
        (!self.measurer.cancellation_requested()).then_some((natural, selected.unwrap_or(natural)))
    }
}

pub fn flowchart_wrap_svg_source_word_lines(
    measurer: &dyn TextMeasurer,
    lines: &[Vec<String>],
    style: &TextStyle,
    max_width_px: Option<f64>,
    break_long_words: bool,
) -> Vec<Vec<String>> {
    fn split_source_word_to_fit(
        probe: &mut ComputedLengthProbe<'_>,
        word: &str,
        max_width_px: f64,
    ) -> Vec<String> {
        let boundaries = word
            .grapheme_indices(true)
            .map(|(offset, _)| offset)
            .chain(std::iter::once(word.len()))
            .collect::<Vec<_>>();
        if boundaries.len() <= 1 {
            return vec![word.to_string()];
        }

        let has_decoded_entities =
            word.contains("&lt;") || word.contains("&gt;") || word.contains("&amp;");
        if probe.has_builtin() && !has_decoded_entities {
            let mut chunks = Vec::new();
            let mut start_index = 0usize;
            while start_index + 1 < boundaries.len() {
                if probe.measurer.cancellation_requested() {
                    return Vec::new();
                }
                probe.reset();
                let mut split_index = start_index + 1;
                let mut previous_end = boundaries[start_index];
                for (end_index, &end) in boundaries.iter().enumerate().skip(start_index + 1) {
                    if probe.measurer.cancellation_requested() {
                        return Vec::new();
                    }
                    probe.push_visible(&word[previous_end..end]);
                    if probe.width_px() <= max_width_px {
                        split_index = end_index;
                        previous_end = end;
                    } else {
                        break;
                    }
                }
                chunks.push(word[boundaries[start_index]..boundaries[split_index]].to_string());
                start_index = split_index;
            }
            return chunks;
        }

        // Opaque/custom measurers retain Mermaid's exact growing-prefix request order. The
        // grapheme boundaries are collected once and output chunks borrow the original word, so
        // the compatibility path no longer recopies/resegments every shrinking tail.
        let mut chunks = Vec::new();
        let mut start_index = 0usize;
        let mut first_tail_already_measured = true;
        while start_index + 1 < boundaries.len() {
            if probe.measurer.cancellation_requested() {
                return Vec::new();
            }
            let start = boundaries[start_index];
            if !first_tail_already_measured && probe.measure_source(&word[start..]) <= max_width_px
            {
                chunks.push(word[start..].to_string());
                break;
            }
            first_tail_already_measured = false;

            let mut split_index = start_index + 1;
            for (end_index, &end) in boundaries.iter().enumerate().skip(start_index + 1) {
                if probe.measurer.cancellation_requested() {
                    return Vec::new();
                }
                if probe.measure_source(&word[start..end]) <= max_width_px {
                    split_index = end_index;
                } else {
                    break;
                }
            }
            chunks.push(word[start..boundaries[split_index]].to_string());
            start_index = split_index;
        }
        chunks
    }

    let Some(max_width_px) = max_width_px.filter(|width| width.is_finite() && *width > 0.0) else {
        if measurer.cancellation_requested() {
            return Vec::new();
        }
        return lines.to_vec();
    };

    let mut wrapped = Vec::new();
    let mut probe = ComputedLengthProbe::new(measurer, style);
    for source_line in lines {
        if measurer.cancellation_requested() {
            return Vec::new();
        }
        if source_line.is_empty() {
            wrapped.push(Vec::new());
            continue;
        }
        probe.reset();
        for (word_index, word) in source_line.iter().enumerate() {
            if measurer.cancellation_requested() {
                return Vec::new();
            }
            probe.push_source_word(word, word_index > 0);
        }
        if probe.width_px() <= max_width_px {
            if measurer.cancellation_requested() {
                return Vec::new();
            }
            wrapped.push(source_line.clone());
            continue;
        }

        probe.reset();
        let mut current = Vec::new();
        let mut word_index = 0usize;
        while let Some(word) = source_line.get(word_index) {
            if measurer.cancellation_requested() {
                return Vec::new();
            }
            let checkpoint = probe.checkpoint();
            probe.push_source_word(word, !current.is_empty());
            if probe.width_px() <= max_width_px {
                if measurer.cancellation_requested() {
                    return Vec::new();
                }
                current.push(word.clone());
                word_index += 1;
                continue;
            }
            probe.restore(checkpoint);
            if !current.is_empty() {
                wrapped.push(std::mem::take(&mut current));
                probe.reset();
                continue;
            }
            if !break_long_words {
                wrapped.push(vec![word.clone()]);
                word_index += 1;
                continue;
            }

            let chunks = split_source_word_to_fit(&mut probe, word, max_width_px);
            if measurer.cancellation_requested() {
                return Vec::new();
            }
            for chunk in chunks {
                wrapped.push(vec![chunk]);
            }
            probe.reset();
            word_index += 1;
        }
        if !current.is_empty() {
            wrapped.push(current);
        }
    }

    if wrapped.is_empty() {
        vec![Vec::new()]
    } else {
        wrapped
    }
}

#[derive(Clone, Copy)]
struct SvgLineBreak {
    /// End of the source consumed at this opportunity, including trailing spaces.
    end: usize,
    visible_end: usize,
    kind: HtmlBreakKind,
}

/// Wraps a single decoded SVG row at the same soft opportunities as HTML labels.
/// The caller projects explicit rows before wrapping. An overwide indivisible segment is
/// allowed to overflow so punctuation and joined graphemes stay attached.
pub(super) fn wrap_svg_line_uax14<'a>(
    measurer: &dyn TextMeasurer,
    style: &TextStyle,
    text: &'a str,
    limit: f64,
) -> Option<Vec<Cow<'a, str>>> {
    let mut checkpoint = || (!measurer.cancellation_requested()).then_some(()).ok_or(());
    checkpoint().ok()?;
    let mut probe = ComputedLengthProbe::new(measurer, style);
    probe.push_visible(text);
    let natural = probe.width_px();
    checkpoint().ok()?;
    if natural <= limit {
        return Some(vec![Cow::Borrowed(text)]);
    }

    let segments = svg_break_segments_with_checkpoints(text, &mut checkpoint).ok()?;
    let mut graphemes = text.grapheme_indices(true).enumerate().peekable();
    let mut breaks = Vec::new();
    let mut grapheme_end = 0;
    let mut end = 0;
    let mut visible_end = 0;
    for segment in segments {
        checkpoint().ok()?;
        end += segment.text.len();
        // Only break at extended grapheme boundaries, including when Unicode versions differ.
        while let Some((index, (start, grapheme))) =
            graphemes.next_if(|(_, (start, grapheme))| *start + grapheme.len() <= end)
        {
            if index.is_multiple_of(64) {
                checkpoint().ok()?;
            }
            grapheme_end = start + grapheme.len();
            if !trim_end_html_collapsible_ascii_whitespace(grapheme).is_empty() {
                visible_end = grapheme_end;
            }
        }
        if grapheme_end == end {
            breaks.push(SvgLineBreak {
                end,
                visible_end,
                kind: segment.end,
            });
        }
    }

    let mut rows = Vec::new();
    let mut start = 0;
    let mut index = 0;
    while index < breaks.len() {
        probe.reset();
        let mut measured_end = start;
        let mut first_break = None;
        let mut fitting = None;
        for (candidate, cut) in breaks.iter().enumerate().skip(index) {
            checkpoint().ok()?;
            if cut.visible_end <= start {
                continue;
            }
            let tail = &text[measured_end..cut.visible_end];
            let (natural, selected) = probe.push_break_candidate(tail, cut.kind)?;
            first_break.get_or_insert(candidate);
            if selected <= limit {
                fitting = Some(candidate);
            }
            if natural > limit {
                fitting = fitting.or(first_break);
                break;
            }
            measured_end = cut.visible_end;
        }
        let Some(chosen) = fitting else { break };
        let cut = breaks[chosen];
        rows.push(html_line_text_with_break(
            &text[start..cut.visible_end],
            cut.kind == HtmlBreakKind::SoftHyphen,
        ));
        start = cut.end;
        index = chosen + 1;
    }
    checkpoint().ok()?;
    if rows.is_empty() {
        rows.push(Cow::Borrowed(text));
    }
    Some(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::{
        DeterministicTextMeasurer, TextMetrics, measurement::TrustedMeasurementQuery,
    };

    #[test]
    fn svg_uax14_uses_first_soft_break_when_visible_hyphen_overflows() {
        struct ComputedLengthOnly<'a>(&'a DeterministicTextMeasurer);

        impl TextMeasurer for ComputedLengthOnly<'_> {
            fn measure(&self, _text: &str, _style: &TextStyle) -> TextMetrics {
                panic!("SVG wrapping must use computed length")
            }

            fn measure_svg_text_computed_length_px(&self, text: &str, style: &TextStyle) -> f64 {
                self.0.measure_svg_text_computed_length_px(text, style)
            }
        }

        let builtin = DeterministicTextMeasurer::default();
        let style = TextStyle::default();
        let natural = builtin.measure_svg_text_computed_length_px("inter\u{00ad}", &style);
        let selected = builtin.measure_svg_text_computed_length_px("inter-", &style);
        assert!(natural < selected);
        for measurer in [&builtin as &dyn TextMeasurer, &ComputedLengthOnly(&builtin)] {
            let rows = wrap_svg_line_uax14(
                measurer,
                &style,
                "inter\u{00ad}nationalization",
                natural.midpoint(selected),
            )
            .unwrap();
            assert_eq!(rows, ["inter-", "nationalization"]);
        }
    }

    #[test]
    fn builtin_svg_word_wrapping_streams_long_grapheme_labels() {
        struct StreamingOnlyMeasurer;

        impl TextMeasurer for StreamingOnlyMeasurer {
            #[allow(private_interfaces)]
            fn begin_svg_text_computed_length(
                &self,
                _: TrustedMeasurementQuery,
                style: &TextStyle,
            ) -> Option<BuiltinSvgComputedLength> {
                Some(BuiltinSvgComputedLength::deterministic(style))
            }

            fn measure(&self, _text: &str, _style: &TextStyle) -> TextMetrics {
                TextMetrics {
                    width: 0.0,
                    height: 10.0,
                    line_count: 1,
                }
            }

            fn measure_svg_text_computed_length_px(&self, _text: &str, _style: &TextStyle) -> f64 {
                panic!("the built-in streaming path must not rescan complete prefixes")
            }
        }

        let word = "a".repeat(4_096);
        let wrapped = flowchart_wrap_svg_source_word_lines(
            &StreamingOnlyMeasurer,
            &[vec![word]],
            &TextStyle::default(),
            Some(1.0),
            true,
        );

        assert_eq!(wrapped.len(), 4_096);
        assert!(wrapped.iter().all(|line| line == &["a".to_string()]));
    }
}
