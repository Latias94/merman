use super::*;

pub(super) fn class_math_html_label(
    text: &str,
    mermaid_config: Option<&merman_model::presentation::PresentationConfig>,
    math_renderer: Option<&(dyn merman_render_core::math::MathRenderer + Send + Sync)>,
) -> Option<String> {
    if !merman_render_core::math::contains_delimited_math(text) {
        return None;
    }
    let (Some(config), Some(renderer)) = (mermaid_config, math_renderer) else {
        return None;
    };
    merman_render_core::math::render_math_html_label(text, config, Some(renderer))
        .map(merman_render_core::math::mark_math_html_native_unavailable)
}

pub(super) struct ClassHtmlLabelSpec<'a> {
    pub span_class: &'a str,
    pub text: &'a str,
    pub include_p: bool,
    pub extra_span_class: Option<&'a str>,
    pub span_style: Option<&'a str>,
    pub prepared_xhtml: Option<&'a str>,
    pub mermaid_config: Option<&'a merman_model::presentation::PresentationConfig>,
    pub math_renderer: Option<&'a (dyn merman_render_core::math::MathRenderer + Send + Sync)>,
}

pub(super) fn render_class_html_label(out: &mut impl SvgOutput, spec: &ClassHtmlLabelSpec<'_>) {
    out.push_str(r#"<span class=""#);
    merman_render_core::xml::escape_attr_into(out, spec.span_class);
    if let Some(extra) = spec
        .extra_span_class
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        out.push(' ');
        merman_render_core::xml::escape_attr_into(out, extra);
    }
    let span_style = spec.span_style.map(str::trim).unwrap_or("");
    out.push('"');
    merman_render_core::text::svg_label::write_style_attribute(
        out,
        (spec.span_class == "nodeLabel" || !span_style.is_empty()).then_some(span_style),
    );
    out.push('>');

    let html = spec
        .prepared_xhtml
        .map(std::borrow::Cow::Borrowed)
        .unwrap_or_else(|| {
            std::borrow::Cow::Owned(
                class_math_html_label(spec.text, spec.mermaid_config, spec.math_renderer)
                    .unwrap_or_else(|| {
                        merman_render_core::text::mermaid_markdown_to_xhtml_label_fragment(
                            spec.text, true,
                        )
                    }),
            )
        });
    if spec.include_p {
        out.push_str(&html);
    } else {
        let inner = html
            .strip_prefix("<p>")
            .and_then(|s| s.strip_suffix("</p>"))
            .unwrap_or(html.as_ref());
        out.push_str(inner);
    }
    out.push_str("</span>");
}

pub(super) fn class_svg_plain_node_lines(text: &str) -> Vec<Vec<String>> {
    merman_render_core::text::DeterministicTextMeasurer::normalized_text_lines(text)
        .into_iter()
        .map(|line| {
            merman_render_core::text::non_markdown_svg_words(&line)
                .map(str::to_owned)
                .collect()
        })
        .collect()
}

pub(super) fn write_class_svg_plain_node_text(out: &mut impl SvgOutput, text: &str) {
    let lines = class_svg_plain_node_lines(text);
    out.push_str(r#"<g><rect class="background" style="stroke: none"/>"#);
    merman_render_core::text::svg_label::write_svg_text_source_word_lines_with_style(
        out, &lines, "", false, None,
    );
    out.push_str("</g>");
}

pub(super) fn write_class_svg_edge_text(out: &mut impl SvgOutput, text: &str, include_style: bool) {
    merman_render_core::text::svg_label::write_svg_text_centered(out, text, include_style);
}

pub(super) fn write_class_svg_empty_markdown_fallback(
    out: &mut impl SvgOutput,
    text: &str,
    style: &str,
) {
    out.push_str(r#"<text y="-10.1""#);
    merman_render_core::text::svg_label::write_style_attribute(out, Some(style));
    out.push_str(r#"><tspan class="row text-outer-tspan" x="0" y="-0.1em" dy="1.1em">"#);
    escape_xml_into(out, text);
    out.push_str("</tspan></text>");
}

pub(super) fn write_class_svg_text_markdown_with_style(
    out: &mut impl SvgOutput,
    markdown: &str,
    style: &str,
) {
    merman_render_core::text::svg_label::write_svg_text_markdown_with_style(
        out,
        markdown,
        Some(if style.trim().is_empty() { "" } else { style }),
    );
}

pub(super) fn write_class_diagram_title(out: &mut impl SvgOutput, x: f64, y: f64, text: &str) {
    let _ = write!(
        out,
        r#"<text text-anchor="middle" x="{}" y="{}" class="classDiagramTitleText">"#,
        fmt(x),
        fmt(y)
    );
    escape_xml_into(out, text);
    out.push_str("</text>");
}

pub(super) fn open_class_note_label(out: &mut impl SvgOutput, style: &str) {
    out.push_str("<span");
    merman_render_core::text::svg_label::write_style_attribute(out, Some(style));
    out.push_str(r#" class="nodeLabel markdown-node-label">"#);
}

pub(super) fn class_html_div_style(width: f64, max_width_px: i64) -> String {
    class_html_div_style_aligned(width, max_width_px, "center")
}

pub(super) fn class_html_member_div_style(
    width: f64,
    max_width_px: i64,
    uses_canonical_routes: bool,
) -> String {
    let align = if uses_canonical_routes {
        "left"
    } else {
        "center"
    };
    class_html_div_style_aligned(width, max_width_px, align)
}

fn class_html_div_style_aligned(width: f64, max_width_px: i64, text_align: &str) -> String {
    let max_width_px = max_width_px.max(0);
    if width >= max_width_px as f64 - 0.01 {
        format!(
            "display: table; white-space: break-spaces; line-height: 1.5; max-width: {max_width_px}px; text-align: {text_align}; width: {max_width_px}px;"
        )
    } else {
        format!(
            "display: table-cell; white-space: nowrap; line-height: 1.5; max-width: {max_width_px}px; text-align: {text_align};"
        )
    }
}

pub(super) fn class_note_html_div_style(width: f64, max_width_px: i64) -> String {
    let max_width_px = max_width_px.max(0);
    if width >= max_width_px as f64 - 0.01 {
        format!(
            "text-align: center; white-space: break-spaces; display: table; line-height: 1.5; max-width: {max_width_px}px; width: {max_width_px}px;"
        )
    } else {
        format!(
            "text-align: center; white-space: nowrap; display: table-cell; line-height: 1.5; max-width: {max_width_px}px;"
        )
    }
}

pub(super) fn class_html_label_metrics(
    measurer: &dyn TextMeasurer,
    style: &TextStyle,
    text: &str,
    max_width_px: i64,
    css_style: &str,
) -> merman_render_core::text::TextMetrics {
    crate::class::class_html_measure_label_metrics(measurer, style, text, max_width_px, css_style)
}

pub(super) fn class_html_title_metrics(
    measurer: &dyn TextMeasurer,
    style: &TextStyle,
    text: &str,
    max_width_px: i64,
    span_style: &str,
) -> merman_render_core::text::TextMetrics {
    let style = crate::class::class_html_node_text_style(style, "font-weight:bolder", span_style);
    crate::class::class_html_measure_label_metrics(measurer, &style, text, max_width_px, "")
}

pub(super) fn class_svg_label_rect(
    metrics: &merman_render_core::text::TextMetrics,
    y_offset: f64,
) -> Option<super::Rect> {
    if !(metrics.width.is_finite() && metrics.height.is_finite()) {
        return None;
    }
    let w = metrics.width.max(0.0);
    let h = metrics.height.max(0.0);
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let lines = metrics.line_count.max(1) as f64;
    let y = y_offset - (h / (2.0 * lines));
    Some(super::Rect::from_min_max(0.0, y, w, y + h))
}

pub(super) fn wrap_class_svg_text_like_mermaid(
    text: &str,
    measurer: &dyn TextMeasurer,
    style: &TextStyle,
    probe_style: &TextStyle,
    wrap_probe_font_size: f64,
    bold: bool,
    work: &merman_render_core::resources::OperationWorkMeter,
) -> merman_render_core::Result<String> {
    let Some(width) = crate::class::mermaid_class_svg_create_text_width_px(
        measurer,
        text,
        probe_style,
        wrap_probe_font_size,
    )?
    else {
        return Ok(text.to_owned());
    };
    let bold_style = bold.then(|| TextStyle {
        font_family: style.font_family.clone(),
        font_size: style.font_size,
        font_weight: Some("bolder".to_string()),
        font_style: None,
    });
    merman_render_core::text::wrap_class_svg_plain_text(
        text,
        measurer,
        bold_style.as_ref().unwrap_or(style),
        width,
        |units| {
            work.charge_emit_work(units)?;
            Ok(())
        },
    )
}

#[cfg(test)]
mod tests {
    use super::{ClassHtmlLabelSpec, render_class_html_label};

    #[test]
    fn class_svg_wrap_width_uses_the_same_host_dimensions_probe_as_layout() {
        struct HostProbe;

        impl merman_render_core::text::TextMeasurer for HostProbe {
            fn measure(
                &self,
                _text: &str,
                _style: &merman_render_core::text::TextStyle,
            ) -> merman_render_core::text::TextMetrics {
                panic!("Class width must use the dedicated calculateTextDimensions operation");
            }

            fn measure_mermaid_calculate_text_dimensions(
                &self,
                text: &str,
                style: &merman_render_core::text::TextStyle,
            ) -> merman_render_core::text::TextMetrics {
                assert_eq!(text, "member");
                assert_eq!(style.font_size, 10.0);
                assert_eq!(style.font_weight, None);
                assert_eq!(style.font_style, None);
                let (width, height) = match style.font_family.as_deref() {
                    Some("sans-serif") => (120.4, 20.0),
                    Some("HostFont") => (80.4, 30.0),
                    family => panic!("unexpected probe font: {family:?}"),
                };
                merman_render_core::text::TextMetrics {
                    width,
                    height,
                    line_count: 1,
                }
            }
        }

        let render_style = merman_render_core::text::TextStyle {
            font_family: Some("HostFont".to_string()),
            font_size: 24.0,
            font_weight: Some("bold".to_string()),
            font_style: Some("italic".to_string()),
        };
        let width = crate::class::mermaid_class_svg_create_text_width_px(
            &HostProbe,
            "member",
            &render_style,
            10.0,
        )
        .unwrap();
        // Mermaid keeps the configured font when sans-serif is wider but not taller.
        // Its rounded width (80) then receives shapeUtil's 50px wrapping allowance.
        assert_eq!(width, Some(130.0));
    }

    #[test]
    fn class_html_label_serializes_raw_html_and_escaped_generics_structurally() {
        let mut rich = String::new();
        render_class_html_label(
            &mut rich,
            &ClassHtmlLabelSpec {
                span_class: "nodeLabel",
                text: "<a href='https://example.com'><code>Entity</code></a>",
                include_p: true,
                extra_span_class: Some("markdown-node-label"),
                span_style: None,
                prepared_xhtml: None,
                mermaid_config: None,
                math_renderer: None,
            },
        );
        assert!(rich.contains(r#"<a href='https://example.com'><code>Entity</code></a>"#));
        assert!(!rich.contains("&lt;code&gt;"));

        let mut generic = String::new();
        render_class_html_label(
            &mut generic,
            &ClassHtmlLabelSpec {
                span_class: "nodeLabel",
                text: "Generic&lt;T&gt; driver_license",
                include_p: true,
                extra_span_class: Some("markdown-node-label"),
                span_style: None,
                prepared_xhtml: None,
                mermaid_config: None,
                math_renderer: None,
            },
        );
        assert!(generic.contains("<p>Generic&lt;T&gt; driver_license</p>"));
        assert!(!generic.contains("&amp;lt;"));
    }
}

#[cfg(test)]
mod svg_label_tests {
    use super::*;

    #[test]
    fn styled_class_markdown_preserves_unstyled_dom_bytes() {
        // These byte oracles retain the pre-consolidation Class writer's empty and multiline DOM.
        for (markdown, expected) in [
            (
                "",
                r#"<text y="-10.1" style=""><tspan class="row text-outer-tspan" x="0" y="-0.1em" dy="1.1em"/></text>"#,
            ),
            (
                "`first\n\n**bold** *em*`",
                concat!(
                    r#"<text y="-10.1" style=""><tspan class="row text-outer-tspan" x="0" y="-0.1em" dy="1.1em"><tspan font-style="normal" class="text-inner-tspan" font-weight="normal">first</tspan></tspan>"#,
                    r#"<tspan class="row text-outer-tspan" x="0" y="1em" dy="1.1em"><tspan font-style="normal" class="text-inner-tspan" font-weight="bold">bold</tspan><tspan font-style="italic" class="text-inner-tspan" font-weight="normal"> em</tspan></tspan></text>"#,
                ),
            ),
        ] {
            for style in ["", " \t", "color:#123456;fill:#123456"] {
                let mut output = String::new();
                write_class_svg_text_markdown_with_style(&mut output, markdown, style);
                if style.trim().is_empty() {
                    assert_eq!(output, expected);
                } else {
                    assert_eq!(output.replacen(style, "", 1), expected);
                    let document = roxmltree::Document::parse(&output).unwrap();
                    assert_eq!(document.root_element().attribute("style"), Some(style));
                }
            }
        }
        for markdown in [
            "",
            "`first\n\n**bold** *em* &amp; &lt;`",
            "plain &nbsp; text",
            "\\\\method()",
        ] {
            let mut plain = String::new();
            merman_render_core::text::svg_label::write_svg_text_markdown_with_style(
                &mut plain,
                markdown,
                Some(""),
            );
            let mut styled = String::new();
            let style = "color:#123456;fill:#123456";
            write_class_svg_text_markdown_with_style(&mut styled, markdown, style);
            assert_eq!(styled.replacen(style, "", 1), plain, "{markdown:?}");
            for empty in ["", " \t"] {
                let mut empty_style = String::new();
                write_class_svg_text_markdown_with_style(&mut empty_style, markdown, empty);
                assert_eq!(empty_style, plain, "{markdown:?}");
            }
        }
    }

    #[test]
    fn note_label_writes_respect_the_svg_byte_limit() {
        use merman_render_core::resources::{
            OperationWorkMeter, RenderResourcePolicy, ResourceLimitId,
        };
        let style = "color:#123456;fill:#123456";
        let mut prefix = String::new();
        open_class_note_label(&mut prefix, style);
        assert!(prefix.contains(style));
        // Fail before the attribute, inside its value, and before its closing quote.
        for budget in [1, "<span".len() + 10, prefix.len() - 2] {
            let policy = RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(ResourceLimitId::MaxSvgBytes, budget)
                .unwrap();
            let meter = OperationWorkMeter::new(policy);
            let mut out = merman_render_core::svg_output::BoundedSvgOutput::new(&meter);
            open_class_note_label(&mut out, style);
            assert!(out.checkpoint().is_err(), "budget={budget}");
            assert!(out.finish().is_err());
        }
        let policy = RenderResourcePolicy::unbounded_for_trusted_input()
            .with_limit(ResourceLimitId::MaxSvgBytes, prefix.len())
            .unwrap();
        let meter = OperationWorkMeter::new(policy);
        let mut out = merman_render_core::svg_output::BoundedSvgOutput::new(&meter);
        open_class_note_label(&mut out, style);
        out.checkpoint().unwrap();
        out.push_str("<p>Label</p></span>");
        assert!(out.checkpoint().is_err());
        assert!(out.finish().is_err());
    }
}
