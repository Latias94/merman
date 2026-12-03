use super::foreign_object_label_fallback_svg_text as render_fallback;
use crate::text::styled_html::cascade;
use crate::text::{DeterministicTextMeasurer, TextMeasurer, TextMetrics, TextStyle};
use roxmltree as xml_dom;
use std::cell::RefCell;

fn has_background_rect(svg: &str, color: &str, width: &str, height: &str) -> bool {
    let document = xml_dom::Document::parse(svg).unwrap();
    document.descendants().any(|node| {
        node.has_tag_name("rect")
            && node.attribute("fill") == Some(color)
            && node.attribute("x") == Some("0")
            && node.attribute("y") == Some("0")
            && node.attribute("width") == Some(width)
            && node.attribute("height") == Some(height)
    })
}

#[test]
fn break_spaces_overlay_preserves_measured_trailing_spaces_in_svg_text() {
    let measurer =
        DeterministicTextMeasurer::default().with_width_callback(|text, _| text.len() as f64);
    let svg = r#"<svg><foreignObject width="9.5" height="100"><div style="white-space: break-spaces; width: 9.5px">iiii iiii iiii iiii iiii iiii</div></foreignObject></svg>"#;
    let converted = render_fallback(svg, measurer.as_ref());
    assert_eq!(converted.matches(r#"xml:space="preserve""#).count(), 5);
    assert_eq!(converted.matches(">iiii </text>").count(), 4);
    assert_eq!(converted.matches(">iiii iiii</text>").count(), 1);

    let normal = svg.replace("break-spaces", "normal");
    let converted = render_fallback(&normal, measurer.as_ref());
    // Normal-mode runs are already collapsed before SVG emission; preserve that result.
    assert_eq!(converted.matches(r#"xml:space="preserve""#).count(), 3);
    assert_eq!(converted.matches(">iiii iiii</text>").count(), 3);
}

#[test]
fn overlay_keeps_nbsp_boundaries_and_explicit_empty_break_rows() {
    let measurer = DeterministicTextMeasurer::default();
    let nbsp = r#"<svg><foreignObject width="200" height="100"><div>&nbsp;A&nbsp;</div></foreignObject></svg>"#;
    let converted = render_fallback(nbsp, &measurer);
    assert!(converted.contains(">\u{a0}A\u{a0}</text>"));

    let breaks = r#"<svg><foreignObject width="200" height="100"><div>A<br/><br/>B</div></foreignObject></svg>"#;
    let converted = render_fallback(breaks, &measurer);
    assert_eq!(
        converted
            .matches("class=\"merman-foreignobject-fallback-text\"")
            .count(),
        3
    );
    assert!(converted.contains("></text>"));
    assert!(converted.contains(">A</text>"));
    assert!(converted.contains(">B</text>"));
}

#[test]
fn break_spaces_overlay_keeps_boundary_spaces_and_normal_collapses_indentation() {
    let measurer = DeterministicTextMeasurer::default();
    let svg = r#"<svg><foreignObject width="200" height="100"><div style="white-space: break-spaces">  A  </div></foreignObject></svg>"#;
    let converted = render_fallback(svg, &measurer);
    assert!(converted.contains(">  A  </text>"));
    assert!(converted.contains(r#"xml:space="preserve""#));

    let normal = "<svg><foreignObject width=\"200\" height=\"100\">\n  <div>\n    A   B\n  </div>\n</foreignObject></svg>";
    let converted = render_fallback(normal, &measurer);
    assert!(converted.contains(">A B</text>"));
    assert_eq!(
        converted
            .matches("class=\"merman-foreignobject-fallback-text\"")
            .count(),
        1
    );
}

#[test]
fn overlay_discards_only_trailing_empty_break_rows() {
    let measurer = DeterministicTextMeasurer::default();
    for (white_space, text, expected_rows) in [
        ("normal", "A<br/>", 1),
        ("break-spaces", "A<br/>", 1),
        ("normal", "A<br/><br/>B", 3),
        ("normal", "A<br/>&nbsp;", 2),
        ("break-spaces", "A<br/>  ", 2),
    ] {
        let svg = format!(
            r#"<svg><foreignObject width="200" height="100"><div style="white-space: {white_space}">{text}</div></foreignObject></svg>"#,
        );
        let converted = render_fallback(&svg, &measurer);
        assert_eq!(
            converted
                .matches("class=\"merman-foreignobject-fallback-text\"")
                .count(),
            expected_rows,
            "{white_space}: {text}",
        );
    }
}

#[derive(Default)]
struct RecordingMeasurer {
    styles: RefCell<Vec<TextStyle>>,
}

impl TextMeasurer for RecordingMeasurer {
    fn measure(&self, text: &str, style: &TextStyle) -> TextMetrics {
        self.styles.borrow_mut().push(style.clone());
        TextMetrics {
            width: text.chars().count() as f64 * style.font_size,
            height: style.font_size,
            line_count: 1,
        }
    }
}

#[test]
fn rich_text_fallback_preserves_html_emphasis_and_author_overrides() {
    for (fragment, expected) in [
        ("<b>Alpha</b>", "font-weight: 700"),
        ("<strong>Alpha</strong>", "font-weight: 700"),
        ("<i>Alpha</i>", "font-style: italic"),
        ("<em>Alpha</em>", "font-style: italic"),
        ("<code>Alpha</code>", "font-family: monospace"),
        ("<b style='font-weight:400'>Alpha</b>", "font-weight: 400"),
        (
            "<i style='font-style:normal'>Alpha</i>",
            "font-style: normal",
        ),
    ] {
        let svg = format!(
            "<svg><foreignObject width='200' height='24'><div>{fragment}</div></foreignObject></svg>"
        );
        let output = foreign_object_label_fallback_svg_text(&svg);
        let document = xml_dom::Document::parse(&output).unwrap();
        let text = document
            .descendants()
            .find(|node| node.has_tag_name("text"))
            .unwrap();
        assert!(
            text.attribute("style").unwrap().contains(expected),
            "{output}"
        );
        assert_eq!(text.text(), Some("Alpha"));
    }
}

#[test]
fn rich_text_fallback_preserves_sub_and_sup_baselines_and_measured_sizes() {
    let svg = r#"<svg><foreignObject width="360" height="60"><div style="font-size:20px">H<sub>2</sub>O / O<sup><b>3</b></sup> <sup style="font-size:12px;vertical-align:baseline">base</sup></div></foreignObject></svg>"#;
    let measurer = RecordingMeasurer::default();
    let output = render_fallback(svg, &measurer);
    let document = xml_dom::Document::parse(&output).unwrap();
    let find_run = |text| {
        document
            .descendants()
            .find(|node| {
                node.has_tag_name("tspan") && node.text().is_some_and(|value| value.trim() == text)
            })
            .and_then(|node| node.attribute("style"))
            .unwrap_or_else(|| panic!("missing run {text}: {output}"))
    };
    let subscript = find_run("2");
    assert!(subscript.contains("font-size: 16px"));
    assert!(subscript.contains("baseline-shift: -"));
    let superscript = find_run("3");
    assert!(superscript.contains("font-size: 16px"));
    assert!(superscript.contains("font-weight: 700"));
    assert!(superscript.contains("baseline-shift: ") && !superscript.contains("baseline-shift: -"));
    let author_override = find_run("base");
    assert!(author_override.contains("font-size: 12px"));
    assert!(!author_override.contains("baseline-shift:"));
    for size in [12.0, 16.0, 20.0] {
        assert!(
            measurer
                .styles
                .borrow()
                .iter()
                .any(|style| style.font_size == size)
        );
    }

    let only_subscript = foreign_object_label_fallback_svg_text(
        r#"<svg><foreignObject width="60" height="40"><div><sub>Only</sub></div></foreignObject></svg>"#,
    );
    assert!(
        only_subscript.contains("baseline-shift: -") && only_subscript.contains(">Only</tspan>")
    );
}

#[test]
fn rich_text_fallback_keeps_decorations_and_projects_link_ink_without_navigation() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg"><foreignObject width="720" height="60"><div xmlns="http://www.w3.org/1999/xhtml"><s>Strike</s> | <del><u>Both</u></del> | <a href="#details">Anchor</a> | <a href="https://example.test/">External</a> | <a href="javascript&#58;bad">Unsafe</a> <u style="text-decoration-line:none">Plain</u> | <span style="text-decoration:underline">Authored</span></div></foreignObject></svg>"##;
    let output = foreign_object_label_fallback_svg_text(svg);
    let document = xml_dom::Document::parse(&output).unwrap();
    let text = document
        .descendants()
        .find(|node| node.has_tag_name("text"))
        .unwrap();
    assert!(text.descendants().all(|node| !node.has_tag_name("a")));
    for (word, decoration) in [
        ("Strike", "line-through"),
        ("Both", "underline line-through"),
        ("Anchor", "underline"),
        ("External", "underline"),
        ("Authored", "underline"),
    ] {
        let span = text
            .children()
            .find(|node| {
                node.has_tag_name("tspan") && node.text().is_some_and(|value| value.trim() == word)
            })
            .unwrap_or_else(|| panic!("missing run {word}: {output}"));
        assert!(
            span.attribute("style")
                .unwrap()
                .contains(&format!("text-decoration: {decoration} !important")),
            "{word}: {span:?}"
        );
    }
    let undecorated = text
        .children()
        .find(|node| {
            node.text()
                .is_some_and(|text| text.contains("Unsafe Plain"))
        })
        .unwrap();
    assert!(
        !undecorated
            .attribute("style")
            .unwrap()
            .contains("text-decoration:")
    );
}

#[test]
fn rich_text_fallback_keeps_markers_and_rows_for_html_list_items() {
    let svg = r#"<svg><foreignObject width="240" height="180"><div>Before<ul><li>One</li><li><p>Two</p></li></ul><ol start="4"><li>Four<br/>continued</li><li value="8"><strong>Eight</strong></li><li></li></ol>After</div></foreignObject></svg>"#;
    let output = foreign_object_label_fallback_svg_text(svg);
    let document = xml_dom::Document::parse(&output).unwrap();
    let rows = document
        .descendants()
        .filter(|node| node.has_tag_name("text"))
        .map(|row| {
            row.descendants()
                .filter(|node| node.is_text())
                .filter_map(|node| node.text())
                .collect::<String>()
        })
        .collect::<Vec<_>>();
    assert_eq!(
        rows,
        [
            "Before",
            "•\u{a0}One",
            "•\u{a0}Two",
            "4.\u{a0}Four",
            "continued",
            "8.\u{a0}Eight",
            "After"
        ]
    );
}

#[test]
fn fallback_keeps_adjacent_divs_and_lists_on_their_own_rows() {
    let svg = r#"<svg><foreignObject width="240" height="180"><div dir="rtl">שלום</div>Next<ul><li>One</li></ul>After</foreignObject></svg>"#;
    let output = foreign_object_label_fallback_svg_text(svg);
    let document = xml_dom::Document::parse(&output).unwrap();
    let rows = document
        .descendants()
        .filter(|node| node.has_tag_name("text"))
        .map(|row| {
            row.descendants()
                .filter(|node| node.is_text())
                .filter_map(|node| node.text())
                .collect::<String>()
        })
        .collect::<Vec<_>>();
    assert_eq!(rows, ["שלום", "Next", "•\u{a0}One", "After"]);
}

#[test]
fn fallback_resolves_html_and_css_direction_against_the_viewport() {
    let svg = r#"<svg><g style="direction: RTL"><foreignObject text-anchor="start" width="200" height="100"><div>אבג</div></foreignObject><foreignObject text-anchor="end" width="200" height="100"><div dir="rtl">אבג</div></foreignObject><foreignObject text-anchor="start" width="200" height="100"><div dir="rtl" style="direction:ltr">abc</div></foreignObject></g></svg>"#;
    let output = render_fallback(svg, &DeterministicTextMeasurer::default());
    let document = xml_dom::Document::parse(&output).unwrap();
    let rows: Vec<_> = document
        .descendants()
        .filter(|node| node.has_tag_name("text"))
        .map(|row| {
            (
                row.attribute("direction").unwrap(),
                row.attribute("x").unwrap(),
                row.attribute("text-anchor").unwrap(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            ("rtl", "200", "start"),
            ("rtl", "0", "end"),
            ("ltr", "0", "start")
        ]
    );
}

#[test]
fn rich_text_fallback_measures_and_emits_each_mixed_style_run() {
    let svg = "<svg><foreignObject width='400' height='24'><div>Alpha <b>Beta</b> <i>Gamma</i> אבגד</div></foreignObject></svg>";
    let measurer = RecordingMeasurer::default();
    let output = render_fallback(svg, &measurer);
    let document = xml_dom::Document::parse(&output).unwrap();
    let text = document
        .descendants()
        .find(|node| node.has_tag_name("text"))
        .unwrap();
    assert_eq!(
        text.descendants()
            .filter(|node| node.is_text())
            .filter_map(|node| node.text())
            .collect::<String>(),
        "Alpha Beta Gamma אבגד"
    );
    for (label, declaration) in [
        ("Beta", "font-weight: 700"),
        ("Gamma", "font-style: italic"),
    ] {
        let run = text
            .children()
            .find(|node| node.has_tag_name("tspan") && node.text() == Some(label))
            .expect("styled run is retained");
        assert!(
            run.attribute("style").unwrap().contains(declaration),
            "{output}"
        );
    }
    let styles = measurer.styles.borrow();
    assert!(
        styles
            .iter()
            .any(|style| style.font_weight.as_deref() == Some("700")),
        "{styles:?}"
    );
    assert!(
        styles
            .iter()
            .any(|style| style.font_style.as_deref() == Some("italic")),
        "{styles:?}"
    );
}

#[test]
fn rich_text_fallback_wraps_with_the_emitted_run_metrics() {
    struct StyledMeasurer;
    impl TextMeasurer for StyledMeasurer {
        fn measure(&self, text: &str, style: &TextStyle) -> TextMetrics {
            let factor = if style.font_weight.as_deref() == Some("700") {
                2.0
            } else {
                1.0
            };
            TextMetrics {
                width: text.chars().count() as f64 * style.font_size * factor,
                height: style.font_size,
                line_count: 1,
            }
        }
    }
    let svg = r#"<svg style='font-size:10px'><foreignObject width='80' height='30'><div style="max-width:80px">aa <b>bb</b> cc</div></foreignObject></svg>"#;
    let output = render_fallback(svg, &StyledMeasurer);
    let document = xml_dom::Document::parse(&output).unwrap();
    let rows = document
        .descendants()
        .filter(|node| node.has_tag_name("text"))
        .map(|node| {
            node.descendants()
                .filter(|child| child.is_text())
                .filter_map(|child| child.text())
                .collect::<String>()
        })
        .collect::<Vec<_>>();
    assert_eq!(rows, ["aa bb", "cc"], "{output}");
}

#[test]
fn rich_text_fallback_keeps_repeated_words_and_selected_hyphen_styles() {
    let measurer = DeterministicTextMeasurer::default().with_width_callback(|text, _| {
        text.chars().filter(|ch| *ch != '\u{00ad}').count() as f64 * 10.0
    });
    let svg = r#"<svg><foreignObject width='40' height='100'><div style="max-width:40px"><b>aa&#173;bb</b> aa <i>aa</i></div></foreignObject></svg>"#;
    let output = render_fallback(svg, measurer.as_ref());
    let document = xml_dom::Document::parse(&output).unwrap();
    let rows = document
        .descendants()
        .filter(|node| node.has_tag_name("text"))
        .collect::<Vec<_>>();
    let content = |node: xml_dom::Node<'_, '_>| {
        node.descendants()
            .filter(|child| child.is_text())
            .filter_map(|child| child.text())
            .collect::<String>()
    };
    assert_eq!(
        rows.iter().map(|row| content(*row)).collect::<Vec<_>>(),
        ["aa\u{00ad}bb", "aa", "aa"]
    );
    assert!(
        rows[0]
            .children()
            .find(|node| node.has_tag_name("tspan"))
            .unwrap()
            .attribute("style")
            .unwrap()
            .contains("font-weight: 700")
    );
    assert!(
        rows[2]
            .children()
            .find(|node| node.has_tag_name("tspan"))
            .unwrap()
            .attribute("style")
            .unwrap()
            .contains("font-style: italic")
    );

    let svg = r#"<svg><foreignObject width='30' height='100'><div style="max-width:30px"><b>aa&#173;bb</b> cc</div></foreignObject></svg>"#;
    let output = render_fallback(svg, measurer.as_ref());
    let document = xml_dom::Document::parse(&output).unwrap();
    let first = document
        .descendants()
        .find(|node| node.has_tag_name("text"))
        .unwrap();
    assert_eq!(content(first), "aa-");
    assert!(
        first
            .children()
            .find(|node| node.has_tag_name("tspan"))
            .unwrap()
            .attribute("style")
            .unwrap()
            .contains("font-weight: 700")
    );
}

#[test]
fn rich_text_fallback_shapes_same_font_across_color_boundaries() {
    struct KerningMeasurer;
    impl TextMeasurer for KerningMeasurer {
        fn measure(&self, text: &str, style: &TextStyle) -> TextMetrics {
            TextMetrics {
                width: text.chars().count() as f64 * 10.0
                    - if text.contains("AV") { 5.0 } else { 0.0 },
                height: style.font_size,
                line_count: 1,
            }
        }
    }
    let svg = r#"<svg><foreignObject width='35' height='24'><div style="max-width:35px">A<span style='color:red'>V</span> B</div></foreignObject></svg>"#;
    let output = render_fallback(svg, &KerningMeasurer);
    let document = xml_dom::Document::parse(&output).unwrap();
    assert_eq!(
        document
            .descendants()
            .filter(|node| node.has_tag_name("text"))
            .count(),
        1,
        "{output}"
    );
    let red = document
        .descendants()
        .find(|node| node.has_tag_name("tspan") && node.text() == Some("V"))
        .unwrap();
    assert!(
        red.attribute("style").unwrap().contains("fill: red"),
        "{output}"
    );
}

#[test]
fn rich_text_fallback_computes_emphasis_from_the_inherited_font() {
    for (base, fragment, expected) in [
        ("font-weight:600", "<b>Alpha</b>", "font-weight: 900"),
        (
            "font-weight:900",
            "<strong>Alpha</strong>",
            "font-weight: 900",
        ),
        ("font-style:oblique", "<em>Alpha</em>", "font-style: italic"),
        (
            "font-weight:900",
            "<b style='font-weight:400'>Alpha</b>",
            "font-weight: 400",
        ),
    ] {
        let svg = format!(
            "<svg><foreignObject width='200' height='24'><div style='{base}'>{fragment}</div></foreignObject></svg>"
        );
        let output = foreign_object_label_fallback_svg_text(&svg);
        let document = xml_dom::Document::parse(&output).unwrap();
        let text = document
            .descendants()
            .find(|node| node.has_tag_name("text"))
            .unwrap();
        assert!(
            text.attribute("style").unwrap().contains(expected),
            "{output}"
        );
    }
}

#[test]
fn rich_text_fallback_preserves_kerning_across_equivalent_font_spellings() {
    struct KerningMeasurer;
    impl TextMeasurer for KerningMeasurer {
        fn measure(&self, text: &str, style: &TextStyle) -> TextMetrics {
            TextMetrics {
                width: text.chars().count() as f64 * 10.0
                    - if text.contains("AV") { 5.0 } else { 0.0 },
                height: style.font_size,
                line_count: 1,
            }
        }
    }
    for spelling in ["normal", "400", "Normal"] {
        let svg = format!(
            r#"<svg><foreignObject width="35" height="24"><div style="max-width:35px"><span style="font-weight:{spelling};font-style:Normal">A</span>V B</div></foreignObject></svg>"#
        );
        let output = render_fallback(&svg, &KerningMeasurer);
        let document = xml_dom::Document::parse(&output).unwrap();
        assert_eq!(
            document
                .descendants()
                .filter(|node| node.has_tag_name("text"))
                .count(),
            1,
            "{output}"
        );
    }
}

#[test]
fn rich_text_fallback_isolates_generated_tspans_from_svg_only_css() {
    let svg = r#"<svg><style>tspan{font-size:64px;opacity:0;stroke:red}</style><foreignObject width="200" height="24"><div>Alpha <b>Beta</b></div></foreignObject></svg>"#;
    let output = foreign_object_label_fallback_svg_text(svg);
    let document = xml_dom::Document::parse(&output).unwrap();
    assert!(!output.contains(super::FALLBACK_CSS_RESIDUAL_DATA_ATTR));
    let spans = document
        .descendants()
        .filter(|node| node.has_tag_name("tspan"))
        .collect::<Vec<_>>();
    assert_eq!(spans.len(), 2);
    for span in spans {
        let style = span.attribute("style").unwrap();
        for expected in [
            "font-size: 16px !important",
            "opacity: 1 !important",
            "stroke: none !important",
        ] {
            assert!(style.contains(expected), "{output}");
        }
    }
    for declaration in ["dx:30px", "font-size:64px!important"] {
        let unsupported = svg.replace("font-size:64px;opacity:0;stroke:red", declaration);
        let result = super::foreign_object_label_fallback_svg_text_with_checkpoints(
            &unsupported,
            &DeterministicTextMeasurer::default(),
            &mut || Ok::<(), &'static str>(()),
            &mut |_, _| Ok(()),
            &mut |_, _| Ok(()),
            &mut |_| Err("quality residuals must not fail rendering"),
        )
        .unwrap();
        assert!(
            result.contains(&format!(
                r#"{}="true""#,
                super::FALLBACK_CSS_RESIDUAL_DATA_ATTR
            )),
            "{result}"
        );
        assert!(result.contains("<tspan"), "{result}");
    }
    for declaration in ["dx:30px", "letter-spacing:100px"] {
        let source = svg.replace(
            "tspan{font-size:64px;opacity:0;stroke:red}",
            &format!("defs tspan{{{declaration}}}"),
        );
        let result = super::foreign_object_label_fallback_svg_text_with_checkpoints(
            &source,
            &DeterministicTextMeasurer::default(),
            &mut || Ok::<(), &'static str>(()),
            &mut |_, _| Ok(()),
            &mut |_, _| Ok(()),
            &mut |_| Err("quality residuals must not fail rendering"),
        )
        .unwrap();
        assert!(
            result.contains(&format!(
                r#"{}="true""#,
                super::FALLBACK_CSS_RESIDUAL_DATA_ATTR
            )),
            "{result}"
        );
        assert!(result.contains("<tspan"), "{result}");
    }
}

#[test]
fn rich_text_css_residual_marks_in_place_source_occurrences() {
    for declaration in ["font-size:64px!important", "letter-spacing:30px"] {
        let source = format!(
            r##"<svg><style>tspan{{{declaration}}}</style><foreignObject width="200" height="24" data-merman-fallback-occurrence="test-label" data-merman-fallback-background-fill="#123456"><div class="labelBkg">Alpha <b>Beta</b></div></foreignObject></svg>"##
        );
        let output = foreign_object_label_fallback_svg_text(&source);
        let document = xml_dom::Document::parse(&output).unwrap();
        let fallback = document
            .descendants()
            .find(|node| node.attribute("data-merman-foreignobject") == Some("fallback"))
            .unwrap();
        assert_eq!(
            fallback.attribute(super::FALLBACK_CSS_RESIDUAL_DATA_ATTR),
            Some("true")
        );
        assert!(
            fallback
                .descendants()
                .any(|node| node.has_tag_name("tspan")),
            "{output}"
        );
    }
}

fn foreign_object_label_fallback_svg_text(svg: &str) -> String {
    render_fallback(svg, &DeterministicTextMeasurer::default())
}

fn instance_for_text<'a, 'input>(text: xml_dom::Node<'a, 'input>) -> xml_dom::Node<'a, 'input> {
    if let Some(definition) = text.ancestors().find(|node| {
        node.has_tag_name("g")
            && node
                .parent()
                .is_some_and(|parent| parent.has_tag_name("defs"))
    }) {
        let reference = format!("#{}", definition.attribute("id").unwrap());
        return text
            .document()
            .descendants()
            .find(|node| {
                node.has_tag_name("use") && node.attribute("href") == Some(reference.as_str())
            })
            .unwrap();
    }
    text
}

#[test]
fn filtered_foreign_object_keeps_local_coordinates_and_paint_order() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg"><defs><filter id="glow" filterUnits="userSpaceOnUse" x="-20" y="-20" width="100" height="80"><feDropShadow stdDeviation="4"/></filter></defs><g transform="translate(100,200)"><g filter="url(#glow)" transform="translate(7,9)"><foreignObject x="3" y="5" width="60" height="30"><div xmlns="http://www.w3.org/1999/xhtml">Alpha</div></foreignObject></g><rect id="later-paint" width="10" height="10"/></g><foreignObject x="400" width="40" height="20"><div xmlns="http://www.w3.org/1999/xhtml">Beta</div></foreignObject></svg>"##;
    let out = foreign_object_label_fallback_svg_text(svg);
    let xml = xml_dom::Document::parse(&out).unwrap();
    let alpha = xml
        .descendants()
        .find(|node| node.has_tag_name("text") && node.text() == Some("Alpha"))
        .unwrap();
    assert!(
        instance_for_text(alpha)
            .ancestors()
            .any(|node| node.attribute("filter") == Some("url(#glow)")),
        "filter was lost: {out}"
    );
    assert_eq!(alpha.attribute("x"), Some("30"));
    assert_eq!(instance_for_text(alpha).attribute("x"), Some("3"));
    assert_eq!(alpha.attribute("y"), Some("15"));
    assert_eq!(instance_for_text(alpha).attribute("y"), Some("5"));
    let later = xml
        .descendants()
        .find(|node| node.attribute("id") == Some("later-paint"))
        .unwrap();
    assert!(
        instance_for_text(alpha).range().start < later.range().start,
        "fallback changed painter order"
    );
    let beta = xml
        .descendants()
        .find(|node| node.has_tag_name("text") && node.text() == Some("Beta"))
        .unwrap();
    assert!(
        !instance_for_text(beta)
            .ancestors()
            .any(|node| node.attribute("filter").is_some())
    );
    assert_eq!(beta.attribute("x"), Some("20"));
    assert_eq!(instance_for_text(beta).attribute("x"), Some("400"));
}

#[test]
fn unrelated_structural_selectors_do_not_hoist_filtered_text() {
    for css in [
        ".cluster:not(.swimlane) rect{fill:red}",
        ".swimlane-title path:nth-of-type(2){stroke:red}",
        ".swimlane-body path:first-of-type{stroke:red}",
        ".other:first-child text{filter:none}",
        "[data-other]:first-child text{filter:none}",
        "[data-look=neo].node rect{filter:url(#other)}",
        "[data-look=neo].node .outer-path{filter:url(#other)}",
    ] {
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg"><style>{css}</style><g class="node" filter="url(#glow)"><foreignObject width="60" height="30"><div xmlns="http://www.w3.org/1999/xhtml"><span class="nodeLabel">Alpha</span></div></foreignObject></g></svg>"##
        );
        let out = foreign_object_label_fallback_svg_text(&svg);
        let document = xml_dom::Document::parse(&out).unwrap();
        let text = document
            .descendants()
            .find(|node| node.has_tag_name("text"))
            .unwrap();
        assert!(
            instance_for_text(text)
                .ancestors()
                .any(|node| node.attribute("filter") == Some("url(#glow)")),
            "unrelated structural selector must retain the local effect: {css}: {out}"
        );
    }
}

#[test]
fn isolated_definitions_preserve_ancestor_effects_under_uncertain_selectors() {
    for css in [
        ".node:not(.off) text{filter:none}",
        ".node:first-child .nodeLabel{font-size:99px}",
        ".node:first-child{font-size:99px}",
        ".node .nodeLabel{filter:url(#other)}",
        ".node{filter:url(#other)}",
        "text:nth-of-type(2){filter:none}",
        ":first-child{opacity:0}",
        "text:is(.one,.two){filter:none}",
        "text:where(.one){filter:none}",
        "g:has(text){opacity:0}",
        "text::before{content:'other'}",
        r"te\78t:first-child{filter:none}",
        r"te\78t{filter:url(#other)}",
        "#id#id{filter:url(#other)}",
        "[*|class]{filter:url(#other)}",
        "text:first-child,#id#id{font-size:99px!important}",
        "#id#id,text:first-child{font-size:99px!important}",
    ] {
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg"><style>{css}</style><g class="node" filter="url(#glow)"><foreignObject width="60" height="30"><div xmlns="http://www.w3.org/1999/xhtml"><span class="nodeLabel">Alpha</span></div></foreignObject></g></svg>"##
        );
        let out = foreign_object_label_fallback_svg_text(&svg);
        let document = xml_dom::Document::parse(&out).unwrap();
        let text = document
            .descendants()
            .find(|node| node.has_tag_name("text"))
            .unwrap();
        assert!(
            instance_for_text(text)
                .ancestors()
                .any(|node| node.attribute("filter") == Some("url(#glow)")),
            "isolated glyph definitions must retain the source paint ancestry: {css}: {out}"
        );
    }
}

#[test]
fn isolated_definition_keeps_source_void_element_label_paint_ancestry() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg"><style>.node div > .nodeLabel:last-child{font-size:99px}</style><g class="node" filter="url(#glow)"><foreignObject width="60" height="30"><div xmlns="http://www.w3.org/1999/xhtml"><br><span class="nodeLabel">Alpha</span></div></foreignObject></g></svg>"##;
    let out = foreign_object_label_fallback_svg_text(svg);
    // Keep the HTML void element in the scanner input. Normalize the retained
    // HTML only after fallback conversion, so strict XML can inspect its result.
    let xml = out.replace("<br>", "<br/>");
    let document = xml_dom::Document::parse(&xml).unwrap();
    let text = document
        .descendants()
        .find(|node| node.has_tag_name("text"))
        .unwrap();
    assert!(
        instance_for_text(text)
            .ancestors()
            .any(|node| { node.attribute("filter") == Some("url(#glow)") }),
        "a void HTML element must not lose its label's paint ancestry: {out}"
    );
}

#[test]
fn structural_projection_guards_never_enter_the_style_cascade() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg"><style>.node:first-child .nodeLabel{font-size:99px}</style><g class="node"><foreignObject width="60" height="30"><div xmlns="http://www.w3.org/1999/xhtml"><span class="nodeLabel">Alpha</span></div></foreignObject></g></svg>"##;
    let out = foreign_object_label_fallback_svg_text(svg);
    let document = xml_dom::Document::parse(&out).unwrap();
    let text = document
        .descendants()
        .find(|node| node.has_tag_name("text"))
        .unwrap();
    assert!(
        text.attribute("style").unwrap().contains("font-size: 16px"),
        "{out}"
    );
}

#[test]
fn fallback_reuses_ancestors_without_leaking_sibling_classes_or_styles() {
    let svg = r#"<svg class="root" xmlns="http://www.w3.org/2000/svg">
<style>.lab\65 l{font-size:11px!important}.scoped .label{font-size:12px!important}.scoped .label{font-size:13px!important}</style>
<g class="unused" style="font-size:99px"><rect/></g>
<g class="root sc&#111;ped">
<foreignObject class="item root" width="80" height="30"><div class="label" style="font-size:17px">Alpha</div></foreignObject>
<foreignObject class="item" width="80" height="30"><div class="label">Beta</div></foreignObject>
</g>
<foreignObject class="item" width="80" height="30"><div class="label">Gamma</div></foreignObject>
</svg>"#;
    let output = foreign_object_label_fallback_svg_text(svg);
    let document = xml_dom::Document::parse(&output).unwrap();
    let classes: Vec<_> = document
        .descendants()
        .filter(|node| node.has_tag_name("g"))
        .filter_map(|node| node.attribute("data-merman-source-classes"))
        .collect();
    assert_eq!(
        classes,
        [
            "root scoped item label",
            "root scoped item label",
            "root item label"
        ]
    );
    let styles: Vec<_> = document
        .descendants()
        .filter(|node| node.has_tag_name("text"))
        .map(|node| node.attribute("style").unwrap())
        .collect();
    assert_eq!(styles.len(), 3);
    for (style, size) in styles.into_iter().zip([13, 13, 16]) {
        assert!(style.contains(&format!("font-size: {size}px")), "{style}");
    }
}

#[test]
fn isolated_fallback_accounts_for_definition_and_instance_bytes() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg"><g filter="url(#glow)"><g><foreignObject width="60" height="30">Alpha</foreignObject><foreignObject width="60" height="30">Beta</foreignObject></g></g><foreignObject width="60" height="30">Gamma</foreignObject></svg>"##;
    let mut projected_bytes = 0;
    let mut preflight = |bytes, _: usize| {
        // Projection can shrink when a temporary wrapper moves to a root definition.
        projected_bytes = bytes;
        Ok::<(), &'static str>(())
    };
    let output = super::foreign_object_label_fallback_svg_text_with_checkpoints(
        svg,
        &DeterministicTextMeasurer::default(),
        &mut || Ok(()),
        &mut |_, _| Ok(()),
        &mut preflight,
        &mut |_| Ok(()),
    )
    .unwrap();
    assert_eq!(projected_bytes, output.len());

    let byte_limit = output.len() - 1;
    let result = super::foreign_object_label_fallback_svg_text_with_checkpoints(
        svg,
        &DeterministicTextMeasurer::default(),
        &mut || Ok(()),
        &mut |_, _| Ok(()),
        &mut |bytes, _| {
            if bytes > byte_limit {
                Err("resource limit")
            } else {
                Ok(())
            }
        },
        &mut |_| Ok(()),
    );
    assert_eq!(result, Err("resource limit"));
}

#[test]
fn foreign_object_fallback_requires_a_real_native_branch_in_the_same_switch() {
    let foreign = concat!(
        "<foreignObject width='80' height='20'>",
        "<![CDATA[</foreignObject>]]>",
        "<div xmlns='http://www.w3.org/1999/xhtml'>HTML label</div>",
        "</foreignObject >",
    );
    let svg = format!(
        "<svg xmlns='http://www.w3.org/2000/svg'><switch>{foreign}<!-- don't </switch> -->\
         <switch><text>Native</text></switch ></switch >\
         <switch>{foreign}<textPath/> <!-- <text>fake</text> --> </switch ></svg>"
    );
    let out = foreign_object_label_fallback_svg_text(&svg);
    let doc = xml_dom::Document::parse(&out).expect("well-formed SVG after fallback");
    let switches: Vec<_> = doc
        .root_element()
        .children()
        .filter(|node| node.has_tag_name("switch"))
        .collect();
    let is_native = |node: xml_dom::Node<'_, '_>| {
        node.attribute("data-merman-foreignobject-source") == Some("switch-native-fallback")
    };
    assert!(switches[0].children().any(is_native), "{out}");
    assert!(!switches[1].children().any(is_native), "{out}");
}

#[test]
fn foreign_object_fallback_places_defs_in_the_qualified_root() {
    let svg = concat!(
        r#"<s:svg xmlns:s="http://www.w3.org/2000/svg" xmlns="http://www.w3.org/2000/svg" id="diagram">"#,
        r#"<svg><foreignObject width="80" height="30"><div xmlns="http://www.w3.org/1999/xhtml">Label</div></foreignObject></svg>"#,
        "</s:svg><!-- literal </svg> -->",
    );
    let output = foreign_object_label_fallback_svg_text(svg);
    let doc = xml_dom::Document::parse(&output).unwrap();
    let reference = doc
        .descendants()
        .find(|node| node.has_tag_name("use"))
        .and_then(|node| node.attribute("href"))
        .and_then(|href| href.strip_prefix('#'))
        .expect("fallback instance has a fragment reference");
    let defs = doc
        .root_element()
        .children()
        .find(|node| node.has_tag_name("defs"))
        .unwrap();
    assert!(
        defs.children()
            .any(|node| node.attribute("id") == Some(reference))
    );
    assert!(output.ends_with("<!-- literal </svg> -->"));
}

#[test]
fn foreign_object_inside_switch_with_native_text_generates_tagged_fallback() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg"><switch><foreignObject x="150" y="50" width="550" height="50"><div class="journey-section" xmlns="http://www.w3.org/1999/xhtml" style="display: table; height: 100%; width: 100%;"><div class="label" style="display: table-cell; text-align: center; vertical-align: middle;">Go to work</div></div></foreignObject><text x="425" y="75" fill="#333"><tspan x="425" dy="0">Go to work</tspan></text></switch></svg>"##;
    let out = foreign_object_label_fallback_svg_text(svg);
    assert!(
        out.contains(r#"data-merman-foreignobject="fallback""#),
        "should generate fallback overlay: {out}"
    );
    assert!(
        out.contains(r#"data-merman-foreignobject-source="switch-native-fallback""#),
        "fallback should be tagged with switch source: {out}"
    );
}

#[test]
fn foreign_object_overlay_accounts_for_parent_translate() {
    let svg = r#"<svg viewBox="90 -310 425 99" xmlns="http://www.w3.org/2000/svg"><g transform="translate(183.3046875, -300)"><foreignObject width="33.390625" height="24"><div xmlns="http://www.w3.org/1999/xhtml"><p>Todo</p></div></foreignObject></g></svg>"#;
    let out = foreign_object_label_fallback_svg_text(svg);
    assert!(
        out.contains(r#"transform="translate(183.3046875, -300)""#)
            && out.contains(r#"x="16.6953125""#),
        "the local center plus the parent matrix must place x at 200"
    );
    assert!(
        out.contains(r#"y="12""#),
        "the local center plus the parent matrix must place y at -288"
    );
    assert!(
        out.contains(">Todo<"),
        "expected text content to be present"
    );
}

#[test]
fn foreign_object_overlay_renders_label_bkg_rect_when_present() {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg"><style>#d .labelBkg{background-color:rgba(232,232,232,0.5);}</style><g id="d"><foreignObject x="10" y="20" width="30" height="24"><div xmlns="http://www.w3.org/1999/xhtml" class="labelBkg"><p>Hello</p></div></foreignObject></g></svg>"#;
    let out = foreign_object_label_fallback_svg_text(svg);
    assert!(
        out.contains(r#"fill="rgba(232,232,232,0.5)""#),
        "expected labelBkg fill"
    );
    assert!(
        out.contains(r#"<rect x="0" y="0" width="30" height="24""#)
            && out.contains(r#"<use x="10" y="20""#),
        "expected rect with foreignObject bounds"
    );
}

#[test]
fn foreign_object_text_filter_keeps_background_outside_and_requires_the_real_reference() {
    let source = r##"<svg xmlns="http://www.w3.org/2000/svg"><style>.edgeLabel rect{opacity:.5;fill:red}</style><g class="edgeLabel" transform="translate(20,30)"><foreignObject width="80" height="24" style="overflow: visible;" data-merman-fallback-text-filter="url(#glow)"><div xmlns="http://www.w3.org/1999/xhtml" class="labelBkg" style="background:rgba(255,0,0,0.7)"><span class="edgeLabel" style=";background:transparent"><p style="background:transparent;filter:url(#glow);">Hello</p></span></div></foreignObject></g></svg>"##;
    let out = foreign_object_label_fallback_svg_text(source);
    let document = xml_dom::Document::parse(&out).unwrap();
    let filtered = document
        .descendants()
        .find(|n| n.attribute("filter") == Some("url(#glow)"))
        .unwrap();
    assert!(filtered.descendants().any(|n| n.has_tag_name("text")));
    assert!(!filtered.descendants().any(|n| n.has_tag_name("rect")));
    let background = filtered
        .parent()
        .unwrap()
        .children()
        .find(|n| n.has_tag_name("rect"))
        .unwrap();
    assert_eq!(background.attribute("fill"), Some("rgba(255,0,0,0.7)"));
    assert!(background.attribute("style").unwrap().contains("opacity:1"));
    assert!(
        filtered
            .ancestors()
            .any(|n| n.attribute("transform") == Some("translate(20,30)"))
    );
    for invalid in [
        source.replace("overflow: visible;", "overflow: visible;filter:url(#other)"),
        source.replace("<p style=", "<p xmlns=\"\" style="),
        source.replace("<style>", "<style>foreignObject{filter:none!important}"),
        source.replace("<style>", "<style>p{filter:none!important}"),
        source.replace("<style>", "<style>.labelBkg{opacity:.2}"),
        source.replace(
            "background:transparent\"><p",
            "background:transparent;transform:translateX(3px)\"><p",
        ),
        source.replace("filter:url(#glow);", "filter:url(#other);"),
        source.replace("Hello</p>", "Hello</p><p>Other</p>"),
        source.replace("Hello</p>", "Hello</p><span>Outside</span>"),
        source.replace("Hello</p>", "Hello</p>Outside"),
        source.replace("Hello</p>", "<span style='filter:none'>Hello</span></p>"),
        source.replace("data-merman-fallback-text-filter=", "ignored="),
        source.replace(
            ".edgeLabel rect{opacity:.5;fill:red}",
            "text{filter:none!important}",
        ),
        source.replace(
            ".edgeLabel rect{opacity:.5;fill:red}",
            ".edgeLabel rect{opacity:.2!important}",
        ),
    ] {
        let out = foreign_object_label_fallback_svg_text(&invalid);
        let document = xml_dom::Document::parse(&out).unwrap();
        assert!(
            !document
                .descendants()
                .any(|n| n.attribute("filter") == Some("url(#glow)")),
            "{invalid}\n{out}"
        );
        assert!(
            document
                .descendants()
                .any(|n| n.has_tag_name("text")
                    && n.text().is_some_and(|text| text.contains("Hello")))
        );
    }
}

const WRITER_TEXT_FILTER_TAG: &str =
    r##"<foreignObject data-merman-fallback-text-filter="url(#glyph.dot)">"##;

#[test]
fn writer_text_filter_preserves_expanded_xhtml_and_first_local_attributes() {
    let aliased = concat!(
        r#"<h:div xmlns:h="http://www.w3.org/1999/xhtm&#108;" xmlns:m="urn:meta" "#,
        r#"m:class="labelBkg" class="unused" m:style="display:table">"#,
        r#"&#xA0;<h:span m:class="edgeLabel"><h:p "#,
        r##"m:style="background:transparent&#59;filter:url(#glyph.dot);">"##,
        r#"<h:span>Label<h:br/>text</h:span></h:p></h:span></h:div>"#,
    );
    let project = |inner: &str| {
        super::writer_owned_fallback_text_filter(WRITER_TEXT_FILTER_TAG, inner, &mut || {
            Ok::<_, ()>(())
        })
        .unwrap()
    };
    assert_eq!(project(aliased), Some("url(#glyph.dot)"));
    for declined in [
        aliased.replace("xhtm&#108;", "svg"),
        aliased.replace("<h:br/>", r#"<h:br xmlns:h="urn:foreign"/>"#),
        aliased.replace("<h:br/>", "<h:BR/>"),
        aliased.replace("<h:br/>", r#"<h:br m:class="unowned"/>"#),
        aliased.replace(
            r#"m:class="labelBkg" class="unused""#,
            r#"class="unused" m:class="labelBkg""#,
        ),
        aliased.replace("&#xA0;", "&#x4E2D;"),
        aliased.replace(
            "</h:p></h:span>",
            "</h:p><![CDATA[not whitespace]]></h:span>",
        ),
        aliased.replace("</h:span></h:div>", "</h:div>"),
        format!("<?xml version='1.0'unknown='value'?>{aliased}"),
    ] {
        assert_eq!(project(&declined), None, "{declined}");
    }
}

#[test]
fn writer_text_filter_cancellation_respects_earliest_descendant_refusal() {
    let source = concat!(
        "\u{feff}<?probe prolog?><!-- before -->",
        r#"<div xmlns="http://www.w3.org/1999/xhtml" class="labelBkg" style="display:table">"#,
        "\r\n&#32;<![CDATA[ ]]><!-- direct -->",
        r#"<span class="edgeLabel" style="white-space:nowrap"><?probe inner?>"#,
        r##"<p style="background:transparent;filter:url(#glyph.dot);">"##,
        r#"A<![CDATA[B]]><span/>C<br/></p></span></div><!-- after -->"#,
    );
    let project = |inner: &str, stop: usize| {
        let mut polls = 0usize;
        let result =
            super::writer_owned_fallback_text_filter(WRITER_TEXT_FILTER_TAG, inner, &mut || {
                polls += 1;
                if polls == stop { Err(stop) } else { Ok(()) }
            });
        (result, polls)
    };
    let document = xml_dom::Document::parse(source).unwrap();
    let (result, total_polls) = project(source, usize::MAX);
    assert_eq!(result, Ok(Some("url(#glyph.dot)")));
    let before_descendants = total_polls - document.descendants().count();
    for (declined, is_text) in [
        (source.replace("&#32;", "&#x4E2D;"), true),
        (
            source.replace("<span/>C", r#"<span xmlns="urn:foreign"/>C"#),
            false,
        ),
    ] {
        let parsed = xml_dom::Document::parse(&declined).unwrap();
        let rejected_at = parsed
            .descendants()
            .position(|node| {
                if is_text {
                    node.is_text() && node.text().is_some_and(|text| text.contains('中'))
                } else {
                    node.is_element() && node.tag_name().namespace() == Some("urn:foreign")
                }
            })
            .unwrap();
        let expected = before_descendants + rejected_at + 1;
        assert_eq!(project(&declined, usize::MAX), (Ok(None), expected));
        for stop in [before_descendants + 1, expected] {
            assert_eq!(project(&declined, stop), (Err(stop), stop));
        }
        assert_eq!(project(&declined, expected + 1), (Ok(None), expected));
    }
}

#[test]
fn foreign_object_overlay_does_not_inherit_background_color_by_default() {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg"><g style="background-color:#ff0000"><foreignObject x="10" y="20" width="30" height="24"><div xmlns="http://www.w3.org/1999/xhtml" class="labelBkg"><p>Hello</p></div></foreignObject></g></svg>"#;
    let out = foreign_object_label_fallback_svg_text(svg);
    assert!(
        !out.contains(r##"fill="#ff0000""##),
        "background-color is not inherited by a child without a specified value: {out}"
    );

    let explicit_initial = r#"<svg xmlns="http://www.w3.org/2000/svg"><style>.labelBkg{background-color:initial}</style><foreignObject x="10" y="20" width="30" height="24"><div xmlns="http://www.w3.org/1999/xhtml" class="labelBkg"><p>Hello</p></div></foreignObject></svg>"#;
    let out = foreign_object_label_fallback_svg_text(explicit_initial);
    let fallback = out
        .split(r#"data-merman-foreignobject="fallback""#)
        .nth(1)
        .unwrap_or_else(|| panic!("expected fallback output: {out}"));
    assert!(
        !fallback.contains("rgba(232, 232, 232, 0.5)"),
        "explicit background-color: initial must not become the compatibility gray: {out}"
    );

    for clear in ["transparent", "initial", "unset", "rgba(0,0,0,0)", "#0000"] {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg"><style>.labelBkg{{background-color:#ff0000}}.labelBkg .clear{{background-color:{clear}}}</style><foreignObject x="10" y="20" width="30" height="24"><div xmlns="http://www.w3.org/1999/xhtml" class="labelBkg"><span class="clear">Hello</span></div></foreignObject></svg>"#,
        );
        let out = foreign_object_label_fallback_svg_text(&svg);
        let fallback = out
            .split(r#"data-merman-foreignobject="fallback""#)
            .nth(1)
            .unwrap_or_else(|| panic!("expected fallback output: {out}"));
        assert!(
            fallback.contains(r##"fill="#ff0000""##)
                && !fallback.contains("rgba(232, 232, 232, 0.5)"),
            "a specified {clear} descendant must leave its parent's background visible: {out}"
        );
    }

    let inherited_child = r#"<svg xmlns="http://www.w3.org/2000/svg"><style>.labelBkg{background-color:#ff0000}.labelBkg .keep{background-color:inherit}</style><foreignObject x="10" y="20" width="30" height="24"><div xmlns="http://www.w3.org/1999/xhtml" class="labelBkg"><span class="keep">Hello</span></div></foreignObject></svg>"#;
    let out = foreign_object_label_fallback_svg_text(inherited_child);
    assert!(
        out.contains(r##"fill="#ff0000""##),
        "an explicit inherit descendant must retain the nearest resolved background: {out}"
    );
}

#[test]
fn foreign_object_overlay_splits_literal_backslash_n() {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg"><g transform="translate(10, 20)"><foreignObject width="80" height="48"><div xmlns="http://www.w3.org/1999/xhtml"><p>Layer 7\nHTTP</p></div></foreignObject></g></svg>"#;
    let out = foreign_object_label_fallback_svg_text(svg);
    assert!(out.contains(">Layer 7<"), "got: {out}");
    assert!(out.contains(">HTTP<"), "got: {out}");
    assert!(
        !out.contains(">Layer 7\\nHTTP</text>"),
        "literal backslash-n should not remain in fallback text overlay: {out}"
    );
}

#[test]
fn foreign_object_overlay_propagates_style_context() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg"><g class="node selected" fill="#112233" style="font-size: 14px; font-family: Inter; font-weight: 600;"><foreignObject width="80" height="24"><div xmlns="http://www.w3.org/1999/xhtml" class="labelBkg host-label" style="color: #abcdef; font-style: italic;"><p>Hello</p></div></foreignObject></g></svg>"##;
    let out = foreign_object_label_fallback_svg_text(svg);

    assert!(
            out.contains(
                r#"class="merman-foreignobject-fallback" data-merman-source-classes="node selected labelBkg host-label""#
            ),
            "expected fallback group to retain source classes as inert metadata: {out}"
        );
    assert!(
            out.contains(
                r#"class="merman-foreignobject-fallback-text" data-merman-source-classes="node selected labelBkg host-label""#
            ),
            "expected fallback text to retain source classes as inert metadata: {out}"
        );
    assert!(
        out.contains(r##"fill="#abcdef""##),
        "expected inline HTML color to drive fallback fill: {out}"
    );
    assert!(
        out.contains("font-size: 14px")
            && out.contains("font-family: Inter")
            && out.contains("font-weight: 600")
            && out.contains("font-style: italic"),
        "expected font context to propagate: {out}"
    );
}

#[test]
fn foreign_object_overlay_uses_scoped_label_css_for_fallback_fill() {
    let svg = r##"<svg id="host-theme-block" xmlns="http://www.w3.org/2000/svg"><style>#host-theme-block{fill:#eeeeee;}#host-theme-block .node rect{fill:#111827;}#host-theme-block .label text,#host-theme-block span,#host-theme-block p{fill:#e5e7eb;color:#e5e7eb;}</style><g class="block"><g class="node flowchart-label"><g class="label"><foreignObject width="80" height="24"><div xmlns="http://www.w3.org/1999/xhtml"><p>Alpha</p></div></foreignObject></g></g></g></svg>"##;
    let out = foreign_object_label_fallback_svg_text(svg);

    assert!(
        out.contains(r##"fill="#e5e7eb""##),
        "expected scoped label CSS, not shape CSS/default fill, to drive fallback text: {out}"
    );
    assert!(
        !out.contains(r##"fill="#111827""##),
        "fallback text should not inherit node rectangle fill: {out}"
    );
}

#[test]
fn foreign_object_overlay_uses_root_fill_when_no_label_context_matches() {
    let svg = r##"<svg id="host-theme-root" xmlns="http://www.w3.org/2000/svg"><style>#host-theme-root{font-family:Inter;fill:#ddeeff;}#host-theme-root .node rect{fill:#111827;}</style><g><foreignObject width="80" height="24"><div xmlns="http://www.w3.org/1999/xhtml"><p>Alpha</p></div></foreignObject></g></svg>"##;
    let out = foreign_object_label_fallback_svg_text(svg);

    assert!(
        out.contains(r##"fill="#ddeeff""##),
        "expected root fill to be the final readable fallback: {out}"
    );
}

#[test]
fn foreign_object_overlay_ignores_non_stylesheet_markup_before_and_inside_style() {
    let svg = r##"<svg id="brace-theme" xmlns="http://www.w3.org/2000/svg"><!-- > <style>#brace-theme{fill:red;}</style> --><text>{</text><style><![CDATA[/* </style> */ #brace-theme{fill:#ddeeff;font-family:Inter;}#brace-theme .labelBkg{background-color:#c0ffee;}]]></style><g><foreignObject x="10" y="20" width="30" height="24"><div xmlns="http://www.w3.org/1999/xhtml" class="labelBkg"><p>Alpha</p></div></foreignObject></g></svg>"##;
    let out = foreign_object_label_fallback_svg_text(svg);

    assert!(
        out.contains(r##"fill="#ddeeff""##),
        "expected the real root rule after authored brace text to drive fallback text: {out}"
    );
    assert!(
        out.contains(r##"fill="#c0ffee""##)
            && out.contains(r#"<rect x="0" y="0" width="30" height="24""#)
            && out.contains(r#"<use x="10" y="20""#),
        "expected the real labelBkg rule after authored brace text to drive fallback background: {out}"
    );
    assert!(
        out.contains("font-family: Inter"),
        "expected root font declarations to remain indexed: {out}"
    );
}

#[test]
fn foreign_object_overlay_inherits_logical_xml_stylesheet_font_strings() {
    for serialized in [
        r##"font-family:&quot;A&amp;B&quot;,monospace;fill:#123456;"##,
        r##"font-family:"A&amp;B",monospace;fill:#123456;"##,
        r##"<![CDATA[font-family:"A&B",monospace;fill:#123456;]]>"##,
    ] {
        let css = if serialized.starts_with("<![CDATA[") {
            r##"<![CDATA[#root{font-family:"A&B",monospace;fill:#123456;}]]>"##.to_owned()
        } else {
            format!("#root{{{serialized}}}")
        };
        let svg = format!(
            r#"<svg id="root" xmlns="http://www.w3.org/2000/svg"><style>{css}</style><foreignObject width="80" height="24"><div xmlns="http://www.w3.org/1999/xhtml">Root</div></foreignObject></svg>"#
        );
        let output = foreign_object_label_fallback_svg_text(&svg);
        let document = xml_dom::Document::parse(&output).unwrap();
        let fallback = document
            .descendants()
            .find(|node| {
                node.has_tag_name("text")
                    && node.attribute("class") == Some("merman-foreignobject-fallback-text")
            })
            .expect("actual fallback text");
        assert_eq!(
            fallback
                .descendants()
                .filter(xml_dom::Node::is_text)
                .filter_map(|node| node.text())
                .collect::<String>(),
            "Root"
        );
        let style = fallback.attribute("style").unwrap();
        assert!(
            style.contains(r#"font-family: "A&B",monospace;"#),
            "logical font stack must inherit: {style}"
        );
        assert_eq!(fallback.attribute("fill"), Some("#123456"));
    }
}

#[test]
fn foreign_object_overlay_uses_logical_inline_font_attributes() {
    for (encoded, logical) in [
        ("&quot;Safe Font&quot;,monospace", "\"Safe Font\",monospace"),
        ("&quot;A&amp;B&quot;,monospace", "\"A&B\",monospace"),
    ] {
        for owner in ["svg", "g", "div", "span"] {
            let style = format!("style=\"font-family:{encoded};fill:#123456;\"");
            let attributes = |tag| if owner == tag { style.as_str() } else { "" };
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" {}><g {}><foreignObject width="80" height="24"><div xmlns="http://www.w3.org/1999/xhtml" {}><span {}>Label</span></div></foreignObject></g></svg>"#,
                attributes("svg"),
                attributes("g"),
                attributes("div"),
                attributes("span"),
            );
            let output = foreign_object_label_fallback_svg_text(&svg);
            let document = xml_dom::Document::parse(&output).unwrap();
            let fallback = document
                .descendants()
                .find(|node| {
                    node.has_tag_name("text")
                        && node.attribute("class") == Some("merman-foreignobject-fallback-text")
                })
                .expect("actual fallback text");
            let style = fallback.attribute("style").unwrap();
            assert!(
                style.contains(&format!("font-family: {logical};")),
                "{owner}/{encoded}: {style}"
            );
            assert_eq!(fallback.attribute("fill"), Some("#123456"));
        }
    }
}

#[test]
fn foreign_object_overlay_uses_root_font_context() {
    let svg = r##"<svg id="host-theme-root-font" xmlns="http://www.w3.org/2000/svg"><style>#host-theme-root-font{font-family:Inter,system-ui;font-size:14px;fill:#ddeeff;}</style><g><foreignObject width="80" height="21"><div xmlns="http://www.w3.org/1999/xhtml"><p>Alpha</p></div></foreignObject></g></svg>"##;
    let out = foreign_object_label_fallback_svg_text(svg);

    assert!(out.contains(r##"fill="#ddeeff""##), "got: {out}");
    assert!(out.contains("font-size: 14px"), "got: {out}");
    assert!(out.contains("font-family: Inter,system-ui"), "got: {out}");
}

#[test]
fn foreign_object_overlay_does_not_flatten_descendant_font_selector() {
    let svg = r#"<svg id="class-context" xmlns="http://www.w3.org/2000/svg"><style>#class-context{font-size:16px}.classLabel .label{font-size:10px}</style><g class="node"><g class="label"><foreignObject width="80" height="24"><div xmlns="http://www.w3.org/1999/xhtml"><span class="nodeLabel">Alpha</span></div></foreignObject></g></g></svg>"#;
    let out = foreign_object_label_fallback_svg_text(svg);

    assert!(
        out.contains("font-size: 16px"),
        "a missing .classLabel ancestor must not collapse the selector to .label: {out}"
    );
    assert!(
        !out.contains("font-size: 10px"),
        "the contextual 10px rule must not leak into the class-node label: {out}"
    );
}

#[test]
fn foreign_object_overlay_matches_real_descendant_font_selector() {
    let svg = r#"<svg id="class-context-positive" xmlns="http://www.w3.org/2000/svg"><style>#class-context-positive{font-size:16px}.classLabel .label{font-size:10px}</style><g class="classLabel"><g class="label"><foreignObject width="80" height="24"><div xmlns="http://www.w3.org/1999/xhtml"><span class="nodeLabel">Alpha</span></div></foreignObject></g></g></svg>"#;
    let out = foreign_object_label_fallback_svg_text(svg);

    assert!(
        out.contains("font-size: 10px"),
        "a fully matching contextual selector must remain effective: {out}"
    );
}

#[test]
fn foreign_object_overlay_does_not_match_svg_text_selector_to_xhtml_text() {
    let svg = r#"<svg id="element-context" xmlns="http://www.w3.org/2000/svg"><style>#element-context{font-size:16px}g.classGroup text{font-size:10px}</style><g class="classGroup"><foreignObject width="80" height="24"><div xmlns="http://www.w3.org/1999/xhtml"><span class="nodeLabel">Alpha</span></div></foreignObject></g></svg>"#;
    let out = foreign_object_label_fallback_svg_text(svg);

    assert!(
        out.contains("font-size: 16px"),
        "an SVG text selector must not match an XHTML span target: {out}"
    );
}

#[test]
fn foreign_object_overlay_inherits_font_size_presentation_attribute() {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg"><g font-size="20px"><foreignObject width="80" height="30"><div xmlns="http://www.w3.org/1999/xhtml"><span>Alpha</span></div></foreignObject></g></svg>"#;
    let out = foreign_object_label_fallback_svg_text(svg);

    assert!(
        out.contains("font-size: 20px"),
        "font-size presentation attributes must participate in inheritance: {out}"
    );
}

#[test]
fn foreign_object_overlay_uses_nested_xhtml_font_style() {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg"><g><foreignObject width="80" height="30"><div xmlns="http://www.w3.org/1999/xhtml" style="line-height:1.5"><span style="font-size:18px;font-style:italic">Alpha</span></div></foreignObject></g></svg>"#;
    let out = foreign_object_label_fallback_svg_text(svg);

    assert!(out.contains("font-size: 18px"), "got: {out}");
    assert!(out.contains("font-style: italic"), "got: {out}");
}

#[test]
fn foreign_object_overlay_matches_admitted_attribute_selectors() {
    let svg = r#"
<svg xmlns="http://www.w3.org/2000/svg"><style>[data-fallback-role=label][data-tags~=choice]{font-size:13px}</style><g><foreignObject width="80" height="30"><div xmlns="http://www.w3.org/1999/xhtml"><span data-fallback-role='label' data-tags="primary choice">Alpha</span></div></foreignObject></g></svg>"#;
    let out = foreign_object_label_fallback_svg_text(svg);

    assert!(out.contains("font-size: 13px"), "got: {out}");
}

#[test]
fn foreign_object_overlay_keeps_admitted_selector_siblings_and_rejects_invalid_lists() {
    let valid_but_unadmitted = r#"
<svg xmlns="http://www.w3.org/2000/svg"><style>span:hover,.nodeLabel{font-size:13px}</style><g><foreignObject width="80" height="30"><div xmlns="http://www.w3.org/1999/xhtml"><span class="nodeLabel">Alpha</span></div></foreignObject></g></svg>"#;
    let out = foreign_object_label_fallback_svg_text(valid_but_unadmitted);
    assert!(
        out.contains("font-size: 13px"),
        "a valid-but-unadmitted sibling must not discard an admitted branch: {out}"
    );

    for selector in [".a + .b", ".a ~ .b", "svg|a", "*|span", "a||b"] {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg"><style>{selector},.nodeLabel{{font-size:13px}}</style><g><foreignObject width="80" height="30"><div xmlns="http://www.w3.org/1999/xhtml"><span class="nodeLabel">Alpha</span></div></foreignObject></g></svg>"#,
        );
        let out = foreign_object_label_fallback_svg_text(&svg);
        assert!(
            out.contains("font-size: 13px"),
            "valid unsupported selector must preserve its admitted sibling ({selector}): {out}"
        );
    }

    let invalid = r#"
<svg xmlns="http://www.w3.org/2000/svg"><style>.nodeLabel,{font-size:13px}</style><g><foreignObject width="80" height="30"><div xmlns="http://www.w3.org/1999/xhtml"><span class="nodeLabel">Alpha</span></div></foreignObject></g></svg>"#;
    let out = foreign_object_label_fallback_svg_text(invalid);
    assert!(
        out.contains("font-size: 16px"),
        "an invalid ordinary selector list must discard its complete rule: {out}"
    );

    let malformed_combinator = r#"
<svg xmlns="http://www.w3.org/2000/svg"><style>span >> .nodeLabel{font-size:10px}</style><g><foreignObject width="80" height="30"><div xmlns="http://www.w3.org/1999/xhtml"><span class="nodeLabel">Alpha</span></div></foreignObject></g></svg>"#;
    let out = foreign_object_label_fallback_svg_text(malformed_combinator);
    assert!(
        out.contains("font-size: 16px") && !out.contains("font-size: 10px"),
        "malformed repeated child combinators must fail closed: {out}"
    );

    let malformed_compound = r#"
<svg xmlns="http://www.w3.org/2000/svg"><style>.nodeLabel,$bad{font-size:10px}</style><g><foreignObject width="80" height="30"><div xmlns="http://www.w3.org/1999/xhtml"><span class="nodeLabel">Alpha</span></div></foreignObject></g></svg>"#;
    let out = foreign_object_label_fallback_svg_text(malformed_compound);
    assert!(
        out.contains("font-size: 16px") && !out.contains("font-size: 10px"),
        "an invalid compound must invalidate its complete selector list: {out}"
    );

    for operator in ["|=", "^=", "*="] {
        let selector = format!("[data-tags{operator}choice],.nodeLabel");
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg"><style>{selector}{{font-size:13px}}</style><foreignObject width="80" height="30"><div xmlns="http://www.w3.org/1999/xhtml"><span class="nodeLabel">Alpha</span></div></foreignObject></svg>"#,
        );
        let out = foreign_object_label_fallback_svg_text(&svg);
        assert!(
            out.contains("font-size: 13px"),
            "a valid-but-unadmitted attribute operator must preserve an admitted sibling ({operator}): {out}"
        );
    }

    let malformed_attribute = r#"
<svg xmlns="http://www.w3.org/2000/svg"><style>[data-tags^=],.nodeLabel{font-size:13px}</style><foreignObject width="80" height="30"><div xmlns="http://www.w3.org/1999/xhtml"><span class="nodeLabel">Alpha</span></div></foreignObject></svg>"#;
    let out = foreign_object_label_fallback_svg_text(malformed_attribute);
    assert!(
        out.contains("font-size: 16px") && !out.contains("font-size: 13px"),
        "a malformed attribute selector must invalidate its complete selector list: {out}"
    );

    for malformed_selector in [
        "span:hover@bad",
        "span:hover$bad",
        "span:hover #",
        "span:hover .",
        "span:hover [data-tags=\"foo\" junk]",
        "a | b",
    ] {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg"><style>{malformed_selector},.nodeLabel{{font-size:13px}}</style><foreignObject width="80" height="30"><div xmlns="http://www.w3.org/1999/xhtml"><span class="nodeLabel">Alpha</span></div></foreignObject></svg>"#,
        );
        let out = foreign_object_label_fallback_svg_text(&svg);
        assert!(
            out.contains("font-size: 16px") && !out.contains("font-size: 13px"),
            "malformed unsupported selector must invalidate its sibling list ({malformed_selector}): {out}"
        );
    }
}

#[test]
fn foreign_object_overlay_skips_nested_at_rules_without_leaking_inner_selectors() {
    let svg = r#"
<svg xmlns="http://www.w3.org/2000/svg"><style>@media screen {.nodeLabel{font-size:10px}} .nodeLabel{font-size:14px}</style><g><foreignObject width="80" height="30"><div xmlns="http://www.w3.org/1999/xhtml"><span class="nodeLabel">Alpha</span></div></foreignObject></g></svg>"#;
    let out = foreign_object_label_fallback_svg_text(svg);
    assert!(
        out.contains("font-size: 14px"),
        "nested @media rules are outside the admitted fallback cascade and must not leak: {out}"
    );
    assert!(
        !out.contains("font-size: 10px"),
        "an inner at-rule selector must not be parsed as a top-level rule: {out}"
    );
}

#[test]
fn foreign_object_overlay_resolves_important_inline_and_invalid_value_cascade() {
    let stylesheet_important = r#"
<svg xmlns="http://www.w3.org/2000/svg"><style>.nodeLabel{font-size:12px !important}</style><g><foreignObject width="80" height="30"><div xmlns="http://www.w3.org/1999/xhtml"><span class="nodeLabel" style="font-size:14px">Alpha</span></div></foreignObject></g></svg>"#;
    let out = foreign_object_label_fallback_svg_text(stylesheet_important);
    assert!(out.contains("font-size: 12px"), "got: {out}");

    let inline_important = r#"
<svg xmlns="http://www.w3.org/2000/svg"><style>.nodeLabel{font-size:12px !important}</style><g><foreignObject width="80" height="30"><div xmlns="http://www.w3.org/1999/xhtml"><span class="nodeLabel" style="font-size:14px !important">Alpha</span></div></foreignObject></g></svg>"#;
    let out = foreign_object_label_fallback_svg_text(inline_important);
    assert!(out.contains("font-size: 14px"), "got: {out}");

    let unsupported_winner = r#"
<svg xmlns="http://www.w3.org/2000/svg"><style>.nodeLabel{font-size:14px;font-size:calc(2px) !important}</style><g><foreignObject width="80" height="30"><div xmlns="http://www.w3.org/1999/xhtml"><span class="nodeLabel">Alpha</span></div></foreignObject></g></svg>"#;
    let out = foreign_object_label_fallback_svg_text(unsupported_winner);
    assert!(
        out.contains("font-size: 14px"),
        "an unsupported high-priority value must not erase a lower valid declaration: {out}"
    );

    let invalid_non_metric_winner = r#"
<svg xmlns="http://www.w3.org/2000/svg"><style>.nodeLabel{font-weight:600;font-weight:9999 !important;font-style:italic;font-style:bogus !important;fill:#123456;fill:definitely-not-a-paint !important;color:#abcdef;color:none !important;color:VAR(--missing) !important}</style><g><foreignObject width="80" height="30"><div xmlns="http://www.w3.org/1999/xhtml"><span class="nodeLabel">Alpha</span></div></foreignObject></g></svg>"#;
    let out = foreign_object_label_fallback_svg_text(invalid_non_metric_winner);
    let fallback = out
        .split(r#"data-merman-foreignobject="fallback""#)
        .nth(1)
        .unwrap_or_else(|| panic!("expected fallback output: {out}"));
    assert!(fallback.contains("font-weight: 600"), "got: {out}");
    assert!(fallback.contains("font-style: italic"), "got: {out}");
    assert!(
        fallback.contains(r##"fill="#abcdef""##),
        "XHTML fallback text should prefer CSS color over SVG fill: {out}"
    );
    assert!(
        !fallback.contains("9999"),
        "invalid font weight leaked: {out}"
    );
    assert!(
        !fallback.contains("bogus"),
        "invalid font style leaked: {out}"
    );
    assert!(
        !fallback.contains("definitely-not-a-paint"),
        "invalid fill leaked: {out}"
    );
    assert!(
        !fallback.contains("VAR("),
        "case-insensitive var() leaked: {out}"
    );

    let invalid_relative_values = r#"
<svg xmlns="http://www.w3.org/2000/svg"><style>.nodeLabel{font-size:14px;line-height:1.5}.nodeLabel{font-size:20 px !important;line-height:1e308 !important}</style><g><foreignObject width="80" height="30"><div xmlns="http://www.w3.org/1999/xhtml"><span class="nodeLabel">Alpha</span></div></foreignObject></g></svg>"#;
    let out = foreign_object_label_fallback_svg_text(invalid_relative_values);
    let fallback = out
        .split(r#"data-merman-foreignobject="fallback""#)
        .nth(1)
        .unwrap_or_else(|| panic!("expected fallback output: {out}"));
    assert!(fallback.contains("font-size: 14px"), "got: {out}");
    assert!(fallback.contains("line-height: 21px"), "got: {out}");
    assert!(
        !fallback.contains("20 px") && !fallback.contains("inf"),
        "non-finite metric leaked: {out}"
    );
}

#[test]
fn foreign_object_overlay_rejects_malformed_functional_paints() {
    for invalid in [
        "rgb(foo)",
        "rgba(1)",
        "hsl(1 2 3)",
        "hsla(10,20%,30%,oops)",
        "rgb(1,2,3)garbage",
        "rgb(1, 2 3)",
        "hsl(1, 2% 3%)",
    ] {
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg"><style>.nodeLabel{{color:#123456;color:{invalid} !important}}</style><foreignObject width="80" height="30"><div xmlns="http://www.w3.org/1999/xhtml"><span class="nodeLabel">Alpha</span></div></foreignObject></svg>"##,
        );
        let out = foreign_object_label_fallback_svg_text(&svg);
        let fallback = out
            .split(r#"data-merman-foreignobject="fallback""#)
            .nth(1)
            .unwrap_or_else(|| panic!("expected fallback output: {out}"));
        assert!(
            fallback.contains(r##"fill="#123456""##) && !fallback.contains(invalid),
            "an invalid functional paint must not hide a lower valid declaration ({invalid}): {out}"
        );
    }

    for valid in [
        "rgb(18 52 86 / .5)",
        "rgb(18, 52, 86)",
        "hsl(210, 65%, 20%)",
    ] {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg"><style>.nodeLabel{{color:{valid}}}</style><foreignObject width="80" height="30"><div xmlns="http://www.w3.org/1999/xhtml"><span class="nodeLabel">Alpha</span></div></foreignObject></svg>"#,
        );
        let out = foreign_object_label_fallback_svg_text(&svg);
        assert!(
            out.contains(&format!(r#"fill="{valid}""#)),
            "a valid Mermaid functional paint must remain admitted ({valid}): {out}"
        );
    }
}

#[test]
fn foreign_object_overlay_keeps_late_universal_winners() {
    let mut svg = String::from(r#"<svg xmlns="http://www.w3.org/2000/svg"><style>"#);
    for _ in 0..cascade::MAX_UNIVERSAL_POSTINGS {
        svg.push_str("*{font-size:12px}");
    }
    svg.push_str(
            r#"*{font-size:19px}</style><foreignObject width="80" height="30"><div xmlns="http://www.w3.org/1999/xhtml"><span>Alpha</span></div></foreignObject></svg>"#,
        );

    let out = foreign_object_label_fallback_svg_text(&svg);
    let fallback = out
        .split(r#"data-merman-foreignobject="fallback""#)
        .nth(1)
        .unwrap_or_else(|| panic!("expected fallback output: {out}"));
    assert!(
        fallback.contains("font-size: 12px") && !fallback.contains("font-size: 19px"),
        "the infallible helper must ignore universal rules beyond its bounded bucket: {out}"
    );
}

#[test]
fn foreign_object_overlay_rejects_universal_selector_overflow_in_controlled_path() {
    let mut svg = String::from(r#"<svg xmlns="http://www.w3.org/2000/svg"><style>"#);
    for _ in 0..=cascade::MAX_UNIVERSAL_POSTINGS {
        svg.push_str("*{font-size:12px}");
    }
    svg.push_str(
            r#"</style><foreignObject width="80" height="30"><div xmlns="http://www.w3.org/1999/xhtml"><span>Alpha</span></div></foreignObject></svg>"#,
        );

    let measurer = DeterministicTextMeasurer::default();
    let mut checkpoint = || Ok::<(), &'static str>(());
    let mut selector_limit = |actual, maximum| {
        assert_eq!(actual, cascade::MAX_UNIVERSAL_POSTINGS + 1);
        assert_eq!(maximum, cascade::MAX_UNIVERSAL_POSTINGS);
        Err("selector limit")
    };
    let mut preflight = |_, _| Ok::<(), &'static str>(());
    let result = super::foreign_object_label_fallback_svg_text_with_checkpoints(
        &svg,
        &measurer,
        &mut checkpoint,
        &mut selector_limit,
        &mut preflight,
        &mut |_| Ok::<(), &'static str>(()),
    );

    assert_eq!(result, Err("selector limit"));
}

#[test]
fn foreign_object_overlay_bounds_ordinary_selector_postings() {
    let mut svg = String::from(r#"<svg xmlns="http://www.w3.org/2000/svg"><style>"#);
    for index in 0..cascade::MAX_SELECTOR_POSTINGS {
        if index > 0 {
            svg.push(',');
        }
        svg.push_str(".posting");
        svg.push_str(&index.to_string());
    }
    svg.push_str(r#"{font-size:12px}.nodeLabel{font-size:19px}</style><foreignObject width="80" height="30"><div xmlns="http://www.w3.org/1999/xhtml"><span class="nodeLabel posting"#);
    svg.push_str(&(cascade::MAX_SELECTOR_POSTINGS - 1).to_string());
    svg.push_str(r#"">Alpha</span></div></foreignObject></svg>"#);

    let out = foreign_object_label_fallback_svg_text(&svg);
    let fallback = out
        .split(r#"data-merman-foreignobject="fallback""#)
        .nth(1)
        .unwrap_or_else(|| panic!("expected fallback output: {out}"));
    assert!(
        fallback.contains("font-size: 12px") && !fallback.contains("font-size: 19px"),
        "the infallible helper must ignore ordinary postings beyond the private cap: {out}"
    );

    let measurer = DeterministicTextMeasurer::default();
    let mut checkpoint = || Ok::<(), &'static str>(());
    let mut selector_limit = |actual, maximum| {
        assert_eq!(actual, cascade::MAX_SELECTOR_POSTINGS + 1);
        assert_eq!(maximum, cascade::MAX_SELECTOR_POSTINGS);
        Err("selector limit")
    };
    let mut preflight = |_, _| Ok::<(), &'static str>(());
    let result = super::foreign_object_label_fallback_svg_text_with_checkpoints(
        &svg,
        &measurer,
        &mut checkpoint,
        &mut selector_limit,
        &mut preflight,
        &mut |_| Ok::<(), &'static str>(()),
    );

    assert_eq!(result, Err("selector limit"));
}

#[test]
fn foreign_object_overlay_rejects_oversized_selector_stylesheet() {
    let mut svg = String::from(r#"<svg xmlns="http://www.w3.org/2000/svg"><style>"#);
    svg.extend(std::iter::repeat_n(
        ' ',
        cascade::MAX_SELECTOR_STYLESHEET_BYTES + 1,
    ));
    svg.push_str(
            r#"</style><foreignObject width="80" height="30"><div xmlns="http://www.w3.org/1999/xhtml"><span>Alpha</span></div></foreignObject></svg>"#,
        );

    let measurer = DeterministicTextMeasurer::default();
    let mut checkpoint = || Ok::<(), &'static str>(());
    let mut selector_limit = |actual, maximum| {
        assert_eq!(actual, cascade::MAX_SELECTOR_STYLESHEET_BYTES + 1);
        assert_eq!(maximum, cascade::MAX_SELECTOR_STYLESHEET_BYTES);
        Err("selector limit")
    };
    let mut preflight = |_, _| Ok::<(), &'static str>(());
    let result = super::foreign_object_label_fallback_svg_text_with_checkpoints(
        &svg,
        &measurer,
        &mut checkpoint,
        &mut selector_limit,
        &mut preflight,
        &mut |_| Ok::<(), &'static str>(()),
    );

    assert_eq!(result, Err("selector limit"));
}

#[test]
fn foreign_object_overlay_discards_a_rule_over_the_declaration_cap() {
    let mut svg = String::from(
        r#"<svg xmlns="http://www.w3.org/2000/svg"><style>.nodeLabel{font-size:12px;"#,
    );
    for _ in 1..cascade::MAX_SELECTOR_DECLARATIONS_PER_RULE {
        svg.push_str("font-weight:400;");
    }
    svg.push_str(
            r#"font-size:19px}</style><foreignObject width="80" height="30"><div xmlns="http://www.w3.org/1999/xhtml"><span class="nodeLabel">Alpha</span></div></foreignObject></svg>"#,
        );

    let out = foreign_object_label_fallback_svg_text(&svg);
    let fallback = out
        .split(r#"data-merman-foreignobject="fallback""#)
        .nth(1)
        .unwrap_or_else(|| panic!("expected fallback output: {out}"));
    assert!(
        fallback.contains("font-size: 16px")
            && !fallback.contains("font-size: 12px")
            && !fallback.contains("font-size: 19px"),
        "an over-limit declaration block must be discarded atomically: {out}"
    );

    let measurer = DeterministicTextMeasurer::default();
    let mut checkpoint = || Ok::<(), &'static str>(());
    let mut selector_limit = |actual, maximum| {
        assert_eq!(actual, cascade::MAX_SELECTOR_DECLARATIONS_PER_RULE + 1);
        assert_eq!(maximum, cascade::MAX_SELECTOR_DECLARATIONS_PER_RULE);
        Err("selector limit")
    };
    let mut preflight = |_, _| Ok::<(), &'static str>(());
    let result = super::foreign_object_label_fallback_svg_text_with_checkpoints(
        &svg,
        &measurer,
        &mut checkpoint,
        &mut selector_limit,
        &mut preflight,
        &mut |_| Ok::<(), &'static str>(()),
    );
    assert_eq!(result, Err("selector limit"));
}

#[test]
fn foreign_object_overlay_discards_a_selector_list_over_the_component_cap() {
    let mut svg = String::from(r#"<svg xmlns="http://www.w3.org/2000/svg"><style>.nodeLabel"#);
    for _ in 0..cascade::MAX_SELECTOR_COMPONENTS_PER_BRANCH {
        svg.push_str(".extra");
    }
    svg.push_str(
            r#",.nodeLabel{font-size:19px}</style><foreignObject width="80" height="30"><div xmlns="http://www.w3.org/1999/xhtml"><span class="nodeLabel">Alpha</span></div></foreignObject></svg>"#,
        );

    let out = foreign_object_label_fallback_svg_text(&svg);
    let fallback = out
        .split(r#"data-merman-foreignobject="fallback""#)
        .nth(1)
        .unwrap_or_else(|| panic!("expected fallback output: {out}"));
    assert!(
        fallback.contains("font-size: 16px") && !fallback.contains("font-size: 19px"),
        "a selector-list resource overflow must not retain an admitted sibling: {out}"
    );

    let measurer = DeterministicTextMeasurer::default();
    let mut checkpoint = || Ok::<(), &'static str>(());
    let mut selector_limit = |actual, maximum| {
        assert_eq!(actual, cascade::MAX_SELECTOR_COMPONENTS_PER_BRANCH + 1);
        assert_eq!(maximum, cascade::MAX_SELECTOR_COMPONENTS_PER_BRANCH);
        Err("selector limit")
    };
    let mut preflight = |_, _| Ok::<(), &'static str>(());
    let result = super::foreign_object_label_fallback_svg_text_with_checkpoints(
        &svg,
        &measurer,
        &mut checkpoint,
        &mut selector_limit,
        &mut preflight,
        &mut |_| Ok::<(), &'static str>(()),
    );
    assert_eq!(result, Err("selector limit"));
}

#[test]
fn foreign_object_overlay_accounts_for_source_selector_width_in_match_work() {
    let mut svg = String::from(r#"<svg xmlns="http://www.w3.org/2000/svg"><style>"#);
    for index in 0..512 {
        if index > 0 {
            svg.push(',');
        }
        svg.push_str(".hit.missing");
        svg.push_str(&index.to_string());
    }
    svg.push_str(
            r#"{font-size:12px}.hit{font-size:19px}</style><foreignObject width="80" height="30"><div xmlns="http://www.w3.org/1999/xhtml"><span class="hit"#,
        );
    for index in 0..3000 {
        svg.push_str(" filler");
        svg.push_str(&index.to_string());
    }
    svg.push_str(r#"">Alpha</span></div></foreignObject></svg>"#);

    let out = foreign_object_label_fallback_svg_text(&svg);
    let fallback = out
        .split(r#"data-merman-foreignobject="fallback""#)
        .nth(1)
        .unwrap_or_else(|| panic!("expected fallback output"));
    assert!(
        fallback.contains("font-size: 16px")
            && !fallback.contains("font-size: 12px")
            && !fallback.contains("font-size: 19px"),
        "an exhausted match budget must skip all stylesheet candidates for the element"
    );

    let measurer = DeterministicTextMeasurer::default();
    let mut checkpoint = || Ok::<(), &'static str>(());
    let mut selector_limit = |actual, maximum| {
        assert!(actual > maximum);
        assert_eq!(maximum, cascade::MAX_SELECTOR_MATCH_WORK);
        Err("selector limit")
    };
    let mut preflight = |_, _| Ok::<(), &'static str>(());
    let result = super::foreign_object_label_fallback_svg_text_with_checkpoints(
        &svg,
        &measurer,
        &mut checkpoint,
        &mut selector_limit,
        &mut preflight,
        &mut |_| Ok::<(), &'static str>(()),
    );
    assert_eq!(result, Err("selector limit"));
}

#[test]
fn foreign_object_overlay_bounds_source_ancestry_before_building_paths() {
    let mut svg =
        String::from(r#"<svg xmlns="http://www.w3.org/2000/svg"><style>a{font-size:12px}</style>"#);
    for _ in 0..=super::MAX_SELECTOR_ANCESTRY_DEPTH {
        svg.push_str("<a>");
    }
    svg.push_str(
            r#"<foreignObject width="80" height="30"><div xmlns="http://www.w3.org/1999/xhtml">Alpha</div></foreignObject>"#,
        );
    for _ in 0..=super::MAX_SELECTOR_ANCESTRY_DEPTH {
        svg.push_str("</a>");
    }
    svg.push_str("</svg>");

    let out = foreign_object_label_fallback_svg_text(&svg);
    let fallback = out
        .split(r#"data-merman-foreignobject="fallback""#)
        .nth(1)
        .unwrap_or_else(|| panic!("expected fallback output: {out}"));
    assert!(
        fallback.contains("font-size: 16px") && !fallback.contains("font-size: 12px"),
        "an over-deep source path must use the bounded fallback defaults: {out}"
    );

    let measurer = DeterministicTextMeasurer::default();
    let mut checkpoint = || Ok::<(), &'static str>(());
    let mut selector_limit = |actual, maximum| {
        assert_eq!(actual, super::MAX_SELECTOR_ANCESTRY_DEPTH + 1);
        assert_eq!(maximum, super::MAX_SELECTOR_ANCESTRY_DEPTH);
        Err("selector limit")
    };
    let mut preflight = |_, _| Ok::<(), &'static str>(());
    let result = super::foreign_object_label_fallback_svg_text_with_checkpoints(
        &svg,
        &measurer,
        &mut checkpoint,
        &mut selector_limit,
        &mut preflight,
        &mut |_| Ok::<(), &'static str>(()),
    );
    assert_eq!(result, Err("selector limit"));
}

#[test]
fn foreign_object_overlay_resolves_nested_label_background_descendants() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg"><style>.labelBkg .nested{background-color:#c0ffee}</style><foreignObject width="80" height="30"><div xmlns="http://www.w3.org/1999/xhtml" class="labelBkg"><span class="nested">Alpha</span></div></foreignObject></svg>"##;
    let out = foreign_object_label_fallback_svg_text(svg);

    assert!(
        out.contains(r##"fill="#c0ffee""##),
        "a nested XHTML background declaration must drive the fallback rect: {out}"
    );
}

#[test]
fn foreign_object_overlay_resolves_classless_common_background_owner() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg"><style>.edgeLabel{background-color:#c0ffee}</style><foreignObject width="80" height="30"><div xmlns="http://www.w3.org/1999/xhtml"><span class="edgeLabel">Alpha</span></div></foreignObject></svg>"##;
    let out = foreign_object_label_fallback_svg_text(svg);

    assert!(
        has_background_rect(&out, "#c0ffee", "80", "30"),
        "a classless common XHTML background owner must drive the fallback rect: {out}"
    );

    let shorthand = r##"<svg xmlns="http://www.w3.org/2000/svg"><style>.edgeLabel{background:#ececff}</style><foreignObject width="80" height="30"><div xmlns="http://www.w3.org/1999/xhtml"><span class="edgeLabel">Alpha</span></div></foreignObject></svg>"##;
    let out = foreign_object_label_fallback_svg_text(shorthand);
    assert!(
        has_background_rect(&out, "#ececff", "80", "30"),
        "a color-only background shorthand must resolve on the real XHTML owner: {out}"
    );

    let current_color = r##"<svg xmlns="http://www.w3.org/2000/svg"><style>.edgeLabel{color:#123456;background-color:currentColor}</style><foreignObject width="80" height="30"><div xmlns="http://www.w3.org/1999/xhtml"><span class="edgeLabel">Alpha</span></div></foreignObject></svg>"##;
    let out = foreign_object_label_fallback_svg_text(current_color);
    assert!(
        has_background_rect(&out, "#123456", "80", "30") && !out.contains(r#"fill="currentcolor""#),
        "background currentColor must be materialized before leaving XHTML context: {out}"
    );
}

#[test]
fn foreign_object_overlay_does_not_expand_partial_run_background() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg"><style>.highlight{background-color:#c0ffee}</style><foreignObject width="80" height="30"><div xmlns="http://www.w3.org/1999/xhtml"><span class="highlight">Alpha</span><span>Beta</span></div></foreignObject></svg>"##;
    let out = foreign_object_label_fallback_svg_text(svg);

    assert!(
        !has_background_rect(&out, "#c0ffee", "80", "30"),
        "a background that covers only one rich-text run must not expand to the complete fallback label: {out}"
    );
}

#[test]
fn foreign_object_overlay_classifies_common_xhtml_type_selectors() {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg"><style>a{font-size:13px}code{font-weight:600}label{font-style:italic}</style><foreignObject width="80" height="30"><div xmlns="http://www.w3.org/1999/xhtml"><label><code><a>Alpha</a></code></label></div></foreignObject></svg>"#;
    let out = foreign_object_label_fallback_svg_text(svg);

    assert!(out.contains("font-size: 13px"), "got: {out}");
    assert!(out.contains("font-weight: 600"), "got: {out}");
    assert!(out.contains("font-style: italic"), "got: {out}");
}

#[test]
fn foreign_object_overlay_keeps_unprefixed_type_selectors_namespace_neutral() {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg"><style>a{font-size:13px}</style><a><foreignObject width="80" height="30"><div xmlns="http://www.w3.org/1999/xhtml"><span>Alpha</span></div></foreignObject></a></svg>"#;
    let out = foreign_object_label_fallback_svg_text(svg);

    assert!(
        out.contains("font-size: 13px"),
        "an unprefixed type selector must match the real SVG ancestor namespace: {out}"
    );
}

#[test]
fn foreign_object_overlay_resolves_specified_values_before_inheritance_and_source_order() {
    let inherited_important = r#"
<svg xmlns="http://www.w3.org/2000/svg"><style>#root{font-size:20px !important}.nodeLabel{font-size:14px}</style><g id="root"><foreignObject width="80" height="30"><div xmlns="http://www.w3.org/1999/xhtml"><span class="nodeLabel">Alpha</span></div></foreignObject></g></svg>"#;
    let out = foreign_object_label_fallback_svg_text(inherited_important);
    assert!(
        out.contains("font-size: 14px"),
        "a child's specified normal value must win before inheriting a parent's important value: {out}"
    );

    let presentation_vs_stylesheet = r#"
<svg xmlns="http://www.w3.org/2000/svg"><style>.host{font-size:12px}</style><g class="host" font-size="20px"><foreignObject width="80" height="30"><div xmlns="http://www.w3.org/1999/xhtml"><span>Alpha</span></div></foreignObject></g></svg>"#;
    let out = foreign_object_label_fallback_svg_text(presentation_vs_stylesheet);
    assert!(
        out.contains("font-size: 12px"),
        "stylesheet declarations must follow presentation attributes in author source order: {out}"
    );

    let source_order = r#"
<svg xmlns="http://www.w3.org/2000/svg"><style>.nodeLabel{font-size:12px}</style><g><foreignObject width="80" height="30"><div xmlns="http://www.w3.org/1999/xhtml"><span class="nodeLabel">Alpha</span></div></foreignObject></g><style/><style><![CDATA[.nodeLabel{font-size:14px}]]></style></svg>"#;
    let out = foreign_object_label_fallback_svg_text(source_order);
    assert!(
        out.contains("font-size: 14px"),
        "later equal-specificity declarations must win by stylesheet source order: {out}"
    );
}

#[test]
fn foreign_object_overlay_uses_root_rem_and_measurement_matches_emission() {
    let svg = r#"
<svg style="font-size:20px" xmlns="http://www.w3.org/2000/svg"><g style="font-size:10px"><foreignObject width="80" height="60"><div xmlns="http://www.w3.org/1999/xhtml" style="white-space:normal;width:80px;line-height:1.5"><span style="font-size:2rem;font-family:Inter;font-weight:600;font-style:italic">Alpha</span></div></foreignObject></g></svg>"#;
    let measurer = RecordingMeasurer::default();
    let out = render_fallback(svg, &measurer);
    let styles = measurer.styles.borrow();

    assert!(
        styles.iter().any(|style| {
            style.font_size == 40.0
                && style.font_family.as_deref() == Some("Inter")
                && style.font_weight.as_deref() == Some("600")
                && style.font_style.as_deref() == Some("italic")
        }),
        "measurement must receive the resolved typography: {styles:?}"
    );
    assert!(out.contains("font-size: 40px"), "got: {out}");
    assert!(out.contains("font-family: Inter"), "got: {out}");
    assert!(out.contains("font-weight: 600"), "got: {out}");
    assert!(out.contains("font-style: italic"), "got: {out}");
    assert!(out.contains("line-height: 60px"), "got: {out}");
}

#[test]
fn foreign_object_overlay_preserves_inherited_line_height_forms() {
    let multiplier = r#"
<svg xmlns="http://www.w3.org/2000/svg"><g><foreignObject width="80" height="48"><div xmlns="http://www.w3.org/1999/xhtml" style="line-height:1.5"><span style="font-size:20px">Alpha</span></div></foreignObject></g></svg>"#;
    let out = foreign_object_label_fallback_svg_text(multiplier);
    assert!(
        out.contains("font-size: 20px") && out.contains("line-height: 30px"),
        "a unitless inherited line-height must scale at the child font size: {out}"
    );

    let absolute = r#"
<svg xmlns="http://www.w3.org/2000/svg"><g><foreignObject width="80" height="48"><div xmlns="http://www.w3.org/1999/xhtml" style="line-height:24px"><span style="font-size:20px">Alpha</span></div></foreignObject></g></svg>"#;
    let out = foreign_object_label_fallback_svg_text(absolute);
    assert!(
        out.contains("font-size: 20px") && out.contains("line-height: 24px"),
        "an absolute inherited line-height must remain absolute: {out}"
    );
}

#[test]
fn foreign_object_overlay_preserves_each_mixed_text_leaf_typography() {
    let svg = r#"
<svg xmlns="http://www.w3.org/2000/svg"><g><foreignObject width="80" height="30"><div xmlns="http://www.w3.org/1999/xhtml" style="font-size:14px"><span>Alpha</span><strong style="font-size:20px">Beta</strong></div></foreignObject></g></svg>"#;
    let out = foreign_object_label_fallback_svg_text(svg);

    assert!(
        out.contains("font-size: 14px"),
        "the row keeps its common ancestor's base typography: {out}"
    );
    assert!(
        out.contains("font-size: 20px"),
        "the styled leaf retains its own measured typography: {out}"
    );
}

#[test]
fn foreign_object_overlay_reads_unicode_root_style_identity() {
    let svg = r##"<svg id="图表-α" xmlns="http://www.w3.org/2000/svg"><style>#图表-α{font-family:Inter;font-size:14px;fill:#ddeeff;}</style><g><foreignObject width="80" height="21"><div xmlns="http://www.w3.org/1999/xhtml"><p>Alpha</p></div></foreignObject></g></svg>"##;
    let out = foreign_object_label_fallback_svg_text(svg);

    assert!(out.contains(r##"fill="#ddeeff""##), "got: {out}");
    assert!(out.contains("font-family: Inter"), "got: {out}");
}

#[test]
fn foreign_object_overlay_does_not_put_structural_label_class_on_text() {
    let svg = r##"<svg id="host-theme-edge-label" xmlns="http://www.w3.org/2000/svg"><style>#host-theme-edge-label .edgeLabel .label{fill:#665c54;font-size:14px;}#host-theme-edge-label .edgeLabel .label text{fill:#ebdbb2;}</style><g class="edgeLabel"><g class="label"><foreignObject width="80" height="21"><div xmlns="http://www.w3.org/1999/xhtml" class="labelBkg"><span class="edgeLabel">places</span></div></foreignObject></g></g></svg>"##;
    let out = foreign_object_label_fallback_svg_text(svg);
    let text_tag_start = out
        .find(r#"<text "#)
        .unwrap_or_else(|| panic!("expected fallback text: {out}"));
    let text_tag_end = out[text_tag_start..]
        .find('>')
        .map(|offset| text_tag_start + offset)
        .unwrap_or_else(|| panic!("expected fallback text tag end: {out}"));
    let text_tag = &out[text_tag_start..=text_tag_end];

    assert!(text_tag.contains(r##"fill="#665c54""##), "got: {out}");
    assert!(
        !text_tag.contains(r##"fill="#ebdbb2""##),
        "the SVG-only `text` branch must not match the XHTML source leaf: {out}"
    );
    assert!(
        text_tag.contains(r#"class="merman-foreignobject-fallback-text""#)
            && text_tag.contains(r#"data-merman-source-classes="edgeLabel label labelBkg""#),
        "fallback text should retain source classes without making them live selectors: {out}"
    );
}

#[test]
fn foreign_object_overlay_decodes_double_escaped_html_entities_for_fallback_text() {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg"><g><foreignObject width="1000" height="24"><div xmlns="http://www.w3.org/1999/xhtml"><p>List&amp;lt;Animal&amp;gt; &amp;amp; friends &amp;apos;x&amp;apos; &amp;quot;y&amp;quot; &amp;#39;z&amp;#39; &amp;#x2F;</p></div></foreignObject></g></svg>"#;
    let out = foreign_object_label_fallback_svg_text(svg);

    assert!(
        out.contains(">List&lt;Animal&gt; &amp; friends 'x' \"y\" 'z' /<"),
        "expected fallback text to avoid double-escaped entities: {out}"
    );
    let fallback = &out[out
        .find(r#"data-merman-foreignobject="fallback""#)
        .expect("fallback group")..];
    assert!(!fallback.contains("&amp;lt;"), "got: {fallback}");
    assert!(!fallback.contains("&amp;gt;"), "got: {fallback}");
    assert!(!fallback.contains("&amp;amp;"), "got: {fallback}");
    assert!(!fallback.contains("&amp;apos;"), "got: {fallback}");
    assert!(!fallback.contains("&amp;quot;"), "got: {fallback}");
    assert!(!fallback.contains("&amp;#"), "got: {fallback}");
}

#[test]
fn foreign_object_overlay_wraps_break_spaces_labels_to_foreign_object_width() {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg"><g transform="translate(20, 30)"><foreignObject width="200" height="48"><div xmlns="http://www.w3.org/1999/xhtml" style="display: table; white-space: break-spaces; line-height: 1.5; max-width: 200px; text-align: center; width: 200px;"><span class="nodeLabel">Import / WebSurface / Data Egress Gates</span></div></foreignObject></g></svg>"#;
    let out = foreign_object_label_fallback_svg_text(svg);

    assert!(
        !out.contains(">Import / WebSurface / Data Egress Gates</text>"),
        "fallback text should inherit Mermaid HTML soft wrapping instead of flattening into one SVG text line: {out}"
    );
    let fallback = out
        .split(r#"data-merman-foreignobject="fallback""#)
        .nth(1)
        .expect("fallback group");
    assert!(
        fallback.contains("Import") && fallback.contains("Egress Gates"),
        "fallback text should preserve all visible content: {out}"
    );
    assert_eq!(
        fallback
            .matches("merman-foreignobject-fallback-text")
            .count(),
        2,
        "the deterministic fallback should fit this label in two readable rows: {out}"
    );
}

#[test]
fn foreign_object_overlay_uses_layout_breaks_for_unicode_and_long_paths() {
    use crate::text::{TextStyle, WrapMode};

    let measurer = DeterministicTextMeasurer::default().with_width_callback(|text, _| {
        text.chars().filter(|ch| *ch != '\u{200b}').count() as f64 * 10.0
    });
    for (label, limit, expected_rows) in [
        ("alpha-beta", 60.0, vec!["alpha-", "beta"]),
        ("alpha\u{200b}beta", 50.0, vec!["alpha\u{200b}", "beta"]),
        ("负责人审批", 20.0, vec!["负责", "人审", "批"]),
        ("a  b", 20.0, vec!["a ", " b"]),
        ("unbreakable", 20.0, vec!["unbreakable"]),
        ("alpha\u{a0}beta", 50.0, vec!["alpha\u{a0}beta"]),
        ("alpha\u{2011}beta", 50.0, vec!["alpha\u{2011}beta"]),
        ("https://x.test/a/b", 50.0, vec!["https://x.test/a/b"]),
        (
            "docs/plans/2026-10-11-release-checklist.final.md",
            200.0,
            vec!["docs/plans/2026-10-", "11-release-", "checklist.final.md"],
        ),
        (
            "src/components/navigation/sidebar-tree.tsx",
            200.0,
            vec!["src/components/navigation/sidebar-", "tree.tsx"],
        ),
    ] {
        let metrics = measurer.measure_wrapped(
            label,
            &TextStyle::default(),
            Some(limit),
            WrapMode::HtmlLike,
        );
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" style="font-size:16px"><foreignObject width="{}" height="{}"><div xmlns="http://www.w3.org/1999/xhtml" style="white-space:break-spaces;max-width:{limit}px;width:{limit}px"><span>{label}</span></div></foreignObject></svg>"#,
            metrics.width, metrics.height,
        );
        let output = render_fallback(&svg, measurer.as_ref());
        let document = xml_dom::Document::parse(&output).expect("valid fallback SVG");
        let rows: Vec<_> = document
            .descendants()
            .filter(|node| {
                node.has_tag_name("text")
                    && node.attribute("class") == Some("merman-foreignobject-fallback-text")
            })
            .map(|node| node.text().unwrap_or(""))
            .collect();
        assert_eq!(rows, expected_rows, "label={label:?}");
        assert_eq!(rows.concat(), label, "visible content must be preserved");
        assert_eq!(rows.len(), metrics.line_count, "label={label:?}");
        assert!(
            document
                .descendants()
                .filter(|node| node.has_tag_name("text"))
                .all(
                    |node| node.attribute(("http://www.w3.org/XML/1998/namespace", "space"))
                        == Some("preserve")
                )
        );
        assert!(rows.iter().all(|row| {
            measurer
                .measure_wrapped(row, &TextStyle::default(), None, WrapMode::HtmlLike)
                .width
                <= metrics.width
        }));
    }
}

#[test]
fn foreign_object_overlay_collapses_spaces_for_normal_and_pre_line_wrapping() {
    let measurer = DeterministicTextMeasurer::default()
        .with_width_callback(|text, _| text.chars().count() as f64 * 10.0);
    for white_space in ["normal", "pre-line"] {
        for (label, limit, expected_rows) in [
            ("a    b", 20.0, vec!["a", "b"]),
            ("a\t\tb", 20.0, vec!["a", "b"]),
            ("a    b", 30.0, vec!["a b"]),
            ("a\u{a0}b", 20.0, vec!["a\u{a0}b"]),
            ("alpha-beta", 60.0, vec!["alpha-", "beta"]),
        ] {
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" style="font-size:16px"><foreignObject width="{limit}" height="48"><div xmlns="http://www.w3.org/1999/xhtml" style="white-space:{white_space};width:{limit}px">{label}</div></foreignObject></svg>"#,
            );
            let output = render_fallback(&svg, measurer.as_ref());
            let document = xml_dom::Document::parse(&output).expect("valid fallback SVG");
            let rows: Vec<_> = document
                .descendants()
                .filter(|node| node.has_tag_name("text"))
                .map(|node| node.text().unwrap_or(""))
                .collect();
            assert_eq!(
                rows, expected_rows,
                "white-space={white_space}, label={label:?}"
            );
        }
    }
}

#[test]
fn foreign_object_overlay_hangs_preserved_trailing_spaces_for_pre_wrap() {
    let measurer = DeterministicTextMeasurer::default().with_width_callback(|text, _| {
        // Model a kerning pair so hanging width cannot be obtained by adding space widths.
        text.chars().count() as f64 * 10.0 - if text.contains("a ") { 8.0 } else { 0.0 }
    });
    for label in ["a    b", "aaaa    b"] {
        for (anchor, expected_x) in [
            ("start", [0.0, 0.0]),
            ("middle", [26.0, 10.0]),
            ("end", [52.0, 20.0]),
        ] {
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" style="font-size:16px"><foreignObject width="20" height="48" text-anchor="{anchor}"><div xmlns="http://www.w3.org/1999/xhtml" style="white-space:pre-wrap;width:20px">{label}</div></foreignObject></svg>"#
            );
            let output = render_fallback(&svg, measurer.as_ref());
            let document = xml_dom::Document::parse(&output).expect("valid fallback SVG");
            let rows: Vec<_> = document
                .descendants()
                .filter(|node| node.has_tag_name("text"))
                .collect();
            assert_eq!(
                rows.iter()
                    .map(|node| node.text().unwrap_or(""))
                    .collect::<Vec<_>>(),
                [label.trim_end_matches('b'), "b"]
            );
            for (row, x) in rows.iter().zip(expected_x) {
                assert_eq!(row.attribute("x").unwrap().parse::<f64>().unwrap(), x);
            }
        }
    }
}

#[test]
fn foreign_object_overlay_aligns_rtl_hanging_spaces_and_final_letter_spacing() {
    let measurer = DeterministicTextMeasurer::default()
        .with_width_callback(|text, _| text.chars().count() as f64 * 10.0);
    for (anchor, pre_wrap, break_spaces) in [
        ("start", [20.0, 20.0], [20.0, 20.0]),
        ("middle", [-5.0, 10.0], [11.0, 11.0]),
        ("end", [-30.0, 0.0], [2.0, 2.0]),
    ] {
        for (white_space, letter_spacing, rows, expected_x) in [
            ("pre-wrap", 0, ["א   ", "ב"], pre_wrap),
            ("break-spaces", 2, ["א ", "ב"], break_spaces),
        ] {
            let label = format!("{}{}", rows[0], rows[1]);
            let svg = format!(
                r#"<svg><foreignObject width="20" height="48" text-anchor="{anchor}"><div dir="rtl" style="white-space:{white_space};width:20px;letter-spacing:{letter_spacing}px">{label}</div></foreignObject></svg>"#,
            );
            let output = render_fallback(&svg, measurer.as_ref());
            let document = xml_dom::Document::parse(&output).unwrap();
            let actual = document
                .descendants()
                .filter(|node| node.has_tag_name("text"))
                .map(|row| {
                    assert_eq!(row.attribute("direction"), Some("rtl"));
                    (
                        row.descendants().find_map(|node| node.text()).unwrap(),
                        row.attribute("x").unwrap().parse::<f64>().unwrap(),
                    )
                })
                .collect::<Vec<_>>();
            assert_eq!(actual, rows.into_iter().zip(expected_x).collect::<Vec<_>>());
        }
    }
}

#[test]
fn foreign_object_overlay_uses_each_text_run_whitespace_mode() {
    let measurer = DeterministicTextMeasurer::default()
        .with_width_callback(|text, _| text.chars().count() as f64 * 10.0);
    for (label, expected) in [
        (r#"<span style="white-space:normal">a    b</span>"#, "a b"),
        (
            r#"<span style="white-space:normal">a </span><span style="white-space:normal">   b</span>"#,
            "a b",
        ),
        (
            r#"<span style="white-space:normal">a    </span><span style="white-space:break-spaces">  b </span>"#,
            "a   b ",
        ),
    ] {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg"><foreignObject width="100" height="24"><div style="white-space:break-spaces;width:100px">{label}</div></foreignObject></svg>"#
        );
        let output = render_fallback(&svg, measurer.as_ref());
        let document = xml_dom::Document::parse(&output).unwrap();
        let row = document
            .descendants()
            .find(|node| node.has_tag_name("text"))
            .unwrap();
        assert_eq!(row.text().unwrap_or(""), expected, "label={label}");
    }
}

#[test]
fn foreign_object_overlay_preserves_boundary_spaces_and_empty_rows() {
    for mode in ["pre", "pre-wrap", "break-spaces"] {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg"><foreignObject width="200" height="72"><div style="white-space:{mode};width:200px">  a  <br/><br/> b </div></foreignObject></svg>"#
        );
        let output = foreign_object_label_fallback_svg_text(&svg);
        let document = xml_dom::Document::parse(&output).unwrap();
        let rows: Vec<_> = document
            .descendants()
            .filter(|node| node.has_tag_name("text"))
            .map(|node| node.text().unwrap_or(""))
            .collect();
        assert_eq!(rows, ["  a  ", "", " b "], "mode={mode}");
    }
}

#[test]
fn foreign_object_overlay_hangs_unicode_normal_separators() {
    let measurer = DeterministicTextMeasurer::default()
        .with_width_callback(|text, _| text.chars().count() as f64 * 10.0);
    for (anchor, x) in [("start", 0.0), ("middle", 15.0), ("end", 30.0)] {
        let label = "a\u{2002} b";
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg"><foreignObject width="20" height="48" text-anchor="{anchor}"><div style="white-space:normal;width:20px">{label}</div></foreignObject></svg>"#
        );
        let output = render_fallback(&svg, measurer.as_ref());
        let document = xml_dom::Document::parse(&output).unwrap();
        let rows: Vec<_> = document
            .descendants()
            .filter(|node| node.has_tag_name("text"))
            .collect();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].text(), Some("a\u{2002}"));
        assert_eq!(rows[0].attribute("x").unwrap().parse::<f64>().unwrap(), x);
    }
}

#[test]
fn foreign_object_overlay_materializes_selected_soft_hyphens() {
    use crate::text::{TextStyle, WrapMode};
    let measurer = DeterministicTextMeasurer::default().with_width_callback(|text, _| {
        text.chars().filter(|ch| *ch != '\u{00ad}').count() as f64 * 10.0
    });
    for label in ["alpha\u{00ad}beta", "alpha&amp;shy;beta"] {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg"><foreignObject width="60" height="48"><div style="white-space:break-spaces;width:60px">{label}</div></foreignObject></svg>"#
        );
        let output = render_fallback(&svg, measurer.as_ref());
        let document = xml_dom::Document::parse(&output).unwrap();
        let rows: Vec<_> = document
            .descendants()
            .filter(|node| node.has_tag_name("text"))
            .map(|node| node.text().unwrap_or(""))
            .collect();
        assert_eq!(rows, ["alpha-", "beta"]);
    }
    let metrics = measurer.measure_wrapped(
        "alpha\u{00ad}beta",
        &TextStyle::default(),
        Some(50.0),
        WrapMode::HtmlLike,
    );
    assert_eq!(metrics.line_count, 2);
    assert_eq!(
        metrics.width, 60.0,
        "min-content must include the visible hyphen"
    );
}

#[test]
fn foreign_object_overlay_and_measurement_share_numeric_identifier_breaks() {
    use crate::text::{TextStyle, WrapMode};
    let measurer = DeterministicTextMeasurer::default()
        .with_width_callback(|text, _| text.chars().count() as f64 * 10.0);
    for (label, expected) in [
        ("ID: DOC-12345", vec!["ID: ", "DOC-", "12345"]),
        ("ID: -12345", vec!["ID: ", "-12345"]),
    ] {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg"><foreignObject width="60" height="72"><div style="white-space:break-spaces;width:40px">{label}</div></foreignObject></svg>"#
        );
        let output = render_fallback(&svg, measurer.as_ref());
        let document = xml_dom::Document::parse(&output).unwrap();
        let rows: Vec<_> = document
            .descendants()
            .filter(|node| node.has_tag_name("text"))
            .map(|node| node.text().unwrap_or(""))
            .collect();
        assert_eq!(rows, expected, "native conversion: {label}");
        let metrics =
            measurer.measure_wrapped(label, &TextStyle::default(), Some(40.0), WrapMode::HtmlLike);
        assert_eq!(metrics.line_count, expected.len(), "measurement: {label}");
    }
}

#[test]
fn foreign_object_overlay_uses_incremental_builtin_html_width() {
    use crate::resources::{OperationWorkMeter, RenderResourcePolicy};
    use crate::text::measurement::{
        TextMeasurementPhase, TextMeasurementPolicy, TextMeasurementSession,
    };

    let meter = OperationWorkMeter::new(RenderResourcePolicy::interactive());
    let session = TextMeasurementSession::new(TextMeasurementPolicy::deterministic());
    let measurer = session.routed(&meter, TextMeasurementPhase::Wrap, None);
    let label = "中".repeat(1000);
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg"><foreignObject width="8000" height="48"><div style="white-space:break-spaces;width:8000px">{label}</div></foreignObject></svg>"#
    );
    let output = render_fallback(&svg, &measurer);
    let document = xml_dom::Document::parse(&output).unwrap();
    assert_eq!(
        document
            .descendants()
            .filter(|node| node.has_tag_name("text"))
            .count(),
        2
    );
    let report = session.report();
    let complete_calls = report
        .entries()
        .iter()
        .map(|entry| entry.count())
        .sum::<u64>();
    assert!(
        (1..16).contains(&complete_calls),
        "complete measurements must scale with rows, not Unicode segments: {report:?}"
    );
}

#[test]
fn foreign_object_overlay_uses_common_ancestor_whitespace_at_inline_boundaries() {
    let measurer = DeterministicTextMeasurer::default()
        .with_width_callback(|text, _| text.chars().count() as f64 * 10.0);
    for (parent, label, expected) in [
        (
            "normal",
            r#"<span style="white-space:nowrap">中文</span><span style="white-space:normal">中</span>"#,
            vec!["中文", "中"],
        ),
        (
            "nowrap",
            r#"<span style="white-space:normal">中</span><span style="white-space:normal">文</span>"#,
            vec!["中文"],
        ),
    ] {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg"><foreignObject width="10" height="48"><div style="white-space:{parent};width:10px">{label}</div></foreignObject></svg>"#
        );
        let output = render_fallback(&svg, measurer.as_ref());
        let document = xml_dom::Document::parse(&output).unwrap();
        let rows: Vec<_> = document
            .descendants()
            .filter(|node| node.has_tag_name("text"))
            .map(|node| node.text().unwrap_or(""))
            .collect();
        assert_eq!(rows, expected);
    }
}

#[test]
fn foreign_object_overlay_normalizes_source_cr_before_decoding_entities() {
    for (label, expected_rows) in [
        ("a\rb", 2),
        ("a\r\nb", 2),
        ("a&#13;b", 1),
        ("a&amp;#13;b", 1),
    ] {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg"><foreignObject width="200" height="48"><div style="white-space:pre">{label}</div></foreignObject></svg>"#
        );
        let output = foreign_object_label_fallback_svg_text(&svg);
        let overlay = output
            .split(r#"data-merman-foreignobject="fallback""#)
            .nth(1)
            .unwrap();
        assert_eq!(
            overlay
                .matches("merman-foreignobject-fallback-text")
                .count(),
            expected_rows,
            "label={label:?}"
        );
    }
}

#[test]
fn foreign_object_overlay_measures_decoded_markup_as_literal_text() {
    let measurer = DeterministicTextMeasurer::default()
        .with_width_callback(|text, _| text.chars().count() as f64 * 10.0);
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg"><foreignObject width="100" height="48"><div style="white-space:pre-wrap;width:100px">a&amp;lt;br&amp;gt;  b</div></foreignObject></svg>"#;
    let output = render_fallback(svg, measurer.as_ref());
    let document = xml_dom::Document::parse(&output).unwrap();
    let rows: Vec<_> = document
        .descendants()
        .filter(|node| node.has_tag_name("text"))
        .collect();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].text(), Some("a<br>  b"));
    assert_eq!(rows[0].attribute("x"), Some("50"));
}

#[test]
fn foreign_object_overlay_distinguishes_space_hyphen_and_character_boundaries() {
    let measurer = DeterministicTextMeasurer::default().with_width_callback(|text, _| {
        text.chars().filter(|ch| *ch != '\u{00ad}').count() as f64 * 10.0
    });
    for (parent, label, width, expected) in [
        (
            "normal",
            r#"<span style="white-space:nowrap">a </span><span>b</span>"#,
            10.0,
            vec!["a b"],
        ),
        (
            "nowrap",
            r#"<span style="white-space:normal">a </span><span>b</span>"#,
            10.0,
            vec!["a", "b"],
        ),
        (
            "normal",
            "<span style=\"white-space:nowrap\">alpha\u{00ad}</span><span>beta</span>",
            60.0,
            vec!["alpha\u{00ad}", "beta"],
        ),
        (
            "nowrap",
            "<span style=\"white-space:normal\">alpha\u{00ad}</span><span>beta</span>",
            60.0,
            vec!["alpha-", "beta"],
        ),
        (
            "normal",
            r#"<span style="white-space:nowrap">a <i> </i><i> </i></span><span>b</span>"#,
            10.0,
            vec!["a b"],
        ),
        (
            "normal",
            r#"<span style="white-space:nowrap">a </span><span style="white-space:normal"> </span><span>b</span>"#,
            10.0,
            vec!["a", "b"],
        ),
    ] {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg"><foreignObject width="{width}" height="48"><div style="white-space:{parent};width:{width}px">{label}</div></foreignObject></svg>"#
        );
        let output = render_fallback(&svg, measurer.as_ref());
        let document = xml_dom::Document::parse(&output).unwrap();
        let rows: Vec<_> = document
            .descendants()
            .filter(|node| node.has_tag_name("text"))
            .map(|node| node.text().unwrap_or(""))
            .collect();
        assert_eq!(rows, expected, "parent={parent}, label={label}");
    }
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg"><foreignObject width="100" height="48"><div>a</br>b</div></foreignObject></svg>"#;
    let output = render_fallback(svg, measurer.as_ref());
    let overlay = output
        .split(r#"data-merman-foreignobject="fallback""#)
        .nth(1)
        .unwrap();
    assert_eq!(
        overlay
            .matches("merman-foreignobject-fallback-text")
            .count(),
        2
    );
}

#[test]
fn foreign_object_overlay_keeps_nowrap_labels_as_single_fallback_line() {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg"><g><foreignObject width="200" height="24"><div xmlns="http://www.w3.org/1999/xhtml" style="display: table-cell; white-space: nowrap; line-height: 1.5; max-width: 200px; text-align: center;"><span class="nodeLabel">Import / WebSurface / Data Egress Gates</span></div></foreignObject></g></svg>"#;
    let out = foreign_object_label_fallback_svg_text(svg);

    assert!(
        out.contains(">Import / WebSurface / Data Egress Gates</text>"),
        "explicit nowrap labels should keep the existing single-line fallback behavior: {out}"
    );
}

#[test]
fn self_closing_and_whitespace_etag_foreign_objects_do_not_swallow_or_abort_fallback() {
    let svg = concat!(
        r#"<svg xmlns="http://www.w3.org/2000/svg">"#,
        r#"<foreignObject width="0" height="0"/>"#,
        r#"<rect x="0" y="0" width="50" height="20"/>"#,
        r#"<foreignObject width="120" height="24"><div xmlns="http://www.w3.org/1999/xhtml"><p>Surviving Label</p></div></foreignObject  >"#,
        r#"</svg>"#,
    );
    let out = foreign_object_label_fallback_svg_text(svg);
    assert!(
        out.contains(r#"<rect x="0" y="0" width="50" height="20"/>"#),
        "intervening SVG after self-closing foreignObject must survive: {out}"
    );
    assert!(
        out.contains(">Surviving Label</text>"),
        "paired foreignObject with whitespace before closing `>` must still produce fallback text: {out}"
    );
    xml_dom::Document::parse(&out).expect("fallback output must remain valid XML");
}
