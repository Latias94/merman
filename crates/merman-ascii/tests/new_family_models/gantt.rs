use super::*;
use merman_model::families::gantt::GanttTask;

#[test]
fn repeated_sections_preserve_source_order() {
    let rendered = render_parsed(concat!(
        "gantt\n",
        "dateFormat YYYY-MM-DD\n",
        "section A\n",
        "First: first, 2026-01-01, 1d\n",
        "section B\n",
        "Middle: middle, 2026-01-02, 1d\n",
        "section A\n",
        "Last: last, 2026-01-03, 1d\n",
    ));

    let rows: Vec<_> = rendered
        .lines()
        .filter(|line| line.starts_with(['A', 'B', 'F', 'M', 'L']))
        .map(|line| line.split_whitespace().next().unwrap())
        .collect();
    assert_eq!(rows, ["A", "First", "B", "Middle", "A", "Last"]);
}
#[test]
fn typed_constraints_and_precise_times_are_readable() {
    let mut model = GanttDiagramRenderModel::default();
    model.tasks = vec![GanttRenderTask {
        semantic: GanttTask {
            id: "task".into(),
            task: "Review".into(),
            start_ms: 1,
            end_ms: 2,
            active: true,
            start_constraint: merman_model::families::gantt::GanttTaskStartConstraint::After {
                dependency_ids: vec!["draft".into(), "plan".into()],
            },
            ..Default::default()
        },
        render_end_ms: Some(3),
    }];
    let output = render(RenderSemanticModel::Gantt(model));
    for text in [
        "Review",
        "active",
        "After draft",
        "After plan",
        "00:00:00.001",
        "00:00:00.002",
        "00:00:00.003",
    ] {
        assert!(output.contains(text), "{output}");
    }
}
#[test]
fn gantt_direct_model_rejects_duplicate_task_ids() {
    let task = GanttRenderTask {
        semantic: GanttTask {
            id: "same".to_string(),
            task: "Task".to_string(),
            section: "Build".to_string(),
            ..GanttTask::default()
        },
        ..GanttRenderTask::default()
    };
    let mut model = GanttDiagramRenderModel::default();
    model.tasks = vec![task.clone(), task];

    let error = render_model(
        &RenderSemanticModel::Gantt(model),
        &AsciiRenderOptions::ascii(),
    )
    .expect_err("duplicate task ids cannot provide stable identity");
    assert!(matches!(
        error,
        AsciiError::UnsupportedFeature {
            diagram_type: "gantt",
            feature: "duplicate task ids",
        }
    ));
}
#[test]
fn gantt_direct_model_preserves_typed_constraints_and_separate_legacy_raw_data() {
    let mut model = GanttDiagramRenderModel::default();
    model.sections = vec!["Build".to_string()];
    model.tasks = vec![GanttRenderTask {
        semantic: GanttTask {
            id: "implementation".to_string(),
            task: "Implement".to_string(),
            section: "Build".to_string(),
            start_constraint: GanttTaskStartConstraint::After {
                dependency_ids: vec!["design".to_string(), "review".to_string()],
            },
            end_constraint: GanttTaskEndConstraint::Until {
                dependency_ids: vec!["release".to_string()],
            },
            prev_task_id: Some("legacy-previous".to_string()),
            raw: GanttTaskRaw {
                data: "implementation,after raw-start,until raw-end".to_string(),
                start_time: GanttTaskStart::GetStartDate {
                    start_data: "after raw-start".to_string(),
                },
                end_time: GanttTaskEnd {
                    data: "until raw-end".to_string(),
                },
            },
            ..GanttTask::default()
        },
        ..GanttRenderTask::default()
    }];

    let output = render(RenderSemanticModel::Gantt(model));
    for rule in ["After design", "After review", "Until release"] {
        assert!(output.contains(rule), "{output}");
    }
    assert!(!output.contains("raw-start"));
}
#[test]
fn gantt_direct_model_discloses_task_order() {
    let mut model = GanttDiagramRenderModel::default();
    model.tasks = vec![
        GanttRenderTask {
            semantic: GanttTask {
                id: "first".to_string(),
                task: "First".to_string(),
                order: 7,
                ..GanttTask::default()
            },
            ..GanttRenderTask::default()
        },
        GanttRenderTask {
            semantic: GanttTask {
                id: "second".to_string(),
                task: "Second".to_string(),
                order: 3,
                ..GanttTask::default()
            },
            ..GanttRenderTask::default()
        },
    ];

    let rendered = render(RenderSemanticModel::Gantt(model.clone()));
    assert!(rendered.find("First").unwrap() < rendered.find("Second").unwrap());
}
#[test]
fn gantt_task_keys_do_not_alias_literal_ids_or_normalize_dependencies() {
    let mut model = GanttDiagramRenderModel::default();
    model.tasks = ["T2", "a-b", "a_b"]
        .into_iter()
        .map(|id| GanttRenderTask {
            semantic: GanttTask {
                id: id.to_string(),
                task: "Same label".to_string(),
                start_constraint: GanttTaskStartConstraint::After {
                    dependency_ids: vec![
                        "T2".to_string(),
                        "a-b".to_string(),
                        "a_b".to_string(),
                        "a b".to_string(),
                    ],
                },
                ..GanttTask::default()
            },
            ..GanttRenderTask::default()
        })
        .collect();

    let rendered = render(RenderSemanticModel::Gantt(model));
    for id in ["T2", "a-b", "a_b", "a b"] {
        assert_eq!(rendered.matches(&format!("After {id}")).count(), 3);
    }
}
#[test]
fn gantt_render_model_retains_sections_task_fields_and_flags() {
    let mut model = GanttDiagramRenderModel::default();
    model.title = Some("Gantt".to_string());
    model.acc_title = Some("Gantt title".to_string());
    model.acc_descr = Some("Gantt description".to_string());
    model.date_format = "YYYY-MM-DD".to_string();
    model.axis_format = "%d".to_string();
    model.sections = vec![
        "Empty".to_string(),
        "Empty".to_string(),
        "Build".to_string(),
    ];
    model.tasks = vec![GanttRenderTask {
        semantic: GanttTask {
            id: "task-1".to_string(),
            task: "Implement".to_string(),
            section: "Build".to_string(),
            task_type: "Build".to_string(),
            classes: vec!["delivery".to_string()],
            active: true,
            done: true,
            crit: true,
            milestone: true,
            vert: true,
            manual_end_time: true,
            order: 0,
            start_ms: 9_223_372_036_854_775_000,
            end_ms: 9_223_372_036_854_775_001,
            ..GanttTask::default()
        },
        render_end_ms: Some(9_223_372_036_854_775_002),
    }];

    let rendered = render(RenderSemanticModel::Gantt(model));
    for text in [
        "Implement",
        "Build",
        "active",
        "done",
        "critical",
        "milestone",
    ] {
        assert!(rendered.contains(text), "{rendered}");
    }
}
