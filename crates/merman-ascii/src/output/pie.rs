use merman_ascii_core::output::{FallbackContext, FamilyContext, RenderedPrimary};
use merman_model::families::pie::PieDiagramModel;

pub(crate) fn render_primary(
    model: &PieDiagramModel,
    ctx: FamilyContext<'_>,
) -> Result<RenderedPrimary> {
    let (text, projection) = merman_ascii_structured::render_pie_overview(
        model,
        &ctx.policies.options,
        ctx.source.title,
        ctx.execution,
    )?;
    Ok(if projection == crate::AsciiProjection::Diagrammatic {
        RenderedPrimary::diagrammatic(text)
    } else {
        RenderedPrimary::structured(text)
    })
}

pub(crate) fn render_fallback(model: &PieDiagramModel, ctx: FallbackContext<'_>) -> Result<String> {
    let mut doc = ctx.reading()?;
    let family = ctx.family;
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
    if let Some(title) = model.title.as_deref().or(ctx.family.source.title) {
        doc.title(&authored(title)?)?;
    }
    for section in &model.sections {
        doc.line(&format!(
            "{}  {}",
            authored(&section.label)?,
            ExactPieValue(section.value)
        ))?;
    }
    if model.sections.is_empty() {
        doc.line("No sections")?;
    }
    doc.finish()
}

use super::record::{RecordWriter, SemanticRecordWriter, write_plain_record};
use super::{AsciiDiagram, Result};
use crate::AsciiSourceContext;
use merman_ascii_structured::ExactPieValue;

const _: fn(
    &PieDiagramModel,
    &crate::AsciiRenderOptions,
    AsciiSourceContext<'_>,
    crate::operation::AsciiExecution<'_>,
) -> Result<RenderedPrimary> = super::retained::render_pie;

pub(super) fn write_if_pie(
    model: &AsciiDiagram<'_>,
    source: AsciiSourceContext<'_>,
    lines: &mut SemanticRecordWriter<'_>,
) -> Result<bool> {
    let AsciiDiagram::Pie(model) = model else {
        return Ok(false);
    };
    lines.admit_node(0)?;
    write_plain_record(
        if model.show_data {
            "showData: true"
        } else {
            "showData: false"
        },
        lines,
    )?;
    for (name, value) in [
        ("title", model.title.as_deref()),
        ("accTitle", model.acc_title.as_deref()),
        ("accDescr", model.acc_descr.as_deref()),
    ] {
        if let Some(value) = value {
            let mut record = RecordWriter::new(lines)?;
            record.plain(name)?;
            record.plain(": ")?;
            record.quoted(value)?;
            record.finish()?;
        }
    }
    for (index, section) in model.sections.iter().enumerate() {
        lines.admit_node(1)?;
        let key = format!("P{}", index + 1);
        let mut record = RecordWriter::new(lines)?;
        record.plain(&key)?;
        record.plain(" label=")?;
        record.quoted(&section.label)?;
        record.plain(" value=")?;
        record.plain(&ExactPieValue(section.value).to_string())?;
        if !section.value.is_finite() {
            record.plain(&format!(" bits=0x{:016x}", section.value.to_bits()))?;
        }
        record.finish()?;
    }
    lines.details("pie", |details| {
        if model.acc_descr.is_none() {
            details.field_raw("accDescr", "null")?;
        }
        if model.acc_title.is_none() {
            details.field_raw("accTitle", "null")?;
        }
        details.field_source_config(source, false)?;
        details.field_source_title(source, false)?;
        if model.title.is_none() {
            details.field_raw("title", "null")?;
        }
        Ok(())
    })?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::AsciiError;
    use crate::operation::AsciiExecution;
    use crate::{AsciiResourceLimitId, AsciiResourcePolicy, TerminalWidthProfile};
    use merman_model::families::pie::{PieDiagramModel, PieSection};
    use merman_model::{MermaidConfig, OperationControl, OperationPhase};

    fn fixture() -> (PieDiagramModel, MermaidConfig) {
        let model = PieDiagramModel {
            show_data: true,
            title: Some("  exact \"quote\"\nnext  ".into()),
            acc_title: Some("Accessible".into()),
            acc_descr: Some("All values".into()),
            sections: vec![
                PieSection {
                    label: "A".into(),
                    value: 1.0,
                },
                PieSection {
                    label: "A".into(),
                    value: -0.0,
                },
            ],
        };
        let config = MermaidConfig::from_value(serde_json::json!({"pie": {"future": true}}));
        (model, config)
    }

    fn render(
        model: &PieDiagramModel,
        config: &MermaidConfig,
        policy: &AsciiResourcePolicy,
    ) -> Result<String> {
        let source = AsciiSourceContext {
            diagram_type: "pie",
            config,
            semantic_config: config,
            title: Some("Source"),
        };
        let execution = AsciiExecution::for_test(policy);
        let mut lines = SemanticRecordWriter::new(execution, 80, TerminalWidthProfile::Unicode);
        write_if_pie(&AsciiDiagram::Pie(model), source, &mut lines)?;
        Ok(lines.finish().into_text())
    }

    #[test]
    fn complete_pie_records_keep_source_metadata_and_duplicate_order() {
        let (model, config) = fixture();
        let output = render(&model, &config, &AsciiResourcePolicy::default()).unwrap();
        let compact = output.split_whitespace().collect::<String>();
        for value in [
            r#"sourceConfig:{"pie":{"future":true}}"#,
            r#"sourceTitle:"Source""#,
        ] {
            assert!(compact.contains(value), "missing {value}:\n{output}");
        }
        assert!(output.contains(r#"title: "  exact \"quote\"\nnext  ""#));
        let first = output.find("P1 label=\"A\" value=1").unwrap();
        let second = output.find("P2 label=\"A\" value=-0").unwrap();
        assert!(first < second);
    }

    #[test]
    fn complete_pie_record_budget_and_cancellation_remain_terminal() {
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
            diagram_type: "pie",
            config: &config,
            semantic_config: &config,
            title: Some("Source"),
        };
        let mut lines = SemanticRecordWriter::new(execution, 80, TerminalWidthProfile::Unicode);
        assert!(
            matches!(write_if_pie(&AsciiDiagram::Pie(&model), source, &mut lines),
            Err(AsciiError::Cancelled(cancelled)) if cancelled.phase == OperationPhase::Semantic)
        );
    }
}
