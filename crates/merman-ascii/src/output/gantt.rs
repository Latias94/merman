use merman_ascii_core::output::{FallbackContext, FamilyContext, RenderedPrimary};
use merman_model::families::gantt::{
    GanttTaskEndConstraint as End, GanttTaskStartConstraint as Start, GanttTerminalView,
};

pub(crate) fn render_primary(
    model: GanttTerminalView<'_>,
    ctx: FamilyContext<'_>,
) -> Result<RenderedPrimary> {
    if let Some(text) = merman_ascii_structured::render_gantt_overview(
        model,
        &ctx.policies.options,
        ctx.local_time_zone,
        ctx.execution,
    )? {
        return Ok(RenderedPrimary::diagrammatic(text));
    }
    let mut doc = ctx.reading(ctx.execution.max_width().unwrap_or(80))?;
    read_schedule(model, ctx, &mut doc)?;
    RenderedPrimary::reading(doc)
}
pub(crate) fn render_fallback(
    model: GanttTerminalView<'_>,
    ctx: FallbackContext<'_>,
) -> Result<String> {
    let mut doc = ctx.reading()?;
    read_schedule(model, ctx.family, &mut doc)?;
    doc.finish()
}
fn read_schedule(
    model: GanttTerminalView<'_>,
    ctx: FamilyContext<'_>,
    doc: &mut merman_ascii_core::reading::ReadingDoc<'_>,
) -> Result<()> {
    let family = ctx;
    let authored = |text: &str| -> Result<String> {
        let resources = family
            .execution
            .new_resource_context(merman_model::OperationPhase::Semantic);
        let safe = merman_ascii_core::safe_text::SafeTextLine::try_from_raw(
            text,
            family.policies.options.terminal_width_profile,
            &resources,
        )?;
        if family.policies.options.charset == crate::AsciiCharset::Ascii
            && !safe.as_str().is_ascii()
        {
            Ok(safe.as_str().escape_default().to_string())
        } else {
            Ok(safe.as_str().to_owned())
        }
    };
    let meta = model.metadata();
    if let Some(title) = meta.title.as_deref().or(ctx.source.title) {
        doc.title(&authored(title)?)?;
    }
    let mut next_section = 0;
    let mut previous = None;
    let date = |ms| merman_ascii_structured::format_gantt_date(ms, ctx.local_time_zone);
    for view in model.tasks() {
        let task = view.semantic;
        let section = (task.section_index, task.section.as_str());
        if let Some(index) = task.section_index.filter(|&index| {
            meta.sections
                .get(index)
                .is_some_and(|name| name == &task.section)
        }) {
            while next_section <= index {
                let name = &meta.sections[next_section];
                doc.section(&authored(name)?)?;
                next_section += 1;
            }
        } else if previous != Some(section) && !task.section.is_empty() {
            doc.section(&authored(&task.section)?)?;
        }
        previous = Some(section);
        doc.line(&format!(
            "{} ({})",
            authored(&task.task)?,
            authored(&task.id)?
        ))?;
        doc.indented(
            1,
            &format!("{} to {}", date(task.start_ms), date(task.end_ms)),
        )?;
        if let Some(end) = view.render_end_ms.filter(|end| *end != task.end_ms) {
            doc.indented(1, &format!("Visible until {}", date(end)))?;
        }
        let flags = [
            (task.done, "done"),
            (task.active, "active"),
            (task.crit, "critical"),
            (task.milestone, "milestone"),
            (task.vert, "vertical"),
            (!task.processed, "pending"),
        ]
        .into_iter()
        .filter_map(|(set, name)| set.then_some(name))
        .collect::<Vec<_>>();
        if !flags.is_empty() {
            doc.indented(1, &flags.join(", "))?;
        }
        match &task.start_constraint {
            Start::After { dependency_ids } => {
                for id in dependency_ids {
                    doc.indented(1, &format!("After {}", authored(id)?))?;
                }
            }
            Start::PreviousTaskEnd {
                dependency_id: Some(id),
            } => doc.indented(1, &format!("After {}", authored(id)?))?,
            _ => {}
        }
        match &task.end_constraint {
            End::Until { dependency_ids } => {
                for id in dependency_ids {
                    doc.indented(1, &format!("Until {}", authored(id)?))?;
                }
            }
            End::Duration { value } => doc.indented(1, &authored(value)?)?,
            _ => {}
        }
    }
    for name in &meta.sections[next_section..] {
        doc.section(&authored(name)?)?;
    }
    if model.tasks().len() == 0 {
        doc.line("No tasks")?;
    }
    Ok(())
}

#[cfg(test)]
use super::AsciiDiagram;
use super::Result;
#[cfg(test)]
use super::record::{RecordWriter, SemanticRecordWriter, sorted_map_entries, write_plain_record};
#[cfg(test)]
use crate::AsciiSourceContext;
#[cfg(test)]
use merman_model::time::LocalTimeZone;

#[cfg(test)]
pub(super) fn write_if_gantt(
    model: &AsciiDiagram<'_>,
    source: AsciiSourceContext<'_>,
    lines: &mut SemanticRecordWriter<'_>,
) -> Result<bool> {
    let AsciiDiagram::Gantt(model) = model else {
        return Ok(false);
    };
    lines.admit_node(0)?;
    write_plain_record(
        "Keys: T1..Tn follow source task order. Dependencies retain literal IDs in typed constraints; raw fields are compatibility data.",
        lines,
    )?;
    let utc = LocalTimeZone::utc();
    for (index, task) in model.tasks().enumerate() {
        lines.admit_node(1)?;
        let key = format!("T{}", index + 1);
        let mut record = RecordWriter::new(lines)?;
        record.plain(&key)?;
        record.plain(" [task] id=")?;
        record.quoted(&task.id)?;
        record.plain(" label=")?;
        record.quoted(&task.task)?;
        record.plain(" section=")?;
        record.quoted(&task.section)?;
        record.plain(" sectionIndex=")?;
        match task.section_index {
            Some(section_index) => record.plain(&section_index.to_string())?,
            None => record.plain("null")?,
        }
        record.plain(&format!(" order={}", task.order))?;
        record.finish()?;

        let mut record = RecordWriter::new(lines)?;
        record.plain(&key)?;
        record.plain(" interval (UTC): ")?;
        record.plain(&merman_ascii_structured::format_gantt_date(
            task.start_ms,
            &utc,
        ))?;
        record.plain(" -> ")?;
        record.plain(&merman_ascii_structured::format_gantt_date(
            task.end_ms,
            &utc,
        ))?;
        if let Some(render_end) = task.render_end_ms {
            record.plain(" renderEnd=")?;
            record.plain(&merman_ascii_structured::format_gantt_date(
                render_end, &utc,
            ))?;
        }
        record.finish()?;

        lines.details(&key, |details| {
            details.field_bool("active", task.active)?;
            details.field_str_slice("classes", &task.classes)?;
            details.field_bool("crit", task.crit)?;
            details.field_bool("done", task.done)?;
            details.field_json("endConstraint", &task.end_constraint)?;
            details.field_int("endTime", task.end_ms)?;
            details.field_bool("manualEndTime", task.manual_end_time)?;
            details.field_bool("milestone", task.milestone)?;
            details.field_opt_str("prevTaskId", task.prev_task_id.as_deref())?;
            details.field_bool("processed", task.processed)?;
            details.field_json("raw", &task.raw)?;
            details.field_opt_int("renderEndTime", task.render_end_ms)?;
            details.field_json("startConstraint", &task.start_constraint)?;
            details.field_int("startTime", task.start_ms)?;
            details.field_str("type", &task.task_type)?;
            details.field_bool("vert", task.vert)
        })?;
    }

    let meta = model.metadata();
    // Sort HashMap keys so fresh canonical and full parses emit identical records.
    {
        let links = sorted_map_entries(meta.links, &lines.semantic_resources)?;
        let mut record = RecordWriter::new(lines)?;
        record.plain("gantt links: {")?;
        for (index, (key, value)) in links.into_iter().enumerate() {
            if index > 0 {
                record.plain(",")?;
            }
            record.quoted(key)?;
            record.plain(":")?;
            record.json_str(value)?;
        }
        record.plain("}")?;
        record.finish()?;
    }
    {
        let events = sorted_map_entries(meta.click_events, &lines.semantic_resources)?;
        let mut record = RecordWriter::new(lines)?;
        record.plain("gantt clickEvents: {")?;
        for (index, (key, value)) in events.into_iter().enumerate() {
            if index > 0 {
                record.plain(",")?;
            }
            record.quoted(key)?;
            record.plain(":")?;
            record.json_value(value)?;
        }
        record.plain("}")?;
        record.finish()?;
    }

    lines.details("gantt", |details| {
        details.field_opt_str("accDescr", meta.acc_descr.as_deref())?;
        details.field_opt_str("accTitle", meta.acc_title.as_deref())?;
        details.field_str("axisFormat", meta.axis_format)?;
        details.field_str("dateFormat", meta.date_format)?;
        details.field_str("displayMode", meta.display_mode)?;
        details.field_str_slice("excludes", meta.excludes)?;
        details.field_str_slice("includes", meta.includes)?;
        details.field_bool("inclusiveEndDates", meta.inclusive_end_dates)?;
        details.field_str_slice("sections", meta.sections)?;
        details.field_source_config(source, false)?;
        details.field_source_title(source, false)?;
        details.field_opt_str("tickInterval", meta.tick_interval.as_deref())?;
        details.field_opt_str("title", meta.title.as_deref())?;
        details.field_str("todayMarker", meta.today_marker)?;
        details.field_bool("topAxis", meta.top_axis)?;
        details.field_str("type", source.diagram_type)?;
        details.field_str("weekday", meta.weekday)?;
        details.field_str("weekend", meta.weekend)
    })?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::AsciiError;
    use crate::operation::AsciiExecution;
    use crate::resource::ResourceContext;
    use crate::{
        AsciiRenderOptions, AsciiResourceLimitId, AsciiResourcePolicy, TerminalWidthProfile,
    };
    use merman_model::families::gantt::{GanttDiagramModel, GanttTask, GanttTerminalView};
    use merman_model::{MermaidConfig, OperationControl, OperationPhase};

    const MODEL_JSON: &[u8] = br#"{
        "title":"Schedule","accTitle":"Accessible","accDescr":"Plan\nDetails",
        "dateFormat":"YYYY-MM-DD","axisFormat":"%d","tickInterval":"1day",
        "todayMarker":"off","includes":["2026-01-03"],"excludes":["weekends"],
        "inclusiveEndDates":true,"topAxis":true,
        "weekday":"monday","weekend":"friday","sections":["A","B","A"],
        "tasks":[{
            "id":"T2","task":"  exact \"label\"\nnext  ","section":"A",
            "sectionIndex":2,"type":"A","order":7,"startTime":1,"endTime":2,
            "startConstraint":{"kind":"after","dependencyIds":["a b","a-b","a_b"]},
            "endConstraint":{"kind":"until","dependencyIds":["missing"]},
            "raw":{"data":"T2,after raw-start,until raw-end",
                "startTime":{"type":"prevTaskEnd","id":"compat"},
                "endTime":{"data":"until raw-end"}}
        }],
        "links":{"T2":"https://example.com/task"},
        "clickEvents":{"T2":{"function_name":"onTask","function_args":["T2"],
            "raw_function_args":"'T2'"}}
    }"#;

    fn render(policy: &AsciiResourcePolicy) -> Result<String> {
        let model: GanttDiagramModel = serde_json::from_slice(MODEL_JSON).unwrap();
        let config =
            MermaidConfig::from_value(serde_json::json!({"gantt": {"displayMode": "compact"}}));
        let source = AsciiSourceContext {
            diagram_type: "gantt",
            config: &config,
            semantic_config: &config,
            title: Some("Source title"),
        };
        let execution = AsciiExecution::for_test(policy);
        let mut lines =
            SemanticRecordWriter::new(execution, usize::MAX, TerminalWidthProfile::Unicode);
        assert!(write_if_gantt(
            &AsciiDiagram::Gantt(GanttTerminalView::from_model(&model, &config)),
            source,
            &mut lines,
        )?);
        Ok(lines.finish().into_text())
    }

    #[test]
    fn complete_records_preserve_literal_rules_and_metadata() {
        let output = render(&AsciiResourcePolicy::default()).unwrap();
        assert!(output.contains(
            r#"T1 [task] id="T2" label="  exact \"label\"\nnext  " section="A" sectionIndex=2 order=7"#,
        ));
        for text in [
            r#"startConstraint:{"kind":"after","dependencyIds":["a b","a-b","a_b"]}"#,
            r#"endConstraint:{"kind":"until","dependencyIds":["missing"]}"#,
            r#"sections:["A","B","A"]"#,
            r#"gantt links: {"T2":"https://example.com/task"}"#,
            r#"sourceConfig:{"gantt":{"displayMode":"compact"}}"#,
            r#"sourceTitle:"Source title""#,
            r#"accDescr:"Plan\nDetails""#,
            r#"includes:["2026-01-03"]"#,
            r#"excludes:["weekends"]"#,
            r#"axisFormat:"%d""#,
            r#"dateFormat:"YYYY-MM-DD""#,
            r#"tickInterval:"1day""#,
            r#"todayMarker:"off""#,
            r#"displayMode:"compact""#,
            r#"weekday:"monday""#,
            r#"weekend:"friday""#,
            "inclusiveEndDates:true",
            "topAxis:true",
        ] {
            assert!(output.contains(text), "missing {text}:\n{output}");
        }
        for token in [
            r#"gantt clickEvents: {"T2":{"function_name":"onTask","function_args":["T2"],"#,
            r#""raw_function_args":"'T2'"}}"#,
        ] {
            assert!(output.contains(token), "missing {token}:\n{output}");
        }
        for field in ["T1 [task]", "T1 details:", "gantt details:"] {
            assert_eq!(output.matches(field).count(), 1);
        }
        let task_details = output
            .lines()
            .find(|line| line.starts_with("T1 details:"))
            .unwrap();
        for identity in ["id:", "task:", "section:", "sectionIndex:", "order:"] {
            assert!(!task_details.contains(identity));
        }
    }

    #[test]
    fn record_output_limit_and_cancellation_remain_terminal() {
        let length = render(&AsciiResourcePolicy::unbounded()).unwrap().len();
        for limit in [length, length - 1] {
            let policy = AsciiResourcePolicy::unbounded()
                .with_limit(AsciiResourceLimitId::MaxOutputBytes, limit)
                .unwrap();
            let result = render(&policy);
            if limit == length {
                assert_eq!(result.unwrap().len(), length);
            } else {
                assert!(matches!(
                    result,
                    Err(AsciiError::ResourceLimitExceeded(details))
                        if details.limit == AsciiResourceLimitId::MaxOutputBytes
                ));
            }
        }
        let model: GanttDiagramModel = serde_json::from_slice(MODEL_JSON).unwrap();
        let config = MermaidConfig::empty_object();
        let source = AsciiSourceContext {
            diagram_type: "gantt",
            config: &config,
            semantic_config: &config,
            title: None,
        };
        let control = OperationControl::new();
        control.cancel_after_checkpoints(0);
        let policy = AsciiResourcePolicy::default();
        let execution = AsciiExecution::new(&control, &policy);
        let mut lines = SemanticRecordWriter::new(execution, 80, TerminalWidthProfile::Unicode);
        assert!(matches!(
            write_if_gantt(
                &AsciiDiagram::Gantt(GanttTerminalView::from_model(&model, &config)),
                source,
                &mut lines,
            ),
            Err(AsciiError::Cancelled(cancelled)) if cancelled.phase == OperationPhase::Semantic
        ));
    }

    #[test]
    fn primary_peak_output_admits_topology_and_records_together() {
        let data = GanttDiagramModel {
            tasks: vec![GanttTask {
                id: "long".into(),
                task: "x".repeat(65_536),
                start_ms: 0,
                end_ms: 1,
                processed: true,
                ..Default::default()
            }],
            ..Default::default()
        };
        let config = MermaidConfig::empty_object();
        let source = AsciiSourceContext {
            diagram_type: "gantt",
            config: &config,
            semantic_config: &config,
            title: None,
        };
        let render = |policy: AsciiResourcePolicy| {
            crate::output::retained::render_gantt(
                GanttTerminalView::from_model(&data, &config),
                &AsciiRenderOptions::ascii(),
                &LocalTimeZone::utc(),
                source,
                AsciiExecution::for_test(&policy),
            )
            .map(|primary| primary.text)
        };
        let text = render(AsciiResourcePolicy::unbounded()).unwrap();
        let topology_bytes = text.split_once("\n\nGantt records").unwrap().0.len() + 1;
        let policy = AsciiResourcePolicy::unbounded();
        let peak = topology_bytes + text.len();
        for limit in [peak - 1, peak] {
            let policy = policy
                .with_limit(AsciiResourceLimitId::MaxOutputBytes, limit)
                .unwrap();
            let result = render(policy);
            if limit == peak {
                assert_eq!(result.unwrap(), text);
            } else {
                assert!(
                    matches!(result, Err(AsciiError::ResourceLimitExceeded(details)) if details.limit == AsciiResourceLimitId::MaxOutputBytes),
                    "limit {limit}, peak {peak}"
                );
            }
        }
    }

    #[test]
    fn canonical_gantt_tasks_match_full_terminal_dates_sections_and_constraints() {
        use merman_core::presentation::SourcePresentationConfig;
        use merman_core::{MermaidEngine, ParseOptions, SemanticParser};
        use merman_model::presentation::RenderSemanticModel;
        use merman_model::{MermaidConfig, SemanticDiagramModel};

        let runtime = merman_model::runtime::RuntimePolicy::deterministic()
            .with_local_time_zone(merman_model::time::LocalTimeZone::utc());
        let config = serde_json::json!({});
        let parser = SemanticParser::new()
            .with_runtime_policy(runtime.clone())
            .with_site_config(MermaidConfig::from_value(config.clone()));
        let engine = MermaidEngine::new()
            .with_runtime_policy(runtime)
            .with_site_config(SourcePresentationConfig::from_value(config));
        let options = AsciiRenderOptions::ascii();
        let policy = AsciiResourcePolicy::default();
        for source in [
            "gantt\ndateFormat YYYY-MM-DD\nexcludes weekends\nsection Delivery\nTask: task,2019-02-01,1d\nsection Delivery\nNext: next,after task,2d\n",
            "gantt\ndateFormat YYYY-MM-DD\nexcludes weekends\nincludes 2019-02-02\nsection Delivery\nTask: task,2019-02-01,1d\nFixed: fixed,2019-02-02,2019-02-04\n",
            "gantt\nsection Empty\nsection Empty\n",
            "---\nconfig:\n  gantt:\n    displayMode: compact\n---\ngantt\ndateFormat YYYY-MM-DD\nTask: a,2026-01-01,1d\n",
            "gantt\ndateFormat YYYY-MM-DD\nTask: a,2026-01-01,1d\nNext: b,after a,1d\nLast: c,after b,1d\nclick c href \"https://example.com/c\"\nclick a href \"https://example.com/a\"\nclick b href \"https://example.com/b\"\n",
        ] {
            let canonical = parser
                .parse_diagram_sync(source)
                .expect("canonical Gantt parse");
            let SemanticDiagramModel::Gantt(model) = &canonical.model else {
                panic!("expected canonical Gantt");
            };
            let full = engine
                .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
                .expect("full Gantt parse")
                .expect("detected Gantt");
            let RenderSemanticModel::Gantt(full) = full.model() else {
                panic!("expected full Gantt");
            };
            for (canonical, full) in model.tasks.iter().zip(&full.tasks) {
                assert_eq!(canonical.render_end_ms, full.render_end_ms);
                assert_eq!(canonical.render_end_ms, full.semantic.render_end_ms);
            }
            let actual = crate::output::retained::render_gantt(
                GanttTerminalView::from_model(model, &canonical.metadata.semantic_config),
                &options,
                &merman_model::time::LocalTimeZone::utc(),
                AsciiSourceContext::from(&canonical.metadata),
                AsciiExecution::for_test(&policy),
            )
            .expect("canonical Gantt terminal output");
            let expected = crate::output::retained::render_gantt(
                GanttTerminalView::from_render(full),
                &options,
                &merman_model::time::LocalTimeZone::utc(),
                AsciiSourceContext::from(&canonical.metadata),
                AsciiExecution::for_test(&policy),
            )
            .expect("full Gantt terminal output");
            assert_eq!(actual, expected, "{source}");
        }
    }

    #[test]
    fn timeline_and_records_keep_exact_resource_boundaries_and_mid_render_cancellation() {
        use merman_core::SemanticParser;
        use merman_model::SemanticDiagramModel;

        let parsed = SemanticParser::new()
            .parse_diagram_sync("gantt\ndateFormat YYYY-MM-DD\nsection Build\n设计 👩‍💻: a,2026-01-01,1d\nShip: b,after a,1d\n")
            .unwrap();
        let SemanticDiagramModel::Gantt(model) = &parsed.model else {
            panic!("Gantt model")
        };
        let policy = AsciiResourcePolicy::unbounded();
        let ledger = ResourceContext::new(policy);
        let render = |execution: AsciiExecution<'_>| {
            let render_ledger = execution.new_resource_context(OperationPhase::Semantic);
            crate::output::retained::render_gantt(
                GanttTerminalView::from_model(model, &parsed.metadata.semantic_config),
                &AsciiRenderOptions::unicode(),
                &merman_model::time::LocalTimeZone::utc(),
                AsciiSourceContext::from(&parsed.metadata),
                execution.with_render_ledger(&render_ledger),
            )
        };
        let text = render(AsciiExecution::for_test(&policy).with_render_ledger(&ledger)).unwrap();
        for (limit, exact) in [
            (
                AsciiResourceLimitId::MaxLayoutWorkUnits,
                ledger.layout_work_used(),
            ),
            (
                AsciiResourceLimitId::MaxDocumentCells,
                text.text
                    .lines()
                    .map(|line| {
                        crate::text::display_width_with_profile(
                            line,
                            crate::TerminalWidthProfile::Unicode,
                        )
                    })
                    .sum(),
            ),
            (AsciiResourceLimitId::MaxGridCells, 80 * 5),
            (AsciiResourceLimitId::MaxGraphemeBytes, "👩‍💻".len()),
        ] {
            let exact_policy = policy.with_limit(limit, exact).unwrap();
            render(AsciiExecution::for_test(&exact_policy)).unwrap();
            let short = policy.with_limit(limit, exact - 1).unwrap();
            let result = render(AsciiExecution::for_test(&short));
            assert!(
                matches!(&result, Err(AsciiError::ResourceLimitExceeded(details)) if details.limit == limit),
                "{limit:?} at {exact}-1: {result:?}"
            );
        }
        for after in [20, 80, 500] {
            let control = OperationControl::new();
            control.cancel_after_checkpoints(after);
            assert!(matches!(
                render(AsciiExecution::new(&control, &policy)),
                Err(AsciiError::Cancelled(_))
            ));
        }
    }
}
