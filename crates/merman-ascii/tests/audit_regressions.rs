use OverflowPolicy::{Allow, Error, Fallback};
use merman_ascii::{
    AsciiColorMode, AsciiDiagram, AsciiError, AsciiOutput, AsciiOutputOutcome, AsciiProjection,
    AsciiRenderOptions, AsciiRenderer, AsciiResourceLimitId, AsciiResourcePolicy,
    AsciiSourceContext, AsciiViewportPolicy, OverflowPolicy, TerminalWidthProfile,
};
use merman_core::SemanticParser;
use merman_model::families::gantt::{GanttDiagramModel, GanttTerminalView};
use merman_model::{
    MermaidConfig, OperationControl, ParsedSemanticDiagram, SemanticDiagramModel,
    runtime::RuntimePolicy,
};

fn parse(source: &str) -> ParsedSemanticDiagram {
    SemanticParser::new()
        .with_runtime_policy(RuntimePolicy::deterministic())
        .parse_diagram_sync(source)
        .unwrap()
}

fn render(
    source: &str,
    options: AsciiRenderOptions,
    width: usize,
    policy: OverflowPolicy,
) -> merman_ascii::Result<AsciiOutput> {
    AsciiRenderer::new(options)?.render_parsed_report(
        &parse(source),
        AsciiViewportPolicy::with_max_width(width).overflow(policy),
        &OperationControl::new(),
        &RuntimePolicy::deterministic().begin_operation().unwrap(),
        AsciiResourcePolicy::default(),
    )
}

fn borrowed(
    diagram: AsciiDiagram<'_>,
    kind: &str,
    title: Option<&str>,
    options: AsciiRenderOptions,
    width: usize,
    overflow: OverflowPolicy,
) -> merman_ascii::Result<AsciiOutput> {
    let config = MermaidConfig::empty_object();
    AsciiRenderer::new(options)?.render_model_report(
        &diagram,
        AsciiSourceContext {
            diagram_type: kind,
            config: &config,
            semantic_config: &config,
            title,
        },
        AsciiViewportPolicy::with_max_width(width).overflow(overflow),
        &OperationControl::new(),
        &RuntimePolicy::deterministic().begin_operation().unwrap(),
        AsciiResourcePolicy::default(),
    )
}

#[test]
fn kanban_padded_cards_use_viewport_admission() {
    for (options, label) in [
        (AsciiRenderOptions::ascii(), "A"),
        (AsciiRenderOptions::unicode(), "é"),
        (
            AsciiRenderOptions::unicode().with_terminal_width_profile(TerminalWidthProfile::Cjk),
            "图",
        ),
    ] {
        let source = format!("kanban\n  todo[To]\n    item[{label}]");
        for width in 8..=10 {
            let mut primary_extent = None;
            for policy in [Allow, Error, Fallback] {
                let result = render(&source, options, width, policy);
                if width < 10 && policy == Error {
                    assert!(
                        matches!(result, Err(AsciiError::WidthOverflow { max_width, actual_width: 10, .. }) if max_width == width),
                        "{result:?}"
                    );
                    continue;
                }
                let output = result.unwrap();
                if policy == Allow {
                    primary_extent = Some(output.emitted_extent);
                }
                assert_eq!(output.primary_extent, primary_extent);
                assert_eq!(output.primary_extent.unwrap().width, 10);
                assert_eq!(output.emitted_overflowed, width < 10 && policy == Allow);
                assert_eq!(output.fallback.attempted, width < 10 && policy == Fallback);
                assert!(output.text.contains(label), "{}", output.text);
            }
        }
    }
}

#[test]
fn two_cell_lines_keep_both_endpoints() {
    let options = AsciiRenderOptions::ascii()
        .with_xychart_horizontal_plot_width(2)
        .with_xychart_vertical_plot_height(2);
    for direction in ["", " horizontal"] {
        for domain in ["-1 --> 1", "1 --> -1"] {
            let source =
                format!("xychart{direction}\nx-axis [A, B]\ny-axis {domain}\nline [-1, 1]");
            let output = render(&source, options, 80, Allow).unwrap();
            let markers: Vec<_> = output
                .text
                .lines()
                .filter(|l| !l.contains("line"))
                .filter_map(|line| line.find('*'))
                .collect();

            assert_eq!(markers.len(), 2, "{}", output.text);
            assert_ne!(markers[0], markers[1]);
            assert_eq!(
                markers[0] < markers[1],
                direction.is_empty() != domain.starts_with('-'),
                "{}",
                output.text
            );
        }
    }
}

fn check_wide_primary(run: impl Fn(usize, OverflowPolicy) -> merman_ascii::Result<AsciiOutput>) {
    let primary = run(1, Allow).unwrap();
    assert_eq!(primary.projection, AsciiProjection::StructuredText);
    assert!(primary.emitted_overflowed);
    assert_eq!(primary.primary_overflowed, Some(true));
    assert_eq!(primary.primary_extent, Some(primary.emitted_extent));
    assert!(primary.text.contains('图'));
    assert!(
        matches!(run(1, Error), Err(AsciiError::WidthOverflow { max_width: 1, actual_width, .. }) if actual_width == primary.emitted_extent.width)
    );
    assert!(matches!(
        run(1, Fallback),
        Err(AsciiError::FallbackUnavailable {
            max_width: 1,
            actual_width: 2,
            ..
        })
    ));
    for policy in [Allow, Error, Fallback] {
        let report = run(2, policy).unwrap();
        assert_eq!(report.outcome, AsciiOutputOutcome::Primary);
        assert_eq!(report.emitted_extent.width, 2);
        assert!(!report.emitted_overflowed && !report.fallback.attempted);
    }
}

#[test]
fn empty_xychart_measures_wide_titles_and_categories() {
    for source in [
        "xychart\ntitle \"图\"\nx-axis [A]",
        "xychart\nx-axis [图, B]",
    ] {
        check_wide_primary(|width, policy| {
            render(source, AsciiRenderOptions::unicode(), width, policy)
        });
    }
}

#[test]
fn empty_xychart_escapes_source_title_before_wrapping() {
    let SemanticDiagramModel::XyChart(model) = parse("xychart\nx-axis [图, B]").model else {
        panic!()
    };
    assert!(model.title.is_none());
    let output = borrowed(
        AsciiDiagram::XyChart {
            model: &model,
            display: Default::default(),
        },
        "xychart",
        Some("月"),
        AsciiRenderOptions::ascii(),
        80,
        Error,
    )
    .unwrap();
    assert!(
        output.text.is_ascii()
            && output.text.starts_with(r"\u{6708}")
            && output.text.contains(r"\u{56fe}"),
        "{}",
        output.text
    );
}

#[test]
fn empty_gantt_encodes_html_and_measures_visible_text() {
    let config = MermaidConfig::empty_object();
    let schedule = GanttDiagramModel::default();
    let run = |title, options, width, policy| {
        borrowed(
            AsciiDiagram::Gantt(GanttTerminalView::from_model(&schedule, &config)),
            "gantt",
            Some(title),
            options,
            width,
            policy,
        )
    };
    let options = AsciiRenderOptions::unicode();
    let html = run(
        "A < B & C",
        options.with_color_mode(AsciiColorMode::Html),
        80,
        Error,
    )
    .unwrap();
    assert!(html.text.contains("A &lt; B &amp; C"), "{}", html.text);
    assert_eq!(html.emitted_extent.width, 9);
    assert_eq!(
        html.emitted_extent,
        run("A < B & C", options, 80, Error).unwrap().emitted_extent
    );
    check_wide_primary(|width, policy| run("图", options, width, policy));
}

#[test]
fn today_uses_the_supplied_instant_unless_disabled() {
    for marker in ["", "todayMarker off\n"] {
        let parsed = parse(&format!(
            "gantt\ndateFormat YYYY-MM-DD\n{marker}Ship: s,2026-01-01,9d"
        ));
        let SemanticDiagramModel::Gantt(schedule) = &parsed.model else {
            panic!()
        };
        let run = |ms| {
            AsciiRenderer::new(AsciiRenderOptions::ascii())
                .unwrap()
                .render_parsed_report(
                    &parsed,
                    AsciiViewportPolicy::unrestricted(),
                    &OperationControl::new(),
                    &RuntimePolicy::deterministic()
                        .with_fixed_unix_millis(ms)
                        .begin_operation()
                        .unwrap(),
                    AsciiResourcePolicy::default(),
                )
                .unwrap()
                .text
        };
        let a = run(schedule.tasks[0].start_ms);
        let b = run(schedule.tasks[0].end_ms);
        if marker.is_empty() {
            assert!(a.contains("Today") && b.contains("Today"));
            assert!(a.find('!').unwrap() < b.find('!').unwrap());
        } else {
            assert_eq!(a, b);
            assert!(!a.contains("Today") && !a.contains('!'));
        }
    }
}

#[test]
fn gantt_resolves_sections_once_in_declared_order() {
    let SemanticDiagramModel::Gantt(mut schedule) =
        parse("gantt\nsection Work\nBuild: b,2026-01-01,1d\nsection End\nShip: s,2026-01-02,1d")
            .model
    else {
        panic!()
    };
    let config = MermaidConfig::empty_object();
    let run = |model: &GanttDiagramModel, width| {
        borrowed(
            AsciiDiagram::Gantt(GanttTerminalView::from_model(model, &config)),
            "gantt",
            None,
            AsciiRenderOptions::ascii(),
            width,
            Fallback,
        )
    };
    schedule.sections = vec!["Work".into(), "Empty".into(), "End".into()];
    for task in &mut schedule.tasks {
        task.section_index = None;
    }
    for width in [80, 20] {
        let output = run(&schedule, width).unwrap();
        assert_eq!(output.fallback.attempted, width == 20);
        let text = output.text;
        assert_eq!(text.matches("Work").count(), 1, "{text}");
        let mut rest = text.as_str();
        for item in ["Work", "Build", "Empty", "End", "Ship"] {
            rest = rest.split_once(item).unwrap_or_else(|| panic!("{text}")).1;
        }
    }
    schedule.tasks.swap(0, 1);
    let output = run(&schedule, 80).unwrap();
    assert_eq!(output.projection, AsciiProjection::StructuredText);
    assert!(output.text.find("Build").unwrap() < output.text.find("Ship").unwrap());
    schedule.sections[2] = "Work".into();
    schedule.tasks[0].section = "Work".into();
    assert!(matches!(
        run(&schedule, 80),
        Err(AsciiError::UnsupportedFeature {
            feature: "ambiguous task section occurrence",
            ..
        })
    ));
    schedule.tasks[0].section_index = Some(2);
    schedule.tasks[1].section_index = Some(0);
    assert_eq!(run(&schedule, 80).unwrap().text.matches("Work").count(), 2);
}

#[test]
fn timeline_td_stays_vertical_when_lr_fits() {
    let example = render(
        "timeline\ntitle Basic\n2024 : Event",
        AsciiRenderOptions::unicode(),
        100,
        Error,
    )
    .unwrap();
    assert_eq!(example.text.trim_end(), "Basic\n2024\n┬───────\n└─ Event");
    for direction in ["LR", "TD"] {
        let source = format!("timeline {direction}\n2024 : Start\n2025 : Build");
        let chart = render(&source, AsciiRenderOptions::unicode(), 100, Error).unwrap();
        assert_eq!(
            chart
                .text
                .lines()
                .any(|l| l.contains("2024") && l.contains("2025")),
            direction == "LR"
        );
    }
}

#[test]
fn usecase_fallback_preserves_order_paths_and_decoded_scalars() {
    let output = render(
        r#"usecase-beta
json Table@{"z":"hello","":"NaN","a/b~":[[1e400,-1e400],{"x":"\ud800"}]}
json Root@{}"#,
        AsciiRenderOptions::ascii(),
        16,
        Fallback,
    )
    .unwrap();
    assert!(output.fallback.attempted);
    let text = output.text.split_whitespace().collect::<String>();
    let mut rest = text.as_str();
    for item in [
        r#"$["z"]:"hello""#,
        r#"$[""]:"NaN""#,
        r#"$["a/b~"][0][0]:Infinity"#,
        r#"$["a/b~"][0][1]:-Infinity"#,
        r#"$["a/b~"][1]["x"]:utf16:"\ud800""#,
        "Root$:{}",
    ] {
        rest = rest
            .split_once(item)
            .unwrap_or_else(|| panic!("{item}: {text}"))
            .1;
    }
}

#[test]
fn folded_json_stops_fallback_descent_and_expansion_overrides_depth() {
    let source = r#"---
config:
  json:
    collapseDepth: 1
---
json
hidden@{ view: collapsed }
shown@{ view: expanded }
{"hidden":{"secret":123},"shown":[{"visible":42}],"other":{"buried":1}}"#;
    let output = render(source, AsciiRenderOptions::ascii(), 10, Fallback).unwrap();
    assert!(output.fallback.attempted);
    let text = output.text.split_whitespace().collect::<String>();
    assert!(
        text.contains("visible") && !text.contains("secret") && !text.contains("buried"),
        "{text}"
    );
    let explicit = render(
        &source[source.find("json\n").unwrap()..],
        AsciiRenderOptions::ascii(),
        10,
        Fallback,
    )
    .unwrap();
    let text = explicit.text.split_whitespace().collect::<String>();
    assert!(
        text.contains("buried") && text.contains("hidden") && !text.contains("secret"),
        "{text}"
    );
}

fn budget(source: &str, exact: usize) -> String {
    let parsed = parse(source);
    let render = |n| {
        AsciiRenderer::new(AsciiRenderOptions::ascii())
            .unwrap()
            .render_parsed_report(
                &parsed,
                AsciiViewportPolicy::unrestricted(),
                &OperationControl::new(),
                &RuntimePolicy::deterministic().begin_operation().unwrap(),
                AsciiResourcePolicy::unbounded()
                    .with_limit(AsciiResourceLimitId::MaxLayoutWorkUnits, n)
                    .unwrap(),
            )
    };
    let output = render(exact).unwrap();
    assert!(
        matches!(render(exact - 1), Err(AsciiError::ResourceLimitExceeded(details)) if details.actual == exact)
    );
    output.text
}

#[test]
fn sankey_charges_the_full_flows_rectangle() {
    assert!(budget("sankey-beta\nA,X,1\nB,Y,2\nC,X,3\nD,Y,4", 945).contains("Flows:"));
}

#[test]
fn event_paths_include_the_last_column_and_both_return_legs() {
    let chart = budget("eventmodeling\ntf 01 cmd Add ->> 01", 577);
    assert!(
        chart.contains(">| 01 cmd Add ||") && chart.contains("|..............|"),
        "{chart}"
    );
    let reverse = budget("eventmodeling\ntf 02 cmd Add ->> 01\nrf 01 ui Cart", 864);
    assert!(
        reverse.contains("|<|") && reverse.contains("|..|"),
        "{reverse}"
    );
}

#[test]
fn catalog_describes_production_output_for_every_family() {
    let catalog = merman_ascii::ascii_capabilities();
    assert_eq!(catalog.len(), 35);
    for entry in catalog {
        assert!(!entry.supported_semantics.is_empty());
        assert!(!entry.limits.is_empty());
        assert!(!entry.evidence.is_empty());
        for text in entry
            .supported_semantics
            .iter()
            .chain(entry.limits)
            .copied()
            .chain(entry.evidence.iter().flat_map(|e| [e.source, e.note]))
        {
            let lower = text.to_ascii_lowercase();
            assert!(!lower.trim().is_empty());
            for stale in [
                "complete keyed",
                "complete reading",
                "complete record",
                "complete structured record",
                "complete plain record",
                "attached record",
                "keyed task",
                "keyed record",
                "record primar",
                "reading records",
                "appended",
                "trailing records",
                "source config",
                "sourceconfig",
                "in records",
                "retained by fallback",
                "length-framed",
                "test-only",
                "cfg(test)",
                "always remain",
                "exact disclosure",
            ] {
                assert!(!lower.contains(stale), "{}: {text}", entry.diagram_type);
            }
        }
        let semantics = entry.supported_semantics.join(" ");
        match entry.diagram_type {
            "pie" => assert!(semantics.contains("showData") && semantics.contains("percent")),
            "xychart" => {
                assert!(semantics.contains("show_data_label") && semantics.contains("point_labels"))
            }
            "zenuml" => assert!(semantics.contains("lifelines")),
            _ => {}
        }
    }
}
