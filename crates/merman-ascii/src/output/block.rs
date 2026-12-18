//! Complete Block reading records without recursive subtree or per-field flattening.

use merman_ascii_core::output::{FallbackContext, FamilyContext, RenderedPrimary};

pub(crate) fn render_primary(
    model: &merman_model::families::block::BlockDiagramModel,
    ctx: FamilyContext<'_>,
) -> crate::Result<RenderedPrimary> {
    let options = &ctx.policies.options;

    merman_ascii_graph::render_block_diagram_with_execution(model, options, ctx.execution)
        .map(RenderedPrimary::diagrammatic)
}

pub(crate) fn render_fallback(
    model: &merman_model::families::block::BlockDiagramModel,
    ctx: FallbackContext<'_>,
) -> crate::Result<String> {
    let mut doc = ctx.reading()?;
    let arrow =
        merman_ascii_core::primitives::Glyphs::new(&ctx.family.policies.options).solid_arrow;
    for (index, node) in model.blocks_flat.iter().enumerate() {
        if Some(index) != model.root && node.block_type != "space" {
            doc.line(&format!("{} {}", node.id, node.label))?;
        }
    }
    for edge in &model.edges {
        doc.line(&format!(
            "{} {arrow} {} {}",
            edge.start, edge.end, edge.label
        ))?;
    }
    doc.finish()
}

#[cfg(test)]
use super::AsciiDiagram;
#[cfg(test)]
use super::Result;
#[cfg(test)]
use super::record::{RecordWriter, SemanticRecordWriter, write_plain_record};
#[cfg(test)]
use crate::AsciiSourceContext;
#[cfg(test)]
use serde::Serialize;

#[derive(Serialize)]
#[serde(transparent)]
#[cfg(test)]
struct OptionalJsNumber(#[serde(with = "merman_model::number::serde_optional_number")] Option<f64>);

#[cfg(test)]
pub(super) fn write_if_block(
    model: &AsciiDiagram<'_>,
    source: AsciiSourceContext<'_>,
    lines: &mut SemanticRecordWriter<'_>,
) -> Result<bool> {
    let AsciiDiagram::Block(model) = model else {
        return Ok(false);
    };
    write_plain_record(
        "Keys: B flat records (zero-based); E authored edges. Child order is authored; edge endpoints name IDs. null columns and -1 mean auto; null span means 1. Spacer width is already expanded.",
        lines,
    )?;
    write_plain_record(
        &model.root.map_or_else(
            || "root: null".to_string(),
            |index| format!("root: B{index}"),
        ),
        lines,
    )?;
    for (index, node) in model.blocks_flat.iter().enumerate() {
        lines.admit_node(0)?;
        let key = format!("B{index}");
        let mut record = RecordWriter::new(lines)?;
        record.plain(&key)?;
        record.plain(" id=")?;
        record.quoted(&node.id)?;
        record.plain(" type=")?;
        record.quoted(&node.block_type)?;
        record.plain(" label=")?;
        record.quoted(&node.label)?;
        record.plain(" columns=")?;
        record.json_value(&OptionalJsNumber(node.columns))?;
        record.plain(" span=")?;
        record.json_value(&OptionalJsNumber(node.width_in_columns))?;
        record.plain(" spacer-count=")?;
        record.json_value(&OptionalJsNumber(node.width))?;
        record.plain(" children=[")?;
        for (position, child) in node.children.iter().enumerate() {
            if position > 0 {
                record.plain(",")?;
            }
            record.plain(&format!("B{child}"))?;
        }
        record.plain("] classes=")?;
        record.json_str_slice(&node.classes)?;
        record.plain(" styles=")?;
        record.json_str_slice(&node.styles)?;
        record.plain(" directions=")?;
        record.json_str_slice(&node.directions)?;
        record.finish()?;
    }
    for (index, edge) in model.edges.iter().enumerate() {
        lines.admit_node(0)?;
        let key = format!("E{index}");
        let mut record = RecordWriter::new(lines)?;
        record.plain(&key)?;
        for (name, value) in [
            ("id", &edge.id),
            ("start", &edge.start),
            ("end", &edge.end),
            ("label", &edge.label),
        ] {
            record.plain(&format!(" {name}="))?;
            record.quoted(value)?;
        }
        record.plain(" start-marker=")?;
        match edge.arrow_type_start.as_deref() {
            Some(value) => record.json_str(value)?,
            None => record.plain("null")?,
        }
        record.plain(" end-marker=")?;
        match edge.arrow_type_end.as_deref() {
            Some(value) => record.json_str(value)?,
            None => record.plain("null")?,
        }
        record.plain(" thickness=")?;
        record.json_str(edge.thickness.as_str())?;
        record.plain(" pattern=")?;
        record.json_str(edge.pattern.as_str())?;
        record.finish()?;
    }
    for (index, (name, def)) in model.class_defs.iter().enumerate() {
        let key = format!("C{index}");
        let mut record = RecordWriter::new(lines)?;
        record.plain(&key)?;
        record.plain(" class=")?;
        record.quoted(name)?;
        record.plain(" definition=")?;
        record.json_value(def)?;
        record.finish()?;
    }
    for (index, warning) in model.warning_facts.iter().enumerate() {
        let mut record = RecordWriter::new(lines)?;
        record.plain(&format!("W{index} warning="))?;
        record.json_value(warning)?;
        record.finish()?;
    }
    lines.details("source", |details| {
        details.field_source_config(source, false)?;
        details.field_source_title(source, false)?;
        details.field_str("type", source.diagram_type)
    })?;
    Ok(true)
}
