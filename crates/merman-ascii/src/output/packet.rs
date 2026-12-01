//! Complete narrow Packet records, including numeric values JSON cannot represent.

use super::record::SemanticRecordWriter;
use super::{AsciiDiagram, Result, flatten_json_value};
use crate::AsciiSourceContext;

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
