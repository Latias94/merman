//! SVG source-word wrapping with private streaming probes.

use super::html_wrap::html_line_text_with_break;
#[cfg(feature = "svg-parse")]
use super::inline_html::{MermaidMarkdownWordType, svg_markdown_word_style};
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

/// Tests a preserved SVG text run against a width without scanning its entire tail when the
/// built-in additive width of a complete grapheme prefix already exceeds the limit.
pub fn svg_computed_length_fits<E>(
    text: &str,
    measurer: &dyn TextMeasurer,
    style: &TextStyle,
    width: f64,
    mut charge: impl FnMut(usize) -> Result<(), E>,
) -> Result<bool, E> {
    if let Some(mut builtin) = preserved_svg_length_probe(measurer, style) {
        return builtin_word_fits(text, &mut builtin, width, &mut charge);
    }
    charge(text.len().max(1))?;
    let fits = measurer.measure_svg_text_computed_length_px(text, style) <= width;
    charge(0)?;
    Ok(fits)
}

fn builtin_word_fits<E>(
    text: &str,
    builtin: &mut BuiltinSvgComputedLength,
    width: f64,
    charge: &mut impl FnMut(usize) -> Result<(), E>,
) -> Result<bool, E> {
    let fits = if builtin.borrowed_prefix_exceeds(text, width, charge)? {
        false
    } else {
        builtin_grapheme_prefix(text, builtin, width, charge)?.0 == text.len()
    };
    charge(0)?;
    Ok(fits)
}

/// Returns the longest fitting character prefix before the first overflow, consuming at least
/// one character for a nonempty word. Opaque measurers receive each original prefix probe.
pub fn svg_computed_length_split_prefix<E>(
    word: &str,
    measurer: &dyn TextMeasurer,
    style: &TextStyle,
    width: f64,
    mut charge: impl FnMut(usize) -> Result<(), E>,
) -> Result<usize, E> {
    let mut builtin = preserved_svg_length_probe(measurer, style);
    let mut cut = 0;
    for (start, character) in word.char_indices() {
        let end = start + character.len_utf8();
        let length = if let Some(builtin) = &mut builtin {
            push_metered_svg_length(builtin, &word[start..end], &mut charge)?
        } else {
            charge(end)?;
            let length = measurer.measure_svg_text_computed_length_px(&word[..end], style);
            charge(0)?;
            length
        };
        if length <= width {
            cut = end;
        } else {
            return Ok(if cut == 0 { end } else { cut });
        }
    }
    Ok(cut)
}

fn push_metered_svg_length<E>(
    builtin: &mut BuiltinSvgComputedLength,
    text: &str,
    charge: &mut (impl FnMut(usize) -> Result<(), E> + ?Sized),
) -> Result<f64, E> {
    charge(text.len())?;
    builtin.push_text(text);
    charge(builtin.pending_width_work())?;
    Ok(builtin.raw_width_px())
}

fn builtin_grapheme_prefix<E>(
    text: &str,
    builtin: &mut BuiltinSvgComputedLength,
    width: f64,
    charge: &mut impl FnMut(usize) -> Result<(), E>,
) -> Result<(usize, usize), E> {
    let mut fitting = 0;
    for (start, grapheme) in text.grapheme_indices(true) {
        let end = start + grapheme.len();
        if push_metered_svg_length(builtin, grapheme, charge)? > width {
            return Ok((fitting, end));
        }
        fitting = end;
    }
    Ok((fitting, fitting))
}

fn preserved_svg_length_probe(
    measurer: &dyn TextMeasurer,
    style: &TextStyle,
) -> Option<BuiltinSvgComputedLength> {
    if !style.font_size.is_finite() {
        return None;
    }
    measurer.begin_svg_text_computed_length(TRUSTED_MEASUREMENT, style)
}

/// Whether computed-length measurement can use additive built-in glyph advances.
pub fn has_builtin_svg_computed_length(measurer: &dyn TextMeasurer, style: &TextStyle) -> bool {
    preserved_svg_length_probe(measurer, style).is_some()
}

/// Wraps plain Class labels using the source spelling and Mermaid's character split rule.
pub fn wrap_class_svg_plain_text(
    text: &str,
    measurer: &dyn TextMeasurer,
    style: &TextStyle,
    width: f64,
    mut charge: impl FnMut(usize) -> crate::Result<()>,
) -> crate::Result<String> {
    charge(text.len())?;
    let mut builtin = preserved_svg_length_probe(measurer, style);
    let probe_host = |candidate: &str, charge: &mut dyn FnMut(usize) -> crate::Result<()>| {
        charge(candidate.len().max(1))?;
        let width = measurer.measure_svg_text_computed_length_px(candidate, style);
        charge(0)?;
        Ok::<_, crate::Error>(width)
    };
    let mut lines = Vec::new();
    let mut cur = String::new();
    for line in super::DeterministicTextMeasurer::normalized_text_lines(text) {
        let mut measured_len = 0;
        let mut visible_len = 0;
        for token in super::DeterministicTextMeasurer::split_line_to_words(&line) {
            let mut whitespace_probe = None;
            let mut token = token.as_str();
            let mut trimmed_token_len = token.trim_end().len();
            while !token.is_empty() {
                if cur.is_empty() && token == " " {
                    break;
                }
                let prev_len = cur.len();
                let candidate_len = if trimmed_token_len == 0 {
                    visible_len
                } else {
                    prev_len + trimmed_token_len
                };
                let fits = if let Some(probe) = &mut builtin {
                    if visible_len == 0 && trimmed_token_len != 0 {
                        if whitespace_probe.is_none() {
                            probe.reset();
                            push_metered_svg_length(probe, &cur, &mut charge)?;
                            whitespace_probe = Some(probe.clone());
                        } else if let Some(prefix) = &whitespace_probe {
                            probe.clone_from(prefix);
                        }
                        builtin_word_fits(&token[..trimmed_token_len], probe, width, &mut charge)?
                    } else {
                        if measured_len == 0 {
                            probe.reset();
                        }
                        let prefix_end = candidate_len.min(prev_len);
                        let prefix = &cur[measured_len..prefix_end];
                        charge(prefix.len())?;
                        probe.push_text(prefix);
                        let length = push_metered_svg_length(
                            probe,
                            &token[..trimmed_token_len],
                            &mut charge,
                        )?;
                        charge(0)?;
                        length <= width
                    }
                } else {
                    cur.push_str(token);
                    probe_host(&cur[..candidate_len], &mut charge)? <= width
                };
                if fits {
                    if builtin.is_some() {
                        cur.push_str(token);
                    }
                    visible_len = candidate_len;
                    measured_len = candidate_len;
                    break;
                }
                cur.truncate(prev_len);
                measured_len = 0;
                if visible_len != 0 {
                    lines.push(cur[..visible_len].to_owned());
                    cur.clear();
                    visible_len = 0;
                    continue;
                }
                if token == " " {
                    break;
                }
                let mut cut = token.chars().next().map_or(0, char::len_utf8);
                let mut measured_cut = 0;
                if let Some(probe) = &mut builtin {
                    probe.reset();
                }
                for (end, _) in token.char_indices().skip(1) {
                    let length = if let Some(probe) = &mut builtin {
                        push_metered_svg_length(probe, &token[measured_cut..end], &mut charge)?
                    } else {
                        probe_host(&token[..end], &mut charge)?
                    };
                    if length > width {
                        break;
                    }
                    cut = end;
                    measured_cut = end;
                }
                charge(0)?;
                lines.push(token[..cut].to_owned());
                token = &token[cut..];
                trimmed_token_len = trimmed_token_len.saturating_sub(cut);
            }
        }
        if visible_len != 0 {
            lines.push(cur[..visible_len].to_owned());
        }
        cur.clear();
    }
    Ok(if lines.len() <= 1 {
        text.to_owned()
    } else {
        lines.join("\n")
    })
}

#[cfg(feature = "svg-parse")]
type MarkdownWord = (String, MermaidMarkdownWordType);

/// Wraps an already-decoded Class type label whose SVG runs are all normal text.
#[cfg(feature = "svg-parse")]
pub fn wrap_class_svg_type_lines(
    measurer: &dyn TextMeasurer,
    parsed: &[Vec<MarkdownWord>],
    style: &TextStyle,
    width: Option<f64>,
    mut charge: impl FnMut(usize) -> crate::Result<()>,
) -> crate::Result<Vec<Vec<MarkdownWord>>> {
    let Some(width) = width.filter(|width| width.is_finite() && *width > 0.0) else {
        charge(0)?;
        return Ok(parsed.to_vec());
    };
    let kind = MermaidMarkdownWordType::Normal;
    let style = svg_markdown_word_style(style, kind);
    let mut builtin = preserved_svg_length_probe(measurer, &style);
    let measure_host = |text: &str, charge: &mut dyn FnMut(usize) -> crate::Result<()>| {
        charge(text.len().max(1))?;
        let length = if text.is_empty() {
            0.0
        } else {
            measurer.measure_svg_text_computed_length_px(text, &style)
        };
        charge(0)?;
        Ok::<_, crate::Error>(length)
    };
    let mut out = Vec::new();
    let mut visible = String::new();
    for line in parsed {
        charge(1)?;
        if line.is_empty() {
            out.push(Vec::new());
            continue;
        }
        visible.clear();
        if let Some(probe) = &mut builtin {
            probe.reset();
        }
        let mut current = Vec::new();
        for (word, word_kind) in line {
            debug_assert_eq!(*word_kind, kind);
            let mut tail = word.as_str();
            loop {
                if !current.is_empty() {
                    let candidate_width = if let Some(probe) = &mut builtin {
                        charge(1)?;
                        probe.push_text(" ");
                        push_metered_svg_length(probe, tail, &mut charge)?
                    } else {
                        charge(tail.len().saturating_add(1))?;
                        visible.push(' ');
                        visible.push_str(tail);
                        measure_host(&visible, &mut charge)?
                    };
                    if candidate_width <= width {
                        current.push((tail.to_owned(), kind));
                        break;
                    }
                    out.push(std::mem::take(&mut current));
                }

                let cut = if let Some(probe) = &mut builtin {
                    probe.reset();
                    let (fitting, overflow) =
                        builtin_grapheme_prefix(tail, probe, width, &mut charge)?;
                    if fitting == tail.len() {
                        current.push((tail.to_owned(), kind));
                        break;
                    }
                    if fitting == 0 { overflow } else { fitting }
                } else {
                    if measure_host(tail, &mut charge)? <= width {
                        visible.clear();
                        visible.push_str(tail);
                        current.push((tail.to_owned(), kind));
                        break;
                    }
                    if measure_host(tail, &mut charge)? <= width {
                        out.push(vec![(tail.to_owned(), kind)]);
                        break;
                    }
                    let mut cut = 0;
                    for (start, grapheme) in tail.grapheme_indices(true) {
                        let end = start + grapheme.len();
                        let length = measure_host(&tail[..end], &mut charge)?;
                        if !length.is_finite() || length > width {
                            if cut == 0 {
                                cut = end;
                            }
                            break;
                        }
                        cut = end;
                    }
                    cut
                };
                out.push(vec![(tail[..cut].to_owned(), kind)]);
                tail = &tail[cut..];
                if tail.is_empty() {
                    break;
                }
            }
        }
        if !current.is_empty() {
            out.push(current);
        }
    }
    charge(0)?;
    if out.is_empty() {
        out.push(Vec::new());
    }
    Ok(out)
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

pub(super) enum SvgWrappedLine<'a> {
    Unchanged,
    Split(Vec<Cow<'a, str>>),
}

/// Wraps a single decoded SVG row at the same soft opportunities as HTML labels.
/// The caller projects explicit rows before wrapping. An overwide indivisible segment is
/// allowed to overflow so punctuation and joined graphemes stay attached.
pub(super) fn wrap_svg_line_uax14<'a>(
    measurer: &dyn TextMeasurer,
    style: &TextStyle,
    text: &'a str,
    limit: f64,
) -> Option<SvgWrappedLine<'a>> {
    let mut checkpoint = || (!measurer.cancellation_requested()).then_some(()).ok_or(());
    checkpoint().ok()?;
    let mut probe = ComputedLengthProbe::new(measurer, style);
    let natural = if let Some(computation) = &probe.builtin {
        computation.complete_width_px(text)
    } else {
        measurer.measure_svg_text_computed_length_px(text, style)
    };
    checkpoint().ok()?;
    if natural <= limit {
        return Some(SvgWrappedLine::Unchanged);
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
    Some(
        if rows.is_empty() || matches!(rows.as_slice(), [line] if line == text) {
            SvgWrappedLine::Unchanged
        } else {
            SvgWrappedLine::Split(rows)
        },
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn class_plain_svg_wrapping_preserves_rows_and_scales_with_title_length() {
        use super::{TextMeasurer, TextStyle, wrap_class_svg_plain_text};
        use crate::text::DeterministicTextMeasurer;

        let measurer = DeterministicTextMeasurer::default();
        let style = TextStyle::default();
        let width = measurer.measure_svg_text_computed_length_px("One two", &style);
        let wrapped = wrap_class_svg_plain_text(
            "One two three<br>One two three",
            &measurer,
            &style,
            width,
            |_| Ok(()),
        )
        .unwrap();
        assert_eq!(wrapped, "One two\nthree\nOne two\nthree");

        let run = |words: usize| {
            let title = vec!["Title"; words].join(" ");
            let width = measurer.measure_svg_text_computed_length_px(&title, &style) + 50.0;
            let mut bytes = 0;
            let wrapped = wrap_class_svg_plain_text(&title, &measurer, &style, width, |units| {
                bytes += units;
                Ok(())
            })
            .unwrap();
            assert_eq!(wrapped, title);
            assert!(bytes <= 6 * title.len());
            bytes
        };
        assert!(run(800) <= 2 * run(400) + 16);
    }

    use super::*;
    use crate::text::{
        DeterministicTextMeasurer, TextMetrics, measurement::TrustedMeasurementQuery,
    };

    #[derive(Default)]
    struct OpaqueLength {
        builtin: DeterministicTextMeasurer,
        calls: std::cell::RefCell<Vec<String>>,
    }

    impl TextMeasurer for OpaqueLength {
        fn measure(&self, text: &str, style: &TextStyle) -> TextMetrics {
            self.builtin.measure(text, style)
        }

        fn measure_svg_text_computed_length_px(&self, text: &str, style: &TextStyle) -> f64 {
            self.calls.borrow_mut().push(text.to_owned());
            self.builtin
                .measure_svg_text_computed_length_px(text, style)
        }
    }

    #[test]
    fn scalar_split_charges_combining_cluster_rescans_before_probing() {
        let measurer = DeterministicTextMeasurer::default();
        let style = TextStyle::default();
        let width = measurer.measure_svg_text_computed_length_px("a", &style);
        let short = format!("a{}W", "\u{0301}".repeat(48));
        for limit in [width, width / 2.0] {
            let expected = if limit == width { short.len() - 1 } else { 1 };
            assert_eq!(
                svg_computed_length_split_prefix(
                    &short,
                    &measurer,
                    &style,
                    limit,
                    |_| Ok::<_, ()>(())
                ),
                Ok(expected)
            );
        }

        let long = format!("a{}W", "\u{0301}".repeat(8192));
        let mut used = 0;
        assert_eq!(
            svg_computed_length_split_prefix(&long, &measurer, &style, width, |units| {
                used += units;
                (used <= 32_768).then_some(()).ok_or("width probe budget")
            }),
            Err("width probe budget")
        );
    }

    #[test]
    fn class_plain_svg_splits_borrowed_tails_and_preserves_host_probes() {
        let opaque = OpaqueLength::default();
        let style = TextStyle::default();
        let width = opaque
            .builtin
            .measure_svg_text_computed_length_px("a", &style);
        assert_eq!(
            wrap_class_svg_plain_text("abc", &opaque, &style, width, |_| Ok(())).unwrap(),
            "a\nb\nc"
        );
        assert_eq!(*opaque.calls.borrow(), ["abc", "a", "ab", "bc", "b", "c"]);

        let run = |size| {
            let word = "a".repeat(size);
            let mut used = 0;
            let wrapped =
                wrap_class_svg_plain_text(&word, &opaque.builtin, &style, width, |units| {
                    used += units;
                    Ok(())
                })
                .unwrap();
            assert_eq!(wrapped.lines().count(), size);
            assert!(wrapped.lines().all(|line| line == "a"));
            assert!(used <= 20 * size);
            used
        };
        assert!(run(4096) <= 2 * run(2048) + 32);
    }

    #[test]
    fn class_plain_svg_borrows_long_tails_after_whitespace() {
        let opaque = OpaqueLength::default();
        let style = TextStyle::default();
        let width = opaque
            .builtin
            .measure_svg_text_computed_length_px("a", &style);
        let expected =
            wrap_class_svg_plain_text("\t abc", &opaque, &style, width, |_| Ok(())).unwrap();
        assert_eq!(expected, "a\nb\nc");
        assert_eq!(
            *opaque.calls.borrow(),
            ["", "", "\t abc", "a", "ab", "\t bc", "b", "\t c"]
        );
        assert_eq!(
            wrap_class_svg_plain_text("\t abc", &opaque.builtin, &style, width, |_| Ok(()))
                .unwrap(),
            expected
        );

        let wider = opaque
            .builtin
            .measure_svg_text_computed_length_px("\t a", &style);
        assert_eq!(
            wrap_class_svg_plain_text("\t aaaa", &opaque.builtin, &style, wider, |_| Ok(()))
                .unwrap(),
            "aaa\n\t a"
        );

        let run = |size| {
            let text = format!("\t {}", "a".repeat(size));
            let mut work = 0;
            let wrapped =
                wrap_class_svg_plain_text(&text, &opaque.builtin, &style, width, |units| {
                    work += units;
                    assert!(work <= 20 * text.len());
                    Ok(())
                })
                .unwrap();
            assert_eq!(wrapped.lines().count(), size);
            assert!(wrapped.lines().all(|line| line == "a"));
            work
        };
        assert!(run(4096) <= 2 * run(2048) + 32);
    }

    #[test]
    fn class_plain_svg_forces_scalar_progress_inside_one_hangul_grapheme() {
        let measurer = DeterministicTextMeasurer::default();
        let style = TextStyle::default();
        let jamo = "\u{1100}";
        let width = measurer.measure_svg_text_computed_length_px(jamo, &style) / 2.0;
        let run = |count| {
            let text = jamo.repeat(count);
            assert_eq!(text.graphemes(true).count(), 1);
            let mut work = 0;
            let wrapped = wrap_class_svg_plain_text(&text, &measurer, &style, width, |units| {
                work += units;
                assert!(work <= 8 * text.len());
                Ok(())
            })
            .unwrap();
            assert_eq!(wrapped.lines().count(), count);
            assert!(wrapped.lines().all(|line| line == jamo));
            work
        };
        assert!(run(4096) <= 2 * run(2048) + 32);
    }

    #[cfg(feature = "svg-parse")]
    #[test]
    fn class_type_svg_wrap_preserves_decoded_graphemes_and_probe_order() {
        use crate::text::{WrapMode, inline_html::SvgTextEntityMode, wrap_markdown_word_lines};

        let kind = MermaidMarkdownWordType::Normal;
        let parsed = [vec![
            ("Vec<a\u{0301}👩‍💻>".to_owned(), kind),
            ("&lt;".to_owned(), kind),
        ]];
        let reference = OpaqueLength::default();
        let opaque = OpaqueLength::default();
        let style = TextStyle::default();
        let width = Some(13.0);
        let expected = wrap_markdown_word_lines(
            &reference,
            &parsed,
            &style,
            width,
            WrapMode::SvgLike,
            true,
            SvgTextEntityMode::DecodedModel,
        );
        let mut host_work = 0;
        assert_eq!(
            wrap_class_svg_type_lines(&opaque, &parsed, &style, width, |units| {
                host_work += units;
                Ok(())
            })
            .unwrap(),
            expected
        );
        assert_eq!(*opaque.calls.borrow(), *reference.calls.borrow());
        assert!(host_work >= opaque.calls.borrow().iter().map(String::len).sum::<usize>());
        assert_eq!(
            wrap_class_svg_type_lines(&opaque.builtin, &parsed, &style, width, |_| Ok(())).unwrap(),
            expected
        );

        let run = |count| {
            let words = vec![("Type".to_owned(), kind); count];
            let mut work = 0;
            let lines =
                wrap_class_svg_type_lines(&opaque.builtin, &[words], &style, Some(1e5), |units| {
                    work += units;
                    Ok(())
                })
                .unwrap();
            assert_eq!(lines[0].len(), count);
            work
        };
        assert!(run(800) <= 2 * run(400) + 16);
    }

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
            assert!(
                matches!(rows, SvgWrappedLine::Split(rows) if rows == ["inter-", "nationalization"])
            );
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
