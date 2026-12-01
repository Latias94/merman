//! Complete Flowchart and State reading documents directly over borrowed typed models.
//!
//! N/G keys are reader identities, E keys identify individual relationships. Remaining authored
//! properties stay with their owner in compact detail records without JSON roundtrips.

#[cfg(feature = "diagram-state")]
use super::record::{DetailRecord, RecordWriter, sorted_map_entries, write_plain_record};
use super::record::{RecordPart, SemanticRecordWriter, write_record};
use super::{AsciiDiagram, AsciiError, Result};
use crate::AsciiSourceContext;
use std::collections::BTreeMap;
#[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
use std::collections::BTreeSet;

type Identities<'a> = BTreeMap<&'a str, String>;

pub(super) fn write_if_graph(
    model: &AsciiDiagram<'_>,
    source: AsciiSourceContext<'_>,
    lines: &mut SemanticRecordWriter<'_>,
) -> Result<bool> {
    match model {
        #[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
        AsciiDiagram::Flowchart(model) => write_flowchart(model, source, lines)?,
        #[cfg(feature = "diagram-state")]
        AsciiDiagram::State(model) => write_state(*model, source, lines)?,
        _ => return Ok(false),
    }
    Ok(true)
}

#[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
fn write_flowchart(
    model: &merman_model::families::flowchart::FlowchartModel,
    source: AsciiSourceContext<'_>,
    lines: &mut SemanticRecordWriter<'_>,
) -> Result<()> {
    use merman_model::families::flowchart::{FlowEdgeStroke, FlowEdgeVisibility, FlowNode};

    let mut identities = Identities::new();
    let mut group_keys = Vec::with_capacity(model.subgraphs.len());
    for (index, subgraph) in model.subgraphs.iter().enumerate() {
        let key = format!("G{}", index + 1);
        identities
            .entry(subgraph.id.as_str())
            .or_insert_with(|| key.clone());
        group_keys.push(key);
    }

    let mut node_keys = Vec::with_capacity(model.nodes.len());
    let mut node_count = 0usize;
    for node in &model.nodes {
        let key = if let Some(group) = identities.get(node.id.as_str()) {
            group.clone()
        } else {
            node_count += 1;
            format!("N{node_count}")
        };
        identities.insert(node.id.as_str(), key.clone());
        node_keys.push(key);
    }

    if let Some(direction) = model.direction.as_deref() {
        lines.push(format!("direction: {direction}"))?;
    }
    if let Some(title) = source.title {
        lines.push_quoted("title", title)?;
    }
    lines.push("Keys: N nodes; G groups; E edges, source then target.")?;
    if !model.subgraphs.is_empty() {
        lines.push("Local directions inherit unless marked explicit.")?;
    }

    if !model.subgraphs.is_empty() {
        lines.push("Groups:")?;
    }
    for (subgraph, key) in model.subgraphs.iter().zip(&group_keys) {
        lines.admit_node(1)?;
        let canonical = identity(&identities, &subgraph.id)?;
        let mut kind = if canonical == key.as_str() {
            "group".to_owned()
        } else {
            format!("group declaration of {canonical}")
        };
        append_direction(
            &mut kind,
            subgraph.dir.as_deref(),
            subgraph.has_explicit_dir,
        );
        lines.push_quoted(&format!("{key} [{kind}]"), &subgraph.title)?;
        let mut member_keys = Vec::with_capacity(subgraph.nodes.len());
        for member in &subgraph.nodes {
            member_keys.push(identity(&identities, member)?.to_owned());
        }
        lines.push(format!("members {canonical}: {}", member_keys.join(", ")))?;
        lines.details(key, |details| {
            if !subgraph.classes.is_empty() {
                details.field_str_slice("classes", &subgraph.classes)?;
            }
            if let Some(label_type) = subgraph.label_type.as_deref()
                && label_type != "text"
            {
                details.field_str("labelType", label_type)?;
            }
            details.field_json_some("metadata", subgraph.metadata.as_ref())?;
            if !subgraph.styles.is_empty() {
                details.field_str_slice("styles", &subgraph.styles)?;
            }
            Ok(())
        })?;
    }

    struct FlowNodeDecl<'a> {
        key: String,
        prefix: String,
        label: &'a str,
        node: &'a FlowNode,
        keep_source_shape: bool,
    }

    let mut group_vertices = Vec::new();
    let mut pending: BTreeMap<String, FlowNodeDecl<'_>> = BTreeMap::new();
    for (node, key) in model.nodes.iter().zip(node_keys) {
        if node.is_subgraph_anchor() {
            continue;
        }
        let source_shape = node.shape.as_deref();
        let shape = node
            .layout_shape
            .as_deref()
            .or(source_shape)
            .unwrap_or("node");
        let keep_source_shape = source_shape.is_some_and(|src| {
            src != shape
                && !matches!(
                    (src, shape),
                    ("square", "squareRect") | ("round", "roundedRect")
                )
        });
        let prefix = if key.starts_with('G') {
            format!("{key} vertex [{shape}]: ")
        } else {
            format!("{key} [{shape}]: ")
        };
        let label = node.label.as_deref().unwrap_or(&node.id);
        let decl = FlowNodeDecl {
            key,
            prefix,
            label,
            node,
            keep_source_shape,
        };
        if decl.key.starts_with('G') {
            group_vertices.push(decl);
        } else if let Some(previous) = pending.insert(decl.key.clone(), decl) {
            lines.push("Nodes:")?;
            write_record(
                &[
                    RecordPart::Plain(&previous.prefix),
                    RecordPart::Quoted(previous.label),
                ],
                lines,
            )?;
            write_flow_node_details(
                &previous.key,
                previous.node,
                previous.keep_source_shape,
                lines,
            )?;
        }
    }

    if !group_vertices.is_empty() {
        lines.push("Nodes:")?;
        for decl in group_vertices {
            write_record(
                &[
                    RecordPart::Plain(&decl.prefix),
                    RecordPart::Quoted(decl.label),
                ],
                lines,
            )?;
            write_flow_node_details(&decl.key, decl.node, decl.keep_source_shape, lines)?;
        }
    }

    let mut explained_markers = BTreeSet::new();
    let mut explained_strokes = BTreeSet::new();
    for (index, edge) in model.edges.iter().enumerate() {
        lines.admit_node(1)?;
        let key = format!("E{}", index + 1);
        let start = flow_marker_name(edge.start_marker);
        let end = flow_marker_name(edge.end_marker);
        let stroke = match edge.stroke_kind {
            FlowEdgeStroke::Normal => "normal",
            FlowEdgeStroke::Dotted => "dotted",
            FlowEdgeStroke::Thick => "thick",
        };
        let mut marker_key = Vec::new();
        for (kind, description) in [("circle", "circle o"), ("cross", "cross x")] {
            if (start == kind || end == kind) && explained_markers.insert(kind) {
                marker_key.push(description);
            }
        }
        if start == "none" && end == "none" && explained_markers.insert("none") {
            marker_key.push("none empty");
        }
        if !marker_key.is_empty() {
            lines.push(format!(
                "Markers (startMarker/endMarker): {}.",
                marker_key.join("; ")
            ))?;
        }
        if stroke != "normal" && explained_strokes.insert(stroke) {
            let description = match edge.stroke_kind {
                FlowEdgeStroke::Dotted => "dotted ..",
                FlowEdgeStroke::Thick => "thick ==",
                FlowEdgeStroke::Normal => unreachable!(),
            };
            lines.push(format!("Stroke: {description}."))?;
        }
        let line = match edge.stroke_kind {
            FlowEdgeStroke::Normal => "--",
            FlowEdgeStroke::Dotted => "..",
            FlowEdgeStroke::Thick => "==",
        };
        let mut connector = format!(
            "{}{line}{}",
            flow_marker_glyph(edge.start_marker, true),
            flow_marker_glyph(edge.end_marker, false),
        );
        if edge.visibility == FlowEdgeVisibility::Invisible {
            connector.push_str(" (invisible constraint)");
        }
        let from = identity(&identities, &edge.from)?;
        let to = identity(&identities, &edge.to)?;
        let source_node = pending.remove(from);
        let target_node = pending.remove(to);
        let prefix = format!("{key}: ");
        let connector = format!(" {connector} ");
        let mut parts = vec![RecordPart::Plain(&prefix)];
        if let Some(node) = &source_node {
            parts.push(RecordPart::Plain(&node.prefix));
            parts.push(RecordPart::Quoted(node.label));
        } else {
            parts.push(RecordPart::Plain(from));
        }
        parts.push(RecordPart::Plain(&connector));
        if let Some(node) = &target_node {
            parts.push(RecordPart::Plain(&node.prefix));
            parts.push(RecordPart::Quoted(node.label));
        } else {
            parts.push(RecordPart::Plain(to));
        }
        if let Some(label) = edge.label.as_deref().filter(|label| !label.is_empty()) {
            parts.push(RecordPart::Plain(": "));
            parts.push(RecordPart::Quoted(label));
        }
        write_record(&parts, lines)?;
        for decl in [&source_node, &target_node].into_iter().flatten() {
            write_flow_node_details(&decl.key, decl.node, decl.keep_source_shape, lines)?;
        }
        lines.details(&key, |details| {
            details.field_opt_bool_some("animate", edge.animate)?;
            if let Some(animation) = edge.animation.as_deref().filter(|s| !s.is_empty()) {
                details.field_str("animation", animation)?;
            }
            if !edge.classes.is_empty() {
                details.field_str_slice("classes", &edge.classes)?;
            }
            if edge.is_user_defined_id {
                details.field_str("id", &edge.id)?;
            }
            if let Some(interpolate) = edge.interpolate.as_deref().filter(|s| !s.is_empty()) {
                details.field_str("interpolate", interpolate)?;
            }
            if let Some(label_type) = edge.label_type.as_deref()
                && label_type != "text"
            {
                details.field_str("labelType", label_type)?;
            }
            if edge.length != 1 {
                details.field_int("length", edge.length)?;
            }
            details.field_json_some("step", edge.step.as_ref())?;
            if !edge.style.is_empty() {
                details.field_str_slice("style", &edge.style)?;
            }
            Ok(())
        })?;
    }

    if !pending.is_empty() {
        lines.push("Nodes:")?;
        for decl in pending.into_values() {
            write_record(
                &[
                    RecordPart::Plain(&decl.prefix),
                    RecordPart::Quoted(decl.label),
                ],
                lines,
            )?;
            write_flow_node_details(&decl.key, decl.node, decl.keep_source_shape, lines)?;
        }
    }

    if let Some(defaults) = &model.edge_defaults {
        lines.details("edge defaults", |details| {
            if let Some(interpolate) = defaults.interpolate.as_deref().filter(|s| !s.is_empty()) {
                details.field_str("interpolate", interpolate)?;
            }
            if !defaults.style.is_empty() {
                details.field_str_slice("style", &defaults.style)?;
            }
            Ok(())
        })?;
    }
    if !model.tooltips.is_empty() {
        let mut tooltips: Vec<(&str, &str)> = model
            .tooltips
            .iter()
            .map(|(id, tip)| (id.as_str(), tip.as_str()))
            .collect();
        tooltips.sort_unstable_by_key(|(lhs, _)| *lhs);
        for (id, tooltip) in tooltips {
            lines.push_quoted(
                &format!("{} tooltip", authored_identity(&identities, id)),
                tooltip,
            )?;
        }
    }
    {
        let mut styles: Vec<(
            &str,
            usize,
            &merman_model::families::flowchart::FlowSubgraphVertexStyle,
        )> = model.subgraph_vertex_styles.iter().collect();
        styles.sort_unstable_by_key(|(lhs, _, _)| *lhs);
        for (_, ordinal, style) in styles {
            lines.details(&format!("G{} vertex", ordinal + 1), |details| {
                details.field_json("style", style)
            })?;
        }
    }
    for dropped in &model.dropped_subgraph_members {
        lines.push(format!(
            "membership: {} kept in {}; excluded from {}",
            authored_identity(&identities, &dropped.node),
            authored_identity(&identities, &dropped.kept_by),
            authored_identity(&identities, &dropped.dropped_from),
        ))?;
    }

    lines.details("graph", |details| {
        if let Some(acc_descr) = model.acc_descr.as_deref().filter(|s| !s.is_empty()) {
            details.field_str("accDescr", acc_descr)?;
        }
        if let Some(acc_title) = model.acc_title.as_deref().filter(|s| !s.is_empty()) {
            details.field_str("accTitle", acc_title)?;
        }
        if !model.class_defs.is_empty() {
            details.field_json("classDefs", &model.class_defs)?;
        }
        if !model.label_sources.is_empty() {
            details.field_json("labelSources", &model.label_sources)?;
        }
        details.field_source_config(source, true)
    })
}

#[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
fn write_flow_node_details(
    key: &str,
    node: &merman_model::families::flowchart::FlowNode,
    keep_source_shape: bool,
    lines: &mut SemanticRecordWriter<'_>,
) -> Result<()> {
    lines.details(key, |details| {
        details.field_json_some("assetHeight", node.asset_height.as_ref())?;
        details.field_json_some("assetWidth", node.asset_width.as_ref())?;
        if !node.classes.is_empty() {
            details.field_str_slice("classes", &node.classes)?;
        }
        if let Some(constraint) = node.constraint.as_deref().filter(|s| !s.is_empty()) {
            details.field_str("constraint", constraint)?;
        }
        if let Some(form) = node.form.as_deref().filter(|s| !s.is_empty()) {
            details.field_str("form", form)?;
        }
        if node.have_callback {
            details.field_bool("haveCallback", true)?;
        }
        if let Some(icon) = node.icon.as_deref().filter(|s| !s.is_empty()) {
            details.field_str("icon", icon)?;
        }
        if let Some(img) = node.img.as_deref().filter(|s| !s.is_empty()) {
            details.field_str("img", img)?;
        }
        if let Some(label_type) = node.label_type.as_deref()
            && label_type != "text"
        {
            details.field_str("labelType", label_type)?;
        }
        if let Some(link) = node.link.as_deref().filter(|s| !s.is_empty()) {
            details.field_str("link", link)?;
        }
        if let Some(link_target) = node.link_target.as_deref().filter(|s| !s.is_empty()) {
            details.field_str("linkTarget", link_target)?;
        }
        if let Some(pos) = node.pos.as_deref().filter(|s| !s.is_empty()) {
            details.field_str("pos", pos)?;
        }
        if keep_source_shape && let Some(shape) = node.shape.as_deref() {
            details.field_str("shape", shape)?;
        }
        if !node.styles.is_empty() {
            details.field_str_slice("styles", &node.styles)?;
        }
        Ok(())
    })
}

#[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
fn flow_marker_name(marker: merman_model::families::flowchart::FlowEdgeMarker) -> &'static str {
    use merman_model::families::flowchart::FlowEdgeMarker;
    match marker {
        FlowEdgeMarker::None => "none",
        FlowEdgeMarker::Point => "point",
        FlowEdgeMarker::Circle => "circle",
        FlowEdgeMarker::Cross => "cross",
    }
}

#[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
fn flow_marker_glyph(
    marker: merman_model::families::flowchart::FlowEdgeMarker,
    start: bool,
) -> &'static str {
    use merman_model::families::flowchart::FlowEdgeMarker;
    match marker {
        FlowEdgeMarker::None => "",
        FlowEdgeMarker::Point if start => "<",
        FlowEdgeMarker::Point => ">",
        FlowEdgeMarker::Circle => "o",
        FlowEdgeMarker::Cross => "x",
    }
}

#[cfg(feature = "diagram-state")]
fn write_state(
    model: merman_model::families::state::StateTerminalView<'_>,
    source: AsciiSourceContext<'_>,
    lines: &mut SemanticRecordWriter<'_>,
) -> Result<()> {
    use merman_model::families::state::StateStatement;
    use serde_json::Value;

    let mut identities = Identities::new();
    let mut node_keys = Vec::with_capacity(model.nodes().len());
    let mut node_count = 0usize;
    let mut group_count = 0usize;
    for node in model.nodes().iter() {
        let key = if node.is_group {
            group_count += 1;
            format!("G{group_count}")
        } else {
            node_count += 1;
            format!("N{node_count}")
        };
        identities.insert(node.id, key.clone());
        node_keys.push(key);
    }

    lines.push(format!("direction: {}", model.direction()))?;
    if let Some(title) = source.title {
        lines.push_quoted("title", title)?;
    }
    lines.push("Keys: N nodes; G groups; E edges, source then target.")?;
    lines.push("Local directions inherit unless marked explicit.")?;

    if !model.nodes().is_empty() {
        lines.push("Nodes:")?;
        let mut membership: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (node, key) in model.nodes().iter().zip(&node_keys) {
            lines.admit_node(1)?;
            let mut kind = match node.shape {
                "stateStart" => "start",
                "stateEnd" => "end",
                "divider" => "concurrent region",
                "rect" => "state",
                "rectWithTitle" => "state with description",
                "roundedWithTitle" => "composite",
                "noteGroup" => "note group",
                other => other,
            }
            .to_owned();
            if let Some(node_type) = node.node_type
                && !matches!(node_type, "default" | "group")
                && node_type != kind
            {
                kind.push_str(&format!("; type={node_type}"));
            }
            append_direction(&mut kind, node.dir, node.explicit_dir == Some(true));
            if node.is_group {
                kind.insert_str(0, "group; ");
            }
            let prefix = format!("{key} [{kind}]: ");
            let mut record = RecordWriter::new(lines)?;
            record.plain(&prefix)?;
            match node.label.filter(|value| !value.is_null()) {
                Some(Value::String(label)) => {
                    let effective = if label == node.id {
                        match node.shape {
                            "stateStart" => "start",
                            "stateEnd" => "end",
                            "divider" => "concurrent region",
                            _ => label.as_str(),
                        }
                    } else {
                        label.as_str()
                    };
                    record.quoted(effective)?;
                }
                Some(structured) => {
                    record.json_value(structured)?;
                }
                None => {
                    let effective = match node.shape {
                        "stateStart" => "start",
                        "stateEnd" => "end",
                        "divider" => "concurrent region",
                        _ => node.id,
                    };
                    record.quoted(effective)?;
                }
            }
            record.finish()?;

            lines.details(key, |details| {
                if !node.css_classes.is_empty()
                    && !matches!(
                        node.css_classes,
                        "statediagram-state"
                            | "statediagram-note"
                            | "statediagram-state statediagram-cluster"
                            | "statediagram-state statediagram-cluster statediagram-cluster-alt"
                    )
                {
                    details.field_str("cssClasses", node.css_classes)?;
                }
                if !node.css_compiled_styles.is_empty() {
                    details.field_str_slice("cssCompiledStyles", node.css_compiled_styles)?;
                }
                if !node.css_styles.is_empty() {
                    details.field_str_slice("cssStyles", node.css_styles)?;
                }
                if let Some(description) = node.description.filter(|items| !items.is_empty()) {
                    details.field_str_slice("description", description)?;
                }
                if !node.label_style.is_empty() {
                    details.field_str("labelStyle", node.label_style)?;
                }
                if let Some(position) = node.position.filter(|s| !s.is_empty()) {
                    details.field_str("position", position)?;
                }
                Ok(())
            })?;

            if let Some(parent) = node.parent_id {
                let parent_key = identity(&identities, parent)?.to_owned();
                membership.entry(parent_key).or_default().push(key.clone());
            }
        }
        for (group, members) in membership {
            lines.push(format!("members {group}: {}", members.join(", ")))?;
        }
    }

    lines.push("Relationships:")?;
    for (index, edge) in model.edges().iter().enumerate() {
        lines.admit_node(1)?;
        let key = format!("E{}", index + 1);
        let connector = if edge.classes.split_whitespace().any(|c| c == "note-edge") {
            "--"
        } else {
            "-->"
        };
        let from = identity(&identities, edge.start)?;
        let to = identity(&identities, edge.end)?;
        let prefix = format!("{key}: ");
        let connector_str = format!(" {connector} ");
        let mut parts = vec![
            RecordPart::Plain(&prefix),
            RecordPart::Plain(from),
            RecordPart::Plain(&connector_str),
            RecordPart::Plain(to),
        ];
        if !edge.label.is_empty() {
            parts.push(RecordPart::Plain(": "));
            parts.push(RecordPart::Quoted(edge.label));
        }
        write_record(&parts, lines)?;
        if !edge.classes.is_empty() && edge.classes != "transition" {
            lines.details(&key, |details| details.field_str("classes", edge.classes))?;
        }
    }

    // State records (sorted by map key).
    for (id, record) in sorted_map_entries(model.states(), &lines.semantic_resources)? {
        if let Some(doc) = record.doc {
            write_plain_record(
                &format!(
                    "{} authored-document: D{}",
                    authored_identity(&identities, id),
                    doc.index() + 1
                ),
                lines,
            )?;
        }
        lines.details(
            &format!("authored state {}", authored_identity(&identities, id)),
            |details| {
                if !record.classes.is_empty() {
                    details.field_str_slice("classes", &record.classes)?;
                }
                if !record.descriptions.is_empty() {
                    details.field_str_slice("descriptions", &record.descriptions)?;
                }
                if record.id != id {
                    details.field_str("id", &record.id)?;
                }
                details.field_json_some("note", record.note.as_ref())?;
                details.field_opt_bool_some("start", record.start)?;
                if !record.styles.is_empty() {
                    details.field_str_slice("styles", &record.styles)?;
                }
                if !record.text_styles.is_empty() {
                    details.field_str_slice("textStyles", &record.text_styles)?;
                }
                if record.state_type != "default" {
                    details.field_str("type", &record.state_type)?;
                }
                Ok(())
            },
        )?;
    }

    // Links (sorted by map key).
    for (id, link) in sorted_map_entries(model.links(), &lines.semantic_resources)? {
        let mut record = RecordWriter::new(lines)?;
        record.plain(&format!("{} links: ", authored_identity(&identities, id)))?;
        record.json_value(link)?;
        record.finish()?;
    }

    // Flat authored document store.
    let document = model.document();
    if let Some(root) = document.root() {
        write_plain_record(&format!("authored root: D{}", root.index() + 1), lines)?;
    }
    for (doc_id, statements) in document.iter() {
        for (ordinal, statement) in statements.iter().enumerate() {
            let base_scope = format!("authored D{}.{}", doc_id.index() + 1, ordinal + 1);
            match statement {
                StateStatement::Noop => continue,
                StateStatement::AccTitle(text) | StateStatement::AccDescr(text) => {
                    let mut record = RecordWriter::new(lines)?;
                    record.plain(&format!("{base_scope}: "))?;
                    record.json_str(text)?;
                    record.finish()?;
                }
                StateStatement::State(state) => {
                    let owner = format_owner_ids(&state.id, &identities);
                    let scope = format!("{base_scope} state {owner}");
                    if let Some(doc) = state.doc {
                        write_plain_record(
                            &format!("{scope} document: D{}", doc.index() + 1),
                            lines,
                        )?;
                    }
                    lines.details(scope.trim_end(), |details| {
                        write_state_statement_details(state, details)
                    })?;
                }
                StateStatement::Relation(relation) => {
                    let scope = format!("{base_scope} relation ");
                    let mut endpoints = Vec::with_capacity(2);
                    for (endpoint_name, state) in
                        [("state1", &relation.state1), ("state2", &relation.state2)]
                    {
                        let mapped = authored_identity(&identities, &state.id);
                        let endpoint_scope = format!("{scope} {endpoint_name} {mapped}");
                        if let Some(doc) = state.doc {
                            write_plain_record(
                                &format!("{endpoint_scope} document: D{}", doc.index() + 1),
                                lines,
                            )?;
                        }
                        endpoints.push(mapped.to_owned());
                        lines.details(&endpoint_scope, |details| {
                            write_state_statement_details(state, details)
                        })?;
                    }
                    write_plain_record(
                        &format!("{scope}{} --> {}", endpoints[0], endpoints[1]),
                        lines,
                    )?;
                    lines.details(scope.trim_end(), |details| {
                        if let Some(desc) =
                            relation.description.as_deref().filter(|s| !s.is_empty())
                        {
                            details.field_str("description", desc)?;
                        }
                        Ok(())
                    })?;
                }
                StateStatement::ClassDef { id, classes } => {
                    let scope = format!("{base_scope} classDef {id}");
                    lines.details(scope.trim_end(), |details| {
                        if !classes.is_empty() {
                            details.field_str("classes", classes)?;
                        }
                        Ok(())
                    })?;
                }
                StateStatement::ApplyClass { ids, class_name } => {
                    let owner = format_owner_ids(ids, &identities);
                    let scope = format!("{base_scope} applyClass {owner}");
                    lines.details(scope.trim_end(), |details| {
                        details.field_str("styleClass", class_name)
                    })?;
                }
                StateStatement::Style { ids, styles } => {
                    let owner = format_owner_ids(ids, &identities);
                    let scope = format!("{base_scope} style {owner}");
                    lines.details(scope.trim_end(), |details| {
                        details.field_str("styleClass", styles)
                    })?;
                }
                StateStatement::Direction(direction) => {
                    let scope = format!("{base_scope} dir");
                    lines.details(&scope, |details| details.field_str("value", direction))?;
                }
                StateStatement::Click(click) => {
                    let owner = format_owner_ids(&click.id, &identities);
                    let scope = format!("{base_scope} click {owner}");
                    lines.details(scope.trim_end(), |details| {
                        details.field_str("tooltip", &click.tooltip)?;
                        details.field_str("url", &click.url)
                    })?;
                }
            }
        }
    }

    for (index, relation) in model.relations().iter().enumerate() {
        let scope = format!(
            "authored relation {}: {} --> {}",
            index + 1,
            authored_identity(&identities, &relation.id1),
            authored_identity(&identities, &relation.id2),
        );
        lines.details(&scope, |details| {
            details.field_opt_str("relationTitle", relation.relation_title.as_deref())
        })?;
    }

    lines.details("graph", |details| {
        if let Some(acc_descr) = model.acc_descr().filter(|s| !s.is_empty()) {
            details.field_str("accDescr", acc_descr)?;
        }
        if let Some(acc_title) = model.acc_title().filter(|s| !s.is_empty()) {
            details.field_str("accTitle", acc_title)?;
        }
        details.field_source_config(source, true)?;
        if !model.style_classes().is_empty() {
            details.field_json("styleClasses", model.style_classes())?;
        }
        Ok(())
    })
}

#[cfg(feature = "diagram-state")]
fn format_owner_ids(ids: &str, identities: &Identities<'_>) -> String {
    ids.split(',')
        .map(|id| authored_identity(identities, id.trim()))
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(feature = "diagram-state")]
fn write_state_statement_details(
    state: &merman_model::families::state::StateStatementState,
    details: &mut DetailRecord<'_, '_>,
) -> Result<()> {
    #[derive(serde::Serialize)]
    struct NoteFields<'a> {
        position: &'a Option<String>,
        text: &'a str,
    }
    if !state.classes.is_empty() {
        details.field_str_slice("classes", &state.classes)?;
    }
    if let Some(desc) = state.description.as_deref().filter(|s| !s.is_empty()) {
        details.field_str("description", desc)?;
    }
    if !state.descriptions.is_empty() {
        details.field_str_slice("descriptions", &state.descriptions)?;
    }
    if let Some(note) = &state.note {
        details.field_json(
            "note",
            &NoteFields {
                position: &note.position,
                text: &note.text,
            },
        )?;
    }
    details.field_opt_bool_some("start", state.start)?;
    if !state.styles.is_empty() {
        details.field_str_slice("styles", &state.styles)?;
    }
    if !state.text_styles.is_empty() {
        details.field_str_slice("textStyles", &state.text_styles)?;
    }
    if state.ty != "default" {
        details.field_str("type", &state.ty)?;
    }
    Ok(())
}

fn append_direction(kind: &mut String, direction: Option<&str>, explicit: bool) {
    if let Some(direction) = direction {
        if explicit {
            kind.push_str(&format!("; direction={direction} (explicit)"));
        } else {
            kind.push_str("; direction=inherited");
        }
    }
}

fn identity<'a>(identities: &'a Identities<'_>, id: &str) -> Result<&'a str> {
    identities
        .get(id)
        .map(String::as_str)
        .ok_or_else(invalid_projection)
}

fn authored_identity<'a>(identities: &'a Identities<'_>, id: &'a str) -> &'a str {
    identities.get(id).map_or(id, String::as_str)
}

fn invalid_projection() -> AsciiError {
    AsciiError::UnsupportedFeature {
        diagram_type: "graph",
        feature: "invalid serialized semantic projection",
    }
}
