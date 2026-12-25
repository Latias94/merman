//! Shared Mermaid `createText` SVG label emission.

use crate::number_format::canonical_number;
use crate::svg_output::SvgOutput;
#[cfg(feature = "markdown-labels")]
use crate::text::inline_html::MermaidMarkdownWordType;
use crate::text::inline_html::SvgTextEntityMode;
use crate::xml::{escape_attr_display, escape_xml_into, escape_xml_serialized_text_into};

#[cfg(feature = "markdown-labels")]
#[derive(Clone, Copy)]
pub struct SvgTextFirstRowStyle<'a> {
    pub style: &'a str,
    pub first_row_start: bool,
}

fn write_svg_text_inner_word(
    out: &mut impl SvgOutput,
    word_index: usize,
    word: &str,
    entity_mode: SvgTextEntityMode,
    reset_font_style: bool,
    font_weight: Option<u16>,
) {
    out.push_str("<tspan");
    if reset_font_style {
        out.push_str(r#" font-style="normal""#);
    }
    out.push_str(r#" class="text-inner-tspan""#);
    if let Some(weight) = font_weight {
        let _ = write!(out, r#" font-weight="{weight}""#);
    } else if reset_font_style {
        out.push_str(r#" font-weight="normal""#);
    }
    out.push('>');
    if word_index > 0 {
        out.push(' ');
    }
    write_svg_text_word(out, word, entity_mode);
    out.push_str("</tspan>");
}

pub fn write_svg_text_centered(out: &mut impl SvgOutput, text: &str, include_style: bool) {
    write_svg_text_impl(
        out,
        text,
        include_style.then_some(""),
        true,
        true,
        SvgTextEntityMode::DecodedModel,
    );
}

pub fn write_svg_text_centered_with_style<'a>(
    out: &mut impl SvgOutput,
    text: &str,
    style: &'a str,
) -> Option<&'a str> {
    write_svg_text_impl(
        out,
        text,
        Some(style),
        true,
        true,
        SvgTextEntityMode::DecodedModel,
    )
}

pub fn write_svg_text_centered_from_create_text_source(
    out: &mut impl SvgOutput,
    text: &str,
    include_style: bool,
) {
    write_svg_text_impl(
        out,
        text,
        include_style.then_some(""),
        true,
        true,
        SvgTextEntityMode::CreateTextSource,
    );
}

pub fn write_svg_text_source_word_lines(
    out: &mut impl SvgOutput,
    lines: &[Vec<String>],
    include_style: bool,
    center_text: bool,
) {
    write_svg_text_source_word_lines_impl(
        out,
        lines,
        include_style.then_some(""),
        center_text,
        None,
        None,
    );
}

pub fn write_svg_text_source_word_lines_with_style(
    out: &mut impl SvgOutput,
    lines: &[Vec<String>],
    style: &str,
    center_text: bool,
    font_weight: Option<u16>,
) {
    write_svg_text_source_word_lines_impl(out, lines, Some(style), center_text, font_weight, None);
}

/// Emits a single unwrapped plain ASCII SVG label line without materializing `Vec<Vec<String>>`.
#[doc(hidden)]
pub fn write_svg_text_plain_single_line(
    out: &mut impl SvgOutput,
    line: &str,
    style: Option<&str>,
    center_text: bool,
    font_weight: Option<u16>,
) {
    open_svg_text(out, style, center_text, None);
    open_tspan(
        out,
        0,
        center_text,
        true,
        SVG_SOURCE_WORD_LINE_HEIGHT_EM,
        false,
    );
    for (word_index, word) in line.split(' ').enumerate() {
        write_svg_text_inner_word(
            out,
            word_index,
            word,
            SvgTextEntityMode::CreateTextSource,
            true,
            font_weight,
        );
    }
    out.push_str("</tspan></text>");
}

pub fn write_measured_svg_title(
    out: &mut impl SvgOutput,
    lines: &[Vec<String>],
    style: &str,
    font_weight: Option<u16>,
    width: f64,
) {
    let length = measured_svg_title_length(lines, width);
    write_svg_text_source_word_lines_impl(out, lines, Some(style), false, font_weight, length);
}

pub fn measured_svg_title_length(lines: &[Vec<String>], width: f64) -> Option<f64> {
    (matches!(lines, [words] if !words.is_empty()) && width.is_finite() && width > 0.0)
        .then_some(width)
}

/// Vertical separation between Mermaid's literal SVG label rows, in em.
pub const SVG_SOURCE_WORD_LINE_HEIGHT_EM: f64 = 1.1;

fn write_svg_text_source_word_lines_impl(
    out: &mut impl SvgOutput,
    lines: &[Vec<String>],
    style: Option<&str>,
    center_text: bool,
    font_weight: Option<u16>,
    text_length: Option<f64>,
) {
    open_svg_text(out, style, center_text, text_length);

    if lines.len() == 1 && lines[0].is_empty() {
        write_empty_tspan(out, center_text, true, SVG_SOURCE_WORD_LINE_HEIGHT_EM);
        out.push_str("</text>");
        return;
    }

    for (line_index, words) in lines.iter().enumerate() {
        open_tspan(
            out,
            line_index,
            center_text,
            true,
            SVG_SOURCE_WORD_LINE_HEIGHT_EM,
            false,
        );
        for (word_index, word) in words.iter().enumerate() {
            write_svg_text_inner_word(
                out,
                word_index,
                word,
                SvgTextEntityMode::CreateTextSource,
                true,
                font_weight,
            );
        }
        out.push_str("</tspan>");
    }

    out.push_str("</text>");
}

/// Returns only the style attribute accepted by the output sink.
/// Final document checkpoints still own failures in subsequent writes.
pub fn write_style_attribute<'a>(
    out: &mut impl SvgOutput,
    style: Option<&'a str>,
) -> Option<&'a str> {
    let style = style?;
    write!(out, r#" style="{}""#, escape_attr_display(style))
        .ok()
        .map(|()| style)
}

fn open_svg_text<'a>(
    out: &mut impl SvgOutput,
    style: Option<&'a str>,
    center_text: bool,
    text_length: Option<f64>,
) -> Option<&'a str> {
    out.push_str(r#"<text y="-10.1""#);
    let emitted_style = write_style_attribute(out, style);
    if center_text {
        out.push_str(r#" text-anchor="middle""#);
    }
    if let Some(length) = text_length {
        let _ = write!(
            out,
            r#" textLength="{}" lengthAdjust="spacingAndGlyphs""#,
            canonical_number(length)
        );
    }
    out.push('>');
    emitted_style
}

fn outer_tspan_class(include_row_class: bool) -> &'static str {
    if include_row_class {
        "row text-outer-tspan"
    } else {
        "text-outer-tspan"
    }
}

fn normalized_em(value: f64) -> f64 {
    (value * 1_000_000.0).round() / 1_000_000.0
}

fn write_empty_tspan(
    out: &mut impl SvgOutput,
    center_text: bool,
    include_row_class: bool,
    line_height_em: f64,
) {
    let outer_class = outer_tspan_class(include_row_class);
    let initial_y_em = 1.0 - line_height_em;
    if center_text {
        let _ = write!(
            out,
            r#"<tspan class="{}" x="0" y="{}em" dy="{}em" text-anchor="middle"/>"#,
            outer_class,
            canonical_number(normalized_em(initial_y_em)),
            canonical_number(normalized_em(line_height_em)),
        );
    } else {
        let _ = write!(
            out,
            r#"<tspan class="{}" x="0" y="{}em" dy="{}em"/>"#,
            outer_class,
            canonical_number(normalized_em(initial_y_em)),
            canonical_number(normalized_em(line_height_em)),
        );
    }
}

fn open_tspan(
    out: &mut impl SvgOutput,
    index: usize,
    center_text: bool,
    include_row_class: bool,
    line_height_em: f64,
    start_text: bool,
) {
    let text_anchor = if center_text {
        r#" text-anchor="middle""#
    } else if start_text {
        r#" text-anchor="start""#
    } else {
        ""
    };
    let outer_class = outer_tspan_class(include_row_class);
    if index == 0 {
        let initial_y_em = 1.0 - line_height_em;
        let _ = write!(
            out,
            r#"<tspan class="{}" x="0" y="{}em" dy="{}em"{}>"#,
            outer_class,
            canonical_number(normalized_em(initial_y_em)),
            canonical_number(normalized_em(line_height_em)),
            text_anchor,
        );
    } else {
        let y_em = 1.0 + (index as f64 - 1.0) * line_height_em;
        let _ = write!(
            out,
            r#"<tspan class="{}" x="0" y="{}em" dy="{}em"{}>"#,
            outer_class,
            canonical_number(normalized_em(y_em)),
            canonical_number(normalized_em(line_height_em)),
            text_anchor,
        );
    }
}

fn write_svg_text_impl<'a>(
    out: &mut impl SvgOutput,
    text: &str,
    style: Option<&'a str>,
    center_text: bool,
    include_row_class: bool,
    entity_mode: SvgTextEntityMode,
) -> Option<&'a str> {
    let emitted_style = open_svg_text(out, style, center_text, None);

    let lines = crate::text::DeterministicTextMeasurer::normalized_text_lines(text);
    if lines.len() == 1 && lines[0].is_empty() {
        write_empty_tspan(out, center_text, include_row_class, 1.1);
        out.push_str("</text>");
        return emitted_style;
    }

    for (index, line) in lines.iter().enumerate() {
        open_tspan(out, index, center_text, include_row_class, 1.1, false);
        for (word_index, word) in crate::text::non_markdown_svg_words(line).enumerate() {
            write_svg_text_inner_word(out, word_index, word, entity_mode, true, None);
        }
        out.push_str("</tspan>");
    }

    out.push_str("</text>");
    emitted_style
}

fn write_svg_text_word(out: &mut impl SvgOutput, word: &str, entity_mode: SvgTextEntityMode) {
    match entity_mode {
        SvgTextEntityMode::DecodedModel => escape_xml_into(out, word),
        SvgTextEntityMode::CreateTextSource => {
            let visible = entity_mode.visible_word(word);
            escape_xml_serialized_text_into(out, visible.as_ref());
        }
    }
}

#[cfg(feature = "markdown-labels")]
fn normalized_markdown_label(markdown: &str) -> &str {
    markdown
        .strip_prefix('`')
        .and_then(|value| value.strip_suffix('`'))
        .unwrap_or(markdown)
}

#[cfg(feature = "markdown-labels")]
fn markdown_to_wrapped_svg_word_lines(
    measurer: &dyn crate::text::TextMeasurer,
    markdown: &str,
    style: &crate::text::TextStyle,
    max_width_px: Option<f64>,
) -> Vec<Vec<(String, MermaidMarkdownWordType)>> {
    crate::text::mermaid_markdown_to_wrapped_word_lines(
        measurer,
        markdown,
        style,
        max_width_px,
        crate::text::WrapMode::SvgLike,
    )
}

#[cfg(feature = "markdown-labels")]
fn write_svg_text_markdown_lines(
    out: &mut impl SvgOutput,
    lines: &[Vec<(String, MermaidMarkdownWordType)>],
    css: Option<&str>,
    center_text: bool,
    include_row_class: bool,
    entity_mode: SvgTextEntityMode,
) {
    write_svg_text_markdown_lines_with_style(
        out,
        lines,
        css,
        center_text,
        include_row_class,
        entity_mode,
        None,
    );
}

#[cfg(feature = "markdown-labels")]
fn write_svg_text_markdown_lines_with_style<'a>(
    out: &mut impl SvgOutput,
    lines: &[Vec<(String, MermaidMarkdownWordType)>],
    style: Option<&'a str>,
    center_text: bool,
    include_row_class: bool,
    entity_mode: SvgTextEntityMode,
    row_style: Option<SvgTextFirstRowStyle<'_>>,
) -> Option<&'a str> {
    let emitted_style = open_svg_text(out, style, center_text, None);

    if lines.len() == 1 && lines[0].is_empty() {
        write_empty_tspan(out, center_text, include_row_class, 1.1);
        out.push_str("</text>");
        return emitted_style;
    }

    for (index, words) in lines.iter().enumerate() {
        let start = index == 0 && row_style.is_some_and(|style| style.first_row_start);
        let word_style = row_style.filter(|_| index == 0).map(|style| style.style);
        open_tspan(out, index, center_text, include_row_class, 1.1, start);

        for (word_index, (word, kind)) in words.iter().enumerate() {
            let font_style = if *kind == MermaidMarkdownWordType::Em {
                "italic"
            } else {
                "normal"
            };
            let font_weight = if *kind == MermaidMarkdownWordType::Strong {
                "bold"
            } else {
                "normal"
            };
            let _ = write!(
                out,
                r#"<tspan font-style="{}" class="text-inner-tspan" font-weight="{}""#,
                font_style, font_weight
            );
            if let Some(word_style) = word_style.filter(|style| !style.is_empty()) {
                let _ = write!(out, r#" style="{}""#, escape_attr_display(word_style));
            }
            if start {
                out.push_str(r#" text-anchor="start""#);
            }
            out.push('>');
            if word_index == 0 {
                write_svg_text_word(out, word, entity_mode);
            } else {
                out.push(' ');
                write_svg_text_word(out, word, entity_mode);
            }
            out.push_str("</tspan>");
        }

        out.push_str("</tspan>");
    }

    out.push_str("</text>");
    emitted_style
}

#[cfg(feature = "markdown-labels")]
pub fn write_svg_text_markdown_with_style<'a>(
    out: &mut impl SvgOutput,
    markdown: &str,
    style: Option<&'a str>,
) -> Option<&'a str> {
    let lines = crate::text::mermaid_markdown_to_lines(normalized_markdown_label(markdown), true);
    write_svg_text_markdown_lines_with_style(
        out,
        &lines,
        style,
        false,
        true,
        SvgTextEntityMode::DecodedModel,
        None,
    )
}

#[cfg(feature = "markdown-labels")]
pub fn write_svg_markdown_word_lines_with_style<'a>(
    out: &mut impl SvgOutput,
    lines: &[Vec<(String, MermaidMarkdownWordType)>],
    style: Option<&'a str>,
    entity_mode: SvgTextEntityMode,
) -> Option<&'a str> {
    write_svg_text_markdown_lines_with_style(out, lines, style, false, true, entity_mode, None)
}

#[cfg(feature = "markdown-labels")]
pub fn write_svg_markdown_word_lines_centered_with_style<'a>(
    out: &mut impl SvgOutput,
    lines: &[Vec<(String, MermaidMarkdownWordType)>],
    style: Option<&'a str>,
    entity_mode: SvgTextEntityMode,
) -> Option<&'a str> {
    write_svg_text_markdown_lines_with_style(out, lines, style, true, true, entity_mode, None)
}

#[cfg(feature = "markdown-labels")]
pub fn write_svg_text_markdown_from_create_text_source(
    out: &mut impl SvgOutput,
    markdown: &str,
    include_style: bool,
) {
    write_svg_text_markdown_from_create_text_source_with_style(
        out,
        markdown,
        include_style.then_some(""),
    );
}

#[cfg(feature = "markdown-labels")]
pub fn write_svg_text_markdown_from_create_text_source_with_style(
    out: &mut impl SvgOutput,
    markdown: &str,
    style: Option<&str>,
) {
    let lines = crate::text::mermaid_markdown_to_lines(normalized_markdown_label(markdown), true);
    write_svg_text_markdown_lines_with_style(
        out,
        &lines,
        style,
        false,
        true,
        SvgTextEntityMode::CreateTextSource,
        None,
    );
}

#[cfg(feature = "markdown-labels")]
pub fn write_svg_text_markdown_wrapped_with_first_row_style(
    out: &mut impl SvgOutput,
    markdown: &str,
    style: &str,
    row_style: SvgTextFirstRowStyle<'_>,
    measurer: &dyn crate::text::TextMeasurer,
    text_style: &crate::text::TextStyle,
    max_width_px: Option<f64>,
) {
    let lines = markdown_to_wrapped_svg_word_lines(
        measurer,
        normalized_markdown_label(markdown),
        text_style,
        max_width_px,
    );
    write_svg_text_markdown_lines_with_style(
        out,
        &lines,
        Some(style),
        false,
        true,
        SvgTextEntityMode::CreateTextSource,
        Some(row_style),
    );
}

#[cfg(feature = "markdown-labels")]
pub fn write_svg_text_markdown_wrapped_centered_from_create_text_source(
    out: &mut impl SvgOutput,
    markdown: &str,
    include_style: bool,
    measurer: &dyn crate::text::TextMeasurer,
    style: &crate::text::TextStyle,
    max_width_px: Option<f64>,
) {
    let lines = markdown_to_wrapped_svg_word_lines(
        measurer,
        normalized_markdown_label(markdown),
        style,
        max_width_px,
    );
    write_svg_text_markdown_lines(
        out,
        &lines,
        include_style.then_some(""),
        true,
        true,
        SvgTextEntityMode::CreateTextSource,
    );
}

#[cfg(feature = "markdown-labels")]
pub fn write_svg_text_markdown_wrapped_from_create_text_source(
    out: &mut impl SvgOutput,
    markdown: &str,
    include_style: bool,
    measurer: &dyn crate::text::TextMeasurer,
    style: &crate::text::TextStyle,
    max_width_px: Option<f64>,
) {
    let lines = markdown_to_wrapped_svg_word_lines(
        measurer,
        normalized_markdown_label(markdown),
        style,
        max_width_px,
    );
    write_svg_text_markdown_lines(
        out,
        &lines,
        include_style.then_some(""),
        false,
        true,
        SvgTextEntityMode::CreateTextSource,
    );
}

pub fn write_svg_text_centered_from_create_text_source_with_style(
    out: &mut impl SvgOutput,
    text: &str,
    css: &str,
) {
    write_svg_text_from_create_text_source_with_style(out, text, css, true);
}

pub fn write_svg_text_from_create_text_source_with_style(
    out: &mut impl SvgOutput,
    text: &str,
    css: &str,
    centered: bool,
) {
    write_svg_text_impl(
        out,
        text,
        Some(css),
        centered,
        true,
        SvgTextEntityMode::CreateTextSource,
    );
}

#[cfg(feature = "markdown-labels")]
pub fn write_svg_text_markdown_wrapped_centered_with_style(
    out: &mut impl SvgOutput,
    markdown: &str,
    css: &str,
    measurer: &dyn crate::text::TextMeasurer,
    style: &crate::text::TextStyle,
    max_width_px: Option<f64>,
) {
    write_svg_text_markdown_wrapped_from_create_text_source_with_style(
        out,
        markdown,
        css,
        measurer,
        style,
        max_width_px,
        true,
    );
}

#[cfg(feature = "markdown-labels")]
pub fn write_svg_text_markdown_wrapped_from_create_text_source_with_style(
    out: &mut impl SvgOutput,
    markdown: &str,
    css: &str,
    measurer: &dyn crate::text::TextMeasurer,
    style: &crate::text::TextStyle,
    max_width_px: Option<f64>,
    centered: bool,
) {
    let lines = markdown_to_wrapped_svg_word_lines(
        measurer,
        normalized_markdown_label(markdown),
        style,
        max_width_px,
    );
    write_svg_text_markdown_lines(
        out,
        &lines,
        Some(css),
        centered,
        true,
        SvgTextEntityMode::CreateTextSource,
    );
}

#[cfg(test)]
mod tests {
    use super::{
        write_svg_text_centered, write_svg_text_source_word_lines,
        write_svg_text_source_word_lines_with_style,
    };

    #[test]
    fn measured_svg_title_binds_only_one_nonempty_row_to_a_finite_positive_width() {
        let single = vec![vec!["A".to_string(), "&amp;".to_string(), "B".to_string()]];
        let multiple = vec![single[0].clone(), vec!["second".to_string()]];
        let empty = vec![Vec::new()];
        for (lines, width, binds) in [
            (&single, 128.5, true),
            (&multiple, 160., false),
            (&empty, 20., false),
            (&single, 0., false),
            (&single, f64::INFINITY, false),
            (&single, f64::NAN, false),
        ] {
            let mut actual = String::new();
            let mut standard = String::new();
            super::write_measured_svg_title(
                &mut actual,
                lines,
                "font-weight:700",
                Some(700),
                width,
            );
            write_svg_text_source_word_lines_with_style(
                &mut standard,
                lines,
                "font-weight:700",
                false,
                Some(700),
            );
            let length = r#" textLength="128.5" lengthAdjust="spacingAndGlyphs""#;
            assert_eq!(actual.contains(length), binds);
            assert_eq!(actual.replace(length, ""), standard);
        }
    }

    #[test]
    fn svg_text_style_preserves_hex_color_declarations_as_attribute_data() {
        let mut svg = String::new();
        write_svg_text_source_word_lines_with_style(
            &mut svg,
            &[vec!["label".to_string()]],
            "color:#112233;fill:#112233",
            true,
            None,
        );

        assert!(
            svg.contains(r#"style="color:#112233;fill:#112233""#),
            "{svg}"
        );
    }

    #[test]
    fn non_markdown_svg_text_uses_ecmascript_whitespace_boundaries() {
        let expected = [
            r#"<tspan font-style="normal" class="text-inner-tspan" font-weight="normal">A</tspan>"#,
            r#"<tspan font-style="normal" class="text-inner-tspan" font-weight="normal"> B</tspan>"#,
        ];

        for text in ["A\tB", "A\u{00A0}B", "A\u{2000}B"] {
            let mut out = String::new();
            write_svg_text_centered(&mut out, text, false);
            for fragment in expected {
                assert!(out.contains(fragment), "{text:?}: {out}");
            }
        }
    }

    #[test]
    fn create_text_source_word_lines_preserve_entity_and_tag_provenance() {
        let raw = vec![vec![
            "<span class='foo bar'>".to_string(),
            "X".to_string(),
            "</span>".to_string(),
        ]];
        let mut raw_svg = String::new();
        write_svg_text_source_word_lines(&mut raw_svg, &raw, false, true);
        assert!(
            raw_svg.contains(">&lt;span class=&#39;foo bar&#39;&gt;</tspan>"),
            "{raw_svg}"
        );
        assert_eq!(raw_svg.matches("text-inner-tspan").count(), 3, "{raw_svg}");

        let encoded = vec![vec![
            "&lt;span".to_string(),
            "class='foo".to_string(),
            "bar'&gt;X&lt;/span&gt;".to_string(),
        ]];
        let mut encoded_svg = String::new();
        write_svg_text_source_word_lines(&mut encoded_svg, &encoded, false, true);
        assert!(encoded_svg.contains(">&lt;span</tspan>"), "{encoded_svg}");
        assert!(
            encoded_svg.contains("> class=&#39;foo</tspan>"),
            "{encoded_svg}"
        );
        assert_eq!(
            encoded_svg.matches("text-inner-tspan").count(),
            3,
            "{encoded_svg}"
        );

        let mut angle_svg = String::new();
        write_svg_text_source_word_lines(
            &mut angle_svg,
            &[vec!["&lt;Less&lt;".to_string()]],
            false,
            true,
        );
        assert!(angle_svg.contains(">&lt;Less&lt;</tspan>"), "{angle_svg}");
    }

    #[test]
    fn create_text_source_word_lines_preserve_explicit_empty_rows() {
        let mut svg = String::new();
        write_svg_text_source_word_lines(
            &mut svg,
            &[Vec::new(), Vec::new(), Vec::new()],
            true,
            true,
        );

        assert_eq!(svg.matches(r#"class="row text-outer-tspan""#).count(), 3);
    }

    #[test]
    fn non_markdown_svg_text_tokenizes_tags_anywhere_in_the_line() {
        let mut out = String::new();
        write_svg_text_centered(&mut out, "x <strong>A B</strong> y", false);

        let expected = ["x", " &lt;strong>", " A", " B", " &lt;/strong>", " y"];
        let mut cursor = 0usize;
        for word in expected {
            let next = out[cursor..]
                .find(&format!(">{word}</tspan>"))
                .unwrap_or_else(|| panic!("missing {word:?}: {out}"));
            cursor += next + word.len();
        }
    }
}
