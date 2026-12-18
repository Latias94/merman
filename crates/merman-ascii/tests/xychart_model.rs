use crate::support;

use merman_ascii::{
    AsciiColorMode, AsciiColorRole, AsciiColorTheme, AsciiError, AsciiRenderOptions,
    AsciiResourceLimitId, AsciiResourcePolicy, AsciiRgb,
};
use merman_core::{ParseOptions, presentation::MermaidEngine};
use merman_model::families::xy_chart::{
    XyChartAxisDisplayPolicy, XyChartAxisModel, XyChartDiagramModel, XyChartDiagramRenderModel,
    XyChartDisplayPolicy, XyChartPlotModel, XyChartPlotType,
};
use merman_model::{OperationControl, presentation::RenderSemanticModel};
use std::path::Path;
use support::{render_controlled_model, render_model_with_resources};

#[path = "xychart_model/series_ownership.rs"]
mod series_ownership;

#[test]
fn xychart_multi_series_values_do_not_force_a_small_plot_into_viewport_fallback() {
    use merman_ascii::{
        AsciiOutputOutcome, AsciiProjection, AsciiViewportPolicy, OverflowPolicy,
        TerminalWidthProfile,
    };

    for orientation in ["", " horizontal"] {
        let source = format!(
            "xychart{orientation}\nx-axis [Jan, Feb, Mar, Apr]\ny-axis 0 --> 10\nline [2, 5, 8, 5]\nline [8, 5, 2, 5]\n"
        );
        let model = support::parse_model(&source);
        for base in [AsciiRenderOptions::ascii(), AsciiRenderOptions::unicode()] {
            for profile in [TerminalWidthProfile::Unicode, TerminalWidthProfile::Cjk] {
                let options = base.with_terminal_width_profile(profile);
                for width in [80, 100, 120] {
                    let report = support::render_model_report(
                        &model,
                        &options,
                        AsciiViewportPolicy::with_max_width(width)
                            .overflow(OverflowPolicy::Fallback),
                    )
                    .unwrap();
                    assert_eq!(
                        report.outcome,
                        AsciiOutputOutcome::Primary,
                        "{}",
                        report.text
                    );
                    assert_eq!(report.projection, AsciiProjection::Diagrammatic);
                    assert!(report.emitted_extent.width <= width);
                    assert_eq!(report.emitted_extent.height, report.text.lines().count());
                    let (first_marker, second_marker) = if options.charset
                        == merman_ascii::AsciiCharset::Unicode
                        && profile == TerminalWidthProfile::Unicode
                    {
                        ('•', '○')
                    } else {
                        ('*', 'o')
                    };
                    let plot = report
                        .text
                        .lines()
                        .take_while(|line| !line.contains("shared samples"))
                        .collect::<Vec<_>>()
                        .join("\n");
                    assert!(plot.contains(first_marker), "{plot}");
                    assert!(plot.contains(second_marker), "{plot}");
                    assert_eq!(
                        plot.matches('X').count(),
                        2,
                        "shared sample ownership: {plot}"
                    );
                    for value in ["line 1", "line 2", "Jan", "Apr"] {
                        assert!(report.text.contains(value), "{value}: {}", report.text);
                    }
                }
            }
        }
    }
}

#[test]
fn xychart_line_composition_is_independent_of_series_paint_order() {
    for orientation in ["", " horizontal"] {
        let render = |lines: &str| {
            let source =
                format!("xychart{orientation}\nx-axis [A, B, C, D]\ny-axis 0 --> 10\n{lines}");
            let rendered = render_xychart(&source, &AsciiRenderOptions::ascii()).unwrap();
            rendered
                .lines()
                .take_while(|line| !line.contains("shared samples"))
                .collect::<Vec<_>>()
                .join("\n")
        };
        let forward = render("line [2, 5, 8, 5]\nline [8, 5, 2, 5]\n");
        let reversed = render("line [8, 5, 2, 5]\nline [2, 5, 8, 5]\n");
        let relabeled = reversed
            .chars()
            .map(|ch| match ch {
                '*' => 'o',
                'o' => '*',
                _ => ch,
            })
            .collect::<String>();
        assert_eq!(
            forward, relabeled,
            "series order must not erase points or connections"
        );
    }
}

#[test]
fn xychart_record_document_keeps_exact_cell_and_output_budgets() {
    let source = "xychart\nx-axis [A, B]\ny-axis 0 --> 10\nline [2, 8]\nline [8, 2]\n";
    let options = AsciiRenderOptions::ascii();
    let rendered = render_xychart(source, &options).unwrap();
    for (limit, usage) in [
        (
            AsciiResourceLimitId::MaxDocumentCells,
            rendered.lines().map(str::len).sum(),
        ),
        (AsciiResourceLimitId::MaxOutputBytes, rendered.len()),
    ] {
        let exact = AsciiResourcePolicy::default()
            .with_limit(limit, usage)
            .unwrap();
        assert_eq!(
            render_xychart_with_resources(source, &options, exact).unwrap(),
            rendered
        );
        let below = AsciiResourcePolicy::default()
            .with_limit(limit, usage - 1)
            .unwrap();
        assert!(matches!(
            render_xychart_with_resources(source, &options, below),
            Err(AsciiError::ResourceLimitExceeded(details)) if details.limit == limit
        ));
    }
}

#[test]
fn xychart_shared_samples_keep_the_same_geometry_in_every_encoding() {
    let source = "xychart\nx-axis [A, B, C]\ny-axis 0 --> 10\nline [2, 5, 8]\nline [8, 5, 2]\n";
    for options in [AsciiRenderOptions::ascii(), AsciiRenderOptions::unicode()] {
        let plain = render_xychart(source, &options).unwrap();
        for mode in [
            AsciiColorMode::Ansi16,
            AsciiColorMode::Ansi256,
            AsciiColorMode::TrueColor,
            AsciiColorMode::Html,
        ] {
            let styled = render_xychart(source, &options.with_color_mode(mode)).unwrap();
            let decoded = if mode == AsciiColorMode::Html {
                strip_html_spans(&styled)
            } else {
                strip_ansi(&styled)
            };
            assert_eq!(decoded, plain, "{mode:?}");
        }
    }
}

fn render_xychart(input: &str, options: &AsciiRenderOptions) -> merman_ascii::Result<String> {
    render_xychart_with_resources(input, options, AsciiResourcePolicy::default())
}

fn render_xychart_with_resources(
    input: &str,
    options: &AsciiRenderOptions,
    resources: AsciiResourcePolicy,
) -> merman_ascii::Result<String> {
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(input, ParseOptions::strict())
        .expect("xychart should parse")
        .expect("xychart should be detected");

    render_model_with_resources(parsed.model(), options, resources)
}

fn render_typed_xychart(
    model: &XyChartDiagramRenderModel,
    options: &AsciiRenderOptions,
) -> merman_ascii::Result<String> {
    render_typed_xychart_with_resources(model, options, AsciiResourcePolicy::default())
}

fn render_typed_xychart_with_resources(
    model: &XyChartDiagramRenderModel,
    options: &AsciiRenderOptions,
    resources: AsciiResourcePolicy,
) -> merman_ascii::Result<String> {
    render_model_with_resources(
        &RenderSemanticModel::XyChart(model.clone()),
        options,
        resources,
    )
}

fn render_xychart_with_grid_limit(
    input: &str,
    options: &AsciiRenderOptions,
    max_grid_cells: usize,
) -> merman_ascii::Result<String> {
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(input, ParseOptions::strict())
        .expect("xychart should parse")
        .expect("xychart should be detected");
    let control = OperationControl::new();
    let context = MermaidEngine::new()
        .begin_operation()
        .expect("deterministic operation context should be available");
    let resources = AsciiResourcePolicy::default()
        .with_limit(AsciiResourceLimitId::MaxGridCells, max_grid_cells)
        .expect("valid grid limit");

    render_controlled_model(parsed.model(), options, &control, &context, resources)
}

fn read_local_semantic_fixture(path: &str) -> String {
    let fixture_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/testdata/local-semantic")
        .join(path);
    std::fs::read_to_string(&fixture_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", fixture_path.display()))
}

fn strip_ansi(input: &str) -> String {
    let mut output = String::new();
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' && chars.peek() == Some(&'[') {
            chars.next();
            for escaped in chars.by_ref() {
                if escaped == 'm' {
                    break;
                }
            }
            continue;
        }
        output.push(ch);
    }
    output
}

fn strip_html_spans(input: &str) -> String {
    let mut output = String::new();
    let mut index = 0;
    while index < input.len() {
        let rest = &input[index..];
        if rest.starts_with("<span ") {
            index += rest.find('>').expect("span start tag should be closed") + 1;
            continue;
        }
        if rest.starts_with("</span>") {
            index += "</span>".len();
            continue;
        }
        let mut decoded_entity = false;
        for (entity, decoded) in [
            ("&quot;", '"'),
            ("&#39;", '\''),
            ("&gt;", '>'),
            ("&lt;", '<'),
            ("&amp;", '&'),
        ] {
            if rest.starts_with(entity) {
                output.push(decoded);
                index += entity.len();
                decoded_entity = true;
                break;
            }
        }
        if decoded_entity {
            continue;
        }
        let ch = rest
            .chars()
            .next()
            .expect("index should be on a char boundary");
        output.push(ch);
        index += ch.len_utf8();
    }
    output
}

fn first_line_index_containing(rendered: &str, needle: &str) -> usize {
    rendered
        .lines()
        .position(|line| line.contains(needle))
        .unwrap_or_else(|| panic!("missing {needle:?} in rendered fixture:\n{rendered}"))
}

fn cjk_test_width(input: &str) -> usize {
    input
        .chars()
        .map(|ch| if ch.is_ascii() { 1 } else { 2 })
        .sum()
}

fn hidden_axis_policy() -> XyChartAxisDisplayPolicy {
    XyChartAxisDisplayPolicy {
        show_label: false,
        show_title: false,
        show_tick: false,
        show_axis_line: false,
    }
}

fn typed_xychart_model(
    orientation: &str,
    x_axis: XyChartAxisModel,
    y_min: f64,
    y_max: f64,
    plots: Vec<XyChartPlotModel>,
) -> XyChartDiagramRenderModel {
    XyChartDiagramRenderModel {
        semantic: XyChartDiagramModel {
            orientation: orientation.to_string(),
            title: None,
            acc_title: None,
            acc_descr: None,
            x_axis,
            y_axis: XyChartAxisModel::Linear {
                title: String::new(),
                min: Some(y_min),
                max: Some(y_max),
            },
            plots,
        },
        display: XyChartDisplayPolicy {
            show_title: false,
            show_data_label: false,
            show_data_label_outside_bar: false,
            x_axis: hidden_axis_policy(),
            y_axis: hidden_axis_policy(),
        },
    }
}

#[test]
fn xychart_color_truecolor_emits_axis_text_and_series_roles_without_changing_plain_text() {
    let theme = AsciiColorTheme::default_light()
        .with_role(AsciiColorRole::Text, AsciiRgb::new(1, 1, 1))
        .with_role(AsciiColorRole::ChartAxis, AsciiRgb::new(2, 2, 2))
        .with_role(AsciiColorRole::ChartSeries(0), AsciiRgb::new(3, 3, 3));
    let options = AsciiRenderOptions::ascii()
        .with_color_mode(AsciiColorMode::TrueColor)
        .with_color_theme(theme);

    let source = r#"xychart
title "Sales"
x-axis "Month" [Jan, Feb, Mar]
y-axis "Revenue" 0 --> 10
bar [2, 5, 8]
"#;
    let rendered = render_xychart(source, &options).expect("xychart should render");

    assert_eq!(
        strip_ansi(&rendered),
        render_xychart(source, &AsciiRenderOptions::ascii()).unwrap()
    );
    for expected_code in [
        "\u{1b}[38;2;1;1;1m",
        "\u{1b}[38;2;2;2;2m",
        "\u{1b}[38;2;3;3;3m",
    ] {
        assert!(
            rendered.contains(expected_code),
            "missing {expected_code:?} in {rendered:?}"
        );
    }
}

#[test]
fn xychart_color_html_wraps_bar_and_line_series_roles_without_changing_plain_text() {
    let theme = AsciiColorTheme::default_light()
        .with_role(AsciiColorRole::Text, AsciiRgb::from_hex24(0x101010))
        .with_role(AsciiColorRole::ChartAxis, AsciiRgb::from_hex24(0x202020))
        .with_role(
            AsciiColorRole::ChartSeries(0),
            AsciiRgb::from_hex24(0x303030),
        )
        .with_role(
            AsciiColorRole::ChartSeries(1),
            AsciiRgb::from_hex24(0x404040),
        );
    let options = AsciiRenderOptions::ascii()
        .with_color_mode(AsciiColorMode::Html)
        .with_color_theme(theme);

    let source = r#"xychart
x-axis [A, B]
y-axis 0 --> 10
bar [2, 8]
line [8, 2]
"#;
    let rendered = render_xychart(source, &options).expect("mixed xychart should render");

    assert_eq!(
        strip_html_spans(&rendered),
        render_xychart(source, &AsciiRenderOptions::ascii()).unwrap()
    );
    for expected_fragment in [
        "<span style=\"color:#303030\">#</span>",
        "<span style=\"color:#404040\">*</span>",
        "<span style=\"color:#202020\">+</span>",
        "<span style=\"color:#303030\">###</span>",
        "<span style=\"color:#404040\">*-+</span>",
    ] {
        assert!(
            rendered.contains(expected_fragment),
            "missing {expected_fragment:?} in {rendered:?}"
        );
    }
}

#[test]
fn xychart_parser_vertical_bar_renders_ascii_chart_with_titles_and_axes() {
    let rendered = render_xychart(
        r#"xychart
title "Sales"
x-axis "Month" [Jan, Feb, Mar]
y-axis "Revenue" 0 --> 10
bar [2, 5, 8]
"#,
        &AsciiRenderOptions::ascii(),
    )
    .expect("xychart should render");

    assert_eq!(
        rendered,
        "Sales\nRevenue\n10 +\n 8 +        ###\n 6 +    ### ###\n 4 +    ### ###\n 2 +### ### ###\n 0 +-+---+---+-\n    Jan Feb Mar\nMonth\n# bar 1\n"
    );
}

#[test]
fn xychart_parser_line_plot_renders_ascii_stair_step_line() {
    let rendered = render_xychart(
        r#"xychart
x-axis [A, B, C]
y-axis 0 --> 10
line [1, 5, 9]
"#,
        &AsciiRenderOptions::ascii(),
    )
    .expect("xychart line plot should render");

    assert_eq!(
        rendered,
        "10 +       +-*\n 8 +       |\n 6 +   +-*-+\n 4 +   |\n 2 + *-+\n 0 +-+---+---+-\n     A   B   C\n* line 1\n"
    );
}

#[test]
fn xychart_parser_mixed_bar_and_line_overlay_in_series_order() {
    let rendered = render_xychart(
        r#"xychart
x-axis [A, B]
y-axis 0 --> 10
bar [2, 8]
line [8, 2]
"#,
        &AsciiRenderOptions::ascii(),
    )
    .expect("mixed xychart should render");

    assert_eq!(
        rendered,
        "10 +\n 8 + *-+###\n 6 +   |###\n 4 +   |###\n 2 +###+-*#\n 0 +-+---+-\n     A   B\n# bar 1  * line 1\n"
    );
}

#[test]
fn xychart_parser_multiple_same_type_series_render_legend_labels_by_type_order() {
    let rendered = render_xychart(
        r#"xychart
x-axis [A, B]
y-axis 0 --> 10
bar [2, 8]
bar [5, 6]
line [8, 2]
line [4, 4]
"#,
        &AsciiRenderOptions::ascii(),
    )
    .expect("multi-series xychart should render");

    let legend = rendered
        .lines()
        .last()
        .expect("multi-series chart should render a legend line");

    assert_eq!(
        legend,
        "# bar 1  = bar 2  * line 1  o line 2  X shared samples"
    );
}

#[test]
fn xychart_parser_uses_series_titles_in_legend_when_available() {
    let rendered = render_xychart(
        r#"xychart
x-axis [A, B]
y-axis 0 --> 10
bar "Revenue" [2, 8]
line "Forecast" [8, 2]
"#,
        &AsciiRenderOptions::ascii(),
    )
    .expect("xychart should render with series titles");

    let legend = rendered
        .lines()
        .last()
        .expect("xychart with series titles should render a legend line");

    assert_eq!(legend, "# Revenue  * Forecast");
}

#[test]
fn xychart_parser_horizontal_bar_renders_ascii_value_axis() {
    let rendered = render_xychart(
        r#"xychart horizontal
x-axis [A, B]
y-axis 0 --> 10
bar [4, 8]
"#,
        &AsciiRenderOptions::ascii(),
    )
    .expect("horizontal xychart should render");

    assert_eq!(
        rendered,
        "A +####\nB +########\n  ++--------+\n   0       10\n# bar 1\n"
    );
}

#[test]
fn xychart_parser_horizontal_bar_shows_data_labels_when_enabled() {
    let rendered = render_xychart(
        r#"%%{init: {"xyChart": {"showDataLabel": true}}}%%
xychart horizontal
x-axis [A, B]
y-axis 0 --> 10
bar [4, 8]
"#,
        &AsciiRenderOptions::ascii(),
    )
    .expect("horizontal xychart with data labels should render");

    assert_eq!(
        rendered,
        "A +###4\nB +#######8\n  ++--------+\n   0       10\n# bar 1\n"
    );
}

#[test]
fn xychart_parser_horizontal_bar_can_place_data_labels_outside_bars() {
    let rendered = render_xychart(
        r#"%%{init: {"xyChart": {"showDataLabel": true, "showDataLabelOutsideBar": true}}}%%
xychart horizontal
x-axis [A, B]
y-axis 0 --> 10
bar [4, 8]
"#,
        &AsciiRenderOptions::ascii(),
    )
    .expect("horizontal xychart with outside data labels should render");

    assert_eq!(
        rendered,
        "A +####       4\nB +########   8\n  ++--------+\n   0       10\n# bar 1\n"
    );
}

#[test]
fn xychart_parser_horizontal_line_uses_terminal_value_disclosure() {
    let rendered = render_xychart(
        r#"%%{init: {"xyChart": {"showDataLabel": true}}}%%
xychart horizontal
x-axis [A, B]
y-axis 0 --> 10
line [4, 8]
"#,
        &AsciiRenderOptions::ascii(),
    )
    .expect("horizontal xychart line plot should render with terminal value disclosure");

    assert_eq!(
        rendered,
        "A +   *-+\nB +     +-*\n  ++--------+\n   0       10\n* line 1\n*  A 4  B 8\n"
    );
}

#[test]
fn xychart_parser_multiseries_data_labels_use_terminal_value_disclosure() {
    let rendered = render_xychart(
        r#"%%{init: {"xyChart": {"showDataLabel": true}}}%%
xychart
x-axis [A, B]
y-axis 0 --> 10
bar "Revenue" [2, 8]
line "Forecast" [8, 2]
"#,
        &AsciiRenderOptions::ascii(),
    )
    .expect("multi-series xychart should render with terminal value disclosure");

    assert_eq!(
        rendered,
        "10 +\n 8 + *-+###\n 6 +   |###\n 4 +   |###\n 2 +###+-*#\n 0 +-+---+-\n     A   B\n# Revenue  * Forecast\n#  A 2  B 8\n*  A 8  B 2\n"
    );
}

#[test]
fn xychart_plot_area_options_scale_vertical_chart() {
    let options = AsciiRenderOptions::ascii()
        .with_xychart_vertical_plot_height(4)
        .with_xychart_category_band_width(4);

    let rendered = render_xychart(
        r#"xychart
x-axis [Jan, Feb]
y-axis 0 --> 8
bar [4, 8]
"#,
        &options,
    )
    .expect("xychart should render with custom vertical plot area");

    assert_eq!(
        rendered,
        "8 +     ####\n6 +     ####\n4 +#### ####\n2 +#### ####\n0 +--+----+-\n   Jan  Feb\n# bar 1\n"
    );
}

#[test]
fn xychart_plot_area_options_scale_horizontal_chart() {
    let options = AsciiRenderOptions::ascii().with_xychart_horizontal_plot_width(5);

    let rendered = render_xychart(
        r#"xychart horizontal
x-axis [A, B]
y-axis 0 --> 10
bar [4, 8]
"#,
        &options,
    )
    .expect("xychart should render with custom horizontal plot area");

    assert_eq!(rendered, "A +##\nB +####\n  ++---+\n   0  10\n# bar 1\n");
}

#[test]
fn xychart_parser_vertical_bar_shows_data_labels_when_enabled() {
    let rendered = render_xychart(
        r#"%%{init: {"xyChart": {"showDataLabel": true}}}%%
xychart
x-axis [A, B]
y-axis 0 --> 10
bar [4, 8]
"#,
        &AsciiRenderOptions::ascii(),
    )
    .expect("vertical xychart with data labels should render");

    assert_eq!(
        rendered,
        "10 +\n 8 +     8\n 6 +    ###\n 4 + 4  ###\n 2 +### ###\n 0 +-+---+-\n     A   B\n# bar 1\n"
    );
}

#[test]
fn xychart_parser_vertical_bar_can_place_data_labels_outside_bars() {
    let rendered = render_xychart(
        r#"%%{init: {"xyChart": {"showDataLabel": true, "showDataLabelOutsideBar": true}}}%%
xychart
x-axis [A, B]
y-axis 0 --> 10
bar [4, 8]
"#,
        &AsciiRenderOptions::ascii(),
    )
    .expect("vertical xychart with outside data labels should render");

    let mut lines = rendered.lines();
    assert_eq!(lines.next(), Some("     4   8"));
    assert_eq!(
        rendered,
        "     4   8\n10 +\n 8 +    ###\n 6 +    ###\n 4 +### ###\n 2 +### ###\n 0 +-+---+-\n     A   B\n# bar 1\n"
    );
}

#[test]
fn xychart_parser_respects_title_and_axis_visibility_config() {
    let rendered = render_xychart(
        r#"%%{init: {"xyChart": {"showTitle": false, "xAxis": {"showLabel": false, "showTitle": false, "showTick": false, "showAxisLine": false}, "yAxis": {"showLabel": false, "showTitle": false, "showTick": false, "showAxisLine": false}}}}%%
xychart
title "Sales"
x-axis "Month" [A, B]
y-axis "Revenue" 0 --> 10
bar [4, 8]
"#,
        &AsciiRenderOptions::ascii(),
    )
    .expect("xychart with hidden titles and axes should render");

    assert!(rendered.contains("###"));
    assert!(!rendered.contains("xDomain:"));
    for hidden in ["Sales", "Month", "Revenue", "|", "+", "-"] {
        assert!(
            !rendered.contains(hidden),
            "hidden token {hidden:?} should not be rendered:\n{rendered}"
        );
    }
}

#[test]
fn xychart_plot_area_respects_resource_limits() {
    let options = AsciiRenderOptions::ascii();

    let err = render_xychart_with_grid_limit(
        r#"xychart
x-axis [A, B]
y-axis 0 --> 10
bar [4, 8]
"#,
        &options,
        3,
    )
    .expect_err("xychart plot area should respect max_ascii_grid_cells");

    let AsciiError::ResourceLimitExceeded(details) = err else {
        panic!("expected a typed resource-limit error, got {err:?}");
    };
    assert_eq!(details.limit, AsciiResourceLimitId::MaxGridCells);
    assert_eq!(details.actual, 35);
    assert_eq!(details.max, 3);
}

#[test]
fn xychart_parser_vertical_bar_renders_unicode_chart_chars() {
    let rendered = render_xychart(
        r#"xychart
x-axis [A, B]
y-axis 0 --> 5
bar [2, 5]
"#,
        &AsciiRenderOptions::unicode(),
    )
    .expect("unicode xychart should render");

    assert_eq!(
        rendered,
        "5 ┤    ███\n4 ┤    ███\n3 ┤    ███\n2 ┤███ ███\n1 ┤███ ███\n0 ┼─┬───┬─\n    A   B\n█ bar 1\n"
    );
}

#[test]
fn xychart_parser_vertical_categories_respect_display_width_for_cjk() {
    let rendered = render_xychart(
        r#"xychart
x-axis [中, B]
y-axis 0 --> 5
bar [2, 5]
"#,
        &AsciiRenderOptions::unicode(),
    )
    .expect("CJK xychart categories should render");

    let axis_line = rendered
        .lines()
        .find(|line| line.contains('┤'))
        .expect("axis line should render");
    let category_line = rendered
        .lines()
        .find(|line| !line.starts_with("xDomain:") && line.contains('中'))
        .expect("CJK category should render");

    assert!(
        cjk_test_width(category_line) <= cjk_test_width(axis_line),
        "category labels must stay inside the plot width:\n{rendered}"
    );
}

#[test]
fn xychart_parser_infers_numeric_x_labels_when_x_axis_is_omitted() {
    let rendered = render_xychart(
        r#"xychart
y-axis 0 --> 10
bar [4]
"#,
        &AsciiRenderOptions::ascii(),
    )
    .expect("xychart with inferred x axis should render");

    assert_eq!(
        rendered,
        "10 +\n 8 +\n 6 +\n 4 +###\n 2 +###\n 0 +-+-\n     1\n# bar 1\n"
    );
}

#[test]
fn xychart_parser_header_only_preserves_empty_chart_state() {
    let rendered = render_xychart("xychart", &AsciiRenderOptions::ascii())
        .expect("empty xychart should render");

    assert_eq!(rendered, "No samples");
}

#[test]
fn xychart_parser_empty_chart_preserves_title_and_axis_semantics() {
    let ascii = render_xychart("xychart\nx-axis [春, 夏]\n", &AsciiRenderOptions::ascii()).unwrap();
    assert!(ascii.is_ascii() && ascii.contains(r"\u{6625}"));
    let rendered = render_xychart(
        concat!(
            "xychart horizontal\n",
            "title Lost\n",
            "x-axis [alpha, beta]\n",
            "y-axis Score 0 --> 10\n",
        ),
        &AsciiRenderOptions::ascii(),
    )
    .expect("empty authored xychart should render");

    assert_eq!(
        rendered,
        "Lost\nX axis: alpha, beta\nY axis Score: 0..10\nNo samples"
    );
}

#[test]
fn xychart_empty_plot_preserves_typed_series_metadata() {
    let model = XyChartDiagramRenderModel {
        semantic: XyChartDiagramModel {
            orientation: "vertical".to_string(),
            title: Some("No samples".to_string()),
            acc_title: None,
            acc_descr: None,
            x_axis: XyChartAxisModel::Band {
                title: "Category".to_string(),
                categories: Vec::new(),
            },
            y_axis: XyChartAxisModel::Linear {
                title: "Score".to_string(),
                min: Some(0.0),
                max: Some(10.0),
            },
            plots: vec![XyChartPlotModel {
                plot_type: XyChartPlotType::Line,
                title: Some("Forecast".to_string()),
                values: Vec::new(),
                data: Vec::new(),
                point_labels: vec!["orphan".to_string()],
            }],
        },
        display: XyChartDisplayPolicy::default(),
    };

    let rendered = render_typed_xychart(&model, &AsciiRenderOptions::ascii())
        .expect("zero-slot typed XYChart should retain its authored fields");

    assert_eq!(
        rendered,
        "No samples\nX axis Category\nY axis Score: 0..10\nForecast\norphan\nNo samples"
    );
}

#[test]
fn xychart_empty_projection_obeys_exact_output_byte_budget() {
    let input = concat!(
        "xychart\n",
        "title 空\n",
        "x-axis [alpha, beta]\n",
        "y-axis Score 0 --> 10\n",
    );
    let rendered = render_xychart(input, &AsciiRenderOptions::ascii())
        .expect("empty XYChart should render under the default budget");
    let exact = AsciiResourcePolicy::default()
        .with_limit(AsciiResourceLimitId::MaxOutputBytes, rendered.len())
        .expect("valid exact output-byte limit");

    assert_eq!(
        render_xychart_with_resources(input, &AsciiRenderOptions::ascii(), exact)
            .expect("exact empty-chart byte budget should render"),
        rendered
    );

    let below = AsciiResourcePolicy::default()
        .with_limit(AsciiResourceLimitId::MaxOutputBytes, rendered.len() - 1)
        .expect("valid N-1 output-byte limit");
    let error = render_xychart_with_resources(input, &AsciiRenderOptions::ascii(), below)
        .expect_err("N-1 empty-chart byte budget should reject the final document");
    let AsciiError::ResourceLimitExceeded(details) = error else {
        panic!("expected output-byte resource error, got {error:?}");
    };
    assert_eq!(details.limit, AsciiResourceLimitId::MaxOutputBytes);
    assert_eq!(details.actual, rendered.len());
    assert_eq!(details.max, rendered.len() - 1);
}

#[test]
fn xychart_empty_projection_obeys_exact_document_cell_budget() {
    let input = concat!(
        "xychart horizontal\n",
        "title Lost\n",
        "x-axis [alpha, beta]\n",
        "y-axis Score 0 --> 10\n",
    );
    let rendered = render_xychart(input, &AsciiRenderOptions::ascii())
        .expect("empty XYChart should render under the default budget");
    let exact_cells = rendered.lines().map(str::len).sum::<usize>();
    let exact = AsciiResourcePolicy::default()
        .with_limit(AsciiResourceLimitId::MaxDocumentCells, exact_cells)
        .expect("valid exact document-cell limit");

    assert_eq!(
        render_xychart_with_resources(input, &AsciiRenderOptions::ascii(), exact)
            .expect("exact empty-chart cell budget should render"),
        rendered
    );

    let below = AsciiResourcePolicy::default()
        .with_limit(AsciiResourceLimitId::MaxDocumentCells, exact_cells - 1)
        .expect("valid N-1 document-cell limit");
    let error = render_xychart_with_resources(input, &AsciiRenderOptions::ascii(), below)
        .expect_err("N-1 empty-chart cell budget should reject the document");
    let AsciiError::ResourceLimitExceeded(details) = error else {
        panic!("expected document-cell resource error, got {error:?}");
    };
    assert_eq!(details.limit, AsciiResourceLimitId::MaxDocumentCells);
    assert_eq!(details.actual, exact_cells);
    assert_eq!(details.max, exact_cells - 1);
}

#[test]
fn xychart_empty_projection_enforces_authored_grapheme_budget() {
    let grapheme = "👩‍💻";
    let model = XyChartDiagramRenderModel {
        semantic: XyChartDiagramModel {
            orientation: "vertical".to_string(),
            title: Some(grapheme.to_string()),
            acc_title: None,
            acc_descr: None,
            x_axis: XyChartAxisModel::Band {
                title: String::new(),
                categories: Vec::new(),
            },
            y_axis: XyChartAxisModel::Linear {
                title: String::new(),
                min: None,
                max: None,
            },
            plots: Vec::new(),
        },
        display: XyChartDisplayPolicy::default(),
    };
    let exact = AsciiResourcePolicy::default()
        .with_limit(AsciiResourceLimitId::MaxGraphemeBytes, grapheme.len())
        .expect("valid exact grapheme-byte limit");

    assert!(
        render_typed_xychart_with_resources(&model, &AsciiRenderOptions::unicode(), exact)
            .expect("exact empty-chart grapheme budget should render")
            .contains(grapheme)
    );

    let below = AsciiResourcePolicy::default()
        .with_limit(AsciiResourceLimitId::MaxGraphemeBytes, grapheme.len() - 1)
        .expect("valid N-1 grapheme-byte limit");
    let error = render_typed_xychart_with_resources(&model, &AsciiRenderOptions::unicode(), below)
        .expect_err("N-1 empty-chart grapheme budget should reject authored text");
    let AsciiError::ResourceLimitExceeded(details) = error else {
        panic!("expected grapheme resource error, got {error:?}");
    };
    assert_eq!(details.limit, AsciiResourceLimitId::MaxGraphemeBytes);
    assert_eq!(details.actual, grapheme.len());
    assert_eq!(details.max, grapheme.len() - 1);
}

#[test]
fn xychart_empty_projection_html_escapes_authored_fields() {
    let model = XyChartDiagramRenderModel {
        semantic: XyChartDiagramModel {
            orientation: "vertical".to_string(),
            title: Some("<empty & safe>".to_string()),
            acc_title: None,
            acc_descr: None,
            x_axis: XyChartAxisModel::Band {
                title: String::new(),
                categories: Vec::new(),
            },
            y_axis: XyChartAxisModel::Linear {
                title: String::new(),
                min: None,
                max: None,
            },
            plots: Vec::new(),
        },
        display: XyChartDisplayPolicy::default(),
    };
    let rendered = render_typed_xychart(
        &model,
        &AsciiRenderOptions::ascii().with_color_mode(AsciiColorMode::Html),
    )
    .expect("empty XYChart HTML output should render");

    assert!(rendered.contains("&lt;empty &amp; safe&gt;"));
    assert!(!rendered.contains("<empty"));
}

#[test]
fn xychart_local_semantic_fixture_covers_small_mixed_plot() {
    let input = read_local_semantic_fixture("xychart/mixed_small.mmd");

    let rendered = render_xychart(&input, &AsciiRenderOptions::ascii())
        .expect("local semantic xychart fixture should render");

    for expected in ["Ops", "A", "B", "C"] {
        assert!(
            rendered.contains(expected),
            "local semantic xychart fixture should keep {expected:?} visible:\n{rendered}"
        );
    }
    assert!(
        rendered.lines().count() >= 5,
        "local semantic xychart fixture should produce a multi-line layout:\n{rendered}"
    );
}

#[test]
fn xychart_local_semantic_fixture_covers_horizontal_mixed_plot_with_cjk_labels() {
    let input = read_local_semantic_fixture("xychart/horizontal_mixed_cjk.mmd");

    let rendered = render_xychart(&input, &AsciiRenderOptions::unicode())
        .expect("local semantic xychart fixture should render");

    for expected in ["营收", "北区", "南区", "东区", "分数", "bar 1", "line 1"] {
        assert!(
            rendered.contains(expected),
            "local semantic xychart fixture should keep {expected:?} visible:\n{rendered}"
        );
    }
    assert!(
        first_line_index_containing(&rendered, "营收",)
            < first_line_index_containing(&rendered, "分数",),
        "title should render above the axis title:\n{rendered}"
    );
    assert!(
        rendered
            .lines()
            .find(|line| line.contains("bar 1") && line.contains("line 1"))
            .is_some_and(|line| line.find("bar 1") < line.find("line 1")),
        "legend should preserve series order on the same row:\n{rendered}"
    );
    let category_row = |category: &str| {
        rendered
            .lines()
            .position(|line| line.starts_with(category))
            .unwrap_or_else(|| panic!("missing category row {category:?}:\n{rendered}"))
    };
    assert!(
        category_row("北区") < category_row("南区") && category_row("南区") < category_row("东区"),
        "CJK category labels should keep their row order:\n{rendered}"
    );
    assert!(
        rendered.lines().count() >= 6,
        "local semantic xychart fixture should produce a multi-line layout:\n{rendered}"
    );
}

#[test]
fn xychart_imported_fixture_matrix_remains_smoke_green() {
    let fixture_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/xychart");
    let mut fixtures = std::fs::read_dir(&fixture_dir)
        .unwrap_or_else(|error| panic!("failed to read {}: {error}", fixture_dir.display()))
        .map(|entry| {
            entry
                .expect("fixture directory entry should be readable")
                .path()
        })
        .filter(|path| path.extension().is_some_and(|extension| extension == "mmd"))
        .collect::<Vec<_>>();
    fixtures.sort();
    assert_eq!(
        fixtures.len(),
        74,
        "the pinned XYChart fixture inventory changed; update the semantic gate intentionally"
    );

    let mut failures = Vec::new();
    for fixture in fixtures {
        let input = std::fs::read_to_string(&fixture)
            .unwrap_or_else(|error| panic!("failed to read {}: {error}", fixture.display()));
        if let Err(error) = render_xychart(&input, &AsciiRenderOptions::ascii()) {
            failures.push(format!(
                "{}: {error}",
                fixture
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("<non-utf8 fixture>")
            ));
        }
    }

    assert!(
        failures.is_empty(),
        "imported XYChart fixtures failed ASCII smoke rendering:\n{}",
        failures.join("\n")
    );
}

#[test]
fn xychart_typed_data_is_the_coordinate_and_value_source_of_truth() {
    let mut model = typed_xychart_model(
        "vertical",
        XyChartAxisModel::Linear {
            title: String::new(),
            min: Some(0.0),
            max: Some(10.0),
        },
        -3.0,
        1.0,
        vec![XyChartPlotModel {
            plot_type: XyChartPlotType::Line,
            title: Some("precision".to_string()),
            values: vec![999.0, 998.0, 997.0],
            data: vec![
                ("0".to_string(), Some(0.001)),
                ("1".to_string(), Some(0.75)),
                ("10".to_string(), Some(-2.5)),
            ],
            point_labels: vec!["tiny".to_string(), "ratio".to_string(), "loss".to_string()],
        }],
    );
    model.display.show_data_label = true;

    let rendered = render_typed_xychart(&model, &AsciiRenderOptions::ascii())
        .expect("typed XYChart data should render");

    for expected in ["tiny 0.001", "ratio 0.75", "loss -2.5"] {
        assert!(
            rendered.contains(expected),
            "typed sample {expected:?} should survive exact disclosure:\n{rendered}"
        );
    }
    assert!(
        !rendered.contains("999") && !rendered.contains("998") && !rendered.contains("997"),
        "legacy values must not override typed data samples:\n{rendered}"
    );
}

#[test]
fn xychart_linear_x_coordinates_control_terminal_point_spacing() {
    let make_model = |second_x: &str| {
        typed_xychart_model(
            "vertical",
            XyChartAxisModel::Linear {
                title: String::new(),
                min: Some(0.0),
                max: Some(10.0),
            },
            0.0,
            1.0,
            vec![XyChartPlotModel {
                plot_type: XyChartPlotType::Line,
                title: None,
                values: vec![0.5, 0.5],
                data: vec![
                    ("0".to_string(), Some(0.5)),
                    (second_x.to_string(), Some(0.5)),
                ],
                point_labels: Vec::new(),
            }],
        )
    };
    let options = AsciiRenderOptions::ascii()
        .with_xychart_vertical_plot_height(3)
        .with_xychart_category_band_width(3);

    let near = render_typed_xychart(&make_model("2"), &options)
        .expect("near linear samples should render");
    let far = render_typed_xychart(&make_model("10"), &options)
        .expect("far linear samples should render");
    let near_width = near.lines().take(3).map(str::len).max().unwrap_or_default();
    let far_width = far.lines().take(3).map(str::len).max().unwrap_or_default();

    assert!(
        far_width > near_width,
        "typed x coordinates should change point spacing (near={near:?}, far={far:?})"
    );
}

#[test]
fn xychart_horizontal_line_series_draw_connected_paths() {
    let model = typed_xychart_model(
        "horizontal",
        XyChartAxisModel::Band {
            title: String::new(),
            categories: vec!["A".to_string(), "B".to_string(), "C".to_string()],
        },
        0.0,
        10.0,
        vec![XyChartPlotModel {
            plot_type: XyChartPlotType::Line,
            title: None,
            values: vec![2.0, 8.0, 4.0],
            data: vec![
                ("A".to_string(), Some(2.0)),
                ("B".to_string(), Some(8.0)),
                ("C".to_string(), Some(4.0)),
            ],
            point_labels: Vec::new(),
        }],
    );

    let rendered = render_typed_xychart(&model, &AsciiRenderOptions::ascii())
        .expect("horizontal line series should render");
    let painted_cells = rendered
        .chars()
        .filter(|ch| matches!(ch, '*' | '-' | '|' | '+'))
        .count();

    assert!(
        painted_cells > 3,
        "three samples should be joined by path cells, not emitted as isolated points:\n{rendered}"
    );
    assert!(
        rendered.contains('-') && rendered.contains('+'),
        "horizontal line topology should expose segments and bends:\n{rendered}"
    );
}

#[test]
fn xychart_horizontal_linear_axis_labels_use_authored_sample_coordinates() {
    let mut model = typed_xychart_model(
        "horizontal",
        XyChartAxisModel::Linear {
            title: String::new(),
            min: Some(0.0),
            max: Some(10.0),
        },
        0.0,
        10.0,
        vec![XyChartPlotModel {
            plot_type: XyChartPlotType::Line,
            title: None,
            values: vec![2.0, 5.0, 8.0],
            data: vec![
                ("0".to_string(), Some(2.0)),
                ("4".to_string(), Some(5.0)),
                ("10".to_string(), Some(8.0)),
            ],
            point_labels: Vec::new(),
        }],
    );
    model.display.x_axis = XyChartAxisDisplayPolicy::default();

    let rendered = render_typed_xychart(&model, &AsciiRenderOptions::ascii())
        .expect("horizontal linear samples should retain their authored x labels");
    let labels = rendered
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .collect::<Vec<_>>();

    assert!(
        labels.contains(&"4"),
        "the x=4 sample was mislabeled:\n{rendered}"
    );
    assert!(
        !labels.contains(&"5"),
        "a generated midpoint tick must not replace the authored x=4 coordinate:\n{rendered}"
    );
    assert!(
        rendered.contains(" 4 +"),
        "authored linear coordinates need exact disclosure:\n{rendered}"
    );
}

#[test]
fn xychart_exact_disclosure_is_injective_for_authored_delimiters() {
    let split_fields = typed_xychart_model(
        "vertical",
        XyChartAxisModel::Band {
            title: String::new(),
            categories: vec!["A".to_string(), "B".to_string()],
        },
        0.0,
        2.0,
        vec![XyChartPlotModel {
            plot_type: XyChartPlotType::Bar,
            title: None,
            values: vec![0.0, 2.0],
            data: vec![("A".to_string(), Some(0.0)), ("B".to_string(), Some(2.0))],
            point_labels: vec![String::new(), "p".to_string()],
        }],
    );
    let authored_delimiters = typed_xychart_model(
        "vertical",
        XyChartAxisModel::Band {
            title: String::new(),
            categories: vec!["unused".to_string(), "A=0, B".to_string()],
        },
        0.0,
        2.0,
        vec![XyChartPlotModel {
            plot_type: XyChartPlotType::Bar,
            title: None,
            values: vec![2.0],
            data: vec![("A=0, B".to_string(), Some(2.0))],
            point_labels: vec!["p".to_string()],
        }],
    );

    let split_fields = render_typed_xychart(&split_fields, &AsciiRenderOptions::ascii())
        .expect("split XYChart fields should render");
    let authored_delimiters =
        render_typed_xychart(&authored_delimiters, &AsciiRenderOptions::ascii())
            .expect("authored XYChart delimiters should render");

    assert_ne!(
        split_fields, authored_delimiters,
        "authored delimiters must not forge disclosure field ownership"
    );
}

#[test]
fn xychart_single_series_title_remains_visible() {
    let render = |title: Option<&str>| {
        let model = typed_xychart_model(
            "vertical",
            XyChartAxisModel::Band {
                title: String::new(),
                categories: vec!["A".to_string()],
            },
            0.0,
            10.0,
            vec![XyChartPlotModel {
                plot_type: XyChartPlotType::Line,
                title: title.map(str::to_string),
                values: vec![5.0],
                data: vec![("A".to_string(), Some(5.0))],
                point_labels: Vec::new(),
            }],
        );
        render_typed_xychart(&model, &AsciiRenderOptions::ascii())
            .expect("single-series XYChart should render")
    };

    let titled = render(Some("Revenue"));
    let untitled = render(None);

    assert!(
        titled.contains("Revenue"),
        "missing series title:\n{titled}"
    );
    assert_ne!(
        titled, untitled,
        "an authored series title must not collapse into an untitled series"
    );
}

#[test]
fn xychart_rejects_unknown_direct_model_orientation() {
    let model = typed_xychart_model(
        "diagonal",
        XyChartAxisModel::Band {
            title: String::new(),
            categories: vec!["A".to_string()],
        },
        0.0,
        10.0,
        vec![XyChartPlotModel {
            plot_type: XyChartPlotType::Line,
            title: None,
            values: vec![5.0],
            data: vec![("A".to_string(), Some(5.0))],
            point_labels: Vec::new(),
        }],
    );

    let error = render_typed_xychart(&model, &AsciiRenderOptions::ascii())
        .expect_err("unknown direct-model orientations must not become vertical charts");
    assert!(matches!(
        error,
        AsciiError::UnsupportedFeature {
            diagram_type: "xychart",
            feature: "chart orientation"
        }
    ));
}

#[test]
fn xychart_rejects_direct_model_band_y_axis() {
    let mut model = typed_xychart_model(
        "vertical",
        XyChartAxisModel::Band {
            title: String::new(),
            categories: vec!["A".to_string()],
        },
        0.0,
        10.0,
        vec![XyChartPlotModel {
            plot_type: XyChartPlotType::Line,
            title: None,
            values: vec![5.0],
            data: vec![("A".to_string(), Some(5.0))],
            point_labels: Vec::new(),
        }],
    );
    model.y_axis = XyChartAxisModel::Band {
        title: "invalid".to_string(),
        categories: vec!["low".to_string(), "high".to_string()],
    };

    let error = render_typed_xychart(&model, &AsciiRenderOptions::ascii())
        .expect_err("Mermaid-invalid Band y-axes must not be silently linearized");
    assert!(matches!(
        error,
        AsciiError::UnsupportedFeature {
            diagram_type: "xychart",
            feature: "band y-axis"
        }
    ));
}

#[test]
fn xychart_accessibility_metadata_is_intentionally_omitted() {
    let model = typed_xychart_model(
        "vertical",
        XyChartAxisModel::Band {
            title: String::new(),
            categories: vec!["A".to_string()],
        },
        0.0,
        10.0,
        vec![XyChartPlotModel {
            plot_type: XyChartPlotType::Line,
            title: None,
            values: vec![5.0],
            data: vec![("A".to_string(), Some(5.0))],
            point_labels: Vec::new(),
        }],
    );
    let mut with_accessibility_metadata = model.clone();
    with_accessibility_metadata.acc_title = Some("Screen reader title".to_string());
    with_accessibility_metadata.acc_descr = Some("Browser-only chart description".to_string());

    let baseline = render_typed_xychart(&model, &AsciiRenderOptions::ascii())
        .expect("baseline XYChart should render");
    let with_accessibility_metadata =
        render_typed_xychart(&with_accessibility_metadata, &AsciiRenderOptions::ascii())
            .expect("accessibility metadata should not block terminal rendering");

    assert_eq!(
        baseline, with_accessibility_metadata,
        "browser accessibility metadata is an intentional terminal omission"
    );
}

#[test]
fn xychart_horizontal_unequal_linear_series_share_exact_sample_labels() {
    let mut model = typed_xychart_model(
        "horizontal",
        XyChartAxisModel::Linear {
            title: String::new(),
            min: Some(0.0),
            max: Some(10.0),
        },
        0.0,
        10.0,
        vec![
            XyChartPlotModel {
                plot_type: XyChartPlotType::Line,
                title: Some("Sparse".to_string()),
                values: vec![1.0, 9.0],
                data: vec![("0".to_string(), Some(1.0)), ("10".to_string(), Some(9.0))],
                point_labels: Vec::new(),
            },
            XyChartPlotModel {
                plot_type: XyChartPlotType::Line,
                title: Some("Dense".to_string()),
                values: vec![2.0, 4.0, 6.0, 8.0],
                data: vec![
                    ("0".to_string(), Some(2.0)),
                    ("3".to_string(), Some(4.0)),
                    ("7".to_string(), Some(6.0)),
                    ("10".to_string(), Some(8.0)),
                ],
                point_labels: Vec::new(),
            },
        ],
    );
    model.display.x_axis = XyChartAxisDisplayPolicy::default();

    let rendered = render_typed_xychart(&model, &AsciiRenderOptions::ascii())
        .expect("unequal linear series should share an exact horizontal axis");
    let first_tokens = rendered
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .collect::<Vec<_>>();

    for expected in ["0", "3", "7", "10"] {
        assert!(
            first_tokens.contains(&expected),
            "missing authored x={expected} row label:\n{rendered}"
        );
    }
    for expected in ["Sparse", "Dense", " 3 +", " 7 +", "10 +"] {
        assert!(rendered.contains(expected), "{rendered}");
    }
}

#[test]
fn xychart_unicode_line_topology_resolves_rounded_corners() {
    let model = typed_xychart_model(
        "vertical",
        XyChartAxisModel::Band {
            title: String::new(),
            categories: vec!["A".to_string(), "B".to_string()],
        },
        0.0,
        10.0,
        vec![XyChartPlotModel {
            plot_type: XyChartPlotType::Line,
            title: None,
            values: vec![2.0, 8.0],
            data: vec![("A".to_string(), Some(2.0)), ("B".to_string(), Some(8.0))],
            point_labels: Vec::new(),
        }],
    );

    let rendered = render_typed_xychart(&model, &AsciiRenderOptions::unicode())
        .expect("Unicode line topology should render");

    for glyph in ['╭', '╯', '─', '│', '•'] {
        assert!(
            rendered.contains(glyph),
            "Unicode line topology should contain {glyph:?}:\n{rendered}"
        );
    }
}

#[test]
fn xychart_horizontal_grouped_bars_get_independent_rows() {
    let model = typed_xychart_model(
        "horizontal",
        XyChartAxisModel::Band {
            title: String::new(),
            categories: vec!["A".to_string(), "B".to_string()],
        },
        0.0,
        10.0,
        vec![
            XyChartPlotModel {
                plot_type: XyChartPlotType::Bar,
                title: Some("first".to_string()),
                values: vec![2.0, 8.0],
                data: vec![("A".to_string(), Some(2.0)), ("B".to_string(), Some(8.0))],
                point_labels: Vec::new(),
            },
            XyChartPlotModel {
                plot_type: XyChartPlotType::Bar,
                title: Some("second".to_string()),
                values: vec![7.0, 3.0],
                data: vec![("A".to_string(), Some(7.0)), ("B".to_string(), Some(3.0))],
                point_labels: Vec::new(),
            },
        ],
    );

    let rendered = render_typed_xychart(&model, &AsciiRenderOptions::ascii())
        .expect("grouped horizontal bars should render");
    let bar_rows = rendered
        .lines()
        .filter(|line| !line.is_empty() && line.chars().all(|ch| matches!(ch, '#' | '=')))
        .count();

    assert_eq!(
        bar_rows, 4,
        "two bar series across two categories need four recoverable lanes:\n{rendered}"
    );
}

#[test]
fn xychart_grouped_horizontal_extent_is_budgeted_before_allocation() {
    let model = typed_xychart_model(
        "horizontal",
        XyChartAxisModel::Band {
            title: String::new(),
            categories: vec!["A".to_string(), "B".to_string()],
        },
        0.0,
        10.0,
        vec![
            XyChartPlotModel {
                plot_type: XyChartPlotType::Bar,
                title: None,
                values: vec![2.0, 8.0],
                data: Vec::new(),
                point_labels: Vec::new(),
            },
            XyChartPlotModel {
                plot_type: XyChartPlotType::Bar,
                title: None,
                values: vec![7.0, 3.0],
                data: Vec::new(),
                point_labels: Vec::new(),
            },
        ],
    );
    let options = AsciiRenderOptions::ascii().with_xychart_horizontal_plot_width(10);
    let resources = AsciiResourcePolicy::default()
        .with_limit(AsciiResourceLimitId::MaxGridCells, 39)
        .expect("valid grid limit");

    let error = render_typed_xychart_with_resources(&model, &options, resources)
        .expect_err("the four-by-ten grouped plot must exceed 39 grid cells");
    let AsciiError::ResourceLimitExceeded(details) = error else {
        panic!("expected resource-limit error, got {error:?}");
    };
    assert_eq!(details.limit, AsciiResourceLimitId::MaxGridCells);
    assert_eq!(details.actual, 40);
    assert_eq!(details.max, 39);
}

#[test]
fn xychart_vertical_grouped_bars_use_distinct_category_lanes() {
    let model = typed_xychart_model(
        "vertical",
        XyChartAxisModel::Band {
            title: String::new(),
            categories: vec!["A".to_string()],
        },
        0.0,
        10.0,
        vec![
            XyChartPlotModel {
                plot_type: XyChartPlotType::Bar,
                title: Some("full".to_string()),
                values: vec![10.0],
                data: vec![("A".to_string(), Some(10.0))],
                point_labels: Vec::new(),
            },
            XyChartPlotModel {
                plot_type: XyChartPlotType::Bar,
                title: Some("half".to_string()),
                values: vec![5.0],
                data: vec![("A".to_string(), Some(5.0))],
                point_labels: Vec::new(),
            },
        ],
    );
    let options = AsciiRenderOptions::ascii()
        .with_xychart_vertical_plot_height(4)
        .with_xychart_category_band_width(4);

    let rendered =
        render_typed_xychart(&model, &options).expect("grouped vertical bars should render");
    let plot_rows = rendered
        .lines()
        .filter(|line| !line.is_empty() && line.chars().all(|ch| matches!(ch, '#' | '=')))
        .collect::<Vec<_>>();

    assert_eq!(
        plot_rows,
        vec!["##", "##", "##==", "##=="],
        "bar series should occupy independent lanes inside the category band:\n{rendered}"
    );
}

#[test]
fn xychart_tiny_axis_ticks_remain_distinct_and_scale_aware() {
    let rendered = render_xychart(
        r#"xychart
x-axis [A, B]
y-axis 0.001 --> 0.005
line [0.001, 0.005]
"#,
        &AsciiRenderOptions::ascii(),
    )
    .expect("tiny XYChart range should render");

    assert!(
        rendered.contains("0.005"),
        "missing exact upper tick:\n{rendered}"
    );
    assert!(
        rendered.contains("0.001"),
        "missing exact lower tick:\n{rendered}"
    );
    let visible_ticks = rendered
        .lines()
        .take(5)
        .filter_map(|line| line.split_whitespace().next())
        .collect::<Vec<_>>();
    assert_eq!(
        visible_ticks.len(),
        5,
        "compact value axis should retain five tick rows:\n{rendered}"
    );
    assert!(
        visible_ticks.windows(2).all(|pair| pair[0] != pair[1]),
        "scale-aware formatting must not collapse adjacent ticks:\n{rendered}"
    );
}

#[test]
fn xychart_degenerate_range_keeps_data_visible() {
    let model = typed_xychart_model(
        "vertical",
        XyChartAxisModel::Band {
            title: String::new(),
            categories: vec!["A".to_string()],
        },
        5.0,
        5.0,
        vec![XyChartPlotModel {
            plot_type: XyChartPlotType::Bar,
            title: None,
            values: vec![5.0],
            data: vec![("A".to_string(), Some(5.0))],
            point_labels: Vec::new(),
        }],
    );

    let options = AsciiRenderOptions::ascii().with_xychart_vertical_plot_height(4);
    let rendered = render_typed_xychart(&model, &options)
        .expect("degenerate XYChart range should render deterministically");

    assert_eq!(
        rendered.lines().filter(|line| line.contains("###")).count(),
        2,
        "a degenerate linear scale should place its bar at the domain midpoint:\n{rendered}"
    );
}

#[test]
fn xychart_reversed_value_range_preserves_authored_axis_direction() {
    let mut model = typed_xychart_model(
        "vertical",
        XyChartAxisModel::Band {
            title: String::new(),
            categories: vec!["A".to_string(), "B".to_string()],
        },
        10.0,
        0.0,
        vec![XyChartPlotModel {
            plot_type: XyChartPlotType::Line,
            title: None,
            values: vec![10.0, 0.0],
            data: vec![("A".to_string(), Some(10.0)), ("B".to_string(), Some(0.0))],
            point_labels: Vec::new(),
        }],
    );
    model.display.x_axis = XyChartAxisDisplayPolicy::default();
    model.display.y_axis = XyChartAxisDisplayPolicy::default();

    let rendered = render_typed_xychart(&model, &AsciiRenderOptions::ascii())
        .expect("reversed XYChart range should render");
    let lines = rendered.lines().collect::<Vec<_>>();
    let top_endpoint = lines
        .iter()
        .position(|line| line.trim_start().starts_with("0 +"));
    let baseline_endpoint = lines
        .iter()
        .position(|line| line.trim_start().starts_with("10 +"));

    assert!(
        matches!((top_endpoint, baseline_endpoint), (Some(top), Some(bottom)) if top < bottom),
        "the authored `0` endpoint should remain at the top of a reversed axis:\n{rendered}"
    );
}
#[test]
fn xychart_orphan_point_labels_and_clipped_values_are_disclosed() {
    let model = typed_xychart_model(
        "vertical",
        XyChartAxisModel::Band {
            title: String::new(),
            categories: vec!["A".to_string()],
        },
        0.0,
        1.0,
        vec![XyChartPlotModel {
            plot_type: XyChartPlotType::Line,
            title: None,
            values: vec![2.0],
            data: vec![("A".to_string(), Some(2.0))],
            point_labels: vec!["peak".to_string(), "detached".to_string()],
        }],
    );

    let rendered = render_typed_xychart(&model, &AsciiRenderOptions::ascii())
        .expect("clipped and orphan XYChart semantics should render through disclosure");

    assert!(rendered.contains("peak 2"));
    assert!(rendered.contains("detached"));
}
#[test]
fn xychart_missing_samples_break_paths_and_remain_explicit() {
    for orientation in ["vertical", "horizontal"] {
        let model = typed_xychart_model(
            orientation,
            XyChartAxisModel::Band {
                title: String::new(),
                categories: vec!["A".to_string(), "B".to_string(), "C".to_string()],
            },
            0.0,
            10.0,
            vec![XyChartPlotModel {
                plot_type: XyChartPlotType::Line,
                title: None,
                values: vec![2.0, 8.0],
                data: vec![
                    ("A".to_string(), Some(2.0)),
                    ("B".to_string(), None),
                    ("C".to_string(), Some(8.0)),
                ],
                point_labels: Vec::new(),
            }],
        );

        let rendered = render_typed_xychart(&model, &AsciiRenderOptions::ascii())
            .unwrap_or_else(|error| panic!("{orientation} sparse line should render: {error}"));
        let plot = rendered
            .lines()
            .filter(|line| !line.contains("line 1"))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(
            plot.matches('*').count(),
            2,
            "{orientation} sparse line should retain both defined points:\n{rendered}"
        );
        assert!(
            !plot.chars().any(|ch| matches!(ch, '-' | '|' | '+')),
            "{orientation} sparse line must not bridge across a missing sample:\n{rendered}"
        );
    }
}
#[test]
fn xychart_duplicate_categories_keep_source_order_and_distinct_slots() {
    let model = typed_xychart_model(
        "vertical",
        XyChartAxisModel::Band {
            title: String::new(),
            categories: vec!["B".to_string(), "A".to_string(), "A".to_string()],
        },
        0.0,
        3.0,
        vec![XyChartPlotModel {
            plot_type: XyChartPlotType::Line,
            title: None,
            values: vec![0.0, 1.0, 2.0],
            data: vec![
                ("B".to_string(), Some(0.0)),
                ("A".to_string(), Some(1.0)),
                ("A".to_string(), Some(2.0)),
            ],
            point_labels: Vec::new(),
        }],
    );

    let rendered = render_typed_xychart(&model, &AsciiRenderOptions::ascii())
        .expect("duplicate categories should render deterministically");

    let plotted_points = rendered
        .lines()
        .filter(|line| !line.contains("line 1"))
        .map(|line| line.matches('*').count())
        .sum::<usize>();
    assert_eq!(
        plotted_points, 3,
        "duplicate category samples must retain separate source-order slots:\n{rendered}"
    );
}
#[test]
fn xychart_quantized_line_collision_shares_one_marker() {
    let model = typed_xychart_model(
        "vertical",
        XyChartAxisModel::Linear {
            title: String::new(),
            min: Some(0.0),
            max: Some(100.0),
        },
        0.0,
        10.0,
        vec![XyChartPlotModel {
            plot_type: XyChartPlotType::Line,
            title: None,
            values: vec![5.0, 5.0],
            data: vec![("0".to_string(), Some(5.0)), ("0.1".to_string(), Some(5.0))],
            point_labels: Vec::new(),
        }],
    );

    let rendered = render_typed_xychart(&model, &AsciiRenderOptions::ascii())
        .expect("quantized line collision should render through disclosure");

    let plotted_points = rendered
        .lines()
        .filter(|line| !line.contains("line 1"))
        .map(|line| line.matches('*').count())
        .sum::<usize>();
    assert_eq!(
        plotted_points, 1,
        "the probe should exercise one quantized terminal cell:\n{rendered}"
    );
}
#[test]
fn xychart_overwide_band_category_discloses_the_complete_axis_domain() {
    let render = |unused_category: &str| {
        let mut model = typed_xychart_model(
            "vertical",
            XyChartAxisModel::Band {
                title: String::new(),
                categories: vec!["A".to_string(), unused_category.to_string()],
            },
            0.0,
            10.0,
            vec![
                XyChartPlotModel {
                    plot_type: XyChartPlotType::Line,
                    title: None,
                    values: vec![5.0],
                    data: vec![("A".to_string(), Some(5.0))],
                    point_labels: Vec::new(),
                },
                XyChartPlotModel {
                    plot_type: XyChartPlotType::Line,
                    title: None,
                    values: Vec::new(),
                    data: Vec::new(),
                    point_labels: Vec::new(),
                },
            ],
        );
        model.display.x_axis.show_label = true;
        let options = AsciiRenderOptions::ascii().with_xychart_category_band_width(3);

        render_typed_xychart(&model, &options)
            .expect("overwide Band categories should render through exact disclosure")
    };

    let alphabetic = render("abcdef");
    let alternate = render("abcxyz");

    assert!(alphabetic.contains("abcdef"));
    assert!(alternate.contains("abcxyz"));
    assert_ne!(alphabetic, alternate);
}
