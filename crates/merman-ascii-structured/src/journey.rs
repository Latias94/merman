use merman_ascii_core::output::{FallbackContext, FamilyContext, RenderedPrimary};

pub fn render_primary(
    model: &merman_model::families::journey::JourneyDiagramModel,
    ctx: FamilyContext<'_>,
) -> crate::Result<RenderedPrimary> {
    let options = &ctx.policies.options;

    visual(model, options, &ctx.execution).map(RenderedPrimary::diagrammatic)
}

use merman_ascii_core::{
    AsciiColorRole as Role,
    canvas::Canvas,
    primitives::{Column, Glyphs, Table, label},
};
fn score(task: &JourneyTask) -> String {
    if task.score_is_nan || task.score.is_nan() {
        "NaN".into()
    } else if task.score.is_infinite() {
        if task.score.is_sign_negative() {
            "-Infinity".into()
        } else {
            "Infinity".into()
        }
    } else {
        task.score.to_string()
    }
}
fn actors(people: &[String], resources: &ResourceContext) -> Result<String> {
    let mut names = String::new();
    for name in people {
        resources.charge_layout_work(name.len() + 2)?;
        if !names.is_empty() {
            names.push(' ');
        }
        names.push('@');
        names.push_str(name);
    }
    Ok(names)
}
fn groups<'a>(
    model: &'a JourneyDiagramModel,
    resources: &mut crate::resource::ResourceContext,
) -> Result<Vec<(&'a str, Vec<&'a JourneyTask>)>> {
    let plan = plan_sectioned_text("journey", &model.sections, &model.tasks, resources)?;
    let mut groups = Vec::new();
    let orphan = plan.orphan_task_indices();
    for &index in orphan {
        let task = &model.tasks[index];
        groups.push((task.section.as_str(), vec![task]));
    }
    for (i, name) in model.sections.iter().enumerate() {
        groups.push((
            name.as_str(),
            plan.tasks_for_section(i)
                .iter()
                .map(|&i| &model.tasks[i])
                .collect(),
        ));
    }
    Ok(groups)
}

pub fn render_fallback(model: &JourneyDiagramModel, ctx: FallbackContext<'_>) -> Result<String> {
    let mut doc = ctx.reading()?;
    let mut resources = ctx
        .family
        .execution
        .new_resource_context(merman_model::OperationPhase::Layout);
    if let Some(title) = &model.title {
        doc.title(title)?;
    }
    if model.tasks.is_empty() && !model.actors.is_empty() {
        doc.line(&actors(&model.actors, &resources)?)?;
    }
    for (heading, tasks) in groups(model, &mut resources)? {
        if !heading.is_empty() {
            doc.line(heading)?;
        }
        for task in tasks {
            doc.indented(
                1,
                format!(
                    "{}  {}/5  {}",
                    task.task,
                    score(task),
                    actors(&task.people, &resources)?
                )
                .trim_end(),
            )?;
        }
    }
    doc.finish()
}
fn visual(
    model: &JourneyDiagramModel,
    options: &AsciiRenderOptions,
    execution: &AsciiExecution<'_>,
) -> Result<String> {
    let mut resources = execution.new_resource_context(merman_model::OperationPhase::Layout);
    let glyphs = Glyphs::new(options);
    let profile = options.terminal_width_profile;
    let max = execution.max_width().unwrap_or(100).clamp(10, 4096);
    let sections = groups(model, &mut resources)?;
    let mut labels = Vec::new();
    let mut top = 0;
    let mut width = 1;
    let mut heading = |text: &str, role: Role, top: &mut usize| -> Result<()> {
        for line in label::wrap(text, max, options, &resources)? {
            labels.push((*top, line, role));
            *top += 1;
        }
        Ok(())
    };
    if let Some(title) = &model.title {
        heading(title, Role::Title, &mut top)?;
    }
    if model.tasks.is_empty() && !model.actors.is_empty() {
        heading(
            &actors(&model.actors, &resources)?,
            Role::EdgeLabel,
            &mut top,
        )?;
    }
    let mut tables = Vec::new();
    for (section, tasks) in sections {
        if !section.is_empty() {
            heading(section, Role::Section, &mut top)?;
        }
        if tasks.is_empty() {
            continue;
        }
        let mut data = Vec::new();
        let mut sum = 0.0;
        let mut count = 0;
        for task in tasks {
            let mut rating = String::new();
            if !task.score_is_nan && task.score.is_finite() {
                sum += task.score;
                count += 1;
                for i in 0..5 {
                    rating.push(glyphs.markers[usize::from(i >= task.score.round() as usize)]);
                }
                rating.push(' ');
            }
            rating.push_str(&score(task));
            rating.push_str("/5");
            data.push((
                task.task.as_str(),
                rating,
                actors(&task.people, &resources)?,
            ));
        }
        let rows: Vec<_> = data
            .iter()
            .map(|(task, rating, names)| [*task, rating.as_str(), names.as_str()])
            .collect();
        let refs: Vec<_> = rows.iter().map(|row| row.as_slice()).collect();
        let table = Table {
            columns: &[
                Column::text("Task"),
                Column::number("Rating"),
                Column {
                    name: "Actors",
                    role: Role::EdgeLabel,
                    ..Column::text("Actors")
                },
            ],
            rows: &refs,
            header_divider: true,
        }
        .render(max, options, &resources)?;
        width = width.max(table.surface_rows().next().map_or(0, |(row, _)| row.len()));
        let height = table.surface_rows().count();
        tables.push((top, table));
        top += height;
        if count > 0 {
            heading(
                &format!("Average {:.1}/5", sum / f64::from(count)),
                Role::StatusEmphasis,
                &mut top,
            )?;
        }
    }
    for (_, line, _) in &labels {
        width = width.max(label::width(line, options));
    }
    execution.admit_primary_extent(width, top, profile)?;
    let mut canvas = Canvas::try_with_controlled_resources(width, top.max(1), profile, &resources)?;
    for (y, line, role) in labels {
        canvas.write_text_role(0, y, &line, role)?;
    }
    let mut rows: Vec<_> = canvas.surface_rows().collect();
    for (start, table) in &tables {
        for (i, row) in table.surface_rows().enumerate() {
            rows[start + i] = row;
        }
    }
    crate::canvas::finish_surface_rows(
        rows.into_iter(),
        options,
        true,
        &resources,
        *execution,
        || {},
    )
}

use crate::Result;
use crate::error::AsciiError;
use crate::operation::AsciiExecution;
use crate::options::AsciiRenderOptions;
use crate::resource::{AsciiResourceLimitPhase, ResourceContext};
use crate::safe_text::{
    BudgetedTextDocument, charge_text_layout, push_line_list, push_optional_document_field,
    push_wrapped_field, push_wrapped_list,
};
use crate::sectioned_text::{emit_sectioned_tasks, plan_sectioned_text};
use merman_model::families::journey::{JourneyDiagramModel, JourneyTask};

const SUMMARY_WRAP_WIDTH: usize = 80;

pub(super) fn render_journey_diagram(
    model: &JourneyDiagramModel,
    options: &AsciiRenderOptions,
    execution: AsciiExecution<'_>,
) -> Result<String> {
    let layout_resources = execution.new_resource_context(merman_model::OperationPhase::Layout);
    let mut document = BudgetedTextDocument::from_resources(layout_resources, options);
    let section_plan = plan_sectioned_text(
        "journey",
        &model.sections,
        &model.tasks,
        document.resources_mut(),
    )?;
    let actors = if model.actors.is_empty() {
        collect_actors(&model.tasks, document.resources_mut())?
    } else {
        for _ in &model.actors {
            execution.checkpoint(merman_model::OperationPhase::Layout)?;
        }
        Vec::new()
    };
    execution.rebind_resource_context(document.resources_mut(), merman_model::OperationPhase::Emit);

    push_optional_document_field(&mut document, "title", model.title.as_deref())?;
    push_optional_document_field(&mut document, "accTitle", model.acc_title.as_deref())?;
    push_optional_document_field(&mut document, "accDescr", model.acc_descr.as_deref())?;

    if !model.actors.is_empty() || !actors.is_empty() {
        document.push_line_with(|line| {
            if model.actors.is_empty() {
                push_line_list(line, "", "actors", actors.iter().copied())?;
            } else {
                push_line_list(line, "", "actors", model.actors.iter().map(String::as_str))?;
            }
            Ok(())
        })?;
    }

    emit_sectioned_tasks(
        &mut document,
        &model.sections,
        &model.tasks,
        &section_plan,
        execution,
        push_task,
    )?;

    document.finish_with_execution(execution)
}

fn collect_actors<'a>(
    tasks: &'a [JourneyTask],
    resources: &ResourceContext,
) -> Result<Vec<&'a str>> {
    admit_then_materialize_journey_actors(tasks, resources, |admission, resources| {
        admission.materialize(tasks, resources)
    })
}

#[derive(Debug, Clone, Copy)]
struct JourneyActorAdmission {
    actor_capacity: usize,
}

impl JourneyActorAdmission {
    fn preflight(tasks: &[JourneyTask], resources: &ResourceContext) -> Result<Self> {
        let mut actor_capacity = 0usize;
        let mut max_actor_bytes = 0usize;
        let mut replay_work = 0usize;

        for task in tasks {
            replay_work = resources.checked_work_add(replay_work, 1)?;
            resources.charge_layout_work(1)?;
            for actor in &task.people {
                replay_work = resources.checked_work_add(replay_work, 1)?;
                resources.charge_layout_work(1)?;
                if actor.is_empty() {
                    continue;
                }
                actor_capacity = resources.checked_work_add(actor_capacity, 1)?;
                max_actor_bytes = max_actor_bytes.max(actor.len());
                charge_text_layout(resources, actor)?;
            }
        }

        let actor_work = actor_materialization_work(actor_capacity, max_actor_bytes, resources)?;
        let materialization_work = resources.checked_work_add(replay_work, actor_work)?;
        resources.charge_layout_work(materialization_work)?;

        Ok(Self { actor_capacity })
    }

    fn materialize<'a>(
        self,
        tasks: &'a [JourneyTask],
        resources: &ResourceContext,
    ) -> Result<Vec<&'a str>> {
        resources.checkpoint()?;
        let mut actors = Vec::new();
        actors
            .try_reserve_exact(self.actor_capacity)
            .map_err(|_| layout_allocation_error())?;

        for (task_index, task) in tasks.iter().enumerate() {
            checkpoint_loop(resources, task_index)?;
            for (actor_index, actor) in task.people.iter().enumerate() {
                checkpoint_loop(resources, actor_index)?;
                if !actor.is_empty() {
                    actors.push(actor.as_str());
                }
            }
        }
        debug_assert_eq!(actors.len(), self.actor_capacity);

        sort_and_dedup_actors(&mut actors, resources)?;
        Ok(actors)
    }
}

fn admit_then_materialize_journey_actors<T>(
    tasks: &[JourneyTask],
    resources: &ResourceContext,
    materialize: impl FnOnce(JourneyActorAdmission, &ResourceContext) -> Result<T>,
) -> Result<T> {
    resources.transaction(|resources| {
        let admission = JourneyActorAdmission::preflight(tasks, resources)?;
        materialize(admission, resources)
    })
}

fn actor_materialization_work(
    actor_count: usize,
    max_actor_bytes: usize,
    resources: &ResourceContext,
) -> Result<usize> {
    if actor_count == 0 {
        return Ok(0);
    }
    if actor_count == 1 {
        return Ok(1);
    }

    // Admit a deterministic upper bound before retaining actor references. Each merge level
    // moves every reference into and back out of scratch, and performs at most N-1 comparisons.
    // A comparison may inspect every byte of the longest actor. Deduplication has the same N-1
    // comparison bound plus at most one in-place reference move per comparison.
    let actor_bytes = max_actor_bytes.max(1);
    let allocation_and_collection = resources.checked_work_mul(actor_count, 2)?;
    let merge_levels = merge_sort_levels(actor_count);
    let comparison_count = actor_count - 1;
    let comparison_work = resources.checked_work_mul(comparison_count, actor_bytes)?;
    let move_work = resources.checked_work_mul(actor_count, 2)?;
    let merge_level_work = resources.checked_work_add(comparison_work, move_work)?;
    let merge_work = resources.checked_work_mul(merge_levels, merge_level_work)?;
    let dedup_item_work = resources.checked_work_add(actor_bytes, 1)?;
    let dedup_work = resources.checked_work_mul(comparison_count, dedup_item_work)?;
    let materialize_and_merge =
        resources.checked_work_add(allocation_and_collection, merge_work)?;
    resources.checked_work_add(materialize_and_merge, dedup_work)
}

fn merge_sort_levels(len: usize) -> usize {
    if len <= 1 {
        0
    } else {
        usize::BITS as usize - (len - 1).leading_zeros() as usize
    }
}

fn sort_and_dedup_actors(actors: &mut Vec<&str>, resources: &ResourceContext) -> Result<()> {
    if actors.len() <= 1 {
        return Ok(());
    }
    resources.checkpoint()?;
    actors.sort_unstable();
    resources.checkpoint()?;
    actors.dedup();
    Ok(())
}

fn checkpoint_loop(resources: &ResourceContext, iteration: usize) -> Result<()> {
    if iteration.is_multiple_of(64) {
        resources.checkpoint()?;
    }
    Ok(())
}

fn layout_allocation_error() -> AsciiError {
    AsciiError::allocation_failed(AsciiResourceLimitPhase::LayoutWork.as_str())
}

fn push_task(
    document: &mut BudgetedTextDocument,
    task: &JourneyTask,
    execution: AsciiExecution<'_>,
) -> Result<()> {
    execution.checkpoint(merman_model::OperationPhase::Emit)?;
    document.resources_mut().charge_layout_work(1)?;
    document.push_wrapped_prefixed_line_with("  - ", "    ", SUMMARY_WRAP_WIDTH, |line| {
        push_wrapped_field(line, "", "task", &task.task)?;
        line.push_str(" score=")?;
        if task.score_is_nan || task.score.is_nan() {
            line.push_str("NaN")?;
        } else if task.score.is_infinite() {
            line.push_str(if task.score.is_sign_negative() {
                "-Infinity"
            } else {
                "Infinity"
            })?;
        } else {
            line.write_fmt(format_args!("{}", task.score))?;
        }
        if !task.people.is_empty() {
            push_wrapped_list(line, " ", "people", task.people.iter().map(String::as_str))?;
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource::{AsciiResourceLimitId, AsciiResourcePolicy};
    use merman_model::resources::ResourceProfile;
    use merman_model::{CancelReason, OperationControl, OperationPhase};
    use std::cell::Cell;

    #[test]
    fn canonical_journey_borrows_full_tasks_and_preserves_complete_terminal_output() {
        use merman_core::{MermaidEngine, ParseOptions, SemanticParser};
        use merman_model::SemanticDiagramModel;
        use merman_model::presentation::RenderSemanticModel;

        let options = AsciiRenderOptions::ascii();
        let policy = AsciiResourcePolicy::default();
        for source in [
            "journey\ntitle Shopping\naccTitle: Accessible\naccDescr: Complete journey\nsection Buy\nChoose: 5: Alice, Bob\nsection Buy\nPay: bad: Bob\n",
            "journey\nTask: 0: Alice\n",
            "journey\nsection Empty\nsection Empty\n",
        ] {
            let canonical = SemanticParser::new().parse_diagram_sync(source).unwrap();
            let SemanticDiagramModel::Journey(model) = &canonical.model else {
                panic!("Journey model")
            };
            let full = MermaidEngine::new()
                .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
                .unwrap()
                .unwrap();
            let RenderSemanticModel::Journey(full) = full.model() else {
                panic!("Journey model")
            };
            assert_eq!(model.actors, full.actors);
            assert_eq!(model.sections, full.sections);
            assert_eq!(model.tasks.len(), full.tasks.len());
            let actual =
                render_journey_diagram(model, &options, AsciiExecution::for_test(&policy)).unwrap();
            let expected =
                render_journey_diagram(full, &options, AsciiExecution::for_test(&policy)).unwrap();
            assert_eq!(actual, expected, "{source}");
        }
    }

    fn actor_tasks() -> Vec<JourneyTask> {
        vec![JourneyTask {
            score: 0.0,
            score_is_nan: false,
            people: vec!["Bob".to_string(), "Alice".to_string(), "Bob".to_string()],
            section: String::new(),
            section_index: None,
            task_type: String::new(),
            task: String::new(),
        }]
    }

    #[test]
    fn actor_collection_accepts_fixed_exact_work_before_materialization() {
        const ACTOR_PLAN_WORK: usize = 72;
        let tasks = actor_tasks();
        let policy = AsciiResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput)
            .with_limit(AsciiResourceLimitId::MaxLayoutWorkUnits, ACTOR_PLAN_WORK)
            .expect("exact actor-planning work limit should be valid");
        let resources = ResourceContext::new(policy);
        let materialized = Cell::new(false);

        let actors =
            admit_then_materialize_journey_actors(&tasks, &resources, |admission, resources| {
                materialized.set(true);
                admission.materialize(&tasks, resources)
            })
            .expect("exact actor-planning work should permit materialization");

        assert!(materialized.get());
        assert_eq!(actors, ["Alice", "Bob"]);
        assert_eq!(resources.layout_work_used(), ACTOR_PLAN_WORK);
    }

    #[test]
    fn actor_collection_rejects_fixed_max_minus_one_before_materialization() {
        const ACTOR_PLAN_WORK: usize = 72;
        let tasks = actor_tasks();
        let policy = AsciiResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput)
            .with_limit(
                AsciiResourceLimitId::MaxLayoutWorkUnits,
                ACTOR_PLAN_WORK - 1,
            )
            .expect("max-minus-one actor-planning work limit should be valid");
        let resources = ResourceContext::new(policy);
        let materialized = Cell::new(false);

        let error =
            admit_then_materialize_journey_actors(&tasks, &resources, |admission, resources| {
                materialized.set(true);
                admission.materialize(&tasks, resources)
            })
            .expect_err("max-minus-one actor work should reject before materialization");

        assert!(!materialized.get());
        assert!(matches!(
            error,
            AsciiError::ResourceLimitExceeded(details)
                if details.limit == AsciiResourceLimitId::MaxLayoutWorkUnits
                    && details.actual == ACTOR_PLAN_WORK
                    && details.max == ACTOR_PLAN_WORK - 1
        ));
        assert_eq!(resources.layout_work_used(), 0);
    }

    #[test]
    fn actor_materialization_cancellation_rolls_back_admitted_work() {
        const PRIOR_WORK: usize = 3;
        const PRIOR_CELLS: usize = 2;
        let tasks = actor_tasks();
        let policy = AsciiResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput);
        let resources = ResourceContext::new(policy);
        resources
            .charge_usage(PRIOR_WORK, PRIOR_CELLS)
            .expect("prior ledger usage should fit");
        let control = OperationControl::new();
        let controlled = resources.controlled(control.clone(), OperationPhase::Layout);

        let error =
            admit_then_materialize_journey_actors(&tasks, &controlled, |admission, resources| {
                control.cancel();
                admission.materialize(&tasks, resources)
            })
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

    #[test]
    fn actor_planning_prioritizes_cancellation_over_next_work_ceiling() {
        const PRIOR_WORK: usize = 1;
        let tasks = actor_tasks();
        let policy = AsciiResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput)
            .with_limit(AsciiResourceLimitId::MaxLayoutWorkUnits, PRIOR_WORK)
            .expect("positive actor-planning work limit should be valid");
        let resources = ResourceContext::new(policy);
        resources
            .charge_layout_work(PRIOR_WORK)
            .expect("the exact prior work should fit");
        let control = OperationControl::new();
        control.cancel();
        let controlled = resources.controlled(control, OperationPhase::Layout);

        let error = collect_actors(&tasks, &controlled)
            .expect_err("cancellation should win before the next failing work charge");

        assert!(matches!(
            error,
            AsciiError::Cancelled(cancelled)
                if cancelled.phase == OperationPhase::Layout
                    && cancelled.reason == CancelReason::Requested
        ));
        assert_eq!(resources.layout_work_used(), PRIOR_WORK);
    }
}
