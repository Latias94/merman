use merman_ascii::{
    AsciiDiagram, AsciiError, AsciiOutput, AsciiOutputOutcome, AsciiProjection, AsciiRenderOptions,
    AsciiRenderer, AsciiResourceLimitId, AsciiResourcePolicy, AsciiSourceContext,
    AsciiViewportPolicy, OverflowPolicy,
};
use merman_core::SemanticParser;
use merman_model::families::gantt::{GanttDiagramModel, GanttTerminalView};
use merman_model::runtime::RuntimePolicy;
use merman_model::{MermaidConfig, OperationControl, ParsedSemanticDiagram, SemanticDiagramModel};

const DELIVERY: &str = concat!(
    "gantt\ndateFormat YYYY-MM-DD\ntodayMarker off\nsection Delivery\n",
    "Design: done,design,2026-01-01,2d\n",
    "Build: active,crit,build,after design,4d\n",
    "Review: review,2026-01-03,3d\n",
    "Release: milestone,release,2026-01-09,0d\n",
);

fn parse(source: &str) -> ParsedSemanticDiagram {
    SemanticParser::new()
        .with_runtime_policy(RuntimePolicy::deterministic())
        .parse_diagram_sync(source)
        .unwrap()
}

fn model(parsed: &ParsedSemanticDiagram) -> &GanttDiagramModel {
    let SemanticDiagramModel::Gantt(model) = &parsed.model else {
        panic!("expected Gantt model")
    };
    model
}

fn render(
    parsed: &ParsedSemanticDiagram,
    options: AsciiRenderOptions,
    width: usize,
    overflow: OverflowPolicy,
) -> merman_ascii::Result<AsciiOutput> {
    AsciiRenderer::new(options)?.render_parsed_report(
        parsed,
        AsciiViewportPolicy::with_max_width(width).overflow(overflow),
        &OperationControl::new(),
        &RuntimePolicy::deterministic().begin_operation().unwrap(),
        AsciiResourcePolicy::default(),
    )
}

fn detached(model: &GanttDiagramModel) -> AsciiOutput {
    let config = MermaidConfig::empty_object();
    AsciiRenderer::new(AsciiRenderOptions::ascii())
        .unwrap()
        .render_model_report(
            &AsciiDiagram::Gantt(GanttTerminalView::from_model(model, &config)),
            AsciiSourceContext {
                diagram_type: "gantt",
                config: &config,
                semantic_config: &config,
                title: None,
            },
            AsciiViewportPolicy::unrestricted(),
            &OperationControl::new(),
            &RuntimePolicy::deterministic().begin_operation().unwrap(),
            AsciiResourcePolicy::default(),
        )
        .unwrap()
}

#[test]
fn delivery_and_narrow_schedule() {
    let parsed = parse(DELIVERY);
    let output = render(
        &parsed,
        AsciiRenderOptions::unicode(),
        80,
        OverflowPolicy::Error,
    )
    .unwrap();
    assert_eq!(output.projection, AsciiProjection::Diagrammatic);
    for token in [
        "Delivery", "Design", "Build", "Review", "Release", "Jan 1", "Jan 9", "░", "▓", "◆",
    ] {
        assert!(output.text.contains(token), "{}", output.text);
    }
    let output = render(
        &parsed,
        AsciiRenderOptions::ascii(),
        22,
        OverflowPolicy::Fallback,
    )
    .unwrap();
    assert_eq!(output.outcome, AsciiOutputOutcome::Fallback);
    for token in [
        "After design",
        "critical",
        "done",
        "milestone",
        "2026-01-03",
        "2026-01-07",
    ] {
        assert!(output.text.contains(token), "{}", output.text);
    }
}
#[test]
fn scheduled_midpoint_and_visible_end_are_distinct() {
    let parsed = parse(
        "gantt\ndateFormat YYYY-MM-DD\nWindow: w,2026-01-01,12d\nCheckpoint: milestone,m,2026-01-05,4d\n",
    );
    let mut data = model(&parsed).clone();
    let start = data.tasks[0].start_ms;
    let span = data.tasks[0].end_ms - start;
    let initial = detached(&data);
    data.tasks[0].render_end_ms = Some(start + span / 2);
    let clipped = detached(&data);
    assert!(clipped.text.matches('+').count() < initial.text.matches('+').count());
    let position = |output: &AsciiOutput| {
        output
            .text
            .lines()
            .find(|line| line.starts_with("Checkpoint"))
            .unwrap()
            .find('*')
            .unwrap()
    };
    assert_eq!(position(&initial), position(&clipped));
    assert!(position(&initial).abs_diff(39) < 5);
}
#[test]
fn deadlines_cancellation_and_explicit_work_limits_do_not_become_text_successes() {
    let parsed = parse(DELIVERY);
    let renderer = AsciiRenderer::new(AsciiRenderOptions::ascii()).unwrap();
    let control = OperationControl::new();
    control.cancel();
    let runtime = RuntimePolicy::deterministic().begin_operation().unwrap();
    assert!(matches!(
        renderer.render_parsed_report(
            &parsed,
            AsciiViewportPolicy::unrestricted(),
            &control,
            &runtime,
            AsciiResourcePolicy::default()
        ),
        Err(AsciiError::Cancelled(_))
    ));
    let deadline = OperationControl::new().with_deadline(std::time::Duration::ZERO);
    assert!(
        matches!(renderer.render_parsed_report(&parsed, AsciiViewportPolicy::unrestricted(), &deadline, &runtime, AsciiResourcePolicy::default()), Err(AsciiError::Cancelled(cancelled)) if cancelled.reason == merman_model::CancelReason::DeadlineExceeded)
    );
    let policy = AsciiResourcePolicy::unbounded()
        .with_limit(AsciiResourceLimitId::MaxLayoutWorkUnits, 1)
        .unwrap();
    assert!(matches!(
        renderer.render_parsed_report(
            &parsed,
            AsciiViewportPolicy::unrestricted(),
            &OperationControl::new(),
            &runtime,
            policy
        ),
        Err(AsciiError::ResourceLimitExceeded(_))
    ));
}
use merman_ascii::{AsciiColorMode, TerminalWidthProfile};
use merman_model::families::gantt::GanttTask;
#[test]
fn excludes_change_visible_bar_end_without_compressing_dependency_time() {
    let parsed = parse(concat!(
        "gantt\ndateFormat YYYY-MM-DD\nexcludes weekends\n",
        "Friday: friday,2019-02-01,1d\n",
        "Monday: monday,after friday,1d\n",
    ));
    let tasks = &model(&parsed).tasks;
    assert_eq!(tasks[1].start_ms, tasks[0].end_ms);
    assert!(tasks[0].render_end_ms.unwrap() < tasks[0].end_ms);
    let output = render(
        &parsed,
        AsciiRenderOptions::ascii(),
        80,
        OverflowPolicy::Error,
    )
    .unwrap();
    assert!(output.text.contains("Feb 1 - Feb 2"));
    assert!(output.text.contains("Feb 4 - Feb 5"));
}
#[test]
fn inclusive_end_dates_are_consumed_once_and_duration_rules_remain_exact() {
    let parsed = parse(concat!(
        "gantt\ndateFormat YYYY-MM-DD\ninclusiveEndDates\n",
        "Fixed: fixed,2026-01-01,2026-01-02\n",
        "Duration: duration,2026-01-01,2d\n",
    ));
    assert_eq!(
        model(&parsed).tasks[0].end_ms,
        model(&parsed).tasks[1].end_ms
    );
    let output = render(
        &parsed,
        AsciiRenderOptions::ascii(),
        80,
        OverflowPolicy::Error,
    )
    .unwrap();
    let spans: Vec<_> = output
        .text
        .lines()
        .filter_map(|row| row.find('+').map(|start| &row[start..]))
        .collect();
    assert_eq!(spans[spans.len() - 1], spans[spans.len() - 2]);
}
#[test]
fn non_utc_operation_axis_and_utc_records_preserve_the_same_instants() {
    let runtime = RuntimePolicy::deterministic()
        .with_local_time_zone(merman_model::time::LocalTimeZone::fixed(8 * 60).unwrap());
    let parsed = SemanticParser::new()
        .with_runtime_policy(runtime.clone())
        .parse_diagram_sync("gantt\ndateFormat YYYY-MM-DD\nWork: w,2026-01-01,1d\n")
        .unwrap();
    let output = AsciiRenderer::new(AsciiRenderOptions::ascii())
        .unwrap()
        .render_parsed_report(
            &parsed,
            AsciiViewportPolicy::with_max_width(80).overflow(OverflowPolicy::Error),
            &OperationControl::new(),
            &runtime.begin_operation().unwrap(),
            AsciiResourcePolicy::default(),
        )
        .unwrap();
    assert!(output.text.contains("Jan 1 - Jan 2"));
    assert_eq!(model(&parsed).tasks[0].start_ms, 1767196800000);
}
#[test]
fn repeated_sections_and_reverse_time_order_keep_source_identity() {
    let parsed = parse(concat!(
        "gantt\ndateFormat YYYY-MM-DD\nsection A\n",
        "Late: late,2026-01-09,1d\nsection B\n",
        "Early: early,2026-01-01,1d\nsection A\n",
        "Middle: middle,2026-01-05,1d\n",
    ));
    let output = render(
        &parsed,
        AsciiRenderOptions::ascii(),
        80,
        OverflowPolicy::Error,
    )
    .unwrap();
    let positions: Vec<_> = output
        .text
        .lines()
        .filter_map(|row| row.find('+'))
        .collect();
    let positions = &positions[positions.len() - 3..];
    assert!(positions[1] < positions[2] && positions[2] < positions[0]);
}
#[test]
fn invalid_detached_schedule_facts_are_disclosed_without_fabricated_geometry() {
    let data = model(&parse(DELIVERY)).clone();
    for variant in 0..6 {
        let mut altered = data.clone();
        match variant {
            0 => altered.tasks[0].processed = false,
            1 => altered.tasks[0].order = 9,
            2 => altered.tasks[0].end_ms = altered.tasks[0].start_ms - 1,
            3 => altered.tasks[0].render_end_ms = Some(altered.tasks[0].end_ms + 1),
            4 => altered.tasks[0].render_end_ms = Some(altered.tasks[0].start_ms - 1),
            _ => {
                altered.sections = vec!["Later".into(), "Delivery".into()];
                altered.tasks[0].section_index = Some(1);
                altered.tasks[1].section = "Later".into();
                altered.tasks[1].section_index = Some(0);
                altered.tasks[2].section_index = Some(1);
                altered.tasks[3].section_index = Some(1);
            }
        }
        let output = detached(&altered);
        assert_eq!(output.projection, AsciiProjection::StructuredText);
        assert!(output.text.contains("Release"));
        assert!(!output.text.contains("Gantt timeline"));
    }
}
#[test]
fn subcell_intervals_and_full_i64_domain_keep_exact_facts() {
    let data = GanttDiagramModel {
        tasks: vec![
            GanttTask {
                id: "range".into(),
                task: "Range".into(),
                start_ms: i64::MIN,
                end_ms: i64::MAX,
                processed: true,
                ..Default::default()
            },
            GanttTask {
                id: "tiny".into(),
                task: "Tiny".into(),
                start_ms: 0,
                end_ms: 1,
                order: 1,
                processed: true,
                ..Default::default()
            },
            GanttTask {
                id: "point".into(),
                task: "Point".into(),
                start_ms: -1,
                end_ms: 0,
                order: 2,
                processed: true,
                milestone: true,
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    let output = detached(&data);
    for instant in [i64::MIN, i64::MAX] {
        let expected = merman_model::time::LocalTimeZone::utc()
            .at_instant(instant)
            .map_or_else(|| instant.to_string(), |local| local.date().to_string());
        assert!(output.text.contains(&expected), "{}", output.text);
    }
    assert!(
        output
            .text
            .lines()
            .any(|row| row.starts_with("Point") && row.contains('*'))
    );
}
#[test]
fn primary_encodings_keep_the_same_measured_geometry_and_styled_fallback_is_rejected() {
    let parsed = parse(DELIVERY);
    let mut extent = None;
    for color in [
        AsciiColorMode::Plain,
        AsciiColorMode::Ansi16,
        AsciiColorMode::Ansi256,
        AsciiColorMode::TrueColor,
        AsciiColorMode::Html,
    ] {
        let options = AsciiRenderOptions::unicode().with_color_mode(color);
        let output = render(&parsed, options, 80, OverflowPolicy::Error).unwrap();
        assert_eq!(output.projection, AsciiProjection::Diagrammatic);
        assert_eq!(
            output.encoding,
            merman_ascii::AsciiOutputEncoding::from_color_mode(color)
        );
        if let Some(expected) = extent {
            assert_eq!(output.emitted_extent, expected);
        }
        extent = Some(output.emitted_extent);
        if color != AsciiColorMode::Plain {
            assert!(render(&parsed, options, 80, OverflowPolicy::Fallback).is_err());
        }
    }
}
#[test]
fn small_typical_and_dense_schedules_keep_each_task_and_record_at_admission_widths() {
    let mut dense = String::from("gantt\ndateFormat YYYY-MM-DD\ntodayMarker off\n");
    for index in 0..24 {
        if index % 8 == 0 {
            dense.push_str(&format!("section Stage {}\n", index / 8 + 1));
        }
        dense.push_str(&format!(
            "Task {index}: t{index},2026-01-{:02},{}d\n",
            index % 12 + 1,
            index % 5 + 1,
        ));
    }
    for source in [
        "gantt\ndateFormat YYYY-MM-DD\nDesign: design,2026-01-01,1d\nBuild: build,after design,2d\n",
        DELIVERY,
        &dense,
    ] {
        let parsed = parse(source);
        let tasks = &model(&parsed).tasks;
        for width in [80, 100, 120] {
            for options in [
                AsciiRenderOptions::ascii(),
                AsciiRenderOptions::unicode(),
                AsciiRenderOptions::unicode()
                    .with_terminal_width_profile(TerminalWidthProfile::Cjk),
            ] {
                let output = render(&parsed, options, width, OverflowPolicy::Error).unwrap();
                assert_eq!(output.projection, AsciiProjection::Diagrammatic);
                for task in tasks {
                    assert!(output.text.lines().any(|row| row.starts_with(&task.task)));
                }
            }
        }
    }
}
