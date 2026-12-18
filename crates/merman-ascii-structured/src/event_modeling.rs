use merman_ascii_core::output::{FallbackContext, FamilyContext, RenderedPrimary};

pub fn render_primary(
    model: &merman_model::families::event_modeling::EventModelingDiagramModel,
    ctx: FamilyContext<'_>,
) -> crate::Result<RenderedPrimary> {
    let options = &ctx.policies.options;

    crate::render_event_modeling_model(model, options, &ctx.execution)
        .map(RenderedPrimary::structured)
}

pub fn render_fallback(
    _model: &merman_model::families::event_modeling::EventModelingDiagramModel,
    ctx: FallbackContext<'_>,
) -> crate::Result<String> {
    (ctx.legacy)()
}

use crate::Result;
use crate::operation::AsciiExecution;
use crate::options::AsciiRenderOptions;
use crate::safe_text::{
    BudgetedTextDocument, push_optional_document_field, push_wrapped_field, push_wrapped_list,
};
use merman_model::OperationPhase;
use merman_model::families::event_modeling::{EventModelingDiagramModel, EventModelingFrame};

const SUMMARY_WRAP_WIDTH: usize = 80;

pub(super) fn render_event_modeling_diagram(
    model: &EventModelingDiagramModel,
    options: &AsciiRenderOptions,
    execution: AsciiExecution<'_>,
) -> Result<String> {
    let layout_resources = execution.new_resource_context(OperationPhase::Layout);
    let mut document = BudgetedTextDocument::from_resources(layout_resources, options);
    execution.rebind_resource_context(document.resources_mut(), OperationPhase::Emit);

    push_optional_document_field(&mut document, "title", model.title.as_deref())?;
    push_optional_document_field(&mut document, "accTitle", model.acc_title.as_deref())?;
    push_optional_document_field(&mut document, "accDescr", model.acc_descr.as_deref())?;
    execution.checkpoint(OperationPhase::Emit)?;

    if !model.frames.is_empty() {
        document.push_line("frames:")?;
        for frame in &model.frames {
            push_frame(&mut document, frame, execution)?;
        }
    }

    if !model.data_entities.is_empty() {
        document.push_line("dataEntities:")?;
        for entity in &model.data_entities {
            execution.checkpoint(OperationPhase::Emit)?;
            document.resources_mut().charge_layout_work(1)?;
            document.push_wrapped_prefixed_line_with(
                "  - ",
                "    ",
                SUMMARY_WRAP_WIDTH,
                |line| {
                    push_wrapped_field(line, "", "name", &entity.name)?;
                    push_wrapped_field(line, " ", "dataBlockValue", &entity.data_block_value)
                },
            )?;
        }
    }

    document.finish_with_execution(execution)
}

fn push_frame(
    document: &mut BudgetedTextDocument,
    frame: &EventModelingFrame,
    execution: AsciiExecution<'_>,
) -> Result<()> {
    execution.checkpoint(OperationPhase::Emit)?;
    document.resources_mut().charge_layout_work(1)?;
    document.push_wrapped_prefixed_line_with("  - ", "    ", SUMMARY_WRAP_WIDTH, |line| {
        push_wrapped_field(line, "", "name", &frame.name)?;
        push_wrapped_field(line, " ", "frameKind", &frame.frame_kind)?;
        push_wrapped_field(line, " ", "modelEntityType", &frame.model_entity_type)?;
        push_wrapped_field(line, " ", "entityIdentifier", &frame.entity_identifier)?;
        if !frame.source_frames.is_empty() {
            push_wrapped_list(
                line,
                " ",
                "sourceFrames",
                frame.source_frames.iter().map(String::as_str),
            )?;
        }
        if let Some(inline_value) = frame.data_inline_value.as_deref() {
            push_wrapped_field(line, " ", "dataInlineValue", inline_value)?;
        }
        if let Some(data_reference) = frame.data_reference.as_deref() {
            push_wrapped_field(line, " ", "dataReference", data_reference)?;
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource::AsciiResourcePolicy;
    use merman_model::families::event_modeling::EventModelingDataEntity;

    #[test]
    fn renders_frames_and_data_entities() {
        let model = EventModelingDiagramModel {
            title: Some("Checkout".to_string()),
            acc_title: Some("Checkout Flow".to_string()),
            acc_descr: Some("Order capture".to_string()),
            frames: vec![
                EventModelingFrame {
                    name: "PlaceOrder".to_string(),
                    frame_kind: "command".to_string(),
                    model_entity_type: "cmd".to_string(),
                    entity_identifier: "place_order".to_string(),
                    source_frames: vec!["CartView".to_string()],
                    data_inline_value: Some("{\"id\":1}".to_string()),
                    data_reference: Some("OrderSchema".to_string()),
                },
                EventModelingFrame {
                    name: "OrderPlaced".to_string(),
                    frame_kind: "event".to_string(),
                    model_entity_type: "evt".to_string(),
                    entity_identifier: "order_placed".to_string(),
                    source_frames: Vec::new(),
                    data_inline_value: None,
                    data_reference: None,
                },
            ],
            data_entities: vec![EventModelingDataEntity {
                name: "OrderSchema".to_string(),
                data_block_value: "id: string".to_string(),
            }],
        };

        let options = AsciiRenderOptions::ascii();
        let policy = AsciiResourcePolicy::default();
        let rendered =
            render_event_modeling_diagram(&model, &options, AsciiExecution::for_test(&policy))
                .expect("event modeling diagram should render");

        assert!(rendered.contains("title(bytes=8)=\"Checkout\""));
        assert!(rendered.contains("accTitle(bytes=13)=\"Checkout Flow\""));
        assert!(rendered.contains("accDescr(bytes=13)=\"Order capture\""));
        assert!(rendered.contains("frames:"));
        assert!(rendered.contains("name(bytes=10)=\"PlaceOrder\""));
        assert!(rendered.contains("frameKind(bytes=7)=\"command\""));
        assert!(rendered.contains("modelEntityType(bytes=3)=\"cmd\""));
        assert!(rendered.contains("entityIdentifier(bytes=11)=\"place_order\""));
        assert_eq!(rendered.matches("sourceFrames=").count(), 1);
        assert_eq!(rendered.matches("dataInlineValue(").count(), 1);
        assert_eq!(rendered.matches("dataReference(").count(), 1);
        assert!(rendered.contains("dataEntities:"));
        assert!(rendered.contains("dataBlockValue(bytes=10)=\"id: string\""));
    }

    #[test]
    fn renders_empty_model_and_escapes_controls() {
        let options = AsciiRenderOptions::ascii();
        let policy = AsciiResourcePolicy::default();
        let empty = render_event_modeling_diagram(
            &EventModelingDiagramModel::default(),
            &options,
            AsciiExecution::for_test(&policy),
        )
        .expect("empty event modeling diagram should render");
        assert!(empty.is_empty());

        let unsafe_model = EventModelingDiagramModel {
            data_entities: vec![EventModelingDataEntity {
                name: "bad\u{1b}name".to_string(),
                data_block_value: "line1\nline2".to_string(),
            }],
            ..Default::default()
        };
        let rendered = render_event_modeling_diagram(
            &unsafe_model,
            &options,
            AsciiExecution::for_test(&policy),
        )
        .expect("control characters should be safely escaped");
        assert!(!rendered.contains('\u{1b}'));
        assert!(rendered.contains(r"\u{1B}"));
        assert!(rendered.contains(r"line1\nline2"));
    }
}
