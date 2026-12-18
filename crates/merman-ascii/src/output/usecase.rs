//! Complete, keyed Usecase reading records directly over the borrowed typed model.

use merman_ascii_core::output::{FallbackContext, FamilyContext, RenderedPrimary};

pub(crate) fn render_primary(
    model: &merman_model::families::usecase::UsecaseDiagramModel,
    ctx: FamilyContext<'_>,
) -> crate::Result<RenderedPrimary> {
    let options = &ctx.policies.options;

    merman_ascii_graph::render_usecase_diagram_with_execution(
        model,
        options,
        ctx.policies.layout.usecase,
        ctx.execution,
    )
    .map(RenderedPrimary::diagrammatic)
}

pub(crate) fn render_fallback(
    model: &merman_model::families::usecase::UsecaseDiagramModel,
    ctx: FallbackContext<'_>,
) -> crate::Result<String> {
    let mut doc = ctx.reading()?;
    if let Some(title) = model.title.as_deref().or(ctx.family.source.title) {
        doc.title(title)?;
    }
    let resources = ctx
        .family
        .execution
        .new_resource_context(merman_model::OperationPhase::Semantic);
    let arrow =
        merman_ascii_core::primitives::Glyphs::new(&ctx.family.policies.options).solid_arrow;
    for boundary in &model.boundaries {
        doc.line(&boundary.label)?;
        for member in &boundary.members {
            doc.indented(1, member)?;
        }
    }
    for node in &model.nodes {
        doc.line(&format!("{}: {}", node.id, node.label))?;
    }
    for table in &model.json_nodes {
        doc.line(&table.id)?;
        let mut pending = vec![(String::new(), &table.value, 1usize)];
        while let Some((key, value, depth)) = pending.pop() {
            resources.check_nesting_depth(depth)?;
            resources.charge_layout_work(key.len() + 1)?;
            match value {
                serde_json::Value::Object(entries) if !entries.is_empty() => {
                    if !key.is_empty() {
                        doc.indented(depth, &key)?;
                    }
                    resources.charge_layout_work(entries.len())?;
                    for (name, child) in entries.iter().rev() {
                        resources.charge_layout_work(name.len())?;
                        let name = table
                            .display_string(name)
                            .unwrap_or_else(|_| name.as_str().into());
                        pending.push((name.into_owned(), child, depth + 1));
                    }
                }
                serde_json::Value::Array(items) if !items.is_empty() => {
                    if !key.is_empty() {
                        doc.indented(depth, &key)?;
                    }
                    resources.charge_layout_work(items.len())?;
                    pending.extend(
                        items
                            .iter()
                            .enumerate()
                            .rev()
                            .map(|(index, child)| (format!("[{index}]"), child, depth + 1)),
                    );
                }
                _ => doc.property(depth, if key.is_empty() { "$" } else { &key }, value)?,
            }
        }
    }
    for edge in &model.relationships {
        let kind = match edge.relationship_type {
            UsecaseRelationshipType::Include => "<<include>>",
            UsecaseRelationshipType::Extend => "<<extend>>",
            UsecaseRelationshipType::Generalization => "generalization",
            UsecaseRelationshipType::Association => "",
        };
        doc.line(&format!("{} {kind} {arrow} {}", edge.source, edge.target))?;
        if let Some(label) = &edge.label {
            doc.indented(1, label)?;
        }
    }
    for note in &model.notes {
        doc.line(&format!("{}: {}", note.target, note.label))?;
    }
    doc.finish()
}

#[cfg(test)]
use super::AsciiDiagram;
#[cfg(test)]
use super::record::{
    RecordPart, RecordWriter, SemanticRecordWriter, write_plain_record, write_record,
};
#[cfg(test)]
use super::{AsciiError, Result};
#[cfg(test)]
use crate::AsciiSourceContext;
use merman_model::families::usecase::UsecaseRelationshipType;
#[cfg(test)]
use merman_model::families::usecase::{UsecaseArrowType, UsecaseNodeKind};
#[cfg(test)]
use std::collections::HashMap;

#[cfg(test)]
pub(super) fn write_if_usecase(
    model: &AsciiDiagram<'_>,
    source: AsciiSourceContext<'_>,
    lines: &mut SemanticRecordWriter<'_>,
) -> Result<bool> {
    let AsciiDiagram::Usecase(model) = model else {
        return Ok(false);
    };
    lines.admit_node(0)?;

    let mut entity_keys = HashMap::new();
    let mut boundary_keys = HashMap::new();
    let entity_count = lines
        .semantic_resources
        .checked_work_add(model.nodes.len(), model.json_nodes.len())?;
    lines.semantic_resources.charge_layout_work(
        lines
            .semantic_resources
            .checked_work_add(entity_count, model.boundaries.len())?,
    )?;
    entity_keys
        .try_reserve(entity_count)
        .map_err(|_| allocation_failed())?;
    boundary_keys
        .try_reserve(model.boundaries.len())
        .map_err(|_| allocation_failed())?;
    for (index, id) in model
        .nodes
        .iter()
        .map(|node| node.id.as_str())
        .chain(model.json_nodes.iter().map(|node| node.id.as_str()))
        .enumerate()
    {
        lines
            .semantic_resources
            .charge_layout_work(id.len().max(1))?;
        if entity_keys.insert(id, index + 1).is_some() {
            return Err(invalid_projection());
        }
    }
    for (index, boundary) in model.boundaries.iter().enumerate() {
        lines
            .semantic_resources
            .charge_layout_work(boundary.id.len().max(1))?;
        if boundary_keys
            .insert(boundary.id.as_str(), index + 1)
            .is_some()
        {
            return Err(invalid_projection());
        }
    }

    write_record(
        &[
            RecordPart::Plain("direction: "),
            RecordPart::Quoted(&model.direction),
        ],
        lines,
    )?;
    write_plain_record(
        "Keys: N nodes; G boundaries; E relationships (written source, then target); T notes.",
        lines,
    )?;

    for (index, node) in model.nodes.iter().enumerate() {
        lines.admit_node(1)?;
        let key = format!("N{}", index + 1);
        let role = match node.kind {
            UsecaseNodeKind::Actor => "actor",
            UsecaseNodeKind::UseCaseEllipse => "use-case ellipse",
            UsecaseNodeKind::UseCaseRect => "use-case rectangle",
        };
        write_record(
            &[
                RecordPart::Plain(&format!("{key} [{role}] id=")),
                RecordPart::Quoted(&node.id),
                RecordPart::Plain(" label="),
                RecordPart::Quoted(&node.label),
            ],
            lines,
        )?;
        if let Some(parent) = node.parent_id.as_deref() {
            let parent = boundary_keys.get(parent).ok_or_else(invalid_projection)?;
            write_plain_record(&format!("{key} parent: G{parent}"), lines)?;
        }
        lines.details(&key, |details| {
            details.field_json("actorType", &node.actor_type)?;
            details.field_bool("business", node.business)?;
            details.field_str_slice("classes", &node.classes)?;
            details.field_opt_str("icon", node.icon.as_deref())?;
            details.field_json("labelType", &node.label_type)?;
            details.field_opt_str("parentId", node.parent_id.as_deref())?;
            details.field_opt_str("stereotype", node.stereotype.as_deref())?;
            details.field_str_slice("styles", &node.styles)
        })?;
    }

    for (index, node) in model.json_nodes.iter().enumerate() {
        lines.admit_node(1)?;
        let key = format!("N{}", model.nodes.len() + index + 1);
        write_record(
            &[
                RecordPart::Plain(&format!("{key} [JSON table] id=")),
                RecordPart::Quoted(&node.id),
            ],
            lines,
        )?;
        lines.details(&key, |details| {
            details.field_str_slice("classes", &node.classes)?;
            if !node.non_finite_numbers.is_empty() {
                details.field_json("nonFiniteNumbers", &node.non_finite_numbers)?;
            }
            details.field_json("propertyOrder", &node.property_order)?;
            details.field_json_some("stringEncoding", node.string_encoding.as_ref())?;
            details.field_str_slice("styles", &node.styles)?;
            details.field_json("value", &node.value)
        })?;
    }

    for (index, boundary) in model.boundaries.iter().enumerate() {
        lines.admit_node(1)?;
        let key = format!("G{}", index + 1);
        write_record(
            &[
                RecordPart::Plain(&format!(
                    "{key} [{}] id=",
                    if boundary.package {
                        "package"
                    } else {
                        "boundary"
                    }
                )),
                RecordPart::Quoted(&boundary.id),
                RecordPart::Plain(" label="),
                RecordPart::Quoted(&boundary.label),
            ],
            lines,
        )?;
        let mut record = RecordWriter::new(lines)?;
        record.plain(&format!("{key} members: ["))?;
        for (member_index, member) in boundary.members.iter().enumerate() {
            if member_index > 0 {
                record.plain(", ")?;
            }
            let member = entity_keys
                .get(member.as_str())
                .ok_or_else(invalid_projection)?;
            record.plain(&format!("N{member}"))?;
        }
        record.plain("]")?;
        record.finish()?;
        lines.details(&key, |details| {
            details.field_str_slice("classes", &boundary.classes)?;
            details.field_json("labelType", &boundary.label_type)?;
            details.field_str_slice("members", &boundary.members)?;
            details.field_bool("package", boundary.package)?;
            details.field_str_slice("styles", &boundary.styles)
        })?;
    }

    for (index, relationship) in model.relationships.iter().enumerate() {
        lines.admit_node(1)?;
        let key = format!("E{}", index + 1);
        let source_key = entity_keys
            .get(relationship.source.as_str())
            .ok_or_else(invalid_projection)?;
        let target_key = entity_keys
            .get(relationship.target.as_str())
            .ok_or_else(invalid_projection)?;
        let kind = match relationship.relationship_type {
            UsecaseRelationshipType::Association => "association",
            UsecaseRelationshipType::Include => "include",
            UsecaseRelationshipType::Extend => "extend",
            UsecaseRelationshipType::Generalization => "generalization",
        };
        let (start, end) = marker_names(relationship.arrow_type);
        write_record(
            &[
                RecordPart::Plain(&format!(
                    "{key}: N{source_key} [{start}] --{} {kind}-- N{target_key} [{end}]; id=",
                    if relationship.dotted {
                        "dotted"
                    } else {
                        "solid"
                    }
                )),
                RecordPart::Quoted(&relationship.id),
            ],
            lines,
        )?;
        if let Some(label) = relationship.label.as_deref() {
            write_record(
                &[
                    RecordPart::Plain(&format!("{key} label: ")),
                    RecordPart::Quoted(label),
                ],
                lines,
            )?;
        }
        lines.details(&key, |details| {
            details.field_bool("animate", relationship.animate)?;
            details.field_json("animation", &relationship.animation)?;
            details.field_int("arrowType", u8::from(relationship.arrow_type))?;
            details.field_str_slice("classes", &relationship.classes)?;
            details.field_bool("dotted", relationship.dotted)?;
            details.field_bool("explicitId", relationship.explicit_id)?;
            if relationship.label.is_none() {
                details.field_raw("label", "null")?;
            }
            details.field_json("labelType", &relationship.label_type)?;
            details.field_int("minlen", relationship.minlen)?;
            details.field_json("relationshipType", &relationship.relationship_type)?;
            details.field_str_slice("styles", &relationship.styles)
        })?;
    }

    for (index, note) in model.notes.iter().enumerate() {
        lines.admit_node(1)?;
        let key = format!("T{}", index + 1);
        let target = entity_keys
            .get(note.target.as_str())
            .ok_or_else(invalid_projection)?;
        write_record(
            &[
                RecordPart::Plain(&format!("{key} note for N{target}; id=")),
                RecordPart::Quoted(&note.id),
                RecordPart::Plain(" label="),
                RecordPart::Quoted(&note.label),
            ],
            lines,
        )?;
        lines.details(&key, |details| {
            details.field_json("labelType", &note.label_type)
        })?;
    }

    lines.details("usecase", |details| {
        details.field_opt_str("acc_description", model.acc_description.as_deref())?;
        details.field_opt_str("acc_title", model.acc_title.as_deref())?;
        details.field_json("class_defs", &model.class_defs)?;
        if model.json_nodes.is_empty() {
            details.field_raw("json_nodes", "[]")?;
        }
        details.field_source_config(source, false)?;
        details.field_source_title(source, false)?;
        details.field_opt_str("title", model.title.as_deref())?;
        details.field_str("type", source.diagram_type)
    })?;
    Ok(true)
}

#[cfg(test)]
fn marker_names(arrow: UsecaseArrowType) -> (&'static str, &'static str) {
    match arrow {
        UsecaseArrowType::Point => ("open", "point"),
        UsecaseArrowType::ReversedPoint => ("point", "open"),
        UsecaseArrowType::Line => ("open", "open"),
        UsecaseArrowType::Circle => ("open", "circle"),
        UsecaseArrowType::Cross => ("open", "cross"),
        UsecaseArrowType::ReversedCircle => ("circle", "open"),
        UsecaseArrowType::ReversedCross => ("cross", "open"),
    }
}

#[cfg(test)]
fn invalid_projection() -> AsciiError {
    AsciiError::UnsupportedFeature {
        diagram_type: "usecase",
        feature: "invalid serialized semantic projection",
    }
}

#[cfg(test)]
fn allocation_failed() -> AsciiError {
    AsciiError::allocation_failed("ascii_semantic_fallback")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation::AsciiExecution;
    use crate::{AsciiResourcePolicy, TerminalWidthProfile};
    use merman_model::MermaidConfig;
    use merman_model::families::usecase::UsecaseDiagramModel;

    const MODEL: &[u8] = br#"{
        "direction":"LR",
        "nodes":[{
            "id":"Owner","label":"Owner","labelType":"text","kind":"actor",
            "actorType":"normal","icon":null,"parentId":null,"business":false,
            "stereotype":null,"classes":[],"styles":[]
        }],
        "boundaries":[{
            "id":"System","label":"System","labelType":"text",
            "members":["Data\"quoted","Owner","Other"],"package":false,
            "classes":[],"styles":[]
        }],
        "relationships":[{
            "id":"edge","explicitId":false,"source":"Owner","target":"Data\"quoted",
            "relationshipType":"association","arrowType":0,"label":null,"labelType":null,
            "dotted":false,"minlen":1,"classes":[],"styles":[],"animate":false,"animation":null
        },{
            "id":"back","explicitId":false,"source":"Other","target":"Owner",
            "relationshipType":"association","arrowType":0,"label":null,"labelType":null,
            "dotted":false,"minlen":1,"classes":[],"styles":[],"animate":false,"animation":null
        }],
        "notes":[{"id":"note","target":"Other","label":"Details","labelType":"text"}],
        "json_nodes":[{
            "id":"Data\"quoted",
            "value":{"\"z\"":"\"\\ud800\"","\"a\"":null},
            "stringEncoding":"json-utf16",
            "propertyOrder":{"":["\"z\"","\"a\""]},
            "nonFiniteNumbers":{"/\"a\"":"positive"},
            "classes":["payload"],"styles":["fill:red"]
        },{
            "id":"Other","value":[],"propertyOrder":{},"classes":[],"styles":[]
        }],
        "class_defs":[],"title":null,"acc_title":null,"acc_description":null
    }"#;

    fn render(model: &UsecaseDiagramModel, width: usize) -> Result<String> {
        let config = MermaidConfig::empty_object();
        let source = AsciiSourceContext {
            diagram_type: "usecase",
            config: &config,
            semantic_config: &config,
            title: None,
        };
        let policy = AsciiResourcePolicy::unbounded();
        let execution = AsciiExecution::for_test(&policy);
        let mut lines = SemanticRecordWriter::new(execution, width, TerminalWidthProfile::Unicode);
        assert!(write_if_usecase(
            &AsciiDiagram::Usecase(model),
            source,
            &mut lines
        )?);
        Ok(lines.finish().into_text())
    }

    #[test]
    fn json_table_keys_resolve_references_and_preserve_lossless_details_at_any_width() {
        let model = serde_json::from_slice(MODEL).unwrap();
        for width in [24, 4096] {
            let text = render(&model, width).unwrap();
            assert!(text.lines().all(|line| line.len() <= width), "{text}");
            let collapsed = text.split_whitespace().collect::<String>();
            for expected in [
                r#"N1[actor]id="Owner""#,
                r#"N2[JSONtable]id="Data\"quoted""#,
                r#"N3[JSONtable]id="Other""#,
                "G1members:[N2,N1,N3]",
                "E1:N1[open]--solidassociation--N2[point]",
                "E2:N3[open]--solidassociation--N1[point]",
                "T1noteforN3",
                r#"value:{"\"a\"":null,"\"z\"":"\"\\ud800\""}"#,
                r#"stringEncoding:"json-utf16""#,
                r#"propertyOrder:{"":["\"z\"","\"a\""]}"#,
                r#"nonFiniteNumbers:{"/\"a\"":"positive"}"#,
                r#"classes:["payload"]"#,
                r#"styles:["fill:red"]"#,
                "N3details:{classes:[],propertyOrder:{},styles:[],value:[]}",
            ] {
                assert!(collapsed.contains(expected), "missing {expected}:\n{text}");
            }
            assert!(!collapsed.contains("json_nodes:"), "{text}");
        }
    }

    #[test]
    fn json_table_ids_cannot_shadow_other_entities() {
        for id in ["Owner", "Data\"quoted"] {
            let mut model: UsecaseDiagramModel = serde_json::from_slice(MODEL).unwrap();
            model.json_nodes[1].id = id.into();
            assert!(matches!(
                render(&model, 80),
                Err(AsciiError::UnsupportedFeature {
                    diagram_type: "usecase",
                    feature: "invalid serialized semantic projection",
                })
            ));
        }
    }

    #[test]
    fn empty_json_tables_keep_the_existing_root_record() {
        let bytes = br#"{
            "direction":"LR","nodes":[],"boundaries":[],"relationships":[],"notes":[],
            "json_nodes":[],"class_defs":[],"title":null,"acc_title":null,"acc_description":null
        }"#;
        let model = serde_json::from_slice(bytes).unwrap();
        assert_eq!(
            render(&model, 4096).unwrap(),
            concat!(
                "direction: \"LR\"\n",
                "Keys: N nodes; G boundaries; E relationships (written source, then target); T notes.\n",
                "usecase details: {acc_description:null,acc_title:null,class_defs:[],json_nodes:[],sourceConfig:{},sourceTitle:null,title:null,type:\"usecase\"}"
            )
        );
    }
}
