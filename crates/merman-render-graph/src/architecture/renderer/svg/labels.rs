use super::super::labels::{SvgLine, SvgWordType};

use super::{SvgOutput, escape_xml_into, fmt};

pub(super) fn write_svg_text_lines(out: &mut impl SvgOutput, lines: &[SvgLine]) {
    write_svg_text_lines_with_widths(out, lines, &[]);
}

pub(super) fn write_svg_text_lines_with_widths(
    out: &mut impl SvgOutput,
    lines: &[SvgLine],
    widths: &[f64],
) {
    out.push_str(r#"<text y="-10.1" style="">"#);
    if lines.is_empty() || (lines.len() == 1 && lines[0].is_empty()) {
        out.push_str(r#"<tspan class="text-outer-tspan row" x="0" y="-0.1em" dy="1.1em"/>"#);
        out.push_str("</text>");
        return;
    }
    for (idx, line) in lines.iter().enumerate() {
        if idx == 0 {
            out.push_str(r#"<tspan class="text-outer-tspan row" x="0" y="-0.1em" dy="1.1em""#);
        } else if idx == 1 {
            out.push_str(r#"<tspan class="text-outer-tspan row" x="0" y="1em" dy="1.1em""#);
        } else {
            let y_em = 1.0 + (idx as f64 - 1.0) * 1.1;
            let _ = write!(
                out,
                r#"<tspan class="text-outer-tspan row" x="0" y="{:.1}em" dy="1.1em""#,
                y_em
            );
        }
        if let Some(&width) = widths.get(idx).filter(|w| w.is_finite() && **w > 0.0) {
            let _ = write!(
                out,
                r#" textLength="{}" lengthAdjust="spacingAndGlyphs""#,
                fmt(width)
            );
        }
        out.push('>');
        for (word_idx, word) in line.iter().enumerate() {
            let (font_style, font_weight) = match word.word_type {
                SvgWordType::Normal => ("normal", "normal"),
                SvgWordType::Strong => ("normal", "bold"),
                SvgWordType::Em => ("italic", "normal"),
            };
            let _ = write!(
                out,
                r#"<tspan font-style="{font_style}" class="text-inner-tspan" font-weight="{font_weight}">"#,
            );
            if word_idx != 0 {
                out.push(' ');
            }
            escape_xml_into(out, word.content.as_str());
            out.push_str("</tspan>");
        }
        out.push_str("</tspan>");
    }
    out.push_str("</text>");
}

pub(super) fn write_architecture_centered_text(
    out: &mut impl SvgOutput,
    lines: &[SvgLine],
    x: f64,
    y: f64,
) {
    let _ = write!(
        out,
        r#"<g dy="1em" alignment-baseline="middle" dominant-baseline="middle" text-anchor="middle" transform="translate({x}, {y})"><g><rect class="background" style="stroke: none"/>"#,
        x = fmt(x),
        y = fmt(y),
    );
    write_svg_text_lines(out, lines);
    out.push_str("</g></g>");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::architecture::renderer::labels::{
        architecture_svg_text_terminal_bounds_with_rows, svg_line_formatted_bbox_width_px,
        wrap_svg_words_to_lines as wrap_with_work,
    };
    use merman_render_core::text::{TextMeasurer, TextMetrics, TextStyle};
    use std::cell::{Cell, RefCell};

    type MeasurementCall = (String, Option<String>, Option<String>);

    #[derive(Default)]
    struct ExactPrimitiveProbe {
        computed_calls: RefCell<Vec<MeasurementCall>>,
        bbox_calls: RefCell<Vec<MeasurementCall>>,
    }

    impl TextMeasurer for ExactPrimitiveProbe {
        fn measure(&self, _text: &str, _style: &TextStyle) -> TextMetrics {
            panic!("Architecture createText must not use generic measurement")
        }

        fn measure_svg_text_computed_length_px(&self, text: &str, style: &TextStyle) -> f64 {
            self.computed_calls.borrow_mut().push((
                text.to_string(),
                style.font_weight.clone(),
                style.font_style.clone(),
            ));
            let scale = if style.font_weight.as_deref() == Some("bold") {
                20.0
            } else if style.font_style.as_deref() == Some("italic") {
                15.0
            } else {
                10.0
            };
            text.chars().count() as f64 * scale
        }

        fn measure_svg_text_bbox_x(&self, text: &str, style: &TextStyle) -> (f64, f64) {
            self.bbox_calls.borrow_mut().push((
                text.to_string(),
                style.font_weight.clone(),
                style.font_style.clone(),
            ));
            (100.0, 111.0)
        }

        fn measure_svg_tspan_text_bbox_width_px(&self, _text: &str, _style: &TextStyle) -> f64 {
            panic!("Architecture formatted rows must not use the single-tspan operation")
        }

        fn measure_svg_tspan_text_bbox_height_px(&self, _text: &str, style: &TextStyle) -> f64 {
            if style.font_weight.as_deref() == Some("bold") {
                48.0
            } else {
                16.0
            }
        }

        fn measure_svg_create_text_bbox_y_offset_px(&self, _text: &str, style: &TextStyle) -> f64 {
            if style.font_weight.as_deref() == Some("bold") {
                -12.0
            } else {
                -4.0
            }
        }
    }

    fn wrap_svg_words_to_lines(
        text: &str,
        width: f64,
        measurer: &dyn TextMeasurer,
        style: &TextStyle,
    ) -> Vec<SvgLine> {
        wrap_with_work(text, width, measurer, style, |_| {
            Ok::<_, std::convert::Infallible>(())
        })
        .unwrap()
    }

    fn text_style() -> merman_render_core::text::TextStyle {
        merman_render_core::text::TextStyle {
            font_family: Some("\"trebuchet ms\", verdana, arial, sans-serif".to_string()),
            font_size: 16.0,
            font_weight: None,
            font_style: None,
        }
    }

    #[derive(Default)]
    struct ScannedBytes(Cell<usize>);

    impl TextMeasurer for ScannedBytes {
        fn measure(&self, _text: &str, _style: &TextStyle) -> TextMetrics {
            panic!("expected SVG computed length")
        }

        fn measure_svg_text_computed_length_px(&self, text: &str, _style: &TextStyle) -> f64 {
            self.0.set(self.0.get() + text.len());
            text.len() as f64
        }
    }

    #[test]
    fn architecture_narrow_word_wrap_does_not_rescan_every_suffix() {
        for count in [512, 4096] {
            let measurer = ScannedBytes::default();
            let title = "x".repeat(count);
            let mut charged = 0;
            let lines = wrap_with_work(&title, 4.0, &measurer, &text_style(), |bytes| {
                charged += bytes;
                Ok::<_, std::convert::Infallible>(())
            })
            .unwrap();
            assert_eq!(lines.len(), count / 4);
            assert!(
                lines
                    .iter()
                    .all(|line| line.len() == 1 && line[0].content == "xxxx")
            );
            assert!(measurer.0.get() <= 10 * title.len(), "{}", measurer.0.get());
            assert!(charged >= title.len() + measurer.0.get());
        }
    }

    #[test]
    fn architecture_multiline_group_title_unions_each_row_at_its_baseline() {
        let measurer = ExactPrimitiveProbe::default();
        let style = text_style();
        let lines = wrap_svg_words_to_lines("x<br/>x **WW**", 80.0, &measurer, &style);
        assert_eq!(lines.len(), 2);
        let mut widths = Vec::new();
        let bounds = architecture_svg_text_terminal_bounds_with_rows(
            &lines,
            10.0,
            20.0,
            &measurer,
            &style,
            |width| widths.push(width),
        );
        assert_eq!(widths, [211.0, 211.0]);
        assert_eq!(bounds.min_y, 16.0);
        assert!((bounds.max_y - 73.6).abs() < 1e-6, "{bounds:?}");
    }

    #[test]
    fn architecture_narrow_word_wrap_keeps_extended_graphemes_and_face() {
        let measurer = ScannedBytes::default();
        let title = "**👩‍💻e\u{301}🇺🇸**";
        let lines = wrap_svg_words_to_lines(title, 1.0, &measurer, &text_style());
        assert_eq!(lines.len(), 3);
        for (line, expected) in lines.iter().zip(["👩‍💻", "e\u{301}", "🇺🇸"]) {
            assert_eq!(line.len(), 1);
            assert_eq!(line[0].content, expected);
            assert_eq!(line[0].word_type, SvgWordType::Strong);
        }
    }

    #[test]
    fn architecture_overwide_atomic_word_preserves_internal_whitespace() {
        let measurer = ScannedBytes::default();
        let title = "<abbr title=\"e\u{301}  👩‍💻\t words\">";
        let lines = wrap_svg_words_to_lines(title, 8.0, &measurer, &text_style());
        let chunks: Vec<_> = lines
            .iter()
            .map(|line| {
                assert_eq!(line.len(), 1);
                assert_eq!(line[0].word_type, SvgWordType::Normal);
                line[0].content.as_str()
            })
            .collect();
        assert_eq!(chunks.concat(), title);
        assert!(chunks.iter().any(|chunk| chunk.contains("e\u{301}")));
        assert!(chunks.contains(&"👩‍💻"));
    }

    #[test]
    fn styled_svg_wrap_uses_computed_length_with_inner_run_styles() {
        let measurer = ExactPrimitiveProbe::default();
        let lines = wrap_svg_words_to_lines("a **b** *c*", 80.0, &measurer, &text_style());

        assert_eq!(lines.len(), 1);
        let calls = measurer.computed_calls.borrow();
        assert!(calls.iter().any(|call| {
            call == &(
                "a".to_string(),
                Some("normal".to_string()),
                Some("normal".to_string()),
            )
        }));
        assert!(calls.iter().any(|call| {
            call == &(
                " b".to_string(),
                Some("bold".to_string()),
                Some("normal".to_string()),
            )
        }));
        assert!(calls.iter().any(|call| {
            call == &(
                " c".to_string(),
                Some("normal".to_string()),
                Some("italic".to_string()),
            )
        }));
    }

    #[test]
    fn architecture_plain_service_title_matches_create_text_dom() {
        let measurer = merman_render_core::text::DeterministicTextMeasurer::default();
        let style = text_style();
        let mut out = String::new();

        let lines = wrap_svg_words_to_lines("s1", 120.0, &measurer, &style);
        write_architecture_centered_text(&mut out, &lines, 40.0, 80.0);

        assert_eq!(
            out,
            r#"<g dy="1em" alignment-baseline="middle" dominant-baseline="middle" text-anchor="middle" transform="translate(40, 80)"><g><rect class="background" style="stroke: none"/><text y="-10.1" style=""><tspan class="text-outer-tspan row" x="0" y="-0.1em" dy="1.1em"><tspan font-style="normal" class="text-inner-tspan" font-weight="normal">s1</tspan></tspan></text></g></g>"#
        );
    }

    #[test]
    fn architecture_plain_words_match_single_line_create_text_dom() {
        let measurer = merman_render_core::text::DeterministicTextMeasurer::default();
        let style = text_style();
        let mut out = String::new();

        write_svg_text_lines(
            &mut out,
            &wrap_svg_words_to_lines("Service Farm", 120.0, &measurer, &style),
        );

        assert_eq!(
            out,
            r#"<text y="-10.1" style=""><tspan class="text-outer-tspan row" x="0" y="-0.1em" dy="1.1em"><tspan font-style="normal" class="text-inner-tspan" font-weight="normal">Service</tspan><tspan font-style="normal" class="text-inner-tspan" font-weight="normal"> Farm</tspan></tspan></text>"#
        );
    }

    #[test]
    fn emitted_line_bbox_uses_formatted_operation_and_homogeneous_run_style() {
        let measurer = ExactPrimitiveProbe::default();
        let style = text_style();
        let lines = wrap_svg_words_to_lines("**Bold words**", 1_000.0, &measurer, &style);
        let line = lines.first().expect("one bold line");

        assert_eq!(
            svg_line_formatted_bbox_width_px(line, &measurer, &style),
            211.0
        );
        assert_eq!(
            measurer.bbox_calls.borrow().as_slice(),
            &[(
                "Bold words".to_string(),
                Some("bold".to_string()),
                Some("normal".to_string()),
            )]
        );
    }
}
