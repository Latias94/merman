use merman_ascii_core::output::{FallbackContext, FamilyContext, RenderedPrimary};

pub fn render_primary(
    model: &merman_model::families::timeline::TimelineDiagramModel,
    ctx: FamilyContext<'_>,
) -> crate::Result<RenderedPrimary> {
    let options = &ctx.policies.options;

    visual(model, options, &ctx.execution).map(RenderedPrimary::diagrammatic)
}

use merman_ascii_core::{
    AsciiColorRole as Role,
    canvas::Canvas,
    primitives::{Glyphs, label},
};
fn groups<'a>(
    model: &'a TimelineDiagramModel,
    resources: &mut crate::resource::ResourceContext,
) -> Result<Vec<(&'a str, Vec<&'a TimelineTask>)>> {
    let plan = plan_sectioned_text("timeline", &model.sections, &model.tasks, resources)?;
    let mut groups: Vec<(&str, Vec<&TimelineTask>)> = Vec::new();
    let orphan = plan.orphan_task_indices();
    for &index in orphan {
        let task = &model.tasks[index];
        if let Some((name, periods)) = groups.last_mut()
            && *name == task.section.as_str()
        {
            periods.push(task);
        } else {
            groups.push((task.section.as_str(), vec![task]));
        }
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

pub fn render_fallback(model: &TimelineDiagramModel, ctx: FallbackContext<'_>) -> Result<String> {
    let mut doc = ctx.reading()?;
    let mut resources = ctx
        .family
        .execution
        .new_resource_context(merman_model::OperationPhase::Layout);
    if let Some(title) = &model.title {
        doc.title(title)?;
    }
    for (heading, tasks) in groups(model, &mut resources)? {
        if !heading.is_empty() {
            doc.line(heading)?;
        }
        for task in tasks {
            doc.indented(1, &task.task)?;
            for event in &task.events {
                doc.indented(2, event)?;
            }
        }
    }
    doc.finish()
}
fn visual(
    model: &TimelineDiagramModel,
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
    let mut marks = Vec::new();
    let mut axes = Vec::new();
    for (section, tasks) in sections {
        if !section.is_empty() {
            heading(section, Role::Section, &mut top)?;
        }
        let mut periods = Vec::new();
        let mut span = 0;
        for task in tasks {
            let mut lines = Vec::new();
            for raw in std::iter::once(&task.task).chain(&task.events) {
                lines.extend(label::wrap(raw, max - 4, options, &resources)?);
            }
            let period_width = lines.first().map_or(0, |line| label::width(line, options));
            let event_width = lines
                .iter()
                .skip(1)
                .map(|line| label::width(line, options) + 3)
                .max()
                .unwrap_or(0);
            let cols = period_width.max(event_width).max(1) + 3;
            span = resources.checked_grid_add(span, cols)?;
            periods.push((cols, lines));
        }
        if periods.is_empty() {
            continue;
        }
        let span = span - 3;
        if model.direction == TimelineDirection::LeftToRight && span <= max {
            width = width.max(span);
            axes.push((top + 1, span));
            let mut x = 0;
            let mut height = 2;
            for (cols, lines) in periods {
                height = height.max(lines.len() + 1);
                marks.push((x, top, lines, true));
                x += cols;
            }
            top += height;
        } else {
            for (_, lines) in periods {
                for line in &lines {
                    width = width.max(4 + label::width(line, options));
                }
                let height = lines.len().max(1);
                marks.push((0, top, lines, false));
                top += height;
            }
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
    let dash = glyphs.horizontal;
    for (y, span) in axes {
        for x in 0..span {
            canvas.try_set_role(x, y, dash, Role::ChartAxis)?;
        }
    }
    for (index, (x, y, lines, horizontal)) in marks.into_iter().enumerate() {
        let role = Role::ChartSeries(index);
        if horizontal {
            canvas.try_set_role(x, y + 1, glyphs.tees[1], role)?;
        }
        for (i, line) in lines.iter().enumerate() {
            if i == 0 {
                if !horizontal {
                    canvas.try_set_role(x, y, glyphs.markers[0], role)?;
                }
                canvas.write_text_role(x + usize::from(!horizontal) * 2, y, line, role)?;
            } else {
                let row = y + i + usize::from(horizontal);
                let joint = if i + 1 == lines.len() {
                    glyphs.sharp[2]
                } else {
                    glyphs.tees[0]
                };
                canvas.try_set_role(x, row, joint, role)?;
                canvas.try_set_role(x + 1, row, dash, role)?;
                canvas.write_text_role(x + 3, row, line, Role::Text)?;
            }
        }
    }
    canvas.finish_with_options_with_execution(options, execution.with_trimmed_canvas())
}

use crate::Result;
use crate::operation::AsciiExecution;
use crate::options::AsciiRenderOptions;
use crate::safe_text::{BudgetedTextDocument, push_optional_document_field, push_wrapped_field};
use crate::sectioned_text::{emit_sectioned_tasks, plan_sectioned_text};
use merman_model::families::timeline::{TimelineDiagramModel, TimelineDirection, TimelineTask};

const SUMMARY_WRAP_WIDTH: usize = 80;

pub(super) fn render_timeline_diagram(
    model: &TimelineDiagramModel,
    options: &AsciiRenderOptions,
    execution: AsciiExecution<'_>,
) -> Result<String> {
    let layout_resources = execution.new_resource_context(merman_model::OperationPhase::Layout);
    let mut document = BudgetedTextDocument::from_resources(layout_resources, options);
    let section_plan = plan_sectioned_text(
        "timeline",
        &model.sections,
        &model.tasks,
        document.resources_mut(),
    )?;
    execution.rebind_resource_context(document.resources_mut(), merman_model::OperationPhase::Emit);

    push_optional_document_field(&mut document, "title", model.title.as_deref())?;
    push_optional_document_field(&mut document, "accTitle", model.acc_title.as_deref())?;
    push_optional_document_field(&mut document, "accDescr", model.acc_descr.as_deref())?;
    document.push_line_with(|line| {
        line.push_str("direction: ")?;
        line.push_str(match model.direction {
            TimelineDirection::LeftToRight => "LR",
            TimelineDirection::TopDown => "TD",
        })
    })?;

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

fn push_task(
    document: &mut BudgetedTextDocument,
    task: &TimelineTask,
    execution: AsciiExecution<'_>,
) -> Result<()> {
    execution.checkpoint(merman_model::OperationPhase::Emit)?;
    document.resources_mut().charge_layout_work(1)?;
    document.push_wrapped_prefixed_line_with("  - ", "    ", SUMMARY_WRAP_WIDTH, |line| {
        push_wrapped_field(line, "", "task", &task.task)
    })?;
    for event in &task.events {
        execution.checkpoint(merman_model::OperationPhase::Emit)?;
        document.resources_mut().charge_layout_work(1)?;
        document.push_wrapped_prefixed_line_with(
            "    * ",
            "      ",
            SUMMARY_WRAP_WIDTH,
            |line| push_wrapped_field(line, "", "event", event),
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource::AsciiResourcePolicy;

    #[test]
    fn canonical_timeline_matches_full_direction_sections_and_events() {
        use merman_core::{MermaidEngine, ParseOptions, SemanticParser};
        use merman_model::SemanticDiagramModel;
        use merman_model::presentation::RenderSemanticModel;

        let options = AsciiRenderOptions::ascii();
        let policy = AsciiResourcePolicy::default();
        for source in [
            "timeline\ntitle History\naccTitle: Accessible\naccDescr: Complete timeline\nsection Era\n2025 : Start : Build\nsection Era\n2026 : Ship\n",
            "timeline TD\n2026 : Released\n",
            "timeline\nsection Empty\nsection Empty\n",
        ] {
            let canonical = SemanticParser::new().parse_diagram_sync(source).unwrap();
            let SemanticDiagramModel::Timeline(model) = &canonical.model else {
                panic!("Timeline model")
            };
            let full = MermaidEngine::new()
                .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
                .unwrap()
                .unwrap();
            let RenderSemanticModel::Timeline(full) = full.model() else {
                panic!("Timeline model")
            };
            assert_eq!(model.direction, full.direction);
            assert_eq!(model.sections, full.sections);
            assert_eq!(model.tasks.len(), full.tasks.len());
            let actual =
                render_timeline_diagram(model, &options, AsciiExecution::for_test(&policy))
                    .unwrap();
            let expected =
                render_timeline_diagram(full, &options, AsciiExecution::for_test(&policy)).unwrap();
            assert_eq!(actual, expected, "{source}");
        }
    }
}
