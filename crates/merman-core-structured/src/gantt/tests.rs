use super::*;
use merman_model::runtime::RuntimePolicy;
use merman_model::time::LocalTimeZone;
use merman_model::{OperationControl, OperationControlResult};

fn runtime() -> OperationContext {
    runtime_in(LocalTimeZone::utc())
}

fn runtime_in(zone: LocalTimeZone) -> OperationContext {
    RuntimePolicy::deterministic()
        .with_local_time_zone(zone)
        .begin_operation()
        .unwrap()
}

fn compile_format(fmt: &str) -> DayjsFormat {
    DayjsFormat::compile(fmt, &OperationControl::new()).unwrap()
}

fn format_dayjs_like(date: OffsetDateTime, fmt: &str, runtime: &OperationContext) -> String {
    super::format_dayjs_like(
        date,
        &compile_format(fmt),
        datetime_to_local(date, runtime),
        &mut GanttDateWork {
            control: &OperationControl::new(),
            steps: 0,
        },
    )
    .unwrap()
}

fn parse_dayjs_like_strict(
    fmt: &str,
    text: &str,
    runtime: &OperationContext,
) -> Option<OffsetDateTime> {
    super::parse_dayjs_like_strict(
        &compile_format(fmt),
        text,
        runtime,
        &OperationControl::new(),
    )
    .unwrap()
}

fn get_end_date(
    db: &GanttDb,
    start: OffsetDateTime,
    fmt: &str,
    end: &str,
    inclusive: bool,
    runtime: &OperationContext,
) -> OperationControlResult<Option<OffsetDateTime>> {
    super::get_end_date(
        db,
        start,
        &compile_format(fmt),
        end,
        inclusive,
        runtime,
        &OperationControl::new(),
    )
}

fn large_gantt_db(task_count: usize) -> GanttDb {
    let mut db = GanttDb::default();
    db.clear();
    db.set_date_format("YYYY-MM-DD");
    db.add_section("Delivery");
    let control = OperationControl::new();
    for index in 0..task_count {
        let id = format!("task-{index}");
        let fields = [id.as_str(), "2026-01-01", "1d"];
        let task_info = db.parse_task_info(&fields, &control).unwrap();
        db.add_task(&format!("Task {index}"), &fields.join(","), task_info);
    }
    db
}

fn local_ms(y: i32, m0: u32, d: u32, h: u32, min: u32, s: u32, runtime: &OperationContext) -> i64 {
    let local = CivilDate::new(y, m0 + 1, d)
        .and_then(|date| date.at_hms(h, min, s))
        .expect("valid test civil datetime");
    runtime
        .local_time_zone()
        .resolve_local(local)
        .expect("test datetime is supported by the active timezone")
        .timestamp_millis()
}

fn utc_ms(y: i32, m: u32, d: u32, h: u32, min: u32, s: u32) -> i64 {
    let utc = CivilDate::new(y, m, d)
        .and_then(|date| date.at_hms(h, min, s))
        .and_then(|civil| OffsetDateTime::from_local(civil, UtcOffset::UTC))
        .expect("valid test UTC datetime");
    utc.timestamp_millis()
}

fn adjust_one_day_at_a_time(
    db: &GanttDb,
    mut start: OffsetDateTime,
    mut end: OffsetDateTime,
    runtime: &OperationContext,
) -> (OffsetDateTime, Option<OffsetDateTime>) {
    let mut render_end = None;
    let mut previous_invalid = false;
    while start <= end {
        if !previous_invalid {
            render_end = Some(end);
        }
        let formatted = format_dayjs_like(start, &db.date_format, runtime);
        let canonical = format_dayjs_like(start, "YYYY-MM-DD", runtime);
        let weekday = datetime_to_local_civil(start, runtime).weekday();
        let weekend_start = if db.weekend == "friday" { 5 } else { 6 };
        previous_invalid = !db
            .includes
            .iter()
            .any(|value| value == &formatted || value == &canonical)
            && db.excludes.iter().any(|value| {
                value == &formatted
                    || value == &canonical
                    || value.eq_ignore_ascii_case(weekday.full_name())
                    || (value == "weekends"
                        && (weekend_start..=weekend_start + 1)
                            .contains(&weekday.number_from_monday()))
            });
        if previous_invalid {
            end = add_days_local(end, 1, runtime).unwrap();
        }
        start = add_days_local(start, 1, runtime).unwrap();
    }
    (end, render_end)
}

#[test]
fn gantt_date_adjustment_preserves_partial_weeks_and_explicit_exceptions() {
    let runtime = runtime_in(LocalTimeZone::fixed(8 * 60).unwrap());
    let base = parse_js_date_fallback("2020-02-24T13:45:00", &runtime).unwrap();
    let control = OperationControl::new();
    for weekend in ["friday", "saturday"] {
        for exceptions in [false, true] {
            let mut db = GanttDb::default();
            db.set_date_format("YYYY-MM-DD");
            db.set_weekend(weekend);
            db.set_excludes("weekends, monday", &control).unwrap();
            if exceptions {
                db.set_excludes("2020-02-25, 2024-02-29", &control).unwrap();
                db.set_includes("2020-02-29, 2023-12-25", &control).unwrap();
            }
            let format = compile_format(&db.date_format);
            let dates = GanttDateIndex::new(&db, &format, &control).unwrap();
            for offset in 0..7 {
                let start = add_days_local(base, offset, &runtime).unwrap();
                for duration in [0, 1, 4, 8, 1_500 + offset] {
                    let end = add_days_local(start, duration, &runtime).unwrap();
                    let end = OffsetDateTime::from_unix_millis(
                        end.timestamp_millis() + 123,
                        UtcOffset::UTC,
                    );
                    let mut work = GanttDateWork {
                        control: &control,
                        steps: 0,
                    };
                    let actual = fix_task_dates(&dates, start, end, &runtime, &mut work).unwrap();
                    assert_eq!(actual, adjust_one_day_at_a_time(&db, start, end, &runtime));
                    if !exceptions {
                        assert!(work.steps <= 20, "{} steps for {duration} days", work.steps);
                    }
                }
            }
        }
    }
}

#[test]
fn gantt_fast_skips_weekday_holidays_once_and_ignores_weekend_overlap() {
    let runtime = runtime_in(LocalTimeZone::fixed(8 * 60).unwrap());
    let control = OperationControl::new();
    let base = parse_js_date_fallback("2026-12-21T13:45:00", &runtime).unwrap();
    for weekend in ["friday", "saturday"] {
        let mut db = GanttDb::default();
        db.set_date_format("YYYY-MM-DD");
        db.set_weekend(weekend);
        db.set_excludes(
            "weekends, 2026-12-25, 2026-12-25, 2026-12-26, 2026-12-28",
            &control,
        )
        .unwrap();
        let format = compile_format(&db.date_format);
        let dates = GanttDateIndex::new(&db, &format, &control).unwrap();
        for offset in 0..7 {
            let start = add_days_local(base, offset, &runtime).unwrap();
            for duration in [0, 4, 5, 6, 9, 10, 100] {
                let end = add_days_local(start, duration, &runtime).unwrap();
                let mut work = GanttDateWork {
                    control: &control,
                    steps: 0,
                };
                let actual = fix_task_dates(&dates, start, end, &runtime, &mut work).unwrap();
                assert_eq!(
                    actual,
                    adjust_one_day_at_a_time(&db, start, end, &runtime),
                    "{weekend}, offset {offset}, duration {duration}"
                );
                assert!(work.steps < 30, "{} steps for {duration} days", work.steps);
            }
        }
    }
}

#[test]
fn gantt_weekend_skipping_with_a_holiday_stays_below_the_date_work_ceiling() {
    let runtime = runtime();
    let control = OperationControl::new();
    let start = parse_js_date_fallback("2026-12-21", &runtime).unwrap();
    let end = add_days_local(start, MAX_GANTT_DATE_WORK as i64 + 4, &runtime).unwrap();
    let mut db = GanttDb::default();
    db.set_date_format("YYYY-MM-DD");
    db.set_excludes("weekends, 2026-12-25", &control).unwrap();
    let format = compile_format(&db.date_format);
    let dates = GanttDateIndex::new(&db, &format, &control).unwrap();
    let mut work = GanttDateWork {
        control: &control,
        steps: 0,
    };
    let (end, _) = fix_task_dates(&dates, start, end, &runtime, &mut work).unwrap();
    assert_eq!(end, add_days_local(start, 1_400_007, &runtime).unwrap());
    assert!(work.steps < 20, "{} steps", work.steps);
}

#[test]
fn gantt_week_jump_shortens_when_a_holiday_precedes_the_landing() {
    let runtime = runtime();
    let control = OperationControl::new();
    let start = parse_js_date_fallback("2026-05-06", &runtime).unwrap();
    let duration = 200_000;
    let holiday = canonical_date_key(
        start
            .local_datetime()
            .date()
            .checked_add_days(duration * 7 - 1)
            .unwrap(),
    );
    let mut db = GanttDb::default();
    db.set_date_format("YYYY-MM-DD");
    db.set_excludes(
        &format!("monday, wednesday, thursday, friday, saturday, sunday, {holiday}"),
        &control,
    )
    .unwrap();
    let format = compile_format(&db.date_format);
    let dates = GanttDateIndex::new(&db, &format, &control).unwrap();
    let mut work = GanttDateWork {
        control: &control,
        steps: 0,
    };
    let end = add_days_local(start, duration, &runtime).unwrap();
    let (adjusted_end, _) = fix_task_dates(&dates, start, end, &runtime, &mut work).unwrap();
    assert_eq!(
        adjusted_end,
        add_days_local(start, duration * 7 + 13, &runtime).unwrap()
    );
    assert!(work.steps < 30, "{} steps", work.steps);
}

#[test]
fn gantt_week_skipping_preserves_the_consecutive_exclusions_limit() {
    let runtime = runtime();
    let control = OperationControl::new();
    let start = parse_js_date_fallback("2026-12-21", &runtime).unwrap();
    let mut db = GanttDb::default();
    db.set_date_format("YYYY-MM-DD");
    db.set_excludes("weekends", &control).unwrap();
    let date = start.local_datetime().date();
    db.excludes
        .extend((7..=400).map(|offset| canonical_date_key(date.checked_add_days(offset).unwrap())));
    let format = compile_format(&db.date_format);
    let dates = GanttDateIndex::new(&db, &format, &control).unwrap();
    let mut work = GanttDateWork {
        control: &control,
        steps: 0,
    };
    let end = add_days_local(start, 1000, &runtime).unwrap();
    assert!(
        matches!(fix_task_dates(&dates, start, end, &runtime, &mut work),
        Err(GanttTaskError::Source(issue)) if issue.message.contains("no includable date found"))
    );
}

#[test]
fn gantt_date_index_matches_custom_and_canonical_keys_with_includes_precedence() {
    let runtime = runtime();
    let mut db = GanttDb::default();
    let control = OperationControl::new();
    db.set_date_format("DD/MM/YYYY");
    db.set_excludes(
        "weekends, 04/03/2024, 2024-03-05, 06/03/2024, 2024-03-07",
        &control,
    )
    .unwrap();
    db.set_includes("02/03/2024, 2024-03-03, 2024-03-06, 07/03/2024", &control)
        .unwrap();
    let format = compile_format(&db.date_format);
    let dates = GanttDateIndex::new(&db, &format, &control).unwrap();
    let mut work = GanttDateWork {
        control: &control,
        steps: 0,
    };
    for (day, excluded) in [
        (2, false),
        (3, false),
        (4, true),
        (5, true),
        (6, false),
        (7, false),
        (9, true),
    ] {
        let date = parse_js_date_fallback(&format!("2024-03-{day:02}"), &runtime).unwrap();
        assert_eq!(
            dates.is_invalid_date(date, &runtime, &mut work).unwrap(),
            excluded,
            "March {day}"
        );
    }

    db.set_date_format("[weekends]");
    let format = compile_format(&db.date_format);
    let dates = GanttDateIndex::new(&db, &format, &control).unwrap();
    let weekday = parse_js_date_fallback("2024-03-08", &runtime).unwrap();
    assert!(dates.is_invalid_date(weekday, &runtime, &mut work).unwrap());
}

#[test]
fn gantt_literal_date_format_matches_explicit_exceptions_without_daily_expansion() {
    let runtime = runtime();
    let control = OperationControl::new();
    let mut db = GanttDb::default();
    let literal = "é".repeat(16_000);
    let format = compile_format(&format!("[{literal}]"));
    let start = parse_js_date_fallback("2024-03-01", &runtime).unwrap();
    let next = add_days_local(start, 1, &runtime).unwrap();
    db.excludes.push(literal.clone());
    db.includes.push("2024-03-01".to_string());

    let dates = GanttDateIndex::new(&db, &format, &control).unwrap();
    let mut work = GanttDateWork {
        control: &control,
        steps: 0,
    };
    assert!(dates.custom_format.is_none());
    assert!(!dates.is_invalid_date(start, &runtime, &mut work).unwrap());
    assert!(dates.is_invalid_date(next, &runtime, &mut work).unwrap());

    db.includes.push(literal);
    let dates = GanttDateIndex::new(&db, &format, &control).unwrap();
    assert!(dates.custom_format.is_none());
    assert!(!dates.is_invalid_date(next, &runtime, &mut work).unwrap());
    assert_eq!(work.steps, 0);
}

#[test]
fn gantt_dynamic_date_format_skips_impossible_keys_and_charges_expansion() {
    let runtime = runtime();
    let control = OperationControl::new();
    let mut db = GanttDb::default();
    let literal = "界".repeat(4_096);
    let format = compile_format(&format!("[{literal}]YYYY"));
    let date = parse_js_date_fallback("2024-03-01", &runtime).unwrap();
    db.excludes.push(literal.clone());
    db.excludes.push("2024-03-01".to_string());
    let dates = GanttDateIndex::new(&db, &format, &control).unwrap();
    let mut work = GanttDateWork {
        control: &control,
        steps: 0,
    };
    assert!(dates.custom_format.is_none());
    assert!(dates.is_invalid_date(date, &runtime, &mut work).unwrap());
    assert_eq!(work.steps, 0);

    db.includes.push(format!("{literal}2024"));
    let dates = GanttDateIndex::new(&db, &format, &control).unwrap();
    assert!(!dates.is_invalid_date(date, &runtime, &mut work).unwrap());
    assert_eq!(work.steps, literal.len() + 1);

    work.steps = MAX_GANTT_DATE_WORK - 256;
    let error = fix_task_dates(&dates, date, date, &runtime, &mut work).unwrap_err();
    assert!(matches!(error,
        GanttTaskError::ResourceLimit(OperationLedgerError::ResourceLimitExceeded(details))
            if details.id == GANTT_DATE_WORK_LIMIT_ID && details.consumed + details.requested > details.limit
    ));

    let cancelled = OperationControl::new();
    cancelled.cancel_after_checkpoints(1);
    let mut work = GanttDateWork {
        control: &cancelled,
        steps: 0,
    };
    assert!(matches!(
        dates.is_invalid_date(date, &runtime, &mut work),
        Err(GanttTaskError::Cancelled(_))
    ));
    assert!((1..literal.len()).contains(&work.steps));
}

#[test]
fn gantt_date_index_handles_hundreds_of_exceptions_and_checks_cancellation_during_build() {
    let runtime = runtime();
    let mut db = GanttDb::default();
    db.set_date_format("DD/MM/YYYY");
    let start = parse_js_date_fallback("2020-01-01", &runtime).unwrap();
    for offset in 0..600 {
        let date = add_days_local(start, 3 * offset + 1, &runtime).unwrap();
        db.excludes
            .push(format_dayjs_like(date, "YYYY-MM-DD", &runtime));
        if offset % 2 == 0 {
            db.includes
                .push(format_dayjs_like(date, &db.date_format, &runtime));
        }
    }
    let cancelled = OperationControl::new();
    cancelled.cancel_after_checkpoints(1);
    assert!(GanttDateIndex::new(&db, &compile_format(&db.date_format), &cancelled).is_err());

    let fields = ["long", "01/01/2020", "3000d"];
    let control = OperationControl::new();
    let task = db.parse_task_info(&fields, &control).unwrap();
    db.add_task("Long", ":long,01/01/2020,3000d", task);
    let first = add_days_local(start, 1, &runtime).unwrap();
    let original_end = add_days_local(start, 3000, &runtime).unwrap();
    let expected = adjust_one_day_at_a_time(&db, first, original_end, &runtime);
    assert_eq!(
        expected.0,
        add_days_local(original_end, 300, &runtime).unwrap()
    );
    db.finalize_tasks_controlled(&runtime, &control).unwrap();
    assert_eq!(db.raw_tasks[0].end_time, Some(expected.0));
    assert_eq!(db.raw_tasks[0].render_end_time, expected.1);
}

#[test]
fn gantt_date_adjustment_checks_cancellation_inside_one_task() {
    let runtime = runtime();
    for checkpoints in [0, 8] {
        let mut db = GanttDb::default();
        db.set_date_format("YYYY-MM-DD");
        db.set_excludes("weekends, 2024-02-29", &OperationControl::new())
            .unwrap();
        let fields = ["long", "2022-01-03", "2000d"];
        let info = db
            .parse_task_info(&fields, &OperationControl::new())
            .unwrap();
        db.add_task("Long", ":long,2022-01-03,2000d", info);
        let control = OperationControl::new();
        if checkpoints == 0 {
            control.cancel();
        } else {
            control.cancel_after_checkpoints(checkpoints);
        }
        assert!(db.finalize_tasks_controlled(&runtime, &control).is_err());
        assert!(db.raw_tasks[0].render_end_time.is_none());
    }
}

#[test]
fn gantt_tasks_share_the_date_adjustment_budget() {
    let runtime = runtime();
    let date = parse_js_date_fallback("2024-02-29", &runtime).unwrap();
    let mut db = GanttDb::default();
    let control = OperationControl::new();
    db.set_excludes("weekends", &control).unwrap();
    let format = compile_format(&db.date_format);
    let dates = GanttDateIndex::new(&db, &format, &control).unwrap();
    let mut work = GanttDateWork {
        control: &control,
        steps: MAX_GANTT_DATE_WORK - 1,
    };
    assert_eq!(
        fix_task_dates(&dates, date, date, &runtime, &mut work).unwrap(),
        (date, Some(date))
    );
    let error = work.charge_step().unwrap_err();
    let GanttTaskError::ResourceLimit(error) = error else {
        panic!("expected resource limit")
    };
    assert!(
        matches!(&error, OperationLedgerError::ResourceLimitExceeded(details)
        if details.id == GANTT_DATE_WORK_LIMIT_ID && details.consumed == MAX_GANTT_DATE_WORK as u64)
    );
    assert!(
        error
            .to_string()
            .contains("Shorten task durations or split the schedule")
    );
    work.control.cancel();
    assert_eq!(
        work.control
            .terminal_checkpoint_at(OperationPhase::Semantic),
        Err(error.clone())
    );
    assert!(
        matches!(work.charge_step(), Err(GanttTaskError::ResourceLimit(replayed)) if replayed == error)
    );
    let cancelled = OperationControl::new();
    cancelled.cancel();
    work.control = &cancelled;
    assert!(matches!(
        work.charge_step(),
        Err(GanttTaskError::Cancelled(_))
    ));
}

#[test]
fn gantt_format_tokenization_preserves_unclosed_brackets_and_checks_cancellation() {
    let brackets = "[".repeat(65_536);
    let source = format!("[YYYY]{brackets}YYYY");
    let control = OperationControl::new();
    control.cancel_after_checkpoints(132);
    let format = DayjsFormat::compile(&source, &control).unwrap();
    let date = parse_js_date_fallback("2024-02-29", &runtime()).unwrap();
    assert_eq!(
        super::format_dayjs_like(
            date,
            &format,
            date,
            &mut GanttDateWork {
                control: &OperationControl::new(),
                steps: 0
            },
        )
        .unwrap(),
        format!("YYYY{brackets}2024")
    );

    let control = OperationControl::new();
    control.cancel_after_checkpoints(3);
    assert!(DayjsFormat::compile(&source, &control).is_err());
}

#[test]
fn gantt_without_adjustable_tasks_does_not_index_date_exceptions() {
    for (end, has_excludes) in [("1d", false), ("2024-02-03", true), ("0d", true)] {
        let mut db = GanttDb::default();
        let control = OperationControl::new();
        db.set_date_format("YYYY-MM-DD");
        let entries = (0..512)
            .map(|index| index.to_string())
            .collect::<Vec<_>>()
            .join(",");
        db.set_includes(&entries, &control).unwrap();
        if has_excludes {
            db.set_excludes(&entries, &control).unwrap();
        }
        let task = db
            .parse_task_info(&["task", "2024-02-01", end], &control)
            .unwrap();
        db.add_task("Task", "", task);
        let control = OperationControl::new();
        control.cancel_after_checkpoints(6);
        db.finalize_tasks_controlled(&runtime(), &control).unwrap();
        assert!(db.raw_tasks[0].render_end_time.is_none());
    }
}

#[test]
fn gantt_weekday_only_index_skips_formatting_and_preserves_first_seen_order() {
    let control = OperationControl::new();
    let mut db = GanttDb::default();
    db.set_excludes("Friday,MONDAY,friday", &control).unwrap();
    db.set_excludes("monday, Tuesday,FRIDAY", &control).unwrap();
    assert_eq!(db.excludes, ["friday", "monday", "tuesday"]);
    let format = compile_format("MM/DD");
    let dates = GanttDateIndex::new(&db, &format, &control).unwrap();
    assert_eq!(dates.canonical_holidays.as_deref(), Some([].as_slice()));
    assert!(dates.custom_format.is_none() && !dates.canonical_lookup);

    db.set_includes("2024-02-21, A,2024-02-21", &control)
        .unwrap();
    db.set_includes("a, 2024-02-22", &control).unwrap();
    assert_eq!(db.includes, ["2024-02-21", "a", "2024-02-22"]);
    let ordered = (0..4096)
        .map(|index| index.to_string())
        .collect::<Vec<_>>()
        .join(",");
    let control = OperationControl::new();
    control.cancel_after_checkpoints(3);
    assert!(db.set_includes(&ordered, &control).is_err());
    assert!(db.includes.len() < 4096);
    db.set_includes(&ordered, &OperationControl::new()).unwrap();
    assert!(
        db.includes
            .iter()
            .skip(3)
            .map(String::as_str)
            .eq(ordered.split(','))
    );
}

#[test]
fn gantt_status_tags_keep_the_first_non_tag_as_a_parameter() {
    let mut db = GanttDb::default();
    let fields = [
        " active ",
        "crit",
        "done",
        "milestone",
        "vert",
        " custom-id ",
        " after done ",
        " 1d ",
    ];
    let info = db
        .parse_task_info(&fields, &OperationControl::new())
        .unwrap();
    db.add_task("Task", "", info);
    let task = &db.raw_tasks[0];
    assert_eq!(task.id, "custom-id");
    assert_eq!(task.raw.end_data, "1d");
    assert!(
        matches!(&task.raw.start_time, StartTimeRaw::GetStartDate { start_data } if start_data == "after done")
    );
    assert!(task.active && task.done && task.crit && task.milestone && task.vert);
    assert_eq!(task.order, -1);

    let fields = [" active ", "2020-01-01", "done"];
    let info = db
        .parse_task_info(&fields, &OperationControl::new())
        .unwrap();
    db.add_task("Next", "", info);
    assert_eq!(db.raw_tasks[1].raw.end_data, "done");
    assert!(!db.raw_tasks[1].done);
}

#[test]
fn gantt_repeated_status_tags_are_consumed_with_periodic_checkpoints() {
    let mut db = GanttDb::default();
    let mut fields = vec!["\u{feff}active\t"; 32_768];
    fields.extend(["done", "2024-02-29", "1d"]);
    let control = OperationControl::new();
    control.cancel_after_checkpoints(2);
    assert!(db.parse_task_info(&fields, &control).is_err());
    assert_eq!(db.task_cnt, 0);

    let info = db
        .parse_task_info(&fields, &OperationControl::new())
        .unwrap();
    db.add_task("Task", "", info);
    let task = &db.raw_tasks[0];
    assert!(task.active && task.done);
    assert_eq!(task.id, "task1");
    assert!(
        matches!(&task.raw.start_time, StartTimeRaw::GetStartDate { start_data } if start_data == "2024-02-29")
    );
    assert_eq!(task.raw.end_data, "1d");
}

#[test]
fn gantt_task_finalization_observes_cancellation_inside_large_task_sets() {
    let runtime = runtime();
    let mut db = large_gantt_db(512);
    let control = OperationControl::new();
    control.cancel_after_checkpoints(2);

    assert!(db.finalize_tasks_controlled(&runtime, &control).is_err());
}

#[test]
fn gantt_task_finalization_propagates_cancellation_during_date_matching() {
    let control = OperationControl::new();
    let literal = "_".repeat(768);
    let source = format!(
        "gantt\ndateFormat [{literal}]YYYY\nFirst : {literal}2024, 1d\nSecond : invalid, 1d"
    );
    let parse = || {
        parse_gantt_syntax_controlled(
            &source,
            &merman_model::MermaidConfig::default(),
            false,
            &control,
        )
        .unwrap()
        .unwrap()
        .unwrap()
    };
    assert!(matches!(
        parse().into_source(runtime(), &control),
        Err(GanttTaskError::Source(error)) if error.message == "Invalid date:invalid"
    ));
    let syntax = parse();
    control.cancel_after_checkpoints(4);
    assert!(matches!(
        syntax.into_source(runtime(), &control),
        Err(GanttTaskError::Cancelled(_))
    ));
}

#[test]
fn gantt_semantic_projection_uses_its_own_cancellation_control() {
    let compile_control = OperationControl::new();
    let pattern = format!("{}YYYY", "YYYY/".repeat(128));
    let start = format!("{}2024", "2024/".repeat(128));
    let end = format!("{}2025", "2025/".repeat(128));
    let diagram = format!("gantt\ndateFormat {pattern}\nTask : {start}, {end}");
    let source = || {
        parse_gantt_syntax_controlled(
            &diagram,
            &merman_model::MermaidConfig::default(),
            false,
            &compile_control,
        )
        .unwrap()
        .unwrap()
        .unwrap()
        .into_source(runtime(), &compile_control)
        .unwrap()
    };
    let ready = source();
    let cancelled_during_projection = source();
    compile_control.cancel();

    let projection_control = OperationControl::new();
    let model = ready
        .into_semantic_model(&projection_control)
        .unwrap()
        .unwrap();
    assert_eq!(
        model.tasks[0].end_constraint,
        GanttTaskEndConstraint::Fixed { value: end }
    );

    projection_control.cancel_after_checkpoints(3);
    assert!(
        cancelled_during_projection
            .into_semantic_model(&projection_control)
            .is_err()
    );
}

#[cfg(feature = "presentation")]
#[test]
fn gantt_model_projection_observes_cancellation_inside_large_task_sets() {
    let runtime = runtime();
    let mut db = large_gantt_db(512);
    let format = db
        .finalize_tasks_controlled(&runtime, &OperationControl::new())
        .unwrap();
    let control = OperationControl::new();
    control.cancel_after_checkpoints(2);

    assert!(
        super::parse::gantt_db_to_render_model_controlled(db, &format, &runtime, &control).is_err()
    );
}

#[test]
fn gantt_js_date_fallback_year_bounds_match_upstream_guardrail() {
    let runtime = runtime();
    let dt = parse_js_date_fallback("10000", &runtime).unwrap();
    assert_eq!(dt.year(), 10000);

    let err = parse_js_date_fallback("10001", &runtime).unwrap_err();
    assert!(err.message.contains("Invalid date:10001"));
}

#[test]
fn gantt_js_date_fallback_keeps_ecmascript_expanded_years_distinct_from_civil_dates() {
    let runtime = runtime_in(LocalTimeZone::fixed(8 * 60).unwrap());
    for invalid in [
        "-0001-01-01",
        "+0001-01-01",
        "+10000-01-01",
        "-10000-01-01",
        "+010001-01-01",
        "-000000-01-01",
        "-000000-01-01T00:00:00",
        "-000000-01-01T00:00:00Z",
        "-000000-01-01T00:00:00+08:00",
    ] {
        assert!(
            parse_js_date_fallback(invalid, &runtime).is_err(),
            "{invalid}"
        );
    }

    assert_eq!(
        parse_js_date_fallback("+002024-01-01", &runtime)
            .unwrap()
            .timestamp_millis(),
        utc_ms(2024, 1, 1, 0, 0, 0)
    );
    assert_eq!(
        parse_js_date_fallback("-000001-01-01", &runtime)
            .unwrap()
            .year(),
        -1
    );
    assert_eq!(
        parse_js_date_fallback("+010000-01-01", &runtime)
            .unwrap()
            .year(),
        10_000
    );
    assert_eq!(
        parse_js_date_fallback("-010000-01-01", &runtime)
            .unwrap()
            .year(),
        -10_000
    );

    assert_eq!(
        parse_js_date_fallback("+002024-01-01T00:00:00", &runtime)
            .unwrap()
            .timestamp_millis(),
        local_ms(2024, 0, 1, 0, 0, 0, &runtime)
    );
    assert_eq!(
        parse_js_date_fallback("+002024-01-01T00:00:00Z", &runtime)
            .unwrap()
            .timestamp_millis(),
        utc_ms(2024, 1, 1, 0, 0, 0)
    );
}

#[cfg(feature = "system-timezone")]
#[test]
fn gantt_js_date_fallback_supports_upper_guardrail_in_system_timezone() {
    let runtime = runtime_in(LocalTimeZone::try_system().expect("system time-zone adapter"));
    let dt = parse_js_date_fallback("10000", &runtime).unwrap();
    assert_eq!(dt.year(), 10000);
}

#[test]
fn gantt_js_date_fallback_parses_mdy_hm_strings_like_v8() {
    let runtime = runtime();
    // Mermaid's gantt parser falls back to `new Date(str)`; in V8, the string
    // `08-08-09-01:00` parses as local time `2009-08-08 01:00`.
    let dt = parse_js_date_fallback("08-08-09-01:00", &runtime).unwrap();
    assert_eq!(dt.year(), 2009);
    assert_eq!(dt.month(), 8);
    assert_eq!(dt.day(), 8);
    assert_eq!(dt.hour(), 1);
    assert_eq!(dt.minute(), 0);
}

#[test]
fn gantt_js_date_fallback_rejects_invalid_calendar_dates() {
    let runtime = runtime();
    let err = parse_js_date_fallback("2019-02-30", &runtime).unwrap_err();
    assert!(err.message.contains("Invalid date:2019-02-30"));
}

#[test]
fn gantt_parse_duration_matches_upstream_examples() {
    assert_eq!(parse_duration("1d"), (1.0, "d".to_string()));
    assert!(parse_duration("1f").0.is_nan());
    assert_eq!(parse_duration("0.1s"), (0.1, "s".to_string()));
    assert_eq!(parse_duration("1ms"), (1.0, "ms".to_string()));
    assert_eq!(parse_duration(" 2m "), (2.0, "m".to_string()));
    assert_eq!(parse_duration("01M"), (1.0, "M".to_string()));

    for invalid in [".1s", "1.s", "1MS", "1msx", "1 ms", ""] {
        let (value, unit) = parse_duration(invalid);
        assert!(value.is_nan(), "expected invalid duration for {invalid:?}");
        assert_eq!(unit, "ms");
    }
}

#[test]
fn gantt_duration_arithmetic_rejects_unrepresentable_ranges_without_panicking() {
    let runtime = runtime();
    let base =
        local_from_civil(CivilDate::new(2026, 1, 1).unwrap().at_midnight(), &runtime).unwrap();
    let max = OffsetDateTime::from_unix_millis(i64::MAX, UtcOffset::UTC);

    assert!(add_days_local(base, i64::MIN, &runtime).is_none());
    assert!(add_months_local(base, i64::MAX, &runtime).is_none());
    assert!(add_months_local(base, i64::MIN, &runtime).is_none());
    assert!(add_years_local(base, i64::MAX, &runtime).is_none());
    assert!(add_years_local(base, i64::MIN, &runtime).is_none());
    let db = GanttDb::default();
    assert_eq!(
        get_end_date(&db, max, "x", "1ms", false, &runtime).unwrap(),
        Some(max)
    );
    assert_eq!(
        get_end_date(
            &db,
            base,
            "x",
            "1000000000000000000000000000000M",
            false,
            &runtime
        )
        .unwrap(),
        Some(base)
    );
    assert_eq!(
        get_end_date(
            &db,
            base,
            "x",
            "1000000000000000000000000000000y",
            false,
            &runtime
        )
        .unwrap(),
        Some(base)
    );
}

#[test]
fn gantt_fractional_calendar_setters_reject_an_invalid_dayjs_month_end() {
    let runtime = runtime();
    let db = GanttDb::default();
    for (year, month, duration) in [(275760, 8, "1.5M"), (275759, 9, "1.5y")] {
        let start = local_from_civil(
            CivilDate::new(year, month, 13).unwrap().at_midnight(),
            &runtime,
        )
        .unwrap();
        let end = get_end_date(&db, start, "x", duration, false, &runtime)
            .unwrap()
            .unwrap();
        assert_eq!(end, start, "{duration}");
    }
}

#[test]
fn gantt_javascript_time_clip_accepts_only_the_inclusive_endpoints() {
    for milliseconds in [-JS_MAX_TIME_MILLIS, JS_MAX_TIME_MILLIS] {
        let datetime = js_date_from_unix_millis(milliseconds)
            .expect("JavaScript TimeClip endpoint must remain representable");
        assert_eq!(datetime.timestamp_millis(), milliseconds);
    }

    assert!(js_date_from_unix_millis(-JS_MAX_TIME_MILLIS - 1).is_none());
    assert!(js_date_from_unix_millis(JS_MAX_TIME_MILLIS + 1).is_none());
}

#[test]
fn dayjs_strict_parses_month_names_and_offsets() {
    let runtime = runtime();
    let dt = parse_dayjs_like_strict("YYYY-MMM-DD", "2013-Jan-02", &runtime).unwrap();
    assert_eq!(
        dt.timestamp_millis(),
        local_ms(2013, 0, 2, 0, 0, 0, &runtime)
    );

    let dt = parse_dayjs_like_strict(
        "YYYY-MM-DDTHH:mm:ssZ",
        "2013-01-01T00:00:00+00:00",
        &runtime,
    )
    .unwrap();
    assert_eq!(dt.timestamp_millis(), utc_ms(2013, 1, 1, 0, 0, 0));

    let dt = parse_dayjs_like_strict(
        "YYYY-MM-DDTHH:mm:ssZ",
        "2013-01-01T00:00:00+08:00",
        &runtime,
    )
    .unwrap();
    assert_eq!(dt.timestamp_millis(), utc_ms(2012, 12, 31, 16, 0, 0));

    let dt = parse_dayjs_like_strict(
        "YYYY-MM-DDTHH:mm:ssZZ",
        "2013-01-01T00:00:00+0800",
        &runtime,
    )
    .unwrap();
    assert_eq!(dt.timestamp_millis(), utc_ms(2012, 12, 31, 16, 0, 0));

    let dt =
        parse_dayjs_like_strict("YYYY-MM-DDTHH:mm:ssZ", "2013-01-01T00:00:00Z", &runtime).unwrap();
    assert_eq!(dt.timestamp_millis(), utc_ms(2013, 1, 1, 0, 0, 0));
}

#[test]
fn gantt_date_parsers_reject_utf8_at_byte_cutoffs_without_panicking() {
    let runtime = runtime();
    assert!(parse_dayjs_like_strict("YYYY", "你好", &runtime).is_none());
    assert!(parse_js_date_fallback("2024-01-01T00:你", &runtime).is_err());
}

#[test]
fn dayjs_strict_rejects_rather_than_panics_on_multibyte_input() {
    let runtime = runtime();
    // `parse_int_exact` used to slice at a byte offset without checking char
    // boundaries, panicking on multi-byte (e.g. Japanese) input.
    assert!(parse_dayjs_like_strict("YYYY-MM-DD", "日本語のテキスト", &runtime).is_none());
    assert!(parse_dayjs_like_strict("MM-DD", "日本-24", &runtime).is_none());
    assert!(parse_dayjs_like_strict("YYYY-MMM-DD", "２０１３-Jan-０２", &runtime).is_none());
}

#[test]
fn js_date_fallback_rejects_rather_than_panics_on_multibyte_timezone_suffix() {
    let runtime = runtime();
    // Same byte-boundary bug as above, reached via the timezone-offset tail
    // of `parse_js_date_fallback`.
    assert!(parse_js_date_fallback("2013-01-01T00:00:00+日本語", &runtime).is_err());
    assert!(parse_js_date_fallback("2013-01-01T00:00+タ", &runtime).is_err());
}

#[test]
fn gantt_js_date_fallback_parses_timezone_offsets_with_or_without_colon() {
    let runtime = runtime();
    let dt = parse_js_date_fallback("2013-01-01T00:00:00+0800", &runtime).unwrap();
    assert_eq!(dt.timestamp_millis(), utc_ms(2012, 12, 31, 16, 0, 0));

    let dt = parse_js_date_fallback("2013-01-01T00:00:00+08:00", &runtime).unwrap();
    assert_eq!(dt.timestamp_millis(), utc_ms(2012, 12, 31, 16, 0, 0));

    let dt = parse_js_date_fallback("2013-01-01T00:00:00Z", &runtime).unwrap();
    assert_eq!(dt.timestamp_millis(), utc_ms(2013, 1, 1, 0, 0, 0));
}

#[test]
fn gantt_js_date_fallback_parses_slash_dates_as_local() {
    let runtime = runtime();
    let dt = parse_js_date_fallback("2013/01/01", &runtime).unwrap();
    assert_eq!(
        dt.timestamp_millis(),
        local_ms(2013, 0, 1, 0, 0, 0, &runtime)
    );

    let dt = parse_js_date_fallback("2013/01/01 00:00:00", &runtime).unwrap();
    assert_eq!(
        dt.timestamp_millis(),
        local_ms(2013, 0, 1, 0, 0, 0, &runtime)
    );
}

#[test]
fn gantt_relative_ref_ids_preserve_source_regex_space_backtracking() {
    assert_eq!(relative_ref_ids("after id_1-2", "after"), Some("id_1-2"));
    assert_eq!(relative_ref_ids("after  #", "after"), Some(" "));
    assert_eq!(relative_ref_ids("after \t #", "after"), Some(" "));
    assert_eq!(relative_ref_ids("after #", "after"), None);
    assert_eq!(relative_ref_ids("After id1", "after"), None);
}

#[test]
fn dayjs_unix_seconds_floor_negative_milliseconds() {
    let runtime = runtime();
    for (milliseconds, expected) in [
        (-1_001, "-2"),
        (-1_000, "-1"),
        (-999, "-1"),
        (-1, "-1"),
        (0, "0"),
        (999, "0"),
        (1_000, "1"),
    ] {
        let datetime = OffsetDateTime::from_unix_millis(milliseconds, UtcOffset::UTC);
        assert_eq!(format_dayjs_like(datetime, "X", &runtime), expected);
    }
}
