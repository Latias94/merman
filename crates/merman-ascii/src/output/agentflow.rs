use merman_ascii_core::output::{FallbackContext, FamilyContext, RenderedPrimary};

pub(crate) fn render_primary(
    model: &merman_model::families::agentflow::AgentflowDiagramModel,
    ctx: FamilyContext<'_>,
) -> crate::Result<RenderedPrimary> {
    let options = &ctx.policies.options;

    use merman_ascii_graph::AgentflowOverview;
    let diagram = match merman_ascii_graph::render_agentflow_overview(
        model,
        options,
        ctx.policies.layout.agentflow,
        ctx.source.title.is_some(),
        ctx.execution,
    )? {
        AgentflowOverview::SpatialOnly(text) | AgentflowOverview::SpatialWithRecords(text) => {
            Some(text)
        }
        AgentflowOverview::RecordsOnly => None,
    };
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
    model: &merman_model::families::agentflow::AgentflowDiagramModel,
    ctx: FallbackContext<'_>,
) -> crate::Result<String> {
    reading(model, ctx.family, ctx.max_width)?.finish()
}

fn reading<'a>(
    model: &merman_model::families::agentflow::AgentflowDiagramModel,
    ctx: FamilyContext<'a>,
    width: usize,
) -> crate::Result<merman_ascii_core::reading::ReadingDoc<'a>> {
    let mut doc = ctx.reading(width)?;
    if let Some(title) = ctx.source.title.or(model.title.as_deref()) {
        doc.title(title)?;
    }
    let arrow = merman_ascii_core::primitives::Glyphs::new(&ctx.policies.options).solid_arrow;
    for group in &model.sub_graphs {
        doc.line(group.title.as_deref().unwrap_or(&group.id))?;
        for member in &group.nodes {
            doc.indented(1, member)?;
        }
    }
    for node in &model.vertices {
        let role = match node.vertex_kind {
            AgentflowVertexKind::Task => "task",
            AgentflowVertexKind::Tool => "tool",
            AgentflowVertexKind::Action => "action",
            AgentflowVertexKind::Refdoc => "reference",
            AgentflowVertexKind::Input => "input",
            AgentflowVertexKind::Decision => "decision",
            AgentflowVertexKind::Connector => "connector",
        };
        doc.line(&format!(
            "{} [{role}] {}",
            node.id,
            node.label.as_deref().unwrap_or_default()
        ))?;
        for (key, value) in &node.metadata {
            if key != "shape" {
                doc.property(1, key, value)?;
            }
        }
    }
    for connector in &model.connectors {
        doc.line(&format!(
            "{} [connector] {}",
            connector.id,
            connector.title.as_deref().unwrap_or_default()
        ))?;
    }
    for edge in &model.edges {
        let glyph = match edge.edge_semantic {
            AgentflowEdgeSemantic::Sequence => arrow,
            AgentflowEdgeSemantic::Reference => "-.-",
            AgentflowEdgeSemantic::Failure => "--x",
        };
        doc.line(&format!(
            "{} {glyph} {} {}",
            edge.start,
            edge.end,
            edge.label.as_deref().unwrap_or_default()
        ))?;
        if edge.is_user_defined_id
            && let Some(id) = &edge.id
        {
            doc.indented(1, &format!("id: {id}"))?;
        }
        for (key, value) in &edge.metadata {
            doc.property(1, key, value)?;
        }
    }
    for diagnostic in &model.diagnostics {
        doc.line(&diagnostic.message)?;
    }
    Ok(doc)
}

#[cfg(test)]
use super::AsciiDiagram;
#[cfg(test)]
use super::record::{
    RecordPart, RecordWriter, SemanticRecordWriter, sorted_map_entries, write_plain_record,
    write_record,
};
#[cfg(test)]
use super::{AsciiError, Result};
#[cfg(test)]
use crate::AsciiSourceContext;
#[cfg(test)]
use crate::resource::ResourceContext;
#[cfg(test)]
use merman_model::families::agentflow::{AgentflowAuthoredStyles, AgentflowDiagramModel};
use merman_model::families::agentflow::{AgentflowEdgeSemantic, AgentflowVertexKind};
#[cfg(test)]
use serde::Serialize;
#[cfg(test)]
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Eq)]
#[cfg(test)]
struct ReadingKey {
    prefix: char,
    number: usize,
}

#[cfg(test)]
struct Identities<'a> {
    by_id: HashMap<&'a str, Vec<ReadingKey>>,
    resources: ResourceContext,
}

#[cfg(test)]
pub(super) fn write_if_agentflow(
    model: &AsciiDiagram<'_>,
    source: AsciiSourceContext<'_>,
    lines: &mut SemanticRecordWriter<'_>,
) -> Result<bool> {
    let AsciiDiagram::Agentflow(model) = model else {
        return Ok(false);
    };
    lines.admit_node(0)?;
    let identities = Identities::new(model, lines)?;

    write_record(
        &[
            RecordPart::Plain("direction: "),
            RecordPart::Quoted(&model.direction),
        ],
        lines,
    )?;
    write_plain_record(
        "Keys: N nodes; G flows; C connectors; E edges; D diagnostics. Each collection keeps source order; edges name authored source then target. Shared IDs list all matching keys.",
        lines,
    )?;

    for (index, node) in model.vertices.iter().enumerate() {
        lines.admit_node(1)?;
        let key = format!("N{}", index + 1);
        let role = match node.vertex_kind {
            AgentflowVertexKind::Tool => "tool",
            AgentflowVertexKind::Action => "action",
            AgentflowVertexKind::Input => "input",
            AgentflowVertexKind::Refdoc => "refdoc",
            AgentflowVertexKind::Decision => "decision",
            AgentflowVertexKind::Connector => "connector",
            AgentflowVertexKind::Task => "task",
        };
        let mut record = RecordWriter::new(lines)?;
        record.plain(&format!("{key} [{role}] id="))?;
        record.quoted(&node.id)?;
        record.plain(" label=")?;
        record.opt_quoted(node.label.as_deref())?;
        record.finish()?;
        if let Some(parent) = node.parent_id.as_deref() {
            let mut record = RecordWriter::new(lines)?;
            record.plain(&format!("{key} parent-flow: "))?;
            identities.reference(parent, true, &mut record)?;
            record.finish()?;
        }
        lines.details(&key, |details| {
            if !node.metadata.is_empty() {
                details.field_json("metadata", &node.metadata)?;
            }
            details.field_opt_str_some("parentId", node.parent_id.as_deref())?;
            details.field_opt_str_some("shape", node.shape.as_deref())
        })?;
        identities.disclose_overlap(&node.id, 'N', index + 1, lines)?;
    }

    for (index, flow) in model.sub_graphs.iter().enumerate() {
        lines.admit_node(1)?;
        let key = format!("G{}", index + 1);
        let mut record = RecordWriter::new(lines)?;
        record.plain(&format!("{key} [flow] id="))?;
        record.quoted(&flow.id)?;
        record.plain(" title=")?;
        record.opt_quoted(flow.title.as_deref())?;
        record.plain(" type=")?;
        record.quoted(&flow.sub_graph_type)?;
        record.plain(" direction=")?;
        if let Some(direction) = flow.direction.as_deref() {
            record.quoted(direction)?;
        } else {
            record.plain("inherit")?;
        }
        record.plain(
            if flow
                .metadata
                .get("view")
                .and_then(serde_json::Value::as_str)
                == Some("collapsed")
            {
                " collapsed=true"
            } else {
                " collapsed=false"
            },
        )?;
        record.finish()?;
        if flow.nodes.is_empty() {
            write_plain_record(&format!("{key} members: []"), lines)?;
        }
        for (position, member) in flow.nodes.iter().enumerate() {
            let mut record = RecordWriter::new(lines)?;
            record.plain(&format!("{key} member {}: ", position + 1))?;
            identities.reference(member, false, &mut record)?;
            record.finish()?;
        }
        lines.details(&key, |details| {
            if !flow.metadata.is_empty() {
                details.field_json("metadata", &flow.metadata)?;
            }
            Ok(())
        })?;
        identities.disclose_overlap(&flow.id, 'G', index + 1, lines)?;
    }

    for (index, connector) in model.connectors.iter().enumerate() {
        lines.admit_node(1)?;
        let key = format!("C{}", index + 1);
        let mut record = RecordWriter::new(lines)?;
        record.plain(&format!("{key} [connector] id="))?;
        record.quoted(&connector.id)?;
        record.plain(" title=")?;
        record.opt_quoted(connector.title.as_deref())?;
        record.finish()?;
        lines.details(&key, |details| {
            if !connector.metadata.is_empty() {
                details.field_json("metadata", &connector.metadata)?;
            }
            Ok(())
        })?;
        identities.disclose_overlap(&connector.id, 'C', index + 1, lines)?;
    }

    for (index, edge) in model.edges.iter().enumerate() {
        lines.admit_node(1)?;
        let key = format!("E{}", index + 1);
        let semantic = match edge.edge_semantic {
            AgentflowEdgeSemantic::Sequence => "sequence -->",
            AgentflowEdgeSemantic::Reference => "reference -.-",
            AgentflowEdgeSemantic::Failure => "failure --x",
        };
        let mut record = RecordWriter::new(lines)?;
        record.plain(&format!("{key} [{semantic}] source="))?;
        identities.reference(&edge.start, false, &mut record)?;
        record.plain(" target=")?;
        identities.reference(&edge.end, false, &mut record)?;
        record.plain("; id=")?;
        record.opt_quoted(edge.id.as_deref())?;
        record.plain(" label=")?;
        record.opt_quoted(edge.label.as_deref())?;
        record.plain(if edge.is_user_defined_id {
            " explicit-id=true"
        } else {
            " explicit-id=false"
        })?;
        record.finish()?;
        lines.details(&key, |details| {
            details.field_json("edgeSemantic", &edge.edge_semantic)?;
            details.field_int("length", edge.length)?;
            if !edge.metadata.is_empty() {
                details.field_json("metadata", &edge.metadata)?;
            }
            details.field_str("stroke", &edge.stroke)?;
            details.field_str("type", &edge.edge_type)
        })?;
    }

    for (index, diagnostic) in model.diagnostics.iter().enumerate() {
        lines.admit_node(1)?;
        let key = format!("D{}", index + 1);
        let mut record = RecordWriter::new(lines)?;
        record.plain(&format!("{key} diagnostic id="))?;
        record.quoted(&diagnostic.id)?;
        record.plain(" severity=")?;
        record.quoted(&diagnostic.severity)?;
        record.plain(" node=")?;
        identities.reference(&diagnostic.node_id, false, &mut record)?;
        record.plain(" message=")?;
        record.quoted(&diagnostic.message)?;
        record.finish()?;
        lines.details(&key, |details| {
            details.field_json_some("position", diagnostic.position.as_ref())
        })?;
    }

    write_authored(&model.authored, lines)?;

    lines.details("agentflow", |details| {
        details.field_opt_str_some("accDescr", model.acc_descr.as_deref())?;
        details.field_opt_str_some("accTitle", model.acc_title.as_deref())?;
        details.field_source_config(source, false)?;
        details.field_source_title(source, false)?;
        details.field_opt_str_some("title", model.title.as_deref())?;
        details.field_str("type", source.diagram_type)?;
        details.field_json("warningFacts", &model.warning_facts)
    })?;
    Ok(true)
}

#[cfg(test)]
fn write_authored(
    authored: &AgentflowAuthoredStyles,
    lines: &mut SemanticRecordWriter<'_>,
) -> Result<()> {
    write_authored_map("nodes", &authored.nodes, lines)?;
    write_authored_map("edges", &authored.edges, lines)?;
    write_authored_map("subgraph_classes", &authored.subgraph_classes, lines)?;
    write_authored_map(
        "subgraph_label_types",
        &authored.subgraph_label_types,
        lines,
    )?;
    write_authored_map("tooltips", &authored.tooltips, lines)?;
    lines.details("authored", |details| {
        details.field_json("class_defs", &authored.class_defs)?;
        details.field_json("edge_defaults", &authored.edge_defaults)
    })
}

#[cfg(test)]
fn write_authored_map<V: Serialize>(
    name: &str,
    map: &HashMap<String, V>,
    lines: &mut SemanticRecordWriter<'_>,
) -> Result<()> {
    if map.is_empty() {
        return Ok(());
    }
    let entries = sorted_map_entries(map, &lines.semantic_resources)?;
    for (id, value) in entries {
        lines.admit_node(1)?;
        let mut record = RecordWriter::new(lines)?;
        record.plain("authored ")?;
        record.plain(name)?;
        record.plain(" id=")?;
        record.quoted(id)?;
        record.plain(" fields=")?;
        record.json_value(value)?;
        record.finish()?;
    }
    Ok(())
}

#[cfg(test)]
impl<'a> Identities<'a> {
    fn new(model: &'a AgentflowDiagramModel, lines: &SemanticRecordWriter<'_>) -> Result<Self> {
        let resources = lines.semantic_resources.clone();
        let count = resources.checked_work_add(model.vertices.len(), model.sub_graphs.len())?;
        let count = resources.checked_work_add(count, model.connectors.len())?;
        resources.charge_layout_work(count)?;
        let mut by_id: HashMap<&str, Vec<ReadingKey>> = HashMap::new();
        by_id.try_reserve(count).map_err(|_| allocation_failed())?;
        for (prefix, index, id) in model
            .vertices
            .iter()
            .enumerate()
            .map(|(index, node)| ('N', index, node.id.as_str()))
            .chain(
                model
                    .sub_graphs
                    .iter()
                    .enumerate()
                    .map(|(index, flow)| ('G', index, flow.id.as_str())),
            )
            .chain(
                model
                    .connectors
                    .iter()
                    .enumerate()
                    .map(|(index, connector)| ('C', index, connector.id.as_str())),
            )
        {
            resources.charge_layout_work(id.len().max(1))?;
            let keys = by_id.entry(id).or_default();
            keys.try_reserve(1).map_err(|_| allocation_failed())?;
            keys.push(ReadingKey {
                prefix,
                number: index + 1,
            });
        }
        Ok(Self { by_id, resources })
    }

    fn reference(
        &self,
        id: &str,
        only_flows: bool,
        record: &mut RecordWriter<'_, '_>,
    ) -> Result<()> {
        self.resources.charge_layout_work(id.len().max(1))?;
        let keys = self.by_id.get(id).map_or(&[][..], Vec::as_slice);
        self.resources.charge_layout_work(keys.len())?;
        record.plain("[")?;
        let mut found = false;
        for key in keys {
            if only_flows && key.prefix != 'G' {
                continue;
            }
            if found {
                record.plain(",")?;
            }
            record.plain(&format!("{}{}", key.prefix, key.number))?;
            found = true;
        }
        record.plain("]")?;
        if !found {
            record.plain(" (unresolved)")?;
        }
        record.plain(" id=")?;
        record.quoted(id)
    }

    fn disclose_overlap(
        &self,
        id: &str,
        prefix: char,
        number: usize,
        lines: &mut SemanticRecordWriter<'_>,
    ) -> Result<()> {
        self.resources.charge_layout_work(id.len().max(1))?;
        let Some(keys) = self.by_id.get(id) else {
            return Ok(());
        };
        if keys.len() < 2 || keys.first() != Some(&ReadingKey { prefix, number }) {
            return Ok(());
        }
        self.resources.charge_layout_work(keys.len())?;
        let duplicates = keys.windows(2).any(|pair| pair[0].prefix == pair[1].prefix);
        let mut record = RecordWriter::new(lines)?;
        record.plain(&format!("{prefix}{number}"))?;
        record.plain(if duplicates {
            " identity diagnostic: duplicate ID within a collection; candidates="
        } else {
            " identity records for shared authored ID: "
        })?;
        self.reference(id, false, &mut record)?;
        record.finish()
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
    use crate::resource::AsciiResourceLimitId;
    use crate::{AsciiResourcePolicy, TerminalWidthProfile};
    use merman_model::{MermaidConfig, OperationControl, OperationPhase};

    const MODEL: &[u8] = br#"{
        "direction":"LR",
        "vertices":[
            {"id":"task\"id","label":"  Step \"one\"\nnext  ","vertexKind":"task",
             "shape":"subroutine","parentId":"worker","metadata":{"instruction":"run"}},
            {"id":"choice","label":null,"vertexKind":"decision","shape":"diamond"},
            {"id":"api","label":"Node API","vertexKind":"connector","shape":"connector"},
            {"id":"worker","label":"Flow vertex","vertexKind":"action","shape":"collapsedGroup"}
        ],
        "subGraphs":[
            {"id":"worker","title":"Worker \"flow\"","nodes":["task\"id","api","inner"],
             "type":"flow","direction":"RL","metadata":{"view":"collapsed","algorithm":"elk.layered"}},
            {"id":"inner","title":null,"nodes":["choice"],"type":"flow"}
        ],
        "connectors":[{"id":"api","title":"Connector API","metadata":{"instruction":"call"}}],
        "edges":[
            {"start":"task\"id","end":"api","id":"run\"edge","label":"do \"it\"",
             "edgeSemantic":"sequence","type":"arrow_point","stroke":"normal","length":2,
             "metadata":{"retry":3}},
            {"start":"api","end":"choice","label":"read docs","edgeSemantic":"reference"},
            {"start":"choice","end":"worker","id":"failure","edgeSemantic":"failure"},
            {"start":"task\"id","end":"task\"id","edgeSemantic":"sequence"}
        ],
        "diagnostics":[{"id":"SHAPE_UNSUPPORTED","severity":"warning","nodeId":"task\"id",
                        "message":"Keep \"authored\" shape",
                        "position":{"startLine":1,"startColumn":2,"endLine":3,"endColumn":4,"startIndex":5,"endIndex":6}}],
        "authored":{"class_defs":{"hot":["fill:red","stroke:blue"]}},
        "warningFacts":[],"title":"Model title","accTitle":"Accessible title","accDescr":"Details"
    }"#;

    fn render_with_policy(
        model: &AgentflowDiagramModel,
        config: &MermaidConfig,
        title: Option<&str>,
        width: usize,
        policy: &AsciiResourcePolicy,
    ) -> Result<String> {
        let source = AsciiSourceContext {
            diagram_type: "agentflow",
            config,
            semantic_config: config,
            title,
        };
        let execution = AsciiExecution::for_test(policy);
        let mut lines = SemanticRecordWriter::new(execution, width, TerminalWidthProfile::Unicode);
        assert!(write_if_agentflow(
            &AsciiDiagram::Agentflow(model),
            source,
            &mut lines,
        )?);
        Ok(lines.finish().into_text())
    }

    fn render(
        model: &AgentflowDiagramModel,
        config: &MermaidConfig,
        title: Option<&str>,
        width: usize,
    ) -> Result<String> {
        render_with_policy(
            model,
            config,
            title,
            width,
            &AsciiResourcePolicy::unbounded(),
        )
    }

    #[test]
    fn complete_document_preserves_semantics_and_details_at_reading_widths() {
        let mut model: AgentflowDiagramModel = serde_json::from_slice(MODEL).unwrap();
        model.edges[0].is_user_defined_id = true;
        let config =
            MermaidConfig::from_value(serde_json::json!({"agentflow": {"defaultRenderer": "elk"}}));
        for width in [24, 4096] {
            let text = render(&model, &config, Some("Source title"), width).unwrap();
            assert!(text.lines().all(|line| line.len() <= width), "{text}");
            let compact = text.split_whitespace().collect::<String>();
            for expected in [
                r#"direction:"LR""#,
                r#"N1[task]id="task\"id"label="Step\"one\"\nnext""#,
                r#"N2[decision]id="choice"label=null"#,
                r#"N1parent-flow:[G1]id="worker""#,
                r#"parentId:"worker""#,
                r#"shape:"subroutine""#,
                r#"G1[flow]id="worker"title="Worker\"flow\""type="flow"direction="RL"collapsed=true"#,
                r#"G1member1:[N1]id="task\"id""#,
                r#"G1member2:[N3,C1]id="api""#,
                r#"G1member3:[G2]id="inner""#,
                r#"G2[flow]id="inner"title=nulltype="flow"direction=inheritcollapsed=false"#,
                r#"metadata:{"algorithm":"elk.layered","view":"collapsed"}"#,
                r#"C1[connector]id="api"title="ConnectorAPI""#,
                r#"metadata:{"instruction":"call"}"#,
                r#"E1[sequence-->]source=[N1]id="task\"id"target=[N3,C1]id="api";id="run\"edge"label="do\"it\""explicit-id=true"#,
                r#"E2[reference-.-]source=[N3,C1]id="api"target=[N2]id="choice";id=nulllabel="readdocs""#,
                r#"E3[failure--x]source=[N2]id="choice"target=[N4,G1]id="worker""#,
                r#"E4[sequence-->]source=[N1]id="task\"id"target=[N1]id="task\"id""#,
                r#"D1diagnosticid="SHAPE_UNSUPPORTED"severity="warning"node=[N1]id="task\"id"message="Keep\"authored\"shape""#,
                r#"position:{"startLine":1,"startColumn":2,"endLine":3,"endColumn":4,"startIndex":5,"endIndex":6}"#,
                r#"class_defs:{"hot":["fill:red","stroke:blue"]}"#,
                r#"sourceConfig:{"agentflow":{"defaultRenderer":"elk"}}"#,
                r#"sourceTitle:"Sourcetitle""#,
                r#"title:"Modeltitle""#,
                r#"accTitle:"Accessibletitle""#,
                r#"accDescr:"Details""#,
                "warningFacts:[]",
            ] {
                assert!(compact.contains(expected), "missing {expected}:\n{text}");
            }
            if width == 4096 {
                assert!(text.contains(r#"label="  Step \"one\"\nnext  ""#), "{text}");
            }
        }
    }

    #[test]
    fn overlaps_keep_distinct_declarations_and_diagnose_duplicate_or_missing_targets() {
        let mut model: AgentflowDiagramModel = serde_json::from_slice(MODEL).unwrap();
        let config = MermaidConfig::empty_object();
        let text = render(&model, &config, None, 4096).unwrap();
        assert!(text.contains("N3 identity records for shared authored ID: [N3,C1] id=\"api\""));
        assert!(text.contains("N4 identity records for shared authored ID: [N4,G1] id=\"worker\""));
        assert!(!text.contains("duplicate ID within a collection"));

        let mut duplicate = model.vertices[0].clone();
        duplicate.label = Some("Distinct duplicate declaration".into());
        model.vertices.push(duplicate);
        model.vertices[0].parent_id = Some("absent-flow".into());
        model.edges[0].end = "absent-node".into();
        model.sub_graphs[0].nodes.push("absent-member".into());
        let text = render(&model, &config, None, 4096).unwrap();
        for expected in [
            "N1 identity diagnostic: duplicate ID within a collection; candidates=[N1,N5]",
            r#"N5 [task] id="task\"id" label="Distinct duplicate declaration""#,
            r#"N1 parent-flow: [] (unresolved) id="absent-flow""#,
            r#"target=[] (unresolved) id="absent-node""#,
            r#"G1 member 4: [] (unresolved) id="absent-member""#,
        ] {
            assert!(text.contains(expected), "missing {expected}:\n{text}");
        }
        assert_eq!(text, render(&model, &config, None, 4096).unwrap());
    }

    #[test]
    fn containment_cycles_and_duplicate_members_remain_authored() {
        let model: AgentflowDiagramModel = serde_json::from_slice(
            br#"{"direction":"TB","vertices":[],"connectors":[],"edges":[],"diagnostics":[],
            "subGraphs":[{"id":"a","nodes":["b","b"],"type":"flow","metadata":{"view":"collapsed"}},
                         {"id":"b","nodes":["a"],"type":"flow"}]}"#,
        )
        .unwrap();
        let config = MermaidConfig::empty_object();
        let text = render(&model, &config, None, 4096).unwrap();
        assert!(text.contains("G1 member 1: [G2] id=\"b\""), "{text}");
        assert!(text.contains("G1 member 2: [G2] id=\"b\""), "{text}");
        assert!(text.contains("G2 member 1: [G1] id=\"a\""), "{text}");
    }

    #[test]
    fn output_budget_is_exact_and_semantic_work_and_cancellation_are_bounded() {
        let model: AgentflowDiagramModel = serde_json::from_slice(MODEL).unwrap();
        let config = MermaidConfig::empty_object();
        let length = render(&model, &config, None, 40).unwrap().len();
        let exact = AsciiResourcePolicy::unbounded()
            .with_limit(AsciiResourceLimitId::MaxOutputBytes, length)
            .unwrap();
        assert_eq!(
            render_with_policy(&model, &config, None, 40, &exact)
                .unwrap()
                .len(),
            length
        );
        let below = AsciiResourcePolicy::unbounded()
            .with_limit(AsciiResourceLimitId::MaxOutputBytes, length - 1)
            .unwrap();
        assert!(matches!(
            render_with_policy(&model, &config, None, 40, &below),
            Err(AsciiError::ResourceLimitExceeded(details))
                if details.limit == AsciiResourceLimitId::MaxOutputBytes
                    && details.actual == length && details.max == length - 1
        ));
        let work = AsciiResourcePolicy::unbounded()
            .with_limit(AsciiResourceLimitId::MaxLayoutWorkUnits, 1)
            .unwrap();
        assert!(matches!(
            render_with_policy(&model, &config, None, 40, &work),
            Err(AsciiError::ResourceLimitExceeded(details))
                if details.limit == AsciiResourceLimitId::MaxLayoutWorkUnits
        ));

        let control = OperationControl::new();
        control.cancel_after_checkpoints(0);
        let policy = AsciiResourcePolicy::unbounded();
        let execution = AsciiExecution::new(&control, &policy);
        let source = AsciiSourceContext {
            diagram_type: "agentflow",
            config: &config,
            semantic_config: &config,
            title: None,
        };
        let mut lines = SemanticRecordWriter::new(execution, 40, TerminalWidthProfile::Unicode);
        assert!(matches!(
            write_if_agentflow(&AsciiDiagram::Agentflow(&model), source, &mut lines),
            Err(AsciiError::Cancelled(cancelled)) if cancelled.phase == OperationPhase::Semantic
        ));
        assert!(lines.finish().into_text().is_empty());
    }

    #[test]
    fn unrelated_diagrams_are_declined() {
        let config = MermaidConfig::empty_object();
        let source = AsciiSourceContext {
            diagram_type: "other",
            config: &config,
            semantic_config: &config,
            title: None,
        };
        let policy = AsciiResourcePolicy::unbounded();
        let execution = AsciiExecution::for_test(&policy);
        let mut lines = SemanticRecordWriter::new(execution, 80, TerminalWidthProfile::Unicode);
        assert!(
            !write_if_agentflow(&AsciiDiagram::Unsupported("other"), source, &mut lines).unwrap()
        );
        assert!(lines.finish().into_text().is_empty());
    }
}
