use merman_ascii_core::output::{FallbackContext, FamilyContext, RenderedPrimary};

pub fn render_primary(
    model: &merman_model::families::cynefin::CynefinDiagramModel,
    ctx: FamilyContext<'_>,
) -> crate::Result<RenderedPrimary> {
    let options = &ctx.policies.options;

    crate::render_cynefin_model(model, options, &ctx.execution).map(RenderedPrimary::structured)
}

pub fn render_fallback(
    _model: &merman_model::families::cynefin::CynefinDiagramModel,
    ctx: FallbackContext<'_>,
) -> crate::Result<String> {
    (ctx.legacy)()
}

use crate::Result;
use crate::operation::AsciiExecution;
use crate::options::AsciiRenderOptions;
use crate::safe_text::{BudgetedTextDocument, push_optional_document_field, push_wrapped_field};
use merman_model::OperationPhase;
use merman_model::families::cynefin::CynefinDiagramModel;

const SUMMARY_WRAP_WIDTH: usize = 80;

pub(super) fn render_cynefin_diagram(
    model: &CynefinDiagramModel,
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

    for domain in &model.domains {
        execution.checkpoint(OperationPhase::Emit)?;
        document.resources_mut().charge_layout_work(1)?;
        document.push_wrapped_prefixed_line_with("domain ", "  ", SUMMARY_WRAP_WIDTH, |line| {
            push_wrapped_field(line, "", "name", &domain.name)
        })?;
        for item in &domain.items {
            execution.checkpoint(OperationPhase::Emit)?;
            document.resources_mut().charge_layout_work(1)?;
            document.push_wrapped_prefixed_line_with(
                "  - ",
                "    ",
                SUMMARY_WRAP_WIDTH,
                |line| push_wrapped_field(line, "", "item", &item.label),
            )?;
        }
    }

    for transition in &model.transitions {
        execution.checkpoint(OperationPhase::Emit)?;
        document.resources_mut().charge_layout_work(1)?;
        document.push_wrapped_prefixed_line_with(
            "transition ",
            "  ",
            SUMMARY_WRAP_WIDTH,
            |line| {
                push_wrapped_field(line, "", "from", &transition.from)?;
                push_wrapped_field(line, " ", "to", &transition.to)?;
                if let Some(label) = transition.label.as_deref() {
                    push_wrapped_field(line, " ", "label", label)?;
                }
                Ok(())
            },
        )?;
    }

    document.finish_with_execution(execution)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource::AsciiResourcePolicy;
    use merman_model::families::cynefin::{
        CynefinDomainModel, CynefinItemModel, CynefinTransitionModel,
    };

    #[test]
    fn renders_cynefin_headers_domains_and_transitions() {
        let model = CynefinDiagramModel {
            title: Some("Map".to_string()),
            acc_title: Some("Acc".to_string()),
            acc_descr: Some("Desc".to_string()),
            domains: vec![
                CynefinDomainModel {
                    name: "Clear".to_string(),
                    items: vec![
                        CynefinItemModel {
                            label: "SOP".to_string(),
                        },
                        CynefinItemModel {
                            label: "FAQ".to_string(),
                        },
                    ],
                },
                CynefinDomainModel {
                    name: "Chaos".to_string(),
                    items: Vec::new(),
                },
            ],
            transitions: vec![
                CynefinTransitionModel {
                    from: "Clear".to_string(),
                    to: "Chaos".to_string(),
                    label: Some("Fail".to_string()),
                },
                CynefinTransitionModel {
                    from: "Chaos".to_string(),
                    to: "Clear".to_string(),
                    label: None,
                },
            ],
        };

        let options = AsciiRenderOptions::ascii();
        let policy = AsciiResourcePolicy::default();
        let rendered = render_cynefin_diagram(&model, &options, AsciiExecution::for_test(&policy))
            .expect("cynefin diagram should render");

        assert_eq!(
            rendered,
            concat!(
                "title(bytes=3)=\"Map\"\n",
                "accTitle(bytes=3)=\"Acc\"\n",
                "accDescr(bytes=4)=\"Desc\"\n",
                "domain name(bytes=5)=\"Clear\"\n",
                "  - item(bytes=3)=\"SOP\"\n",
                "  - item(bytes=3)=\"FAQ\"\n",
                "domain name(bytes=5)=\"Chaos\"\n",
                "transition from(bytes=5)=\"Clear\" to(bytes=5)=\"Chaos\" label(bytes=4)=\"Fail\"\n",
                "transition from(bytes=5)=\"Chaos\" to(bytes=5)=\"Clear\"",
            )
        );
    }

    #[test]
    fn quotes_and_escapes_control_characters_in_cynefin_labels() {
        let model = CynefinDiagramModel {
            domains: vec![CynefinDomainModel {
                name: "A\nB\u{1b}\"C".to_string(),
                items: Vec::new(),
            }],
            ..Default::default()
        };

        let options = AsciiRenderOptions::ascii();
        let policy = AsciiResourcePolicy::default();
        let rendered = render_cynefin_diagram(&model, &options, AsciiExecution::for_test(&policy))
            .expect("cynefin diagram with control chars should render safely");

        assert_eq!(rendered, r#"domain name(bytes=6)="A\nB\u{1B}\"C""#);
    }
}
