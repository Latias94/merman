use merman_ascii_core::output::{FallbackContext, FamilyContext, RenderedPrimary};

pub fn render_primary(
    model: &merman_model::families::venn::VennDiagramModel,
    ctx: FamilyContext<'_>,
) -> crate::Result<RenderedPrimary> {
    let options = &ctx.policies.options;

    crate::render_venn_model(model, options, &ctx.execution).map(RenderedPrimary::structured)
}

pub fn render_fallback(
    _model: &merman_model::families::venn::VennDiagramModel,
    ctx: FallbackContext<'_>,
) -> crate::Result<String> {
    (ctx.legacy)()
}

use crate::Result;
use crate::operation::AsciiExecution;
use crate::options::AsciiRenderOptions;
use crate::safe_text::{
    BudgetedTextDocument, BudgetedWrappedText, push_optional_document_field, push_wrapped_field,
    push_wrapped_list,
};
use merman_model::OperationPhase;
use merman_model::families::venn::VennDiagramModel;

const SUMMARY_WRAP_WIDTH: usize = 80;

pub(super) fn render_venn_diagram(
    model: &VennDiagramModel,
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

    if !model.subsets.is_empty() {
        document.push_line("subsets:")?;
        for subset in &model.subsets {
            execution.checkpoint(OperationPhase::Emit)?;
            document.resources_mut().charge_layout_work(1)?;
            document.push_wrapped_prefixed_line_with(
                "  - ",
                "    ",
                SUMMARY_WRAP_WIDTH,
                |line| {
                    push_wrapped_list(line, "", "sets", subset.sets.iter().map(String::as_str))?;
                    line.push_str(" size=")?;
                    write_f64(line, subset.size)?;
                    if let Some(label) = subset.label.as_deref() {
                        push_wrapped_field(line, " ", "label", label)?;
                    }
                    Ok(())
                },
            )?;
        }
    }

    if !model.text_nodes.is_empty() {
        document.push_line("textNodes:")?;
        for node in &model.text_nodes {
            execution.checkpoint(OperationPhase::Emit)?;
            document.resources_mut().charge_layout_work(1)?;
            document.push_wrapped_prefixed_line_with(
                "  - ",
                "    ",
                SUMMARY_WRAP_WIDTH,
                |line| {
                    push_wrapped_field(line, "", "id", &node.id)?;
                    push_wrapped_list(line, " ", "sets", node.sets.iter().map(String::as_str))?;
                    if let Some(label) = node.label.as_deref() {
                        push_wrapped_field(line, " ", "label", label)?;
                    }
                    Ok(())
                },
            )?;
        }
    }

    if !model.style_entries.is_empty() {
        document.push_line("styleEntries:")?;
        for entry in &model.style_entries {
            execution.checkpoint(OperationPhase::Emit)?;
            document.resources_mut().charge_layout_work(1)?;
            document.push_wrapped_prefixed_line_with(
                "  - ",
                "    ",
                SUMMARY_WRAP_WIDTH,
                |line| {
                    push_wrapped_list(
                        line,
                        "",
                        "targets",
                        entry.targets.iter().map(String::as_str),
                    )?;
                    if !entry.styles.is_empty() {
                        line.push_str(" styles={")?;
                        for (index, (key, value)) in entry.styles.iter().enumerate() {
                            execution.checkpoint(OperationPhase::Emit)?;
                            let separator = if index == 0 { "" } else { ", " };
                            push_wrapped_field(line, separator, "key", key)?;
                            push_wrapped_field(line, " ", "value", value)?;
                        }
                        line.push_str("}")?;
                    }
                    Ok(())
                },
            )?;
        }
    }

    document.finish_with_execution(execution)
}

fn write_f64(line: &mut BudgetedWrappedText<'_>, value: f64) -> Result<()> {
    if value.is_nan() {
        line.push_str("NaN")
    } else if value.is_infinite() {
        line.push_str(if value.is_sign_negative() {
            "-Infinity"
        } else {
            "Infinity"
        })
    } else {
        line.write_fmt(format_args!("{value}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource::AsciiResourcePolicy;
    use merman_model::families::venn::{VennStyleEntryModel, VennSubsetModel, VennTextNodeModel};
    use std::collections::BTreeMap;

    #[test]
    fn renders_subsets_text_nodes_and_sorted_styles() {
        let mut styles = BTreeMap::new();
        styles.insert("stroke".to_string(), "black".to_string());
        styles.insert("fill".to_string(), "blue".to_string());

        let model = VennDiagramModel {
            title: Some("Overlap".to_string()),
            acc_title: Some("Set Overlap".to_string()),
            acc_descr: Some("Two sets".to_string()),
            subsets: vec![
                VennSubsetModel {
                    sets: vec!["A".to_string(), "B".to_string()],
                    size: 10.5,
                    label: Some("Both".to_string()),
                },
                VennSubsetModel {
                    sets: vec!["C".to_string()],
                    size: f64::INFINITY,
                    label: None,
                },
                VennSubsetModel {
                    sets: vec!["D".to_string()],
                    size: f64::NEG_INFINITY,
                    label: None,
                },
                VennSubsetModel {
                    sets: vec!["E".to_string()],
                    size: f64::NAN,
                    label: None,
                },
            ],
            text_nodes: vec![
                VennTextNodeModel {
                    sets: vec!["A".to_string()],
                    id: "t1".to_string(),
                    label: Some("Item".to_string()),
                },
                VennTextNodeModel {
                    sets: vec!["B".to_string()],
                    id: "t2".to_string(),
                    label: None,
                },
            ],
            style_entries: vec![VennStyleEntryModel {
                targets: vec!["A".to_string()],
                styles,
            }],
        };

        let options = AsciiRenderOptions::ascii();
        let policy = AsciiResourcePolicy::default();
        let rendered = render_venn_diagram(&model, &options, AsciiExecution::for_test(&policy))
            .expect("venn diagram should render");

        assert!(rendered.contains("title(bytes=7)=\"Overlap\""));
        assert!(rendered.contains("subsets:"));
        assert!(rendered.contains("size=10.5"));
        assert!(rendered.contains("size=Infinity"));
        assert!(rendered.contains("size=-Infinity"));
        assert!(rendered.contains("size=NaN"));
        assert!(rendered.contains("label(bytes=4)=\"Both\""));
        assert!(rendered.contains("textNodes:"));
        assert!(rendered.contains("id(bytes=2)=\"t1\""));
        assert!(rendered.contains("id(bytes=2)=\"t2\""));
        assert!(rendered.contains("styleEntries:"));
        let fill_pos = rendered
            .find("key(bytes=4)=\"fill\"")
            .expect("fill style should be emitted");
        let stroke_pos = rendered
            .find("key(bytes=6)=\"stroke\"")
            .expect("stroke style should be emitted");
        assert!(fill_pos < stroke_pos);
    }

    #[test]
    fn renders_empty_model() {
        let options = AsciiRenderOptions::ascii();
        let policy = AsciiResourcePolicy::default();
        let rendered = render_venn_diagram(
            &VennDiagramModel::default(),
            &options,
            AsciiExecution::for_test(&policy),
        )
        .expect("empty venn diagram should render");
        assert!(rendered.is_empty());
    }
}
