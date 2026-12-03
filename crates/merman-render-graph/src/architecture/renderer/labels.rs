use super::metrics::{ARCHITECTURE_CREATE_TEXT_DEFAULT_WRAP_WIDTH_PX, extend_bounds};
use merman_render_core::Bounds;
use merman_render_core::entities::decode_mermaid_entities_for_render_text;
use merman_render_core::resources::OperationWorkMeter;
use merman_render_core::text::{
    TextMeasurer, TextStyle, has_builtin_svg_computed_length, svg_computed_length_fits,
    svg_computed_length_split_prefix,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SvgWordType {
    Normal,
    Strong,
    Em,
}

#[derive(Debug, Clone)]
pub struct SvgWord {
    pub content: String,
    pub(crate) word_type: SvgWordType,
}

pub type SvgLine = Vec<SvgWord>;

pub(crate) fn svg_line_plain_text(line: &[SvgWord]) -> String {
    let mut out = String::new();
    for (idx, w) in line.iter().enumerate() {
        if idx > 0 {
            out.push(' ');
        }
        out.push_str(&w.content);
    }
    out
}

fn svg_word_style(
    style: &merman_render_core::text::TextStyle,
    word_type: SvgWordType,
) -> merman_render_core::text::TextStyle {
    let mut word_style = style.clone();
    let (font_weight, font_style) = match word_type {
        SvgWordType::Normal => ("normal", "normal"),
        SvgWordType::Strong => ("bold", "normal"),
        SvgWordType::Em => ("normal", "italic"),
    };
    word_style.font_weight = Some(font_weight.to_string());
    word_style.font_style = Some(font_style.to_string());
    word_style
}

fn svg_word_rendered_text(word: &SvgWord, word_index: usize) -> String {
    if word_index == 0 {
        word.content.clone()
    } else {
        format!(" {}", word.content)
    }
}

fn svg_row_runs(line: &[SvgWord]) -> Vec<(SvgWordType, String)> {
    let mut runs: Vec<(SvgWordType, String)> = Vec::new();
    for (word_index, word) in line.iter().enumerate() {
        if let Some((word_type, text)) = runs.last_mut()
            && *word_type == word.word_type
        {
            text.push(' ');
            text.push_str(&word.content);
        } else {
            runs.push((word.word_type, svg_word_rendered_text(word, word_index)));
        }
    }
    runs
}

pub fn svg_service_title_bounds(
    lines: &[SvgLine],
    measurer: &dyn merman_render_core::text::TextMeasurer,
    style: &merman_render_core::text::TextStyle,
) -> Option<Bounds> {
    if !svg_lines_have_visible_text(lines, style.font_size) {
        return None;
    }
    let mut bounds = None;
    for (row_index, line) in lines.iter().enumerate() {
        if !svg_lines_have_visible_text(std::slice::from_ref(line), style.font_size) {
            continue;
        }
        let runs = svg_row_runs(line);
        let mixed_faces = runs.len() > 1;
        let mut advance = 0.0;
        let mut row_bounds = None;
        for (word_type, text) in runs {
            let run_style = svg_word_style(style, word_type);
            // Scalar probes retain each face. Advances position runs; ink widths do not.
            let run_advance = if mixed_faces {
                measurer.measure_svg_text_computed_length_px(&text, &run_style)
            } else {
                0.0
            };
            let center = advance + run_advance / 2.0;
            let (left, right) = measurer.measure_svg_text_bbox_x(&text, &run_style);
            let height = measurer
                .measure_svg_tspan_text_bbox_height_px(&text, &run_style)
                .max(0.0);
            let top = measurer.measure_svg_create_text_middle_bbox_y_offset_px(&text, &run_style);
            extend_bounds(
                &mut row_bounds,
                Bounds {
                    min_x: center - left,
                    min_y: top,
                    max_x: center + right,
                    max_y: top + height,
                },
            );
            advance += run_advance;
        }
        if let Some(mut row) = row_bounds {
            // Each emitted outer tspan restarts at x=0 and advances by 1.1em per row.
            let row_y = row_index as f64 * style.font_size * 1.1;
            row.min_x -= advance / 2.0;
            row.max_x -= advance / 2.0;
            row.min_y += row_y;
            row.max_y += row_y;
            extend_bounds(&mut bounds, row);
        }
    }
    bounds
}

fn svg_line_formatted_bbox_x_px(
    line: &[SvgWord],
    measurer: &dyn merman_render_core::text::TextMeasurer,
    style: &merman_render_core::text::TextStyle,
) -> (f64, f64) {
    if line.is_empty() {
        return (0.0, 0.0);
    }
    let text = svg_line_plain_text(line);
    let mut measured_style = style.clone();
    // The current operation transports one style. Homogeneous rows can therefore preserve the
    // exact inner-run style; mixed rows still use the correct outer-tspan primitive with the base
    // style until measurement requests can carry structured runs.
    if let Some(word_type) = line.first().map(|word| word.word_type)
        && line.iter().all(|word| word.word_type == word_type)
    {
        measured_style = svg_word_style(style, word_type);
    }
    measurer.measure_svg_text_bbox_x(&text, &measured_style)
}

pub(crate) fn svg_line_formatted_bbox_width_px(
    line: &[SvgWord],
    measurer: &dyn merman_render_core::text::TextMeasurer,
    style: &merman_render_core::text::TextStyle,
) -> f64 {
    let (left, right) = svg_line_formatted_bbox_x_px(line, measurer, style);
    (left + right).max(0.0)
}

pub fn architecture_svg_text_terminal_bounds(
    lines: &[SvgLine],
    anchor_x: f64,
    anchor_y: f64,
    measurer: &dyn merman_render_core::text::TextMeasurer,
    style: &merman_render_core::text::TextStyle,
) -> Bounds {
    architecture_svg_text_terminal_bounds_with_rows(
        lines,
        anchor_x,
        anchor_y,
        measurer,
        style,
        |_| {},
    )
}

/// Measures the start-anchored text and reports its row widths for canonical title paint.
pub fn architecture_svg_text_terminal_bounds_with_rows(
    lines: &[SvgLine],
    anchor_x: f64,
    anchor_y: f64,
    measurer: &dyn merman_render_core::text::TextMeasurer,
    style: &merman_render_core::text::TextStyle,
    mut row_width: impl FnMut(f64),
) -> Bounds {
    if !svg_lines_have_visible_text(lines, style.font_size) {
        return Bounds {
            min_x: anchor_x,
            min_y: anchor_y,
            max_x: anchor_x,
            max_y: anchor_y,
        };
    }
    let mut bounds = None;
    for (index, line) in lines.iter().enumerate() {
        let width = svg_line_formatted_bbox_width_px(line, measurer, style);
        row_width(width);
        if !svg_lines_have_visible_text(std::slice::from_ref(line), style.font_size) {
            continue;
        }
        let baseline = anchor_y + index as f64 * style.font_size * 1.1;
        for (word_type, text) in svg_row_runs(line) {
            let run_style = svg_word_style(style, word_type);
            let top =
                baseline + measurer.measure_svg_create_text_bbox_y_offset_px(&text, &run_style);
            let height = measurer
                .measure_svg_tspan_text_bbox_height_px(&text, &run_style)
                .max(0.0);
            extend_bounds(
                &mut bounds,
                Bounds {
                    min_x: anchor_x,
                    min_y: top,
                    max_x: anchor_x + width,
                    max_y: top + height,
                },
            );
        }
    }
    bounds.unwrap_or(Bounds {
        min_x: anchor_x,
        min_y: anchor_y,
        max_x: anchor_x,
        max_y: anchor_y,
    })
}

#[cfg(any(test, feature = "layout-shoal"))]
pub fn wrap_svg_words_to_lines(
    text: &str,
    max_width_px: f64,
    measurer: &dyn merman_render_core::text::TextMeasurer,
    style: &merman_render_core::text::TextStyle,
) -> Vec<SvgLine> {
    match wrap_svg_words_to_lines_with_charge(text, max_width_px, measurer, style, |_| {
        Ok::<_, std::convert::Infallible>(())
    }) {
        Ok(lines) => lines,
        Err(error) => match error {},
    }
}

pub(super) fn wrap_svg_words_to_lines_controlled(
    text: &str,
    max_width_px: f64,
    measurer: &dyn TextMeasurer,
    style: &TextStyle,
    work: &OperationWorkMeter,
) -> merman_render_core::Result<Vec<SvgLine>> {
    wrap_svg_words_to_lines_with_charge(text, max_width_px, measurer, style, |units| {
        work.charge_emit_work(units)?;
        Ok(())
    })
}

/// Wraps Mermaid SVG Markdown words while charging source scans and complete width probes.
pub fn wrap_svg_words_to_lines_with_charge<E, Charge: FnMut(usize) -> Result<(), E>>(
    text: &str,
    max_width_px: f64,
    measurer: &dyn TextMeasurer,
    style: &TextStyle,
    mut charge: Charge,
) -> Result<Vec<SvgLine>, E> {
    // Mirrors Mermaid `createText(..., { useHtmlLabels: false, width })` behavior for SVG text
    // labels:
    // - tokenization matches `markdownToLines(...)`:
    //   - Markdown parsed (strong/em) into per-word style tags
    //   - inline HTML is kept as an atomic "word" (even if it contains spaces)
    //   - plain text splits on ASCII space and drops empties
    // - long tokens are split by character when they do not fit (via `splitWordToFitWidth`)
    // - lines are greedily constructed and then split further as needed (`splitLineToFitWidth`)
    //
    // References (Mermaid@11.16.0):
    // - `packages/mermaid/src/rendering-util/createText.ts`
    // - `packages/mermaid/src/rendering-util/splitText.ts`
    // - `packages/mermaid/src/rendering-util/handle-markdown-text.ts`
    let max_width_px = if max_width_px.is_finite() && max_width_px > 0.0 {
        max_width_px
    } else {
        ARCHITECTURE_CREATE_TEXT_DEFAULT_WRAP_WIDTH_PX
    };

    let additive = has_builtin_svg_computed_length(measurer, style);
    let word_width = |word: &SvgWord, first: bool, charge: &mut Charge| -> Result<f64, E> {
        if style.font_size == 0.0 {
            return Ok(0.0);
        }
        charge(
            word.content
                .len()
                .saturating_add(usize::from(!first))
                .max(1),
        )?;
        let text = if first {
            std::borrow::Cow::Borrowed(word.content.as_str())
        } else {
            std::borrow::Cow::Owned(svg_word_rendered_text(word, 1))
        };
        let width = measurer
            .measure_svg_text_computed_length_px(&text, &svg_word_style(style, word.word_type));
        charge(0)?;
        Ok(width)
    };
    let line_fits =
        |line: &[SvgWord], next: Option<&SvgWord>, charge: &mut Charge| -> Result<bool, E> {
            if let ([word], None) = (line, next)
                && style.font_size != 0.0
            {
                return svg_computed_length_fits(
                    &word.content,
                    measurer,
                    &svg_word_style(style, word.word_type),
                    max_width_px,
                    charge,
                );
            }
            let mut width = 0.0;
            for (index, word) in line.iter().chain(next).enumerate() {
                width += word_width(word, index == 0, charge)?;
            }
            charge(0)?;
            Ok(width <= max_width_px)
        };

    charge(text.len())?;
    let mut out = Vec::new();
    for line in parse_svg_word_lines(text) {
        if line_fits(&line, None, &mut charge)? {
            out.push(line);
            continue;
        }
        let mut current = Vec::new();
        let mut current_width = 0.0;
        for word in line {
            if !current.is_empty() {
                let fits = if additive {
                    current_width += word_width(&word, false, &mut charge)?;
                    current_width <= max_width_px
                } else {
                    line_fits(&current, Some(&word), &mut charge)?
                };
                if fits {
                    current.push(word);
                    continue;
                }
                out.push(std::mem::take(&mut current));
            }
            let word_style = svg_word_style(style, word.word_type);
            let mut start = 0;
            while start < word.content.len() {
                let tail = &word.content[start..];
                if svg_computed_length_fits(tail, measurer, &word_style, max_width_px, &mut charge)?
                {
                    let first = if start == 0 {
                        word
                    } else {
                        SvgWord {
                            content: tail.to_owned(),
                            word_type: word.word_type,
                        }
                    };
                    if additive {
                        current_width = word_width(&first, true, &mut charge)?;
                    }
                    current.push(first);
                    break;
                }

                let cut = svg_computed_length_split_prefix(
                    tail,
                    measurer,
                    &word_style,
                    max_width_px,
                    &mut charge,
                )?;
                out.push(vec![SvgWord {
                    content: tail[..cut].to_owned(),
                    word_type: word.word_type,
                }]);
                start += cut;
            }
        }
        if !current.is_empty() {
            out.push(current);
        }
    }

    charge(0)?;
    Ok(if out.is_empty() {
        vec![Vec::new()]
    } else {
        out
    })
}

fn parse_svg_word_lines(text: &str) -> Vec<SvgLine> {
    fn preprocess_svg_markdown(text: &str) -> String {
        // Mermaid preprocesses markdown before lexing:
        // - replace `<br/>` with `\n`
        // - collapse multiple newlines
        // - dedent leading indentation
        //
        // We reuse our `<br>` normalization and trailing-empty trimming for determinism.
        let joined =
            merman_render_core::text::DeterministicTextMeasurer::normalized_text_lines(text)
                .join("\n");

        // Collapse multiple newlines to one (equivalent to `/\n{2,}/g -> "\n"`).
        let mut collapsed = String::with_capacity(joined.len());
        let mut prev_nl = false;
        for ch in joined.chars() {
            if ch == '\n' {
                if prev_nl {
                    continue;
                }
                prev_nl = true;
                collapsed.push('\n');
            } else {
                prev_nl = false;
                collapsed.push(ch);
            }
        }

        let lines = collapsed
            .split('\n')
            .map(|s| s.to_string())
            .collect::<Vec<_>>();
        let min_indent = lines
            .iter()
            .filter(|l| !l.trim().is_empty())
            .map(|l| l.chars().take_while(|c| *c == ' ' || *c == '\t').count())
            .min()
            .unwrap_or(0);
        if min_indent == 0 {
            return lines.join("\n");
        }
        lines
            .into_iter()
            .map(|l| l.chars().skip(min_indent).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    let decoded = decode_mermaid_entities_for_render_text(text);
    let plain = decoded.as_bytes();
    if plain.first().is_some_and(u8::is_ascii_alphanumeric)
        && plain.last().is_some_and(u8::is_ascii_alphanumeric)
        && plain
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || *byte == b' ')
    {
        return vec![
            decoded
                .split(' ')
                .filter(|word| !word.is_empty())
                .map(|word| SvgWord {
                    content: word.to_owned(),
                    word_type: SvgWordType::Normal,
                })
                .collect(),
        ];
    }
    let preprocessed = preprocess_svg_markdown(decoded.as_ref());

    let mut parsed_lines: Vec<SvgLine> = vec![Vec::new()];
    let mut current_line: usize = 0;
    let mut strong_depth: usize = 0;
    let mut em_depth: usize = 0;

    let parser = pulldown_cmark::Parser::new_ext(
        preprocessed.as_str(),
        pulldown_cmark::Options::ENABLE_TABLES
            | pulldown_cmark::Options::ENABLE_STRIKETHROUGH
            | pulldown_cmark::Options::ENABLE_TASKLISTS,
    );

    for ev in parser {
        match ev {
            pulldown_cmark::Event::Start(pulldown_cmark::Tag::Strong) => {
                strong_depth += 1;
            }
            pulldown_cmark::Event::Start(pulldown_cmark::Tag::Emphasis) => {
                em_depth += 1;
            }
            pulldown_cmark::Event::End(pulldown_cmark::TagEnd::Strong) => {
                strong_depth = strong_depth.saturating_sub(1);
            }
            pulldown_cmark::Event::End(pulldown_cmark::TagEnd::Emphasis) => {
                em_depth = em_depth.saturating_sub(1);
            }
            pulldown_cmark::Event::Text(t) | pulldown_cmark::Event::Code(t) => {
                let word_type = if strong_depth > 0 {
                    SvgWordType::Strong
                } else if em_depth > 0 {
                    SvgWordType::Em
                } else {
                    SvgWordType::Normal
                };

                let parts = t.split('\n').collect::<Vec<_>>();
                for (idx, part) in parts.iter().enumerate() {
                    if idx != 0 {
                        current_line += 1;
                        parsed_lines.push(Vec::new());
                    }
                    for word in part.split(' ') {
                        let word = word.replace("&#39;", "'");
                        if !word.is_empty() {
                            parsed_lines[current_line].push(SvgWord {
                                content: word,
                                word_type,
                            });
                        }
                    }
                }
            }
            pulldown_cmark::Event::Html(t) => {
                // Mermaid `markdownToLines` keeps HTML as an atomic word (no whitespace split).
                parsed_lines[current_line].push(SvgWord {
                    content: t.to_string(),
                    word_type: SvgWordType::Normal,
                });
            }
            pulldown_cmark::Event::SoftBreak | pulldown_cmark::Event::HardBreak => {
                current_line += 1;
                parsed_lines.push(Vec::new());
            }
            _ => {}
        }
    }

    parsed_lines
}

fn svg_lines_have_visible_words(lines: &[SvgLine]) -> bool {
    lines.iter().flatten().any(|word| {
        !merman_render_core::text::trim_html_collapsible_ascii_whitespace(&word.content).is_empty()
    })
}

pub fn svg_lines_have_visible_text(lines: &[SvgLine], font_size_px: f64) -> bool {
    font_size_px > 0.0 && svg_lines_have_visible_words(lines)
}
