use merman_ascii_core::output::{FallbackContext, FamilyContext, RenderedPrimary};

const _: fn(
    &merman_model::families::architecture::ArchitectureDiagramModel,
    &crate::AsciiRenderOptions,
    crate::AsciiSourceContext<'_>,
    crate::operation::AsciiExecution<'_>,
) -> crate::Result<RenderedPrimary> = super::retained::render_architecture;

pub(crate) fn render_primary(
    model: &merman_model::families::architecture::ArchitectureDiagramModel,
    ctx: FamilyContext<'_>,
) -> crate::Result<RenderedPrimary> {
    let options = &ctx.policies.options;

    let diagram = merman_ascii_graph::render_architecture_overview(model, options, ctx.execution)?;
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
    model: &merman_model::families::architecture::ArchitectureDiagramModel,
    ctx: FallbackContext<'_>,
) -> crate::Result<String> {
    reading(model, ctx.family, ctx.max_width)?.finish()
}

fn reading<'a>(
    model: &merman_model::families::architecture::ArchitectureDiagramModel,
    ctx: FamilyContext<'a>,
    width: usize,
) -> crate::Result<merman_ascii_core::reading::ReadingDoc<'a>> {
    let mut doc = ctx.reading(width)?;
    if let Some(title) = ctx.source.title.or(model.title.as_deref()) {
        doc.title(title)?;
    }

    for group in &model.groups {
        doc.line(&format!(
            "{} [{}]",
            group.title.as_deref().unwrap_or(&group.id),
            group.id
        ))?;
    }
    for node in &model.nodes {
        let name = node.title.as_deref().unwrap_or(&node.id);
        let mut line = format!("{}: {name}", node.id);
        if let Some(icon) = node.icon.as_ref().or(node.icon_text.as_ref()) {
            line.push_str(&format!(" [{icon}]"));
        }
        if let Some(group) = &node.in_group {
            line.push_str(&format!(" in {group}"));
        }
        doc.line(&line)?;
    }
    for edge in &model.edges {
        let left = if edge.lhs_into == Some(true) { "<" } else { "" };
        let right = if edge.rhs_into == Some(true) { ">" } else { "" };
        doc.line(&format!(
            "{}.{} {left}--{right} {}.{} {}",
            edge.lhs_id,
            edge.lhs_dir,
            edge.rhs_id,
            edge.rhs_dir,
            edge.title.as_deref().unwrap_or_default()
        ))?;
    }
    Ok(doc)
}

use super::record::{RecordWriter, SemanticRecordWriter, write_plain_record};
use super::{AsciiDiagram, AsciiError, Result};
use crate::AsciiSourceContext;
use crate::resource::{AsciiResourceLimitId, ResourceContext};
use merman_model::families::architecture::{ArchitectureDiagramModel, ArchitectureNodeKind};
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Eq)]
enum IdentityKind {
    Node,
    Group,
}

impl IdentityKind {
    fn prefix(self) -> char {
        match self {
            Self::Node => 'N',
            Self::Group => 'G',
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Node => "node",
            Self::Group => "group",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct ReadingKey {
    kind: IdentityKind,
    index: usize,
}

struct Identities<'a> {
    by_id: HashMap<&'a str, Vec<ReadingKey>>,
    resources: ResourceContext,
}

pub(super) fn write_if_architecture(
    model: &AsciiDiagram<'_>,
    source: AsciiSourceContext<'_>,
    lines: &mut SemanticRecordWriter<'_>,
) -> Result<bool> {
    let AsciiDiagram::Architecture(model) = model else {
        return Ok(false);
    };
    lines.admit_node(0)?;
    let identities = Identities::new(model, lines)?;

    for (name, text) in [
        ("title", model.title.as_deref()),
        ("accTitle", model.acc_title.as_deref()),
        ("accDescr", model.acc_descr.as_deref()),
    ] {
        let mut record = RecordWriter::new(lines)?;
        record.plain(&format!("Architecture {name}="))?;
        record.opt_quoted(text)?;
        record.finish()?;
    }
    write_plain_record(
        "Keys: N nodes; G groups; E edges; A alignment hints. Each collection keeps declaration order. Duplicate IDs list all matching keys and are ambiguous. edgeIndices are zero-based model indices.",
        lines,
    )?;
    write_plain_record(
        "Edges keep authored lhs and rhs independently. L/R/T/B name endpoint sides. Into=true requests an arrowhead at that end; null/false do not. Group=true requests the node's immediate containing-group boundary. Alignment hints are declarations, not rendered geometry.",
        lines,
    )?;

    for (index, node) in model.nodes.iter().enumerate() {
        lines.admit_node(1)?;
        let key = format!("N{}", index + 1);
        let kind = match node.node_type {
            ArchitectureNodeKind::Service => "service",
            ArchitectureNodeKind::Junction => "junction",
        };
        let mut record = RecordWriter::new(lines)?;
        record.plain(&format!("{key} [{kind}] id="))?;
        record.quoted(&node.id)?;
        record.plain(" title=")?;
        record.opt_quoted(node.title.as_deref())?;
        record.plain(" icon=")?;
        record.opt_quoted(node.icon.as_deref())?;
        record.plain(" iconText=")?;
        record.opt_quoted(node.icon_text.as_deref())?;
        write_parent(node.in_group.as_deref(), &identities, &mut record)?;
        record.finish()?;

        let mut record = RecordWriter::new(lines)?;
        record.plain(&format!("{key} edgeIndices=["))?;
        for (position, &edge_index) in node.edge_indices.iter().enumerate() {
            identities.resources.charge_layout_work(1)?;
            if position > 0 {
                record.plain(",")?;
            }
            if edge_index < model.edges.len() {
                record.plain(&format!("E{}", edge_index + 1))?;
            } else {
                // Invalid external models can contain usize::MAX; never increment it.
                record.plain(&format!("index={edge_index} (unresolved)"))?;
            }
        }
        record.plain("]")?;
        record.finish()?;

        lines.details(&key, |details| {
            details.field_usize_slice("edgeIndices", &node.edge_indices)?;
            details.field_opt_str("in", node.in_group.as_deref())
        })?;
        identities.disclose_duplicate(&node.id, IdentityKind::Node, index, lines)?;
    }

    for (index, group) in model.groups.iter().enumerate() {
        lines.admit_node(1)?;
        let key = format!("G{}", index + 1);
        let mut record = RecordWriter::new(lines)?;
        record.plain(&format!("{key} [group] id="))?;
        record.quoted(&group.id)?;
        record.plain(" title=")?;
        record.opt_quoted(group.title.as_deref())?;
        record.plain(" icon=")?;
        record.opt_quoted(group.icon.as_deref())?;
        write_parent(group.in_group.as_deref(), &identities, &mut record)?;
        record.finish()?;
        lines.details(&key, |details| {
            details.field_opt_str("in", group.in_group.as_deref())
        })?;
        identities.disclose_duplicate(&group.id, IdentityKind::Group, index, lines)?;
    }

    for (index, edge) in model.edges.iter().enumerate() {
        lines.admit_node(1)?;
        let key = format!("E{}", index + 1);
        let mut record = RecordWriter::new(lines)?;
        record.plain(&format!("{key} [edge] title="))?;
        record.opt_quoted(edge.title.as_deref())?;
        record.finish()?;
        for (side, id, direction, into, group) in [
            (
                "lhs",
                edge.lhs_id.as_str(),
                edge.lhs_dir,
                edge.lhs_into,
                edge.lhs_group,
            ),
            (
                "rhs",
                edge.rhs_id.as_str(),
                edge.rhs_dir,
                edge.rhs_into,
                edge.rhs_group,
            ),
        ] {
            let mut record = RecordWriter::new(lines)?;
            record.plain(&format!("{key} {side}="))?;
            let keys = identities.reference(id, IdentityKind::Node, &mut record)?;
            record.plain(&format!(" {side}Dir="))?;
            record.quoted(direction.encode_utf8(&mut [0; 4]))?;
            record.plain(&format!(" {side}Into="))?;
            record.opt_bool(into)?;
            record.plain(&format!(" {side}Group="))?;
            record.opt_bool(group)?;
            record.plain(&format!(" {side}Anchor="))?;
            identities.write_anchor(id, keys, group, model, &mut record)?;
            record.finish()?;
        }
        lines.details(&key, |details| {
            let mut lhs_dir = [0u8; 4];
            let mut rhs_dir = [0u8; 4];
            details.field_str("lhsDir", edge.lhs_dir.encode_utf8(&mut lhs_dir))?;
            details.field_opt_bool("lhsGroup", edge.lhs_group)?;
            details.field_str("lhsId", &edge.lhs_id)?;
            details.field_opt_bool("lhsInto", edge.lhs_into)?;
            details.field_str("rhsDir", edge.rhs_dir.encode_utf8(&mut rhs_dir))?;
            details.field_opt_bool("rhsGroup", edge.rhs_group)?;
            details.field_str("rhsId", &edge.rhs_id)?;
            details.field_opt_bool("rhsInto", edge.rhs_into)
        })?;
    }

    for (index, alignment) in model.layout_hints.iter().enumerate() {
        lines.admit_node(1)?;
        let key = format!("A{}", index + 1);
        let mut record = RecordWriter::new(lines)?;
        record.plain(&format!("{key} [alignment] direction="))?;
        record.quoted(alignment.direction.as_str())?;
        record.plain(" members=[")?;
        for (position, member) in alignment.members.iter().enumerate() {
            if position > 0 {
                record.plain("; ")?;
            }
            identities.reference(member, IdentityKind::Node, &mut record)?;
        }
        record.plain("]")?;
        record.finish()?;
        lines.details(&key, |details| {
            details.field_str_slice("members", &alignment.members)
        })?;
    }

    lines.details("architecture", |details| {
        details.field_source_config(source, false)?;
        details.field_source_title(source, false)?;
        details.field_str("type", source.diagram_type)
    })?;
    Ok(true)
}

fn write_parent(
    parent: Option<&str>,
    identities: &Identities<'_>,
    record: &mut RecordWriter<'_, '_>,
) -> Result<()> {
    record.plain(" in=")?;
    if let Some(id) = parent {
        identities.reference(id, IdentityKind::Group, record)?;
        Ok(())
    } else {
        record.plain("null (root)")
    }
}

impl<'a> Identities<'a> {
    fn new(model: &'a ArchitectureDiagramModel, lines: &SemanticRecordWriter<'_>) -> Result<Self> {
        let resources = lines.semantic_resources.clone();
        let count = resources.checked_work_add(model.nodes.len(), model.groups.len())?;
        resources.charge_layout_work(count)?;
        resources.check(AsciiResourceLimitId::MaxDocumentCells, count)?;
        resources.check(AsciiResourceLimitId::MaxOutputBytes, count)?;
        let mut by_id: HashMap<&str, Vec<ReadingKey>> = HashMap::new();
        by_id.try_reserve(count).map_err(|_| allocation_failed())?;
        for (kind, index, id) in model
            .nodes
            .iter()
            .enumerate()
            .map(|(index, node)| (IdentityKind::Node, index, node.id.as_str()))
            .chain(
                model
                    .groups
                    .iter()
                    .enumerate()
                    .map(|(index, group)| (IdentityKind::Group, index, group.id.as_str())),
            )
        {
            resources.charge_layout_work(id.len().max(1))?;
            let keys = by_id.entry(id).or_default();
            keys.try_reserve(1).map_err(|_| allocation_failed())?;
            keys.push(ReadingKey { kind, index });
        }
        Ok(Self { by_id, resources })
    }

    fn keys(&self, id: &str) -> Result<&[ReadingKey]> {
        self.resources.charge_layout_work(id.len().max(1))?;
        Ok(self.by_id.get(id).map_or(&[], Vec::as_slice))
    }

    fn reference(
        &self,
        id: &str,
        expected: IdentityKind,
        record: &mut RecordWriter<'_, '_>,
    ) -> Result<&[ReadingKey]> {
        let keys = self.keys(id)?;
        self.write_reference(id, keys, expected, record)?;
        Ok(keys)
    }

    fn write_reference(
        &self,
        id: &str,
        keys: &[ReadingKey],
        expected: IdentityKind,
        record: &mut RecordWriter<'_, '_>,
    ) -> Result<()> {
        self.write_keys(keys, record)?;
        match keys {
            [] => record.plain(" (unresolved)")?,
            [key] if key.kind != expected => {
                record.plain(" (unresolved: expected ")?;
                record.plain(expected.name())?;
                record.plain(")")?;
            }
            [_] => {}
            _ => record.plain(" (ambiguous)")?,
        }
        record.plain(" id=")?;
        record.quoted(id)
    }

    fn write_keys(&self, keys: &[ReadingKey], record: &mut RecordWriter<'_, '_>) -> Result<()> {
        self.resources.charge_layout_work(keys.len())?;
        record.plain("[")?;
        for (position, key) in keys.iter().enumerate() {
            if position > 0 {
                record.plain(",")?;
            }
            record.plain(&format!("{}{}", key.kind.prefix(), key.index + 1))?;
        }
        record.plain("]")
    }

    fn write_anchor(
        &self,
        id: &str,
        endpoint_keys: &[ReadingKey],
        group: Option<bool>,
        model: &ArchitectureDiagramModel,
        record: &mut RecordWriter<'_, '_>,
    ) -> Result<()> {
        if group != Some(true) {
            return self.write_reference(id, endpoint_keys, IdentityKind::Node, record);
        }
        let [
            ReadingKey {
                kind: IdentityKind::Node,
                index,
            },
        ] = endpoint_keys
        else {
            return record.plain("[] (unresolved: no unique node endpoint)");
        };
        let Some(node) = model.nodes.get(*index) else {
            return record.plain("[] (unresolved: no unique node endpoint)");
        };
        if let Some(parent) = node.in_group.as_deref() {
            self.reference(parent, IdentityKind::Group, record)?;
            Ok(())
        } else {
            record.plain("[] (unresolved: endpoint has no containing group)")
        }
    }

    fn disclose_duplicate(
        &self,
        id: &str,
        kind: IdentityKind,
        index: usize,
        lines: &mut SemanticRecordWriter<'_>,
    ) -> Result<()> {
        let keys = self.keys(id)?;
        if keys.len() < 2 || keys.first() != Some(&ReadingKey { kind, index }) {
            return Ok(());
        }
        let mut record = RecordWriter::new(lines)?;
        record.plain(&format!(
            "{}{} identity diagnostic: duplicate id ",
            kind.prefix(),
            index + 1
        ))?;
        self.write_keys(keys, &mut record)?;
        record.plain(" (ambiguous) id=")?;
        record.quoted(id)?;
        record.finish()
    }
}

fn allocation_failed() -> AsciiError {
    AsciiError::allocation_failed("ascii_semantic_fallback")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation::AsciiExecution;
    use crate::{AsciiRenderOptions, AsciiResourcePolicy, TerminalWidthProfile};
    use merman_model::{MermaidConfig, OperationControl, OperationPhase};

    const MODEL_JSON: &[u8] = br#"{
        "title":"  Architecture title  ","accTitle":"Accessible title",
        "accDescr":"Description\nsecond line",
        "nodes":[
            {"id":"left","type":"service","edgeIndices":[0,0,9],
             "icon":"logos:database","iconText":"  \"DB\"\n  ",
             "title":"  Left \"title\"\nnext  ","in":"inner"},
            {"id":"right","type":"junction","edgeIndices":[0],"in":"outer"}
        ],
        "groups":[
            {"id":"outer","icon":"cloud","title":"Outer"},
            {"id":"inner","title":"Inner","in":"outer"}
        ],
        "edges":[{"lhsId":"left","lhsDir":"B","lhsInto":true,"lhsGroup":true,
                  "rhsId":"right","rhsDir":"L","rhsInto":false,"rhsGroup":null,
                  "title":"  edge label  "}],
        "layoutHints":[
            {"direction":"row","members":["right","left","missing","left"]},
            {"direction":"column","members":[]}
        ]
    }"#;

    fn render_model(
        model: &ArchitectureDiagramModel,
        config: &MermaidConfig,
        title: Option<&str>,
        policy: &AsciiResourcePolicy,
    ) -> Result<String> {
        let source = AsciiSourceContext {
            diagram_type: "architecture",
            config,
            semantic_config: config,
            title,
        };
        let execution = AsciiExecution::for_test(policy);
        let mut lines =
            SemanticRecordWriter::new(execution, usize::MAX, TerminalWidthProfile::Unicode);
        assert!(write_if_architecture(
            &AsciiDiagram::Architecture(model),
            source,
            &mut lines,
        )?);
        Ok(lines.finish().into_text())
    }

    #[test]
    fn complete_records_preserve_declarations_details_and_independent_endpoints() {
        let model: ArchitectureDiagramModel = serde_json::from_slice(MODEL_JSON).unwrap();
        let config =
            MermaidConfig::from_value(serde_json::json!({"architecture": {"future": true}}));
        let output = render_model(
            &model,
            &config,
            Some("Source title"),
            &AsciiResourcePolicy::default(),
        )
        .unwrap();
        for text in [
            r#"Architecture title="  Architecture title  ""#,
            r#"Architecture accTitle="Accessible title""#,
            r#"Architecture accDescr="Description\nsecond line""#,
            r#"N1 [service] id="left" title="  Left \"title\"\nnext  " icon="logos:database" iconText="  \"DB\"\n  " in=[G2] id="inner""#,
            "N1 edgeIndices=[E1,E1,index=9 (unresolved)]",
            r#"G2 [group] id="inner" title="Inner" icon=null in=[G1] id="outer""#,
            r#"E1 [edge] title="  edge label  ""#,
            r#"E1 lhs=[N1] id="left" lhsDir="B" lhsInto=true lhsGroup=true lhsAnchor=[G2] id="inner""#,
            r#"E1 rhs=[N2] id="right" rhsDir="L" rhsInto=false rhsGroup=null rhsAnchor=[N2] id="right""#,
            r#"A1 [alignment] direction="row" members=[[N2] id="right"; [N1] id="left"; [] (unresolved) id="missing"; [N1] id="left"]"#,
            r#"A2 [alignment] direction="column" members=[]"#,
        ] {
            assert!(output.contains(text), "missing {text}:\n{output}");
        }
        let compact = output.split_whitespace().collect::<String>();
        for text in [
            "edgeIndices:[0,0,9]",
            r#"members:["right","left","missing","left"]"#,
            r#"sourceConfig:{"architecture":{"future":true}}"#,
            r#"sourceTitle:"Sourcetitle""#,
            "lhsInto:true",
            "rhsInto:false",
            "lhsGroup:true",
            "rhsGroup:null",
        ] {
            assert!(compact.contains(text), "missing {text}:\n{output}");
        }
    }

    #[test]
    fn duplicate_ids_wrong_kinds_and_missing_boundaries_never_choose_an_anchor() {
        let model: ArchitectureDiagramModel = serde_json::from_slice(
            br#"{
            "nodes":[
                {"id":"dup","type":"service","in":"g"},
                {"id":"dup","type":"junction"},
                {"id":"orphan","type":"service","in":"missing-group"},
                {"id":"root","type":"junction"}
            ],
            "groups":[{"id":"dup"},{"id":"g"},{"id":"g"},{"id":"group-only"}],
            "edges":[
                {"lhsId":"dup","lhsDir":"R","lhsGroup":true,
                 "rhsId":"absent","rhsDir":"T","rhsInto":true,"rhsGroup":true},
                {"lhsId":"orphan","lhsDir":"L","lhsGroup":true,
                 "rhsId":"root","rhsDir":"B","rhsGroup":true},
                {"lhsId":"group-only","lhsDir":"L","lhsInto":false,"lhsGroup":false,
                 "rhsId":"root","rhsDir":"R","rhsInto":true,"rhsGroup":false}
            ],
            "layoutHints":[{"direction":"column","members":["dup","group-only","absent"]}]
        }"#,
        )
        .unwrap();
        let config = MermaidConfig::empty_object();
        let output = render_model(&model, &config, None, &AsciiResourcePolicy::default()).unwrap();
        for text in [
            r#"in=[G2,G3] (ambiguous) id="g""#,
            r#"E1 lhs=[N1,N2,G1] (ambiguous) id="dup""#,
            "lhsGroup=true lhsAnchor=[] (unresolved: no unique node endpoint)",
            r#"E1 rhs=[] (unresolved) id="absent""#,
            r#"E2 lhs=[N3] id="orphan" lhsDir="L" lhsInto=null lhsGroup=true lhsAnchor=[] (unresolved) id="missing-group""#,
            "rhsGroup=true rhsAnchor=[] (unresolved: endpoint has no containing group)",
            r#"E3 lhs=[G4] (unresolved: expected node) id="group-only""#,
            r#"E3 rhs=[N4] id="root" rhsDir="R" rhsInto=true rhsGroup=false rhsAnchor=[N4] id="root""#,
        ] {
            assert!(output.contains(text), "missing {text}:\n{output}");
        }
        assert_eq!(
            output.matches("identity diagnostic: duplicate id").count(),
            2
        );
    }

    #[test]
    fn invalid_edge_index_does_not_overflow_or_disappear() {
        let mut model: ArchitectureDiagramModel = serde_json::from_slice(MODEL_JSON).unwrap();
        model.nodes[0].edge_indices = vec![usize::MAX];
        let config = MermaidConfig::empty_object();
        let output = render_model(&model, &config, None, &AsciiResourcePolicy::default()).unwrap();
        assert!(output.contains(&format!(
            "N1 edgeIndices=[index={} (unresolved)]",
            usize::MAX
        )));
        assert!(output.contains(&format!("edgeIndices:[{}]", usize::MAX)));
    }

    #[test]
    fn output_budget_and_cancellation_remain_terminal() {
        let model: ArchitectureDiagramModel = serde_json::from_slice(MODEL_JSON).unwrap();
        let config = MermaidConfig::empty_object();
        let length = render_model(&model, &config, None, &AsciiResourcePolicy::unbounded())
            .unwrap()
            .len();
        for limit in [length, length - 1] {
            let policy = AsciiResourcePolicy::unbounded()
                .with_limit(AsciiResourceLimitId::MaxOutputBytes, limit)
                .unwrap();
            let result = render_model(&model, &config, None, &policy);
            if limit == length {
                assert_eq!(result.unwrap().len(), length);
            } else {
                assert!(
                    matches!(result, Err(AsciiError::ResourceLimitExceeded(details))
                    if details.limit == AsciiResourceLimitId::MaxOutputBytes)
                );
            }
        }
        let control = OperationControl::new();
        control.cancel_after_checkpoints(0);
        let policy = AsciiResourcePolicy::default();
        let execution = AsciiExecution::new(&control, &policy);
        let source = AsciiSourceContext {
            diagram_type: "architecture",
            config: &config,
            semantic_config: &config,
            title: None,
        };
        let mut lines = SemanticRecordWriter::new(execution, 80, TerminalWidthProfile::Unicode);
        assert!(matches!(
            write_if_architecture(&AsciiDiagram::Architecture(&model), source, &mut lines),
            Err(AsciiError::Cancelled(cancelled)) if cancelled.phase == OperationPhase::Semantic
        ));
        assert!(lines.finish().into_text().is_empty());
    }

    #[test]
    fn topology_and_reading_records_cannot_each_spend_a_fresh_work_allowance() {
        let model: ArchitectureDiagramModel = serde_json::from_str(
            r#"{
            "nodes":[{"id":"a","type":"service","title":"Gateway"},
                     {"id":"b","type":"service","title":"Storage"}],
            "edges":[{"lhsId":"a","lhsDir":"R","rhsId":"b","rhsDir":"L","rhsInto":true}]
        }"#,
        )
        .unwrap();
        let options = AsciiRenderOptions::ascii();
        let config = MermaidConfig::empty_object();
        let source = AsciiSourceContext {
            diagram_type: "architecture",
            config: &config,
            semantic_config: &config,
            title: None,
        };
        let policy = AsciiResourcePolicy::unbounded();
        let scene_ledger = ResourceContext::new(policy);
        let topology = merman_ascii_graph::render_architecture_overview(
            &model,
            &options,
            AsciiExecution::for_test(&policy).with_render_ledger(&scene_ledger),
        )
        .unwrap()
        .unwrap();
        let scene_work = scene_ledger.layout_work_used();

        let record_ledger = ResourceContext::new(policy);
        crate::output::retained::render_primary(
            &AsciiDiagram::Architecture(&model),
            source,
            &options,
            AsciiExecution::for_test(&policy).with_render_ledger(&record_ledger),
            Some(&topology),
        )
        .unwrap();
        let record_work = record_ledger.layout_work_used();
        assert!(scene_work > 0 && record_work > 0);

        // Each phase fits this allowance separately. The complete operation must account
        // for both, even though its speculative canvas and final document have local cells.
        let limited = policy
            .with_limit(
                AsciiResourceLimitId::MaxLayoutWorkUnits,
                scene_work.max(record_work),
            )
            .unwrap();
        let ledger = ResourceContext::new(limited);
        let result = crate::output::retained::render_architecture(
            &model,
            &options,
            source,
            AsciiExecution::for_test(&limited).with_render_ledger(&ledger),
        );
        assert!(
            matches!(result, Err(AsciiError::ResourceLimitExceeded(details)) if details.limit == AsciiResourceLimitId::MaxLayoutWorkUnits)
        );
    }
}
