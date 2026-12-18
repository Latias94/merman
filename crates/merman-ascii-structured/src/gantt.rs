use crate::Result;
use crate::operation::AsciiExecution;
use crate::options::AsciiRenderOptions;
use crate::resource::ResourceContext;
use crate::safe_text::charge_text_layout;
use crate::sectioned_text::{DeclaredSectionMatch, build_declared_section_lookup};
#[cfg(test)]
use merman_model::families::gantt::GanttTask;
use merman_model::families::gantt::{GanttTerminalTaskView, GanttTerminalView};
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};

mod timeline;

pub fn render_gantt_overview(
    model: GanttTerminalView<'_>,
    options: &AsciiRenderOptions,
    local_time_zone: &merman_model::time::LocalTimeZone,
    execution: AsciiExecution<'_>,
) -> Result<Option<String>> {
    let layout_resources = execution.new_resource_context(merman_model::OperationPhase::Layout);
    let task_index = task_index(model, &layout_resources)?;
    let Some(domain) = timeline::domain(model, task_index.as_ref(), &layout_resources)? else {
        return Ok(None);
    };
    timeline::write(
        model,
        domain,
        task_index.as_ref(),
        local_time_zone,
        options,
        execution,
        &layout_resources,
    )
    .map(Some)
}

#[derive(Debug, Clone, Copy)]
struct GanttStructureAdmission {
    task_capacity: usize,
    grouped: bool,
}

impl GanttStructureAdmission {
    fn preflight(model: GanttTerminalView<'_>, resources: &ResourceContext) -> Result<Self> {
        let metadata = model.metadata();
        let task_capacity = model.tasks().len();
        let grouped = !metadata.sections.is_empty();

        // The declared-section lookup contains exactly one entry per authored occurrence. Orphan
        // sections are owned separately by the per-task grouped index.
        let section_lookup_capacity = if grouped { metadata.sections.len() } else { 0 };
        let allocation_work = if grouped {
            let grouped_task_slots = resources.checked_work_mul(task_capacity, 3)?;
            let indexed_task_slots =
                resources.checked_work_add(task_capacity, grouped_task_slots)?;
            resources.checked_work_add(indexed_task_slots, section_lookup_capacity)?
        } else {
            task_capacity
        };
        resources.charge_layout_work(allocation_work)?;

        // Hashing borrowed identifiers is allocation-free, but preflight their terminal-safety
        // work before any input-sized container is allocated.
        for section in metadata.sections {
            charge_text_layout(resources, section)?;
        }
        for task in model.tasks() {
            let task = task.semantic;
            resources.charge_layout_work(1)?;
            charge_text_layout(resources, &task.id)?;
            charge_text_layout(resources, &task.section)?;
            if task.id.is_empty() {
                return Err(crate::error::AsciiError::UnsupportedFeature {
                    diagram_type: "gantt",
                    feature: "empty task ids",
                });
            }
            if let Some(section_index) = task.section_index
                && metadata.sections.get(section_index).map(String::as_str)
                    != Some(task.section.as_str())
            {
                return Err(invalid_task_section_occurrence());
            }
        }

        Ok(Self {
            task_capacity,
            grouped,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum GanttSectionKey<'model> {
    Declared(usize),
    Orphan(&'model str),
}

struct GanttTaskIndex<'model> {
    orphan_section_order: Vec<&'model str>,
    tasks_by_section: HashMap<GanttSectionKey<'model>, Vec<usize>>,
}

impl<'model> GanttTaskIndex<'model> {
    fn materialize(
        model: GanttTerminalView<'model>,
        admission: GanttStructureAdmission,
        resources: &ResourceContext,
    ) -> Result<Option<Self>> {
        let metadata = model.metadata();
        resources.checkpoint()?;
        let mut task_ids = HashSet::new();
        task_ids
            .try_reserve(admission.task_capacity)
            .map_err(|_| layout_allocation_error())?;

        let mut grouped_index = if admission.grouped {
            resources.checkpoint()?;
            let mut orphan_section_order = Vec::new();
            let mut tasks_by_section = HashMap::new();
            orphan_section_order
                .try_reserve(admission.task_capacity)
                .map_err(|_| layout_allocation_error())?;
            tasks_by_section
                .try_reserve(admission.task_capacity)
                .map_err(|_| layout_allocation_error())?;
            Some(Self {
                orphan_section_order,
                tasks_by_section,
            })
        } else {
            None
        };

        let declared_sections = if admission.grouped {
            build_declared_section_lookup(metadata.sections, resources)?
        } else {
            HashMap::new()
        };

        for (task_index, task) in model.tasks().enumerate() {
            let semantic = task.semantic;
            resources.checkpoint()?;
            if !task_ids.insert(semantic.id.as_str()) {
                return Err(crate::error::AsciiError::UnsupportedFeature {
                    diagram_type: "gantt",
                    feature: "duplicate task ids",
                });
            }
            let Some(index) = grouped_index.as_mut() else {
                if semantic.section_index.is_some() {
                    return Err(invalid_task_section_occurrence());
                }
                continue;
            };
            let section_key = match semantic.section_index {
                Some(section_index)
                    if metadata.sections.get(section_index).map(String::as_str)
                        == Some(semantic.section.as_str()) =>
                {
                    GanttSectionKey::Declared(section_index)
                }
                Some(_) => return Err(invalid_task_section_occurrence()),
                None => match declared_sections.get(semantic.section.as_str()) {
                    Some(DeclaredSectionMatch::Unique(section_index)) => {
                        GanttSectionKey::Declared(*section_index)
                    }
                    Some(DeclaredSectionMatch::Ambiguous) => {
                        return Err(ambiguous_task_section_occurrence());
                    }
                    None => GanttSectionKey::Orphan(semantic.section.as_str()),
                },
            };
            let tasks = match index.tasks_by_section.entry(section_key) {
                Entry::Occupied(entry) => entry.into_mut(),
                Entry::Vacant(entry) => {
                    if let GanttSectionKey::Orphan(section) = section_key {
                        index.orphan_section_order.push(section);
                    }
                    entry.insert(Vec::new())
                }
            };
            resources.checkpoint()?;
            tasks
                .try_reserve(1)
                .map_err(|_| layout_allocation_error())?;
            tasks.push(task_index);
        }

        resources.checkpoint()?;
        Ok(grouped_index)
    }
}

fn task_index<'a>(
    model: GanttTerminalView<'a>,
    resources: &ResourceContext,
) -> Result<Option<GanttTaskIndex<'a>>> {
    admit_then_materialize_gantt_structure(model, resources, |admission, resources| {
        GanttTaskIndex::materialize(model, admission, resources)
    })
}

pub enum ScheduleRow<'a> {
    Section(&'a str),
    Task(GanttTerminalTaskView<'a>),
}

pub fn visit_schedule<'a>(
    model: GanttTerminalView<'a>,
    execution: AsciiExecution<'_>,
    emit: impl FnMut(ScheduleRow<'a>) -> Result<()>,
) -> Result<()> {
    let resources = execution.new_resource_context(merman_model::OperationPhase::Layout);
    let index = task_index(model, &resources)?;
    visit_rows(model, index.as_ref(), emit)
}

fn visit_rows<'a>(
    model: GanttTerminalView<'a>,
    index: Option<&GanttTaskIndex<'a>>,
    mut emit: impl FnMut(ScheduleRow<'a>) -> Result<()>,
) -> Result<()> {
    let Some(index) = index else {
        let mut previous = "";
        for task in model.tasks() {
            let name = task.semantic.section.as_str();
            if name != previous && !name.is_empty() {
                emit(ScheduleRow::Section(name))?;
            }
            previous = name;
            emit(ScheduleRow::Task(task))?;
        }
        return Ok(());
    };
    let sections = model.metadata().sections;
    for key in (0..sections.len()).map(GanttSectionKey::Declared).chain(
        index
            .orphan_section_order
            .iter()
            .copied()
            .map(GanttSectionKey::Orphan),
    ) {
        match key {
            GanttSectionKey::Declared(i) => emit(ScheduleRow::Section(&sections[i]))?,
            GanttSectionKey::Orphan(name) if !name.is_empty() => emit(ScheduleRow::Section(name))?,
            _ => {}
        }
        if let Some(tasks) = index.tasks_by_section.get(&key) {
            for &i in tasks {
                emit(ScheduleRow::Task(
                    model.task(i).expect("index built from this schedule"),
                ))?;
            }
        }
    }
    Ok(())
}

fn invalid_task_section_occurrence() -> crate::error::AsciiError {
    crate::error::AsciiError::UnsupportedFeature {
        diagram_type: "gantt",
        feature: "invalid task section occurrence",
    }
}

fn ambiguous_task_section_occurrence() -> crate::error::AsciiError {
    crate::error::AsciiError::UnsupportedFeature {
        diagram_type: "gantt",
        feature: "ambiguous task section occurrence",
    }
}

fn admit_then_materialize_gantt_structure<T>(
    model: GanttTerminalView<'_>,
    resources: &ResourceContext,
    materialize: impl FnOnce(GanttStructureAdmission, &ResourceContext) -> Result<T>,
) -> Result<T> {
    resources.transaction(|resources| {
        let admission = GanttStructureAdmission::preflight(model, resources)?;
        materialize(admission, resources)
    })
}

pub fn format_date(ms: i64, local_time_zone: &merman_model::time::LocalTimeZone) -> String {
    local_time_zone
        .at_instant(ms)
        .map(|local| {
            format_resolved_date(
                ms,
                local,
                local_time_zone.resolve_local(local.local_datetime()),
            )
        })
        .unwrap_or_else(|| ms.to_string())
}

fn format_resolved_date(
    ms: i64,
    local: merman_model::time::OffsetDateTime,
    compatible: Option<merman_model::time::OffsetDateTime>,
) -> String {
    let datetime = local.local_datetime();
    let mut formatted = if datetime.hour() == 0
        && datetime.minute() == 0
        && datetime.second() == 0
        && datetime.millisecond() == 0
    {
        local.date().to_string()
    } else {
        datetime.to_string()
    };
    if compatible.is_some_and(|compatible| compatible.timestamp_millis() != ms) {
        formatted.push_str(&local.offset().to_string());
    }
    formatted
}

fn layout_allocation_error() -> crate::error::AsciiError {
    crate::error::AsciiError::AllocationFailed {
        phase: crate::resource::AsciiResourceLimitPhase::LayoutWork.as_str(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::AsciiError;
    use crate::resource::{AsciiResourceLimitId, AsciiResourcePolicy};
    use merman_model::families::gantt::{GanttDiagramRenderModel, GanttRenderTask};
    use merman_model::resources::ResourceProfile;
    use merman_model::time::{OffsetDateTime, UtcOffset};
    use merman_model::{CancelReason, OperationControl, OperationPhase};
    use std::cell::Cell;

    fn direct_model() -> GanttDiagramRenderModel {
        let mut model = GanttDiagramRenderModel::default();
        model.sections = vec!["Build".to_string(), "Ship".to_string()];
        model.tasks = vec![
            GanttRenderTask {
                semantic: GanttTask {
                    id: "a".to_string(),
                    section: "Build".to_string(),
                    ..GanttTask::default()
                },
                ..GanttRenderTask::default()
            },
            GanttRenderTask {
                semantic: GanttTask {
                    id: "b".to_string(),
                    section: "Orphan".to_string(),
                    ..GanttTask::default()
                },
                ..GanttRenderTask::default()
            },
        ];
        model
    }

    #[test]
    fn repeated_local_time_discloses_the_later_absolute_instant() {
        let daylight_offset = UtcOffset::from_minutes(-4 * 60).expect("valid EDT offset");
        let standard_offset = UtcOffset::from_minutes(-5 * 60).expect("valid EST offset");
        let earlier_ms = 1_793_511_000_000;
        let later_ms = 1_793_514_600_000;
        let earlier = OffsetDateTime::from_unix_millis(earlier_ms, daylight_offset);
        let later = OffsetDateTime::from_unix_millis(later_ms, standard_offset);

        assert_eq!(earlier.local_datetime(), later.local_datetime());
        assert_eq!(
            format_resolved_date(earlier_ms, earlier, Some(earlier)),
            "2026-11-01T01:30:00.000"
        );
        assert_eq!(
            format_resolved_date(later_ms, later, Some(earlier)),
            "2026-11-01T01:30:00.000-05:00"
        );
    }

    #[test]
    fn gantt_admission_accepts_exact_work_before_materializing_index() {
        const STRUCTURE_WORK: usize = 40;
        let model = direct_model();
        let policy = AsciiResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput)
            .with_limit(AsciiResourceLimitId::MaxLayoutWorkUnits, STRUCTURE_WORK)
            .expect("exact Gantt admission work limit should be valid");
        let resources = ResourceContext::new(policy);
        let materialized = Cell::new(false);
        let index = admit_then_materialize_gantt_structure(
            GanttTerminalView::from_render(&model),
            &resources,
            |admission, resources| {
                materialized.set(true);
                GanttTaskIndex::materialize(
                    GanttTerminalView::from_render(&model),
                    admission,
                    resources,
                )
            },
        )
        .expect("exact Gantt admission work should permit materialization");

        assert!(materialized.get());
        let index = index.expect("declared sections require a grouped task index");
        assert_eq!(index.tasks_by_section.len(), 2);
        assert_eq!(resources.layout_work_used(), STRUCTURE_WORK);
    }

    #[test]
    fn gantt_admission_rejects_max_minus_one_before_materializing_index() {
        const STRUCTURE_WORK: usize = 40;
        let model = direct_model();
        let policy = AsciiResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput)
            .with_limit(AsciiResourceLimitId::MaxLayoutWorkUnits, STRUCTURE_WORK - 1)
            .expect("max-minus-one Gantt admission work limit should be valid");
        let resources = ResourceContext::new(policy);
        let materialized = Cell::new(false);
        let error = admit_then_materialize_gantt_structure(
            GanttTerminalView::from_render(&model),
            &resources,
            |admission, resources| {
                materialized.set(true);
                GanttTaskIndex::materialize(
                    GanttTerminalView::from_render(&model),
                    admission,
                    resources,
                )
                .map(|_| ())
            },
        )
        .expect_err("max-minus-one Gantt admission work should fail before materialization");

        assert!(!materialized.get());
        assert!(matches!(
            error,
            AsciiError::ResourceLimitExceeded(details)
                if details.limit == AsciiResourceLimitId::MaxLayoutWorkUnits
                    && details.actual == STRUCTURE_WORK
                    && details.max == STRUCTURE_WORK - 1
        ));
        assert_eq!(resources.layout_work_used(), 0);
    }

    #[test]
    fn gantt_index_failure_rolls_back_structure_work() {
        const PRIOR_WORK: usize = 3;
        const PRIOR_CELLS: usize = 2;
        let mut model = direct_model();
        let duplicate_id = model.tasks[0].id.clone();
        model.tasks[1].id = duplicate_id;
        let policy = AsciiResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput);
        let resources = ResourceContext::new(policy);
        resources
            .charge_usage(PRIOR_WORK, PRIOR_CELLS)
            .expect("prior ledger usage should fit");

        let error = admit_then_materialize_gantt_structure(
            GanttTerminalView::from_render(&model),
            &resources,
            |admission, resources| {
                GanttTaskIndex::materialize(
                    GanttTerminalView::from_render(&model),
                    admission,
                    resources,
                )
                .map(|_| ())
            },
        )
        .expect_err("duplicate ids should reject index materialization");

        assert_eq!(
            error,
            AsciiError::UnsupportedFeature {
                diagram_type: "gantt",
                feature: "duplicate task ids",
            }
        );
        assert_eq!(resources.layout_work_used(), PRIOR_WORK);
        assert_eq!(resources.document_cells_used(), PRIOR_CELLS);
    }

    #[test]
    fn gantt_rejects_explicit_section_occurrence_without_declared_sections() {
        let mut model = GanttDiagramRenderModel::default();
        model.tasks.push(GanttRenderTask {
            semantic: GanttTask {
                id: "task".to_string(),
                section: "missing".to_string(),
                section_index: Some(0),
                ..GanttTask::default()
            },
            ..GanttRenderTask::default()
        });
        let resources = ResourceContext::new(AsciiResourcePolicy::for_profile(
            ResourceProfile::UnboundedForTrustedInput,
        ));
        let materialized = Cell::new(false);

        let error = match admit_then_materialize_gantt_structure(
            GanttTerminalView::from_render(&model),
            &resources,
            |admission, resources| {
                materialized.set(true);
                GanttTaskIndex::materialize(
                    GanttTerminalView::from_render(&model),
                    admission,
                    resources,
                )
            },
        ) {
            Ok(_) => panic!("an explicit occurrence requires a declared section"),
            Err(error) => error,
        };

        assert_eq!(error, invalid_task_section_occurrence());
        assert!(!materialized.get());
    }

    #[test]
    fn gantt_index_cancellation_rolls_back_admitted_work() {
        const PRIOR_WORK: usize = 3;
        const PRIOR_CELLS: usize = 2;
        let model = direct_model();
        let policy = AsciiResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput);
        let resources = ResourceContext::new(policy);
        resources
            .charge_usage(PRIOR_WORK, PRIOR_CELLS)
            .expect("prior ledger usage should fit");
        let control = OperationControl::new();
        let controlled = resources.controlled(control.clone(), OperationPhase::Layout);

        let error = admit_then_materialize_gantt_structure(
            GanttTerminalView::from_render(&model),
            &controlled,
            |admission, resources| {
                control.cancel();
                GanttTaskIndex::materialize(
                    GanttTerminalView::from_render(&model),
                    admission,
                    resources,
                )
                .map(|_| ())
            },
        )
        .expect_err("materialization should observe cancellation at its first checkpoint");

        assert!(matches!(
            error,
            AsciiError::Cancelled(cancelled)
                if cancelled.phase == OperationPhase::Layout
                    && cancelled.reason == CancelReason::Requested
        ));
        assert_eq!(resources.layout_work_used(), PRIOR_WORK);
        assert_eq!(resources.document_cells_used(), PRIOR_CELLS);
    }
}
