use merman_ascii_core::output::{FallbackContext, FamilyContext, RenderedPrimary};

pub(crate) fn render_primary(
    model: &merman_model::families::c4::C4DiagramModel,
    ctx: FamilyContext<'_>,
) -> crate::Result<RenderedPrimary> {
    let options = &ctx.policies.options;

    let diagram = merman_ascii_graph::render_c4_overview(model, options, ctx.execution)?;
    if let Some(mut text) = diagram {
        if let Some(title) = ctx
            .source
            .title
            .or(model.title.as_deref())
            .filter(|title| !title.is_empty())
        {
            let mut heading = ctx.reading(usize::MAX)?;
            heading.title(title)?;
            let mut prefix = heading.finish()?;
            let resources = ctx
                .execution
                .new_resource_context(merman_model::OperationPhase::Emit);
            if options.color_mode == crate::AsciiColorMode::Html {
                prefix = crate::safe_text::encode_safe_html_document(&prefix, &resources)?;
            }
            let mut output = crate::resource::CheckedOutput::new(&resources);
            output.push_str(&prefix)?;
            output.push_char('\n')?;
            output.push_str(&text)?;
            text = output.finish();
        }
        return Ok(RenderedPrimary::diagrammatic(text));
    }
    let doc = reading(model, ctx, ctx.execution.max_width().unwrap_or(80))?;
    let mut primary = RenderedPrimary::reading(doc)?;
    if options.color_mode == crate::AsciiColorMode::Html {
        let resources = ctx
            .execution
            .new_resource_context(merman_model::OperationPhase::Emit);
        primary.text = crate::safe_text::encode_safe_html_document(&primary.text, &resources)?;
    }
    Ok(primary)
}

pub(crate) fn render_fallback(
    model: &merman_model::families::c4::C4DiagramModel,
    ctx: FallbackContext<'_>,
) -> crate::Result<String> {
    reading(model, ctx.family, ctx.max_width)?.finish()
}

fn reading<'a>(
    model: &merman_model::families::c4::C4DiagramModel,
    ctx: FamilyContext<'a>,
    width: usize,
) -> crate::Result<merman_ascii_core::reading::ReadingDoc<'a>> {
    let mut doc = ctx.reading(width)?;
    if let Some(title) = ctx.source.title.or(model.title.as_deref()) {
        doc.title(title)?;
    }
    let arrow = merman_ascii_core::primitives::Glyphs::new(&ctx.policies.options).solid_arrow;
    fn value(text: &C4Text) -> &str {
        match text {
            C4Text::String(raw) => raw,
            C4Text::Wrapped { text: raw } | C4Text::Value(raw) => raw.as_str().unwrap_or_default(),
        }
    }
    for boundary in &model.boundaries {
        if boundary.alias != "global" {
            doc.line(&format!("{} [{}]", value(&boundary.label), boundary.alias))?;
        }
    }
    for shape in &model.shapes {
        doc.line(&format!(
            "{}: {} [{}]",
            shape.alias,
            value(&shape.label),
            value(&shape.type_c4_shape)
        ))?;
        for field in [&shape.techn, &shape.descr].into_iter().flatten() {
            doc.indented(1, value(field))?;
        }
    }
    for edge in &model.rels {
        let glyph = match edge.rel_type.as_str() {
            "rel_b" => "<-",
            "birel" => "<->",
            _ => arrow,
        };
        doc.line(&format!(
            "{} {glyph} {}: {}",
            edge.from_alias,
            edge.to_alias,
            value(&edge.label)
        ))?;
        for field in [&edge.techn, &edge.descr].into_iter().flatten() {
            doc.indented(1, value(field))?;
        }
    }
    Ok(doc)
}

#[cfg(test)]
use super::AsciiDiagram;
#[cfg(test)]
use super::record::{RecordWriter, SemanticRecordWriter, write_plain_record};
#[cfg(test)]
use super::{AsciiError, Result};
#[cfg(test)]
use crate::AsciiSourceContext;
#[cfg(test)]
use crate::resource::{AsciiResourceLimitId, ResourceContext};
#[cfg(test)]
use merman_model::families::c4::C4DiagramModel;
use merman_model::families::c4::C4Text;
#[cfg(test)]
use serde_json::Value;
#[cfg(test)]
use std::collections::HashMap;

#[derive(Default)]
#[cfg(test)]
struct AliasKeys {
    shapes: Vec<usize>,
    boundaries: Vec<usize>,
}

#[cfg(test)]
struct Identities<'a> {
    by_alias: HashMap<&'a str, AliasKeys>,
    resources: ResourceContext,
}

#[cfg(test)]
pub(super) fn write_if_c4(
    model: &AsciiDiagram<'_>,
    source: AsciiSourceContext<'_>,
    lines: &mut SemanticRecordWriter<'_>,
) -> Result<bool> {
    let AsciiDiagram::C4(model) = model else {
        return Ok(false);
    };
    lines.admit_node(0)?;
    let identities = Identities::new(model, lines)?;

    let known_view = merman_ascii_graph::c4_view_name(&model.c4_type);
    if let Some(view) = known_view {
        let mut record = RecordWriter::new(lines)?;
        record.plain("C4 view=")?;
        record.quoted(view)?;
        record.finish()?;
    }
    write_plain_record(
        "Keys: S shapes; B boundaries (including global); E relationships. Each collection keeps source order. Relationship endpoints use literal aliases; shapes precede boundaries.",
        lines,
    )?;
    write_plain_record(
        "Relationships name authored source then target. rel_b has a source head; birel has both heads; other known relations have a target head. Dynamic render numbers follow final relationship order.",
        lines,
    )?;

    for (index, shape) in model.shapes.iter().enumerate() {
        lines.admit_node(1)?;
        let key = format!("S{}", index + 1);
        let mut record = RecordWriter::new(lines)?;
        record.plain(&format!("{key} [shape] alias="))?;
        record.quoted(&shape.alias)?;
        write_parent(&shape.parent_boundary, &identities, &mut record)?;
        record.finish()?;
        let type_c4_emitted = write_c4_text(&key, "typeC4Shape", &shape.type_c4_shape, lines)?;
        let label_emitted = write_c4_text(&key, "label", &shape.label, lines)?;
        let ty_emitted = match shape.ty.as_ref() {
            Some(value) => write_c4_text(&key, "type", value, lines)?,
            None => true,
        };
        let techn_emitted = match shape.techn.as_ref() {
            Some(value) => write_c4_text(&key, "techn", value, lines)?,
            None => true,
        };
        let descr_emitted = match shape.descr.as_ref() {
            Some(value) => write_c4_text(&key, "descr", value, lines)?,
            None => true,
        };
        lines.details(&key, |details| {
            details.field_opt_str_some("bgColor", shape.bg_color.as_deref())?;
            details.field_opt_str_some("borderColor", shape.border_color.as_deref())?;
            if !descr_emitted {
                details.field_json_some("descr", shape.descr.as_ref())?;
            }
            details.field_opt_str_some("fontColor", shape.font_color.as_deref())?;
            if !label_emitted {
                details.field_json("label", &shape.label)?;
            }
            details.field_json_some("legendSprite", shape.legend_sprite.as_ref())?;
            details.field_json_some("legendText", shape.legend_text.as_ref())?;
            details.field_json_some("link", shape.link.as_ref())?;
            details.field_json_some("shadowing", shape.shadowing.as_ref())?;
            details.field_json_some("shape", shape.shape.as_ref())?;
            details.field_json_some("sprite", shape.sprite.as_ref())?;
            details.field_json_some("tags", shape.tags.as_ref())?;
            if !techn_emitted {
                details.field_json_some("techn", shape.techn.as_ref())?;
            }
            if !ty_emitted {
                details.field_json_some("type", shape.ty.as_ref())?;
            }
            if !type_c4_emitted {
                details.field_json("typeC4Shape", &shape.type_c4_shape)?;
            }
            details.field_bool("wrap", shape.wrap)
        })?;
        identities.disclose_overlap(&shape.alias, 'S', index + 1, lines)?;
    }

    for (index, boundary) in model.boundaries.iter().enumerate() {
        lines.admit_node(1)?;
        let key = format!("B{}", index + 1);
        let mut record = RecordWriter::new(lines)?;
        record.plain(&format!("{key} [boundary] alias="))?;
        record.quoted(&boundary.alias)?;
        write_parent(&boundary.parent_boundary, &identities, &mut record)?;
        record.finish()?;
        let label_emitted = write_c4_text(&key, "label", &boundary.label, lines)?;
        let ty_emitted = match boundary.ty.as_ref() {
            Some(value) => write_c4_text(&key, "type", value, lines)?,
            None => true,
        };
        let techn_emitted = match boundary.techn.as_ref() {
            Some(value) => write_value_text(&key, "techn", value, lines)?,
            None => true,
        };
        let descr_emitted = match boundary.descr.as_ref() {
            Some(value) => write_c4_text(&key, "descr", value, lines)?,
            None => true,
        };
        lines.details(&key, |details| {
            details.field_opt_str_some("bgColor", boundary.bg_color.as_deref())?;
            details.field_opt_str_some("borderColor", boundary.border_color.as_deref())?;
            if !descr_emitted {
                details.field_json_some("descr", boundary.descr.as_ref())?;
            }
            details.field_opt_str_some("fontColor", boundary.font_color.as_deref())?;
            if !label_emitted {
                details.field_json("label", &boundary.label)?;
            }
            details.field_json_some("legendSprite", boundary.legend_sprite.as_ref())?;
            details.field_json_some("legendText", boundary.legend_text.as_ref())?;
            details.field_json_some("link", boundary.link.as_ref())?;
            details.field_opt_str_some("nodeType", boundary.node_type.as_deref())?;
            details.field_json_some("shadowing", boundary.shadowing.as_ref())?;
            details.field_json_some("shape", boundary.shape.as_ref())?;
            details.field_json_some("sprite", boundary.sprite.as_ref())?;
            details.field_json_some("tags", boundary.tags.as_ref())?;
            if !techn_emitted {
                details.field_json_some("techn", boundary.techn.as_ref())?;
            }
            if !ty_emitted {
                details.field_json_some("type", boundary.ty.as_ref())?;
            }
            details.field_opt_bool_some("wrap", boundary.wrap)
        })?;
        identities.disclose_overlap(&boundary.alias, 'B', index + 1, lines)?;
    }

    for (index, relation) in model.rels.iter().enumerate() {
        lines.admit_node(1)?;
        let key = format!("E{}", index + 1);
        let mut record = RecordWriter::new(lines)?;
        record.plain(&format!("{key} [relationship] type="))?;
        record.quoted(&relation.rel_type)?;
        record.plain(" source=")?;
        identities.reference(&relation.from_alias, false, &mut record)?;
        record.plain(" target=")?;
        identities.reference(&relation.to_alias, false, &mut record)?;
        record.plain(" heads=")?;
        record.plain(match relation.rel_type.as_str() {
            "rel_b" => "source",
            "birel" => "both",
            "rel" | "rel_u" | "rel_d" | "rel_l" | "rel_r" => "target",
            _ => "unspecified",
        })?;
        if model.c4_type == "C4Dynamic" {
            record.plain(&format!(" render-number={}", index + 1))?;
        }
        record.finish()?;
        let label_emitted = write_c4_text(&key, "label", &relation.label, lines)?;
        let techn_emitted = match relation.techn.as_ref() {
            Some(value) => write_c4_text(&key, "techn", value, lines)?,
            None => true,
        };
        let descr_emitted = match relation.descr.as_ref() {
            Some(value) => write_c4_text(&key, "descr", value, lines)?,
            None => true,
        };
        lines.details(&key, |details| {
            if !descr_emitted {
                details.field_json_some("descr", relation.descr.as_ref())?;
            }
            if !label_emitted {
                details.field_json("label", &relation.label)?;
            }
            details.field_opt_str_some("lineColor", relation.line_color.as_deref())?;
            details.field_json_some("link", relation.link.as_ref())?;
            details.field_json_some("offsetX", relation.offset_x.as_ref())?;
            details.field_json_some("offsetY", relation.offset_y.as_ref())?;
            details.field_json_some("sprite", relation.sprite.as_ref())?;
            details.field_json_some("tags", relation.tags.as_ref())?;
            if !techn_emitted {
                details.field_json_some("techn", relation.techn.as_ref())?;
            }
            details.field_opt_str_some("textColor", relation.text_color.as_deref())?;
            details.field_bool("wrap", relation.wrap)
        })?;
    }

    lines.details("c4", |details| {
        details.field_opt_str("accDescr", model.acc_descr.as_deref())?;
        details.field_opt_str("accTitle", model.acc_title.as_deref())?;
        if known_view.is_none() {
            details.field_str("c4Type", &model.c4_type)?;
        }
        details.field_json("layout", &model.layout)?;
        details.field_source_config(source, false)?;
        details.field_source_title(source, false)?;
        details.field_opt_str("title", model.title.as_deref())?;
        details.field_str("type", source.diagram_type)?;
        details.field_bool("wrap", model.wrap)
    })?;
    Ok(true)
}

#[cfg(test)]
fn write_parent(
    alias: &str,
    identities: &Identities<'_>,
    record: &mut RecordWriter<'_, '_>,
) -> Result<()> {
    record.plain(" parentBoundary=")?;
    if alias.is_empty() {
        record.plain("[] (root) alias=")?;
        record.quoted(alias)
    } else {
        identities.reference(alias, true, record)
    }
}

#[cfg(test)]
fn extract_ordinary_text_from_value(value: &Value) -> Option<(&str, bool)> {
    match value {
        Value::String(text) => Some((text.as_str(), false)),
        Value::Object(map) if map.len() == 1 => map
            .get("text")
            .and_then(Value::as_str)
            .map(|text| (text, true)),
        _ => None,
    }
}

#[cfg(test)]
fn write_c4_text(
    key: &str,
    name: &str,
    value: &C4Text,
    lines: &mut SemanticRecordWriter<'_>,
) -> Result<bool> {
    let extracted = match value {
        C4Text::String(text) => Some((text.as_str(), false)),
        C4Text::Wrapped {
            text: Value::String(text),
        } => Some((text.as_str(), true)),
        C4Text::Value(inner) => extract_ordinary_text_from_value(inner),
        C4Text::Wrapped { .. } => None,
    };
    let Some((text, wrapped)) = extracted else {
        return Ok(false);
    };
    write_text_record(key, name, text, wrapped, lines)?;
    Ok(true)
}

#[cfg(test)]
fn write_value_text(
    key: &str,
    name: &str,
    value: &Value,
    lines: &mut SemanticRecordWriter<'_>,
) -> Result<bool> {
    let Some((text, wrapped)) = extract_ordinary_text_from_value(value) else {
        return Ok(false);
    };
    write_text_record(key, name, text, wrapped, lines)?;
    Ok(true)
}

#[cfg(test)]
fn write_text_record(
    key: &str,
    name: &str,
    text: &str,
    wrapped: bool,
    lines: &mut SemanticRecordWriter<'_>,
) -> Result<()> {
    let mut record = RecordWriter::new(lines)?;
    record.plain(&format!("{key} {name}="))?;
    if wrapped {
        record.plain("{text:")?;
    }
    record.quoted(text)?;
    if wrapped {
        record.plain("}")?;
    }
    record.finish()
}

#[cfg(test)]
impl<'a> Identities<'a> {
    fn new(model: &'a C4DiagramModel, lines: &SemanticRecordWriter<'_>) -> Result<Self> {
        let resources = lines.semantic_resources.clone();
        let count = resources.checked_work_add(model.shapes.len(), model.boundaries.len())?;
        resources.charge_layout_work(count)?;
        resources.check(AsciiResourceLimitId::MaxDocumentCells, count)?;
        resources.check(AsciiResourceLimitId::MaxOutputBytes, count)?;
        let mut by_alias: HashMap<&str, AliasKeys> = HashMap::new();
        by_alias
            .try_reserve(count)
            .map_err(|_| allocation_failed())?;
        for (prefix, index, alias) in model
            .shapes
            .iter()
            .enumerate()
            .map(|(index, shape)| ('S', index, shape.alias.as_str()))
            .chain(
                model
                    .boundaries
                    .iter()
                    .enumerate()
                    .map(|(index, boundary)| ('B', index, boundary.alias.as_str())),
            )
        {
            resources.charge_layout_work(alias.len().max(1))?;
            let keys = by_alias.entry(alias).or_default();
            let keys = if prefix == 'S' {
                &mut keys.shapes
            } else {
                &mut keys.boundaries
            };
            keys.try_reserve(1).map_err(|_| allocation_failed())?;
            keys.push(index + 1);
        }
        Ok(Self {
            by_alias,
            resources,
        })
    }

    fn reference(
        &self,
        alias: &str,
        only_boundaries: bool,
        record: &mut RecordWriter<'_, '_>,
    ) -> Result<()> {
        self.resources.charge_layout_work(alias.len().max(1))?;
        let identity = self.by_alias.get(alias);
        let shapes = identity.map_or(&[][..], |keys| keys.shapes.as_slice());
        let boundaries = identity.map_or(&[][..], |keys| keys.boundaries.as_slice());
        let use_shapes = !only_boundaries && !shapes.is_empty();
        let (prefix, keys) = if use_shapes {
            ('S', shapes)
        } else {
            ('B', boundaries)
        };
        self.write_keys(prefix, keys, record)?;
        if keys.is_empty() {
            record.plain(" (unresolved)")?;
        } else if keys.len() > 1 {
            record.plain(" (ambiguous)")?;
        }
        record.plain(" alias=")?;
        record.quoted(alias)?;
        if use_shapes && !boundaries.is_empty() {
            record.plain(" shadowed-boundaries=")?;
            self.write_keys('B', boundaries, record)?;
        }
        Ok(())
    }

    fn write_keys(
        &self,
        prefix: char,
        keys: &[usize],
        record: &mut RecordWriter<'_, '_>,
    ) -> Result<()> {
        self.resources.charge_layout_work(keys.len())?;
        record.plain("[")?;
        for (position, number) in keys.iter().enumerate() {
            if position > 0 {
                record.plain(",")?;
            }
            record.plain(&format!("{prefix}{number}"))?;
        }
        record.plain("]")
    }

    fn disclose_overlap(
        &self,
        alias: &str,
        prefix: char,
        number: usize,
        lines: &mut SemanticRecordWriter<'_>,
    ) -> Result<()> {
        self.resources.charge_layout_work(alias.len().max(1))?;
        let Some(keys) = self.by_alias.get(alias) else {
            return Ok(());
        };
        let first = keys
            .shapes
            .first()
            .map(|&number| ('S', number))
            .or_else(|| keys.boundaries.first().map(|&number| ('B', number)));
        let overlap = !keys.shapes.is_empty() && !keys.boundaries.is_empty();
        let duplicate = keys.shapes.len() > 1 || keys.boundaries.len() > 1;
        if first != Some((prefix, number)) || !(overlap || duplicate) {
            return Ok(());
        }
        let mut record = RecordWriter::new(lines)?;
        record.plain(&format!("{prefix}{number} identity diagnostic: "))?;
        if duplicate {
            record.plain("duplicate alias within a collection; ")?;
        }
        if overlap {
            record.plain("shape lookup precedes boundary lookup; ")?;
        }
        record.plain("shapes=")?;
        self.write_keys('S', &keys.shapes, &mut record)?;
        record.plain(" boundaries=")?;
        self.write_keys('B', &keys.boundaries, &mut record)?;
        record.plain(" alias=")?;
        record.quoted(alias)?;
        record.finish()
    }
}

#[cfg(test)]
fn allocation_failed() -> AsciiError {
    AsciiError::allocation_failed("ascii_semantic_fallback")
}
