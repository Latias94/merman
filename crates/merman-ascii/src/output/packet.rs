//! Complete narrow Packet records, including numeric values JSON cannot represent.

use merman_ascii_core::output::{FallbackContext, FamilyContext, RenderedPrimary};

pub(crate) fn render_primary(
    model: &merman_model::families::packet::PacketDiagramModel,
    ctx: FamilyContext<'_>,
) -> crate::Result<RenderedPrimary> {
    let options = &ctx.policies.options;

    merman_ascii_structured::render_packet_model(
        model,
        options,
        Some(ctx.source.semantic_config),
        &ctx.execution,
    )
}

pub(crate) fn render_fallback(
    model: &merman_model::families::packet::PacketDiagramModel,
    ctx: FallbackContext<'_>,
) -> crate::Result<String> {
    let mut doc = ctx.reading()?;
    if let Some(title) = &model.title {
        doc.title(title)?;
    }
    for block in model.packet.iter().flatten() {
        doc.line(&format!(
            "{}..{} ({} bits)  {}",
            ryu_js::Buffer::new().format(block.start),
            ryu_js::Buffer::new().format(block.end),
            ryu_js::Buffer::new().format(block.bits),
            block.label
        ))?;
    }
    doc.finish()
}

#[cfg(test)]
use super::record::SemanticRecordWriter;
#[cfg(test)]
use super::{AsciiDiagram, Result, flatten_json_value};
#[cfg(test)]
use crate::AsciiSourceContext;

#[cfg(test)]
pub(super) fn write_if_packet(
    model: &AsciiDiagram<'_>,
    source: AsciiSourceContext<'_>,
    lines: &mut SemanticRecordWriter<'_>,
) -> Result<bool> {
    let AsciiDiagram::Packet(model) = model else {
        return Ok(false);
    };
    for (key, value) in [
        ("title", model.title.as_deref()),
        ("accTitle", model.acc_title.as_deref()),
        ("accDescr", model.acc_descr.as_deref()),
    ] {
        if let Some(value) = value {
            lines.push_quoted(&format!("{key}(bytes={})", value.len()), value)?;
        }
    }
    for (row_index, row) in model.packet.iter().enumerate() {
        lines.push(format!("row {}:", row_index + 1))?;
        for (field_index, block) in row.iter().enumerate() {
            lines.push(format!(
                "  field {}: range=[{}..{}] bits={}",
                field_index + 1,
                ryu_js::Buffer::new().format(block.start),
                ryu_js::Buffer::new().format(block.end),
                ryu_js::Buffer::new().format(block.bits),
            ))?;
            lines.push_quoted(
                &format!("  label(bytes={})", block.label.len()),
                &block.label,
            )?;
        }
    }

    let config_value = source.config.as_value();
    if !config_value.is_null() && !config_value.as_object().is_some_and(|map| map.is_empty()) {
        flatten_json_value("sourceConfig", config_value, lines)?;
    }
    if let Some(title) = source.title {
        lines.push_quoted("sourceTitle", title)?;
    }
    Ok(true)
}
