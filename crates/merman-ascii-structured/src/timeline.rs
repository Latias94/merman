use merman_ascii_core::output::{FallbackContext, FamilyContext, RenderedPrimary};

pub fn render_primary(
    model: &merman_model::families::timeline::TimelineDiagramModel,
    ctx: FamilyContext<'_>,
) -> crate::Result<RenderedPrimary> {
    let options = &ctx.policies.options;

    crate::render_timeline_model(model, options, &ctx.execution).map(RenderedPrimary::structured)
}

pub fn render_fallback(
    _model: &merman_model::families::timeline::TimelineDiagramModel,
    ctx: FallbackContext<'_>,
) -> crate::Result<String> {
    (ctx.legacy)()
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
