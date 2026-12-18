//! Class/ER reading documents directly over borrowed typed models.
//!
//! Short keys identify declarations, never authored labels. Each relationship keeps both endpoint
//! semantics independently. Known defaults, duplicate labels, native generated ER IDs, and Class's
//! derived topology cache are omitted; custom vocabulary tables, nondefault properties, and
//! authored source configuration remain disclosed.

#[cfg(feature = "diagram-class")]
pub(crate) mod class {
    use merman_ascii_core::output::{FallbackContext, FamilyContext, RenderedPrimary};

    pub(crate) fn render_primary(
        model: &merman_model::families::class::ClassTopologyView<'_>,
        ctx: FamilyContext<'_>,
    ) -> crate::Result<RenderedPrimary> {
        let options = &ctx.policies.options;

        merman_ascii_graph::render_class_diagram_with_execution(model, options, ctx.execution)
            .map(RenderedPrimary::diagrammatic)
    }

    pub(crate) fn render_fallback(
        model: &merman_model::families::class::ClassTopologyView<'_>,
        ctx: FallbackContext<'_>,
    ) -> crate::Result<String> {
        let mut doc = ctx.reading()?;
        let source = model.model();
        for (id, class) in &source.classes {
            doc.line(id)?;
            if class.text != *id {
                doc.indented(1, &class.text)?;
            }
            for member in class.members.iter().chain(&class.methods) {
                doc.indented(
                    1,
                    if member.display_text.is_empty() {
                        &member.id
                    } else {
                        &member.display_text
                    },
                )?;
            }
        }
        for note in &source.notes {
            doc.line(&note.text)?;
        }
        for edge in &source.relations {
            let start = super::class_marker(edge.relation.type1, &source.constants);
            let end = super::class_marker(edge.relation.type2, &source.constants);
            let stroke = if edge.relation.line_type == source.constants.line_type.dotted_line {
                ".."
            } else {
                "--"
            };
            let mut parts = vec![edge.id1.clone()];
            if let Some(value) = edge
                .relation_title_1
                .as_deref()
                .filter(|value| !value.is_empty())
            {
                parts.push(format!("{value:?}"));
            }
            if start != "none" {
                parts.push(format!("[{start}]"));
            }
            parts.push(stroke.to_owned());
            if end != "none" {
                parts.push(format!("[{end}]"));
            }
            if let Some(value) = edge
                .relation_title_2
                .as_deref()
                .filter(|value| !value.is_empty())
            {
                parts.push(format!("{value:?}"));
            }
            if edge.title.is_empty() {
                parts.push(edge.id2.clone());
            } else {
                parts.push(format!("{}: {}", edge.id2, edge.title));
            }
            doc.line(&parts.join(" "))?;
        }
        doc.finish()
    }
}

#[cfg(feature = "diagram-er")]
pub(crate) mod er {
    use merman_ascii_core::output::{FallbackContext, FamilyContext, RenderedPrimary};

    pub(crate) fn render_primary(
        model: &merman_model::families::er::ErDiagramModel,
        ctx: FamilyContext<'_>,
    ) -> crate::Result<RenderedPrimary> {
        let options = &ctx.policies.options;

        merman_ascii_graph::render_er_diagram_with_execution(model, options, ctx.execution)
            .map(RenderedPrimary::diagrammatic)
    }

    pub(crate) fn render_fallback(
        model: &merman_model::families::er::ErDiagramModel,
        ctx: FallbackContext<'_>,
    ) -> crate::Result<String> {
        let mut doc = ctx.reading()?;
        let mut names = std::collections::HashMap::new();
        for (id, entity) in &model.entities {
            names.insert(&entity.id, id);
            doc.line(id)?;
            if !entity.alias.is_empty() {
                doc.indented(1, &entity.alias)?;
            }
            for attribute in &entity.attributes {
                doc.indented(
                    1,
                    &format!(
                        "{} {} {} {}",
                        attribute.ty,
                        attribute.name,
                        attribute.keys.join(", "),
                        attribute.comment
                    ),
                )?;
            }
        }
        for edge in &model.relationships {
            let from = names.get(&edge.entity_a).copied().unwrap_or(&edge.entity_a);
            let to = names.get(&edge.entity_b).copied().unwrap_or(&edge.entity_b);
            let left = super::er_cardinality(&edge.rel_spec.card_b).0;
            let right = super::er_cardinality(&edge.rel_spec.card_a).0;
            let stroke = if edge.rel_spec.rel_type == "NON_IDENTIFYING" {
                ".."
            } else {
                "--"
            };
            doc.line(&format!(
                "{from} {left}{stroke}{right} {to}: {}",
                edge.role_a
            ))?;
        }
        doc.finish()
    }
}

#[cfg(test)]
use super::AsciiDiagram;
#[cfg(test)]
use super::Result;
#[cfg(test)]
use super::record::{
    RecordPart, RecordWriter, SemanticRecordWriter, write_plain_record, write_record,
};
#[cfg(test)]
use crate::AsciiSourceContext;
#[cfg(test)]
use std::collections::BTreeMap;

#[cfg(test)]
type Identities<'a> = BTreeMap<&'a str, &'a str>;

#[cfg(test)]
pub(super) fn write_if_relation(
    model: &AsciiDiagram<'_>,
    source: AsciiSourceContext<'_>,
    lines: &mut SemanticRecordWriter<'_>,
) -> Result<bool> {
    match model {
        #[cfg(feature = "diagram-class")]
        AsciiDiagram::Class(class) => write_class(class, source, lines)?,
        #[cfg(feature = "diagram-er")]
        AsciiDiagram::Er(er) => write_er(er, source, lines)?,
        _ => return Ok(false),
    }
    Ok(true)
}

#[cfg(feature = "diagram-class")]
#[cfg(test)]
fn write_class(
    view: &merman_model::families::class::ClassTopologyView<'_>,
    source: AsciiSourceContext<'_>,
    lines: &mut SemanticRecordWriter<'_>,
) -> Result<()> {
    use merman_model::families::class::ClassStylePrecedenceFacts;

    let model = view.model();
    let constants = &model.constants;
    let aliases = &model.namespace_facade_aliases;

    // Sort declaration maps by key to match canonical deterministic key ordering.
    let mut class_entries: Vec<(&str, &merman_model::families::class::ClassNode)> = model
        .classes
        .iter()
        .map(|(id, node)| (id.as_str(), node))
        .collect();
    class_entries.sort_unstable_by_key(|(lhs, _)| *lhs);
    let class_keys_vec: Vec<String> = (1..=class_entries.len()).map(|i| format!("N{i}")).collect();

    let mut namespace_entries: Vec<(&str, &merman_model::families::class::Namespace)> = model
        .namespaces
        .iter()
        .map(|(id, ns)| (id.as_str(), ns))
        .collect();
    namespace_entries.sort_unstable_by_key(|(lhs, _)| *lhs);
    let ns_keys_vec: Vec<String> = (1..=namespace_entries.len())
        .map(|i| format!("G{i}"))
        .collect();

    let iface_keys_vec: Vec<String> = (1..=model.interfaces.len())
        .map(|i| format!("I{i}"))
        .collect();
    let note_keys_vec: Vec<String> = (1..=model.notes.len()).map(|i| format!("T{i}")).collect();

    let mut class_keys = Identities::new();
    let mut node_ids = Identities::new();
    for ((map_id, node), key) in class_entries.iter().zip(&class_keys_vec) {
        class_keys.entry(*map_id).or_insert(key.as_str());
        node_ids.entry(node.id.as_str()).or_insert(key.as_str());
    }
    let mut group_ids = Identities::new();
    for ((map_id, _), key) in namespace_entries.iter().zip(&ns_keys_vec) {
        group_ids.entry(*map_id).or_insert(key.as_str());
    }
    let interface_ids: Identities<'_> = view
        .interfaces()
        .zip(&iface_keys_vec)
        .map(|(projected, key)| (projected.id, key.as_str()))
        .collect();
    let mut note_ids = Identities::new();
    for (note, key) in model.notes.iter().zip(&note_keys_vec) {
        note_ids.entry(note.id.as_str()).or_insert(key.as_str());
    }
    let mut endpoints = node_ids.clone();
    for (&id, &key) in &interface_ids {
        endpoints.entry(id).or_insert(key);
    }
    for ((map_id, _), key) in namespace_entries.iter().zip(&ns_keys_vec) {
        endpoints.entry(*map_id).or_insert(key.as_str());
    }

    quoted("direction", &model.direction, lines)?;
    if let Some(title) = source.title {
        quoted("title", title, lines)?;
    }
    let mut keys = String::from("Keys: N classes");
    for (present, legend) in [
        (!namespace_entries.is_empty(), "; G namespaces"),
        (!model.interfaces.is_empty(), "; I interfaces"),
        (!model.notes.is_empty(), "; T notes"),
    ] {
        if present {
            keys.push_str(legend);
        }
    }
    keys.push_str("; E relations.");
    write_plain_record(&keys, lines)?;

    for ((map_id, ns), key) in namespace_entries.iter().zip(&ns_keys_vec) {
        lines.admit_node(1)?;
        quoted(&format!("{key} [namespace]"), map_id, lines)?;
        if ns.label != *map_id {
            quoted(&format!("{key} label"), &ns.label, lines)?;
        }
        if let Some(parent) = ns.parent.as_deref() {
            write_reference_line(key, "parent", parent, &group_ids, lines)?;
        }
        write_reference_list(key, "classes", &ns.class_ids, &class_keys, lines)?;
        write_reference_list(key, "notes", &ns.note_ids, &note_ids, lines)?;
        lines.details(key, |details| {
            details.field_bool("explicit", ns.explicit)?;
            if ns.id != *map_id {
                details.field_str("id", &ns.id)?;
            }
            Ok(())
        })?;
    }

    for ((map_id, class), key) in class_entries.iter().zip(&class_keys_vec) {
        lines.admit_node(1)?;
        let alias = aliases.contains_key(&class.id);
        quoted(
            &format!("{key} [{}]", if alias { "class alias" } else { "class" }),
            map_id,
            lines,
        )?;
        if alias {
            let mut record = RecordWriter::new(lines)?;
            record.plain(&format!("{key} alias-of: "))?;
            class_reference(&class.id, &node_ids, aliases, &mut record)?;
            record.finish()?;
        }
        if class.text != *map_id {
            quoted(&format!("{key} label"), &class.text, lines)?;
        }
        if let Some(parent) = class.parent.as_deref() {
            write_reference_line(key, "namespace", parent, &group_ids, lines)?;
        }
        for (members, kind, default_member_type) in [
            (&class.members, "member", "attribute"),
            (&class.methods, "method", "method"),
        ] {
            for (index, member) in members.iter().enumerate() {
                let scope = format!("{key} {kind} {}", index + 1);
                quoted(&scope, &member.display_text, lines)?;
                lines.details(&scope, |details| {
                    if !member.classifier.is_empty() {
                        details.field_str("classifier", &member.classifier)?;
                    }
                    if !member.css_style.is_empty() {
                        details.field_str("cssStyle", &member.css_style)?;
                    }
                    details.field_str("id", &member.id)?;
                    if member.member_type != default_member_type {
                        details.field_str("memberType", &member.member_type)?;
                    }
                    if !member.parameters.is_empty() {
                        details.field_str("parameters", &member.parameters)?;
                    }
                    if !member.return_type.is_empty() {
                        details.field_str("returnType", &member.return_type)?;
                    }
                    if !member.visibility.is_empty() {
                        details.field_str("visibility", &member.visibility)?;
                    }
                    Ok(())
                })?;
            }
        }
        for (index, annotation) in class.annotations.iter().enumerate() {
            quoted(
                &format!("{key} annotation {}", index + 1),
                annotation,
                lines,
            )?;
        }
        let keep_label = class.label != class.text && class.label != *map_id;
        lines.details(key, |details| {
            details.field_json_some("callback", class.callback.as_ref())?;
            if class.callback_effective {
                details.field_bool("callbackEffective", true)?;
            }
            if !class.css_classes.is_empty() && class.css_classes != "default" {
                details.field_str("cssClasses", &class.css_classes)?;
            }
            if class.have_callback {
                details.field_bool("haveCallback", true)?;
            }
            if class.id != *map_id {
                details.field_str("id", &class.id)?;
            }
            if keep_label {
                details.field_str("label", &class.label)?;
            }
            details.field_opt_str_some("link", class.link.as_deref())?;
            details.field_opt_str_some("linkTarget", class.link_target.as_deref())?;
            if !class.styles.is_empty() {
                details.field_str_slice("styles", &class.styles)?;
            }
            details.field_opt_str_some("tooltip", class.tooltip.as_deref())?;
            if !class.type_param.is_empty() {
                details.field_str("type", &class.type_param)?;
            }
            Ok(())
        })?;
    }

    for (interface, key) in model.interfaces.iter().zip(&iface_keys_vec) {
        lines.admit_node(1)?;
        quoted(&format!("{key} [interface]"), &interface.id, lines)?;
        quoted(&format!("{key} label"), &interface.label, lines)?;
        write_class_target(key, &interface.class_id, &node_ids, aliases, lines)?;
    }

    for (note, key) in model.notes.iter().zip(&note_keys_vec) {
        lines.admit_node(1)?;
        quoted(&format!("{key} [note]"), &note.id, lines)?;
        quoted(&format!("{key} text"), &note.text, lines)?;
        if let Some(class_id) = note.class_id.as_deref() {
            write_class_target(key, class_id, &endpoints, aliases, lines)?;
        }
        if let Some(parent) = note.parent.as_deref() {
            write_reference_line(key, "namespace", parent, &group_ids, lines)?;
        }
    }

    if !model.relations.is_empty() {
        write_plain_record("Relationships (first endpoint, then second):", lines)?;
    }
    for (index, (relation, projected)) in model.relations.iter().zip(view.relations()).enumerate() {
        lines.admit_node(1)?;
        let key = format!("E{}", index + 1);
        let type1 = relation.relation.type1;
        let type2 = relation.relation.type2;
        let line_type = relation.relation.line_type;
        let marker1 = class_marker(type1, constants);
        let marker2 = class_marker(type2, constants);
        let stroke = match line_type {
            value if value == constants.line_type.line => "solid".into(),
            value if value == constants.line_type.dotted_line => "dotted".into(),
            value => format!("lineType={value}"),
        };
        let mut record = RecordWriter::new(lines)?;
        record.plain(&format!("{key}: "))?;
        class_reference(projected.id1, &endpoints, aliases, &mut record)?;
        record.plain(&format!(" [{marker1}] --{stroke}-- "))?;
        class_reference(projected.id2, &endpoints, aliases, &mut record)?;
        record.plain(&format!(" [{marker2}]"))?;
        record.finish()?;
        for (side, id, marker) in [
            ("source", &relation.id1, type1),
            ("target", &relation.id2, type2),
        ] {
            if marker == constants.relation_type.lollipop || aliases.contains_key(id) {
                quoted(&format!("{key} {side}-ref"), id, lines)?;
            }
        }
        if let Some(t1) = relation.relation_title_1.as_deref() {
            quoted(&format!("{key} source-label"), t1, lines)?;
        }
        if let Some(t2) = relation.relation_title_2.as_deref() {
            quoted(&format!("{key} target-label"), t2, lines)?;
        }
        if !relation.title.is_empty() {
            quoted(&format!("{key} label"), &relation.title, lines)?;
        }
        if relation.id != index.to_string() {
            lines.details(&key, |details| details.field_str("id", &relation.id))?;
        }
    }

    lines.details("graph", |details| {
        details.field_opt_str_some("accDescr", model.acc_descr.as_deref())?;
        details.field_opt_str_some("accTitle", model.acc_title.as_deref())?;
        if *constants != default_class_constants() {
            details.field_json("constants", constants)?;
        }
        if !aliases.is_empty() {
            details.field_json("namespaceFacadeAliases", aliases)?;
        }
        details.field_source_config(source, false)?;
        if !model.style_classes.is_empty() {
            details.field_json("styleClasses", &model.style_classes)?;
        }
        if model.style_precedence_facts != ClassStylePrecedenceFacts::default() {
            details.field_json("stylePrecedenceFacts", &model.style_precedence_facts)?;
        }
        if !matches!(
            model.diagram_type.as_str(),
            "class" | "classDiagram" | "classDiagram-v2"
        ) {
            details.field_str("type", &model.diagram_type)?;
        }
        Ok(())
    })
}

#[cfg(feature = "diagram-class")]
#[cfg(test)]
fn default_class_constants() -> merman_model::families::class::ClassConstants {
    use merman_model::families::class::{
        ClassConstants, ClassLineTypeConstants, ClassRelationTypeConstants, LINE_DOTTED,
        LINE_SOLID, REL_AGGREGATION, REL_COMPOSITION, REL_DEPENDENCY, REL_EXTENSION, REL_LOLLIPOP,
        REL_NONE,
    };
    ClassConstants {
        line_type: ClassLineTypeConstants {
            line: LINE_SOLID,
            dotted_line: LINE_DOTTED,
        },
        relation_type: ClassRelationTypeConstants {
            none: REL_NONE,
            aggregation: REL_AGGREGATION,
            extension: REL_EXTENSION,
            composition: REL_COMPOSITION,
            dependency: REL_DEPENDENCY,
            lollipop: REL_LOLLIPOP,
        },
    }
}

#[cfg(feature = "diagram-class")]
fn class_marker(marker: i32, constants: &merman_model::families::class::ClassConstants) -> String {
    let constants = &constants.relation_type;
    match marker {
        value if value == constants.none => "none".into(),
        value if value == constants.extension => "inheritance".into(),
        value if value == constants.dependency => "arrow".into(),
        value if value == constants.aggregation => "aggregation".into(),
        value if value == constants.composition => "composition".into(),
        value if value == constants.lollipop => "lollipop".into(),
        value => format!("type={value}"),
    }
}

#[cfg(feature = "diagram-class")]
#[cfg(test)]
fn write_class_target(
    scope: &str,
    id: &str,
    identities: &Identities<'_>,
    aliases: &BTreeMap<String, String>,
    lines: &mut SemanticRecordWriter<'_>,
) -> Result<()> {
    let mut record = RecordWriter::new(lines)?;
    record.plain(&format!("{scope} class: "))?;
    class_reference(id, identities, aliases, &mut record)?;
    record.finish()?;
    if aliases.contains_key(id) {
        quoted(&format!("{scope} class-ref"), id, lines)?;
    }
    Ok(())
}

#[cfg(feature = "diagram-class")]
#[cfg(test)]
fn class_reference(
    id: &str,
    identities: &Identities<'_>,
    aliases: &BTreeMap<String, String>,
    record: &mut RecordWriter<'_, '_>,
) -> Result<()> {
    let resolved = aliases.get(id).map(String::as_str).unwrap_or(id);
    reference(resolved, identities, record)
}

#[cfg(feature = "diagram-er")]
#[cfg(test)]
fn write_er(
    model: &merman_model::families::er::ErDiagramModel,
    source: AsciiSourceContext<'_>,
    lines: &mut SemanticRecordWriter<'_>,
) -> Result<()> {
    let mut entity_entries: Vec<(&str, &merman_model::families::er::ErEntity)> = model
        .entities
        .iter()
        .map(|(id, entity)| (id.as_str(), entity))
        .collect();
    entity_entries.sort_unstable_by_key(|(lhs, _)| *lhs);
    let entity_keys_vec: Vec<String> = (1..=entity_entries.len())
        .map(|i| format!("N{i}"))
        .collect();
    let group_keys_vec: Vec<String> = (1..=model.subgraphs.len())
        .map(|i| format!("G{i}"))
        .collect();

    let mut members = Identities::new();
    for (group, key) in model.subgraphs.iter().zip(&group_keys_vec) {
        lines
            .semantic_resources
            .charge_layout_work(group.id.len().max(1))?;
        members.insert(group.id.as_str(), key.as_str());
    }
    let group_ids = members.clone();
    let mut endpoints = Identities::new();
    if model.subgraphs.is_empty() {
        for ((_, entity), key) in entity_entries.iter().zip(&entity_keys_vec) {
            endpoints.entry(entity.id.as_str()).or_insert(key.as_str());
        }
    } else {
        for (group, key) in model.subgraphs.iter().zip(&group_keys_vec) {
            endpoints.entry(group.id.as_str()).or_insert(key.as_str());
        }
        for ((map_id, entity), key) in entity_entries.iter().zip(&entity_keys_vec) {
            lines
                .semantic_resources
                .charge_layout_work(map_id.len().max(1))?;
            if !group_ids.contains_key(*map_id) {
                members.insert(*map_id, key.as_str());
                endpoints.insert(entity.id.as_str(), key.as_str());
            }
        }
    }

    quoted("direction", &model.direction, lines)?;
    if let Some(title) = source.title {
        quoted("title", title, lines)?;
    }
    write_plain_record(
        if model.subgraphs.is_empty() {
            "Keys: N entities; E relations."
        } else {
            "Keys: N entities; G groups; E relations."
        },
        lines,
    )?;

    for (group, key) in model.subgraphs.iter().zip(&group_keys_vec) {
        lines.admit_node(1)?;
        quoted(&format!("{key} [group]"), &group.id, lines)?;
        quoted(&format!("{key} title"), &group.title, lines)?;
        write_reference_list(key, "members", &group.nodes, &members, lines)?;
        lines.details(key, |details| {
            details.field_str_slice("classes", &group.classes)?;
            details.field_str_slice("cssStyles", &group.css_styles)?;
            details.field_opt_str("dir", group.dir.as_deref())?;
            details.field_str("labelType", &group.label_type)
        })?;
    }

    for ((map_id, entity), key) in entity_entries.iter().zip(&entity_keys_vec) {
        lines.admit_node(1)?;
        if let Some(group_key) = group_ids.get(*map_id) {
            quoted(&format!("{key} [shadow entity]"), map_id, lines)?;
            write_record(
                &[RecordPart::Plain(&format!("{key} shadow-of: {group_key}"))],
                lines,
            )?;
            lines.details(key, |details| {
                details.field_str("alias", &entity.alias)?;
                details.field_json("attributes", &entity.attributes)?;
                details.field_str("cssClasses", &entity.css_classes)?;
                details.field_str_slice("cssStyles", &entity.css_styles)?;
                if entity.id != *map_id {
                    details.field_str("id", &entity.id)?;
                }
                details.field_str("label", &entity.label)?;
                details.field_str("shape", &entity.shape)
            })?;
            continue;
        }
        quoted(&format!("{key} [entity]"), map_id, lines)?;
        if entity.label != *map_id {
            quoted(&format!("{key} label"), &entity.label, lines)?;
        }
        if !entity.alias.is_empty() {
            quoted(&format!("{key} alias"), &entity.alias, lines)?;
        }
        for (index, attribute) in entity.attributes.iter().enumerate() {
            let scope = format!("{key} attribute {}", index + 1);
            write_record(
                &[
                    RecordPart::Plain(&format!("{scope}: ")),
                    RecordPart::Quoted(&attribute.ty),
                    RecordPart::Plain(" "),
                    RecordPart::Quoted(&attribute.name),
                ],
                lines,
            )?;
            lines.details(&scope, |details| {
                if !attribute.comment.is_empty() {
                    details.field_str("comment", &attribute.comment)?;
                }
                if !attribute.keys.is_empty() {
                    details.field_str_slice("keys", &attribute.keys)?;
                }
                Ok(())
            })?;
        }
        let native_generated_id = entity
            .id
            .strip_prefix(&format!("entity-{map_id}-"))
            .is_some_and(|ordinal| {
                !ordinal.is_empty() && ordinal.bytes().all(|byte| byte.is_ascii_digit())
            });
        lines.details(key, |details| {
            if !entity.css_classes.is_empty() && entity.css_classes != "default" {
                details.field_str("cssClasses", &entity.css_classes)?;
            }
            if !entity.css_styles.is_empty() {
                details.field_str_slice("cssStyles", &entity.css_styles)?;
            }
            if entity.id != *map_id && !native_generated_id {
                details.field_str("id", &entity.id)?;
            }
            if !entity.shape.is_empty() && entity.shape != "erBox" {
                details.field_str("shape", &entity.shape)?;
            }
            Ok(())
        })?;
    }

    if !model.relationships.is_empty() {
        write_plain_record("Relationships (first endpoint, then second):", lines)?;
        write_plain_record(
            "Stroke: solid = identifying; dotted = non-identifying.",
            lines,
        )?;
    }
    for (index, relation) in model.relationships.iter().enumerate() {
        lines.admit_node(1)?;
        let key = format!("E{}", index + 1);
        let mut record = RecordWriter::new(lines)?;
        record.plain(&format!("{key}: "))?;
        reference(&relation.entity_a, &endpoints, &mut record)?;
        record.plain(" [")?;
        let (source_marker, source_quoted) = er_cardinality(&relation.rel_spec.card_b);
        record.text(source_marker, source_quoted)?;
        record.plain("] --")?;
        match relation.rel_spec.rel_type.as_str() {
            "IDENTIFYING" => record.plain("solid")?,
            "NON_IDENTIFYING" => record.plain("dotted")?,
            other => record.quoted(other)?,
        }
        record.plain("-- ")?;
        reference(&relation.entity_b, &endpoints, &mut record)?;
        record.plain(" [")?;
        let (target_marker, target_quoted) = er_cardinality(&relation.rel_spec.card_a);
        record.text(target_marker, target_quoted)?;
        record.plain("]")?;
        record.finish()?;
        if !relation.role_a.is_empty() {
            quoted(&format!("{key} label"), &relation.role_a, lines)?;
        }
    }

    lines.details("graph", |details| {
        details.field_opt_str_some("accDescr", model.acc_descr.as_deref())?;
        details.field_opt_str_some("accTitle", model.acc_title.as_deref())?;
        if !model.classes.is_empty() {
            details.field_json("classes", &model.classes)?;
        }
        details.field_source_config(source, false)?;
        if source.diagram_type != "er" {
            details.field_str("type", source.diagram_type)?;
        }
        Ok(())
    })
}

#[cfg(feature = "diagram-er")]
fn er_cardinality(value: &str) -> (&str, bool) {
    match value {
        "ONLY_ONE" => ("1", false),
        "ZERO_OR_ONE" => ("0..1", false),
        "ZERO_OR_MORE" => ("0..*", false),
        "ONE_OR_MORE" => ("1..*", false),
        "MD_PARENT" => ("parent", false),
        _ => (value, true),
    }
}

#[cfg(test)]
fn quoted(scope: &str, text: &str, lines: &mut SemanticRecordWriter<'_>) -> Result<()> {
    write_record(
        &[
            RecordPart::Plain(&format!("{scope}: ")),
            RecordPart::Quoted(text),
        ],
        lines,
    )
}

#[cfg(test)]
fn reference(
    id: &str,
    identities: &Identities<'_>,
    record: &mut RecordWriter<'_, '_>,
) -> Result<()> {
    if let Some(key) = identities.get(id) {
        record.plain(key)
    } else {
        record.quoted(id)
    }
}

#[cfg(feature = "diagram-class")]
#[cfg(test)]
fn write_reference_line(
    scope: &str,
    label: &str,
    id: &str,
    identities: &Identities<'_>,
    lines: &mut SemanticRecordWriter<'_>,
) -> Result<()> {
    let mut record = RecordWriter::new(lines)?;
    record.plain(&format!("{scope} {label}: "))?;
    reference(id, identities, &mut record)?;
    record.finish()
}

#[cfg(test)]
fn write_reference_list(
    scope: &str,
    label: &str,
    values: &[String],
    identities: &Identities<'_>,
    lines: &mut SemanticRecordWriter<'_>,
) -> Result<()> {
    if values.is_empty() {
        return Ok(());
    }
    let mut record = RecordWriter::new(lines)?;
    record.plain(&format!("{scope} {label}: ["))?;
    for (index, id) in values.iter().enumerate() {
        if index > 0 {
            record.plain(", ")?;
        }
        reference(id, identities, &mut record)?;
    }
    record.plain("]")?;
    record.finish()
}

#[cfg(all(test, feature = "diagram-class", feature = "diagram-er"))]
mod tests {
    use super::*;
    use crate::operation::AsciiExecution;
    use crate::{AsciiResourcePolicy, TerminalWidthProfile};
    use merman_core::SemanticParser;

    #[test]
    fn class_and_er_records_preserve_keys_and_source_config() {
        for (source_text, diagram_type) in [
            (
                "classDiagram\nclass Animal\nclass Dog\nAnimal <|-- Dog : is\n",
                "class",
            ),
            ("erDiagram\nCUSTOMER ||--o{ ORDER : places\n", "er"),
        ] {
            let parsed = SemanticParser::new()
                .parse_diagram_sync(source_text)
                .unwrap();
            let config = parsed.metadata.config.clone();
            let source = AsciiSourceContext {
                diagram_type,
                config: &config,
                semantic_config: &config,
                title: parsed.metadata.title.as_deref(),
            };
            let policy = AsciiResourcePolicy::unbounded();
            let execution = AsciiExecution::for_test(&policy);
            let model = crate::output::prepare_model(&parsed.model, source, execution).unwrap();
            let mut lines = SemanticRecordWriter::new(execution, 80, TerminalWidthProfile::Unicode);
            assert!(write_if_relation(&model, source, &mut lines).unwrap());
            let text = lines.finish().into_text();
            assert!(text.contains("sourceConfig:"), "{text}");
            assert!(text.contains("E1:"), "{text}");
        }
    }
}
