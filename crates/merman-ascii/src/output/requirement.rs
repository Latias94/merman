//! Exact Requirement declarations and typed relationships, independent of spatial admission.

use merman_ascii_core::output::{FallbackContext, FamilyContext, RenderedPrimary};

pub(crate) fn render_primary(
    model: &merman_model::families::requirement::RequirementDiagramModel,
    ctx: FamilyContext<'_>,
) -> crate::Result<RenderedPrimary> {
    let options = &ctx.policies.options;

    super::retained::render_requirement(
        model,
        options,
        ctx.policies.layout.requirement,
        ctx.source,
        ctx.execution,
    )
}

pub(crate) fn render_fallback(
    _model: &merman_model::families::requirement::RequirementDiagramModel,
    ctx: FallbackContext<'_>,
) -> crate::Result<String> {
    (ctx.legacy)()
}

use super::record::{RecordWriter, SemanticRecordWriter, write_plain_record};
use super::{AsciiDiagram, Result};
use crate::AsciiSourceContext;
use merman_ascii_graph::RequirementIdentities;

pub(super) fn write_if_requirement(
    model: &AsciiDiagram<'_>,
    source: AsciiSourceContext<'_>,
    lines: &mut SemanticRecordWriter<'_>,
) -> Result<bool> {
    let AsciiDiagram::Requirement(model) = model else {
        return Ok(false);
    };
    lines.admit_node(0)?;
    let identities = RequirementIdentities::new(model, &lines.semantic_resources)?;
    let mut record = RecordWriter::new(lines)?;
    record.plain("direction: ")?;
    record.quoted(&model.direction)?;
    record.finish()?;
    write_plain_record(
        "Keys: R requirements; N elements; E relationships. Collections keep source order.",
        lines,
    )?;
    write_plain_record(
        "Contains: source circle, no target arrow. Other relations: dotted target arrow.",
        lines,
    )?;
    for (index, node) in model.requirements.iter().enumerate() {
        lines.admit_node(1)?;
        let key = format!("R{}", index + 1);
        let mut record = RecordWriter::new(lines)?;
        record.plain(&format!("{key} ["))?;
        record.quoted(&node.node_type)?;
        record.plain("] name=")?;
        record.quoted(&node.name)?;
        record.plain(" id=")?;
        record.quoted(&node.requirement_id)?;
        record.finish()?;
        let mut record = RecordWriter::new(lines)?;
        record.plain(&format!("{key} text="))?;
        record.quoted(&node.text)?;
        record.plain(" risk=")?;
        record.quoted(&node.risk)?;
        record.plain(" verifyMethod=")?;
        record.quoted(&node.verify_method)?;
        record.finish()?;
        lines.details(&key, |details| {
            details.field_str_slice("classes", &node.classes)?;
            details.field_str_slice("cssStyles", &node.css_styles)
        })?;
        disclose_identity(&node.name, &identities, lines)?;
    }
    for (index, node) in model.elements.iter().enumerate() {
        lines.admit_node(1)?;
        let key = format!("N{}", index + 1);
        let mut record = RecordWriter::new(lines)?;
        record.plain(&format!("{key} [element] name="))?;
        record.quoted(&node.name)?;
        record.plain(" type=")?;
        record.quoted(&node.element_type)?;
        record.plain(" docRef=")?;
        record.quoted(&node.doc_ref)?;
        record.finish()?;
        lines.details(&key, |details| {
            details.field_str_slice("classes", &node.classes)?;
            details.field_str_slice("cssStyles", &node.css_styles)
        })?;
        disclose_identity(&node.name, &identities, lines)?;
    }
    for (index, relation) in model.relationships.iter().enumerate() {
        lines.admit_node(1)?;
        let key = format!("E{}", index + 1);
        let resources = lines.semantic_resources.clone();
        let mut record = RecordWriter::new(lines)?;
        record.plain(&format!("{key} ["))?;
        record.quoted(&relation.rel_type)?;
        record.plain("] source=")?;
        reference(&relation.src, &identities, &resources, &mut record)?;
        record.plain(" target=")?;
        reference(&relation.dst, &identities, &resources, &mut record)?;
        record.finish()?;
    }
    lines.details("requirement", |details| {
        details.field_opt_str("accDescr", model.acc_descr.as_deref())?;
        details.field_opt_str("accTitle", model.acc_title.as_deref())?;
        details.field_json("classes", &model.classes)?;
        details.field_source_config(source, false)?;
        details.field_source_title(source, false)?;
        details.field_str("type", source.diagram_type)
    })?;
    Ok(true)
}

fn reference(
    name: &str,
    identities: &RequirementIdentities<'_>,
    resources: &crate::resource::ResourceContext,
    record: &mut RecordWriter<'_, '_>,
) -> Result<()> {
    let keys = identities.keys(name, resources)?;
    record.plain("[")?;
    for (index, key) in keys.iter().enumerate() {
        if index > 0 {
            record.plain(",")?;
        }
        record.plain(&key.to_string())?;
    }
    record.plain("]")?;
    if keys.is_empty() {
        record.plain(" (unresolved)")?;
    }
    if keys.len() > 1 {
        record.plain(" (ambiguous)")?;
    }
    record.plain(" name=")?;
    record.quoted(name)
}

fn disclose_identity(
    name: &str,
    identities: &RequirementIdentities<'_>,
    lines: &mut SemanticRecordWriter<'_>,
) -> Result<()> {
    let resources = lines.semantic_resources.clone();
    if identities.keys(name, &resources)?.len() < 2 {
        return Ok(());
    }
    let mut record = RecordWriter::new(lines)?;
    record.plain("Identity diagnostic: ")?;
    reference(name, identities, &resources, &mut record)?;
    record.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::AsciiError;
    use crate::operation::AsciiExecution;
    use crate::{AsciiResourceLimitId, AsciiResourcePolicy, TerminalWidthProfile};
    use merman_model::families::requirement::{
        RequirementDiagramModel, RequirementElement, RequirementNode, RequirementRelationship,
    };
    use merman_model::{MermaidConfig, OperationControl, OperationPhase};
    use std::collections::BTreeMap;

    fn fixture() -> (RequirementDiagramModel, MermaidConfig) {
        let model = RequirementDiagramModel {
            acc_title: None,
            acc_descr: None,
            direction: "TB".into(),
            requirements: vec![RequirementNode {
                name: "request".into(),
                node_type: "Requirement".into(),
                requirement_id: "R-1".into(),
                text: "  exact \"quote\"\nnext  ".into(),
                risk: "High".into(),
                verify_method: "Test".into(),
                css_styles: Vec::new(),
                classes: Vec::new(),
            }],
            elements: vec![RequirementElement {
                name: "suite".into(),
                element_type: "test suite".into(),
                doc_ref: "docs/spec".into(),
                css_styles: Vec::new(),
                classes: Vec::new(),
            }],
            relationships: vec![RequirementRelationship {
                rel_type: "verifies".into(),
                src: "suite".into(),
                dst: "request".into(),
            }],
            classes: BTreeMap::new(),
        };
        let config =
            MermaidConfig::from_value(serde_json::json!({"requirement": {"future": true}}));
        (model, config)
    }

    fn render(
        model: &RequirementDiagramModel,
        config: &MermaidConfig,
        policy: &AsciiResourcePolicy,
    ) -> Result<String> {
        let source = AsciiSourceContext {
            diagram_type: "requirement",
            config,
            semantic_config: config,
            title: Some("Title"),
        };
        let execution = AsciiExecution::for_test(policy);
        let mut lines = SemanticRecordWriter::new(execution, 80, TerminalWidthProfile::Unicode);
        write_if_requirement(&AsciiDiagram::Requirement(model), source, &mut lines)?;
        Ok(lines.finish().into_text())
    }

    #[test]
    fn complete_requirement_records_keep_fields_and_source_metadata() {
        let (model, config) = fixture();
        let output = render(&model, &config, &AsciiResourcePolicy::default()).unwrap();
        let compact = output.split_whitespace().collect::<String>();
        for value in [
            r#"sourceConfig:{"requirement":{"future":true}}"#,
            r#"sourceTitle:"Title""#,
        ] {
            assert!(compact.contains(value), "missing {value}:\n{output}");
        }
        assert!(
            output.contains(r#"text="  exact \"quote\"\nnext  ""#),
            "{output}"
        );
        assert!(
            compact.contains(r#"E1["verifies"]source=[N1]name="suite"target=[R1]name="request""#)
        );
    }

    #[test]
    fn complete_record_output_budget_and_cancellation_are_terminal() {
        let (model, config) = fixture();
        let length = render(&model, &config, &AsciiResourcePolicy::unbounded())
            .unwrap()
            .len();
        for limit in [length, length - 1] {
            let policy = AsciiResourcePolicy::unbounded()
                .with_limit(AsciiResourceLimitId::MaxOutputBytes, limit)
                .unwrap();
            let result = render(&model, &config, &policy);
            if limit == length {
                assert_eq!(result.unwrap().len(), length);
            } else {
                assert!(
                    matches!(result, Err(AsciiError::ResourceLimitExceeded(details)) if details.limit == AsciiResourceLimitId::MaxOutputBytes)
                );
            }
        }
        let control = OperationControl::new();
        control.cancel_after_checkpoints(0);
        let policy = AsciiResourcePolicy::default();
        let execution = AsciiExecution::new(&control, &policy);
        let source = AsciiSourceContext {
            diagram_type: "requirement",
            config: &config,
            semantic_config: &config,
            title: Some("Title"),
        };
        let mut lines = SemanticRecordWriter::new(execution, 80, TerminalWidthProfile::Unicode);
        assert!(
            matches!(write_if_requirement(&AsciiDiagram::Requirement(&model), source, &mut lines),
            Err(AsciiError::Cancelled(cancelled)) if cancelled.phase == OperationPhase::Semantic)
        );
        assert!(lines.finish().into_text().is_empty());
    }
}
