use indexmap::IndexMap;
#[cfg(all(feature = "links", not(feature = "rich-html")))]
use merman_markup::plain::sanitize_text_controlled;
#[cfg(all(feature = "links", feature = "rich-html"))]
use merman_markup::sanitize::sanitize_text_controlled;
#[cfg(feature = "links")]
use merman_markup::url::format_url_with_checkpoints;
#[cfg(any(
    feature = "links",
    all(test, any(feature = "diagram-flowchart", feature = "diagram-swimlane"))
))]
use merman_model::config::MermaidConfig;
use merman_model::warnings::{DiagramWarningFact, FLOWCHART_UNKNOWN_STYLE_TARGET_WARNING_RULE_ID};
use merman_model::{OperationControl, OperationControlResult};
use std::borrow::Cow;
use std::collections::HashMap;

#[cfg(feature = "links")]
use super::ClickAction;
use super::{
    Edge, EdgeDefaults, EdgeName, FlowNodeProvenance, FlowSubGraph, Node, NodeAction, Result,
    ShapeData, ShapeDataDocument, StatementEvent, StatementReplay, Stmt,
    apply_shape_data_value_to_node, value_to_bool, value_to_string,
};
use super::{FlowSubgraphVertexStyle, FlowchartSubgraphStyles};
use crate::flowchart::retained::{
    RetainedMaterialization, extend_styles, style_size, unique_link_style_positions,
};
use crate::grid::InlineGridReplay;

pub(super) struct FlowchartSemanticContext<'a, 'ast> {
    pub(super) nodes: &'a mut Vec<Node<'ast>>,
    pub(super) occurrence_slots: std::vec::IntoIter<Option<usize>>,
    pub(super) node_index: HashMap<&'ast str, usize>,
    pub(super) edges: &'a mut [Edge<'ast>],
    pub(super) first_edge_indices: &'a HashMap<EdgeName<'ast>, usize>,
    pub(super) active_edge_count: usize,
    pub(super) retained: &'a mut RetainedMaterialization,
    pub(super) subgraphs: &'a mut Vec<FlowSubGraph>,
    pub(super) subgraph_declaration_owners: &'a [usize],
    pub(super) subgraph_vertex_styles: &'a mut FlowchartSubgraphStyles,
    #[cfg(feature = "presentation")]
    pub(super) collapsed_subgraphs: Option<&'a mut rustc_hash::FxHashSet<String>>,
    pub(super) grid_replay: Option<&'a mut InlineGridReplay>,
    pub(super) retain_manual_pins: bool,
    pub(super) vertex_calls: &'a mut Vec<usize>,
    pub(super) warning_facts: &'a mut Vec<DiagramWarningFact>,
    pub(super) class_defs: &'a mut IndexMap<String, Vec<String>>,
    #[cfg(feature = "links")]
    pub(super) tooltips: &'a mut HashMap<String, String>,
    pub(super) edge_defaults: &'a mut EdgeDefaults,
    #[cfg(feature = "links")]
    pub(super) security_level_loose: bool,
    #[cfg(feature = "links")]
    pub(super) config: &'a MermaidConfig,
    pub(super) shape_data_documents:
        &'a HashMap<String, std::result::Result<ShapeDataDocument, String>>,
    pub(super) control: &'a OperationControl,
}

pub(super) fn apply_semantic_statements<'ast, Text: AsRef<str> + 'ast>(
    ast: &'ast impl StatementReplay<Text>,
    ctx: &mut FlowchartSemanticContext<'_, 'ast>,
) -> OperationControlResult<Result<()>> {
    ctx.apply_statements(ast)
}

impl<'ast> FlowchartSemanticContext<'_, 'ast> {
    fn apply_statements<Text: AsRef<str> + 'ast>(
        &mut self,
        ast: &'ast impl StatementReplay<Text>,
    ) -> OperationControlResult<Result<()>> {
        let mut active_subgraphs = HashMap::new();
        let mut vertex_css: HashMap<String, Option<FlowSubgraphVertexStyle>> =
            HashMap::with_capacity(self.subgraphs.len());
        for (index, subgraph) in self.subgraphs.iter().enumerate() {
            if index % 128 == 0 {
                self.control.checkpoint()?;
            }
            vertex_css.insert(subgraph.id.clone(), None);
        }
        let mut next_built_subgraph_index = 0usize;
        for (visited, event) in ast.walk().enumerate() {
            if visited.is_multiple_of(128) {
                self.control.checkpoint()?;
            }
            let StatementEvent::Enter(stmt) = event else {
                let owner = self
                    .subgraph_declaration_owners
                    .get(next_built_subgraph_index)
                    .copied();
                let Some((owner, subgraph)) = owner
                    .and_then(|owner| self.subgraphs.get(owner).map(|subgraph| (owner, subgraph)))
                else {
                    return Ok(Err(
                        "flowchart subgraph replay diverged from the built model".to_string(),
                    ));
                };
                active_subgraphs.insert(subgraph.id.clone(), owner);
                next_built_subgraph_index = next_built_subgraph_index.saturating_add(1);
                continue;
            };

            match stmt {
                Stmt::Subgraph(_) | Stmt::AccessibilityValue(_) => {}
                Stmt::Style(s) => {
                    if self.active_edge_index(&s.target).is_some() {
                        continue;
                    }
                    let copies = 1 + usize::from(vertex_css.contains_key(&s.target));
                    let (bytes, _) = style_size(&s.styles, self.control)?;
                    if let Err(error) = self.retained.charge(copies, bytes, s.styles.len()) {
                        return Ok(Err(error.into()));
                    }
                    let idx = self.node_index[s.target.as_str()];
                    self.vertex_calls.push(idx);
                    let is_new_vertex = !std::mem::replace(&mut self.nodes[idx].seen, true);
                    if let Some(style) = vertex_css.get_mut(&s.target) {
                        extend_styles(
                            &mut style.get_or_insert_default().styles,
                            &s.styles,
                            self.control,
                        )?;
                    }
                    if is_new_vertex {
                        let mut warning = DiagramWarningFact::new(
                            FLOWCHART_UNKNOWN_STYLE_TARGET_WARNING_RULE_ID,
                            format!(
                                "Style applied to unknown node \"{}\". This may indicate a typo. The node will be created automatically.",
                                s.target
                            ),
                        );
                        if let Some(span) = s.target_span {
                            warning = warning.with_span(span);
                        }
                        self.warning_facts.push(warning);
                    }
                    // Without metadata, addVertex also creates/updates the vertex whose ID
                    // belongs to a completed subgraph. Its separate CSS owner remains intact.
                    self.nodes[idx].provenance = FlowNodeProvenance::Authored;
                    extend_styles(&mut self.nodes[idx].styles, &s.styles, self.control)?;
                }
                Stmt::ClassDef(c) => {
                    let (bytes, _) = style_size(&c.styles, self.control)?;
                    if let Err(error) = self.retained.charge(c.ids.len(), bytes, c.styles.len()) {
                        return Ok(Err(error.into()));
                    }
                    for (index, id) in c.ids.iter().enumerate() {
                        if index % 128 == 0 {
                            self.control.checkpoint()?;
                        }
                        let styles = if let Some(styles) = self.class_defs.get_mut(id) {
                            styles
                        } else {
                            if let Err(error) = self.retained.charge(1, id.len(), 1) {
                                return Ok(Err(error.into()));
                            }
                            self.class_defs.entry(id.clone()).or_default()
                        };
                        extend_styles(styles, &c.styles, self.control)?;
                    }
                }
                Stmt::ClassAssign(c) => {
                    let copies = self.class_copy_count(
                        c.targets.iter().map(String::as_str),
                        &active_subgraphs,
                        &vertex_css,
                    )?;
                    if let Err(error) = self.retained.charge(copies, c.class_name.len(), 1) {
                        return Ok(Err(error.into()));
                    }
                    for (index, target) in c.targets.iter().enumerate() {
                        if index % 128 == 0 {
                            self.control.checkpoint()?;
                        }
                        if let Some(style) = vertex_css.get_mut(target).and_then(Option::as_mut) {
                            style.classes.push(c.class_name.clone());
                        }
                        self.add_class_to_target(target, &c.class_name, &active_subgraphs)?;
                    }
                }
                #[cfg(not(feature = "links"))]
                Stmt::Click(_) => {
                    return Ok(Err(
                        merman_model::source::SourceCapability::Links.to_string()
                    ));
                }
                #[cfg(feature = "links")]
                Stmt::Click(c) => {
                    if c.ids.is_empty() {
                        continue;
                    }
                    let tooltip = c
                        .tooltip
                        .as_deref()
                        .map(|raw| sanitize_text_controlled(raw, self.config, self.control))
                        .transpose()?;
                    let mut budget = *self.retained;
                    let mut link_count = 0;
                    for (index, id) in c.ids.iter().enumerate() {
                        if (index + 1).is_multiple_of(128) {
                            self.control.checkpoint()?;
                        }
                        let (bytes, items) = tooltip
                            .as_ref()
                            .map_or((0, 0), |text| (text.len().saturating_add(id.len()), 1));
                        let class_copies =
                            self.class_destinations(id, &active_subgraphs, &vertex_css);
                        if let Err(error) = budget
                            .charge(1, bytes, items)
                            .and_then(|()| budget.charge(class_copies, "clickable".len(), 1))
                        {
                            return Ok(Err(error.into()));
                        }
                        if self.seen_node_index(id).is_some() {
                            link_count += 1;
                        }
                    }
                    let link = match &c.action {
                        ClickAction::Link { href, target } if link_count > 0 => {
                            let link = format_url_with_checkpoints(href, self.config, || {
                                self.control.checkpoint()
                            })?;
                            let bytes = link
                                .as_ref()
                                .map_or(0, String::len)
                                .saturating_add(target.as_ref().map_or(0, String::len));
                            if let Err(error) = budget.charge(link_count, bytes, 0) {
                                return Ok(Err(error.into()));
                            }
                            link
                        }
                        _ => None,
                    };
                    *self.retained = budget;
                    for (index, id) in c.ids.iter().enumerate() {
                        if index % 128 == 0 {
                            self.control.checkpoint()?;
                        }
                        if let Some(tooltip) = &tooltip {
                            self.tooltips.insert(id.clone(), tooltip.clone());
                        }
                        if let Some(style) = vertex_css.get_mut(id).and_then(Option::as_mut) {
                            style.classes.push("clickable".to_string());
                        }
                        self.add_class_to_target(id, "clickable", &active_subgraphs)?;

                        let id = id.as_str();
                        match &c.action {
                            ClickAction::Link { target, .. } => {
                                if let Some(idx) = self.seen_node_index(id) {
                                    self.nodes[idx].link.clone_from(&link);
                                    self.nodes[idx].link_target = target.clone();
                                }
                            }
                            ClickAction::Callback => {
                                if self.security_level_loose
                                    && let Some(idx) = self.seen_node_index(id)
                                {
                                    self.nodes[idx].have_callback = true;
                                }
                            }
                        }
                    }
                }
                Stmt::LinkStyle(ls) => {
                    if ls.styles.is_empty() && ls.interpolate.is_none() {
                        continue;
                    }
                    let positions = match unique_link_style_positions(
                        &ls.positions,
                        self.active_edge_count,
                        self.control,
                    )? {
                        Ok(positions) => positions,
                        Err(index) => {
                            return Ok(Err(format!(
                                "The index {index} for linkStyle is out of bounds. Valid indices for linkStyle are between 0 and {}. (Help: Ensure that the index is within the range of existing edges.)",
                                self.active_edge_count.saturating_sub(1)
                            )));
                        }
                    };
                    let (bytes, has_fill) = style_size(&ls.styles, self.control)?;
                    let add_fill = !ls.styles.is_empty() && !has_fill;
                    let bytes =
                        bytes.saturating_add(ls.interpolate.as_ref().map_or(0, String::len));
                    let items = ls.styles.len() + usize::from(ls.interpolate.is_some());
                    if let Err(error) = self.retained.charge(positions.len(), bytes, items) {
                        return Ok(Err(error.into()));
                    }
                    if add_fill
                        && let Err(error) = self.retained.charge(
                            positions.iter().flatten().count(),
                            "fill:none".len(),
                            1,
                        )
                    {
                        return Ok(Err(error.into()));
                    }
                    for (ordinal, position) in positions.into_iter().enumerate() {
                        if ordinal.is_multiple_of(128) {
                            self.control.checkpoint()?;
                        }
                        let (styles, interpolate) = if let Some(index) = position {
                            let edge = &mut self.edges[index];
                            (&mut edge.style, &mut edge.interpolate)
                        } else {
                            (
                                &mut self.edge_defaults.style,
                                &mut self.edge_defaults.interpolate,
                            )
                        };
                        if ls.interpolate.is_some() {
                            interpolate.clone_from(&ls.interpolate);
                        }
                        if !ls.styles.is_empty() {
                            styles.clear();
                            extend_styles(styles, &ls.styles, self.control)?;
                            if add_fill && position.is_some() {
                                styles.push("fill:none".into());
                            }
                        }
                    }
                }
                Stmt::ShapeData { target, data, .. } => {
                    // The grammar first adds the bare vertex, then applies its metadata.
                    let target = target.as_ref();
                    if self.active_edge_index(target).is_none() {
                        let idx = self.node_index[target];
                        self.vertex_calls.push(idx);
                        self.nodes[idx].seen = true;
                        if let Some(style) = vertex_css.get_mut(target) {
                            style.get_or_insert_default();
                        }
                    }
                    if let Err(error) = self.apply_shape_data(target, data, &active_subgraphs)? {
                        return Ok(Err(error));
                    }
                }
                Stmt::Chain {
                    node_groups,
                    edge_segments,
                } => {
                    let mut node_groups = ast.arena().node_groups(node_groups.clone());
                    let edge_segments = ast.arena().edge_segments(edge_segments.clone());
                    let first_group = node_groups.next().expect("chain has a first group");
                    if let Err(error) = self.observe_node_group(
                        ast,
                        first_group,
                        &active_subgraphs,
                        &mut vertex_css,
                    )? {
                        return Ok(Err(error));
                    }
                    for (next_group, segment) in node_groups.zip(edge_segments) {
                        if let Err(error) = self.observe_node_group(
                            ast,
                            next_group,
                            &active_subgraphs,
                            &mut vertex_css,
                        )? {
                            return Ok(Err(error));
                        }
                        if let Err(error) = self.activate_edges(segment.edge_count())? {
                            return Ok(Err(error));
                        }
                    }
                }
                Stmt::Node(index) => {
                    if let Err(error) = self.observe_node_group(
                        ast,
                        std::slice::from_ref(ast.arena().node(*index)),
                        &active_subgraphs,
                        &mut vertex_css,
                    )? {
                        return Ok(Err(error));
                    }
                }
                Stmt::Direction(_) => {}
            }
        }

        if self.occurrence_slots.len() != 0
            || self.active_edge_count != self.edges.len()
            || next_built_subgraph_index != self.subgraph_declaration_owners.len()
        {
            return Ok(Err(
                "flowchart semantic replay did not consume the built model".to_string(),
            ));
        }
        for (index, (id, style)) in vertex_css.into_iter().enumerate() {
            if index % 128 == 0 {
                self.control.checkpoint()?;
            }
            if let Some(style) = style
                && let Some(&declaration_ordinal) = active_subgraphs.get(&id)
            {
                // Every completed declaration with this id resolves to the same canonical
                // FlowDB group, including CSS authored between repeated declarations.
                self.subgraph_vertex_styles
                    .insert(id, declaration_ordinal, style);
            }
        }
        self.control.checkpoint()?;
        Ok(Ok(()))
    }

    fn observe_node_group<Text: AsRef<str> + 'ast>(
        &mut self,
        ast: &'ast impl StatementReplay<Text>,
        nodes: &'ast [NodeAction<Text>],
        active_subgraphs: &HashMap<String, usize>,
        vertex_css: &mut HashMap<String, Option<FlowSubgraphVertexStyle>>,
    ) -> OperationControlResult<Result<()>> {
        let mut pending_shape_data: Option<(&'ast str, &ShapeData)> = None;
        for (index, node) in nodes.iter().enumerate() {
            if index % 128 == 0 {
                self.control.checkpoint()?;
            }
            let id = node.id.as_ref();
            let attributes = ast.arena().node_attributes(node);
            if let Some(idx) = self
                .occurrence_slots
                .next()
                .expect("built vertex occurrence")
            {
                self.vertex_calls.push(idx);
                if let Some(style) = vertex_css.get_mut(id) {
                    style.get_or_insert_default();
                }

                let target = &mut self.nodes[idx];
                target.seen = true;
                if let Some(attributes) = attributes {
                    if let Some(label) = &attributes.label {
                        target.label = Some(Cow::Borrowed(label.text.as_ref()));
                        target.label_type = label.kind.clone();
                    }
                    if let Some(shape) = &attributes.shape {
                        target.shape = Some(Cow::Borrowed(shape.as_ref()));
                    }
                }
            }

            // A styledVertex calls setClass after addVertex, even when addVertex routed
            // to an edge. Each comma-separated ID can also own a vertex and subgraph.
            let classes = attributes.map_or(&[][..], |attributes| attributes.classes.as_slice());
            if !classes.is_empty() {
                let copies = self.class_copy_count(id.split(','), active_subgraphs, vertex_css)?;
                let (bytes, _) = style_size(classes, self.control)?;
                if let Err(error) = self.retained.charge(copies, bytes, classes.len()) {
                    return Ok(Err(error.into()));
                }
            }
            for class_name in classes {
                for target in id.split(',') {
                    if let Some(style) = vertex_css.get_mut(target).and_then(Option::as_mut) {
                        style.classes.push(class_name.clone());
                    }
                    self.add_class_to_target(target, class_name, active_subgraphs)?;
                }
            }

            // Jison reduces `node shapeData & styledVertex` after adding styledVertex.
            // Keep only that pending metadata call, including when both IDs are the same.
            if let Some((target, data)) = pending_shape_data
                && let Err(error) = self.apply_shape_data(target, data, active_subgraphs)?
            {
                return Ok(Err(error));
            }
            pending_shape_data = attributes
                .and_then(|attributes| attributes.shape_data.as_ref())
                .map(|data| (id, data));
        }
        if let Some((target, data)) = pending_shape_data
            && let Err(error) = self.apply_shape_data(target, data, active_subgraphs)?
        {
            return Ok(Err(error));
        }
        Ok(Ok(()))
    }

    fn apply_shape_data(
        &mut self,
        target: &'ast str,
        data: &ShapeData,
        active_subgraphs: &HashMap<String, usize>,
    ) -> OperationControlResult<Result<()>> {
        let document = match Self::shape_data_document(self.shape_data_documents, &data.yaml) {
            Ok(document) => document,
            Err(error) => return Ok(Err(error)),
        };
        let value = &document.value;
        // FlowDB routes metadata to an already declared subgraph before checking edge IDs.
        if let Some(&slot) = active_subgraphs.get(target)
            && self.apply_shape_data_to_subgraph(slot, target, value)
        {
            if let Some(replay) = &mut self.grid_replay
                && let Some(metadata) = value.as_object()
            {
                replay
                    .subgraphs
                    .update(slot, metadata, Some(data.span), document.grid_nonfinite);
            }
            return Ok(Ok(()));
        }
        if let Some(edge_index) = self.active_edge_index(target) {
            // FlowDB's addVertex updates only the first edge with this raw ID.
            self.apply_shape_data_to_edge(edge_index, value)?;
            return Ok(Ok(()));
        }

        let idx = self.ensure_authored_node(target);
        self.vertex_calls.push(idx);
        if let Err(error) = apply_shape_data_value_to_node(&mut self.nodes[idx], document) {
            return Ok(Err(error));
        }
        if let Some(replay) = &mut self.grid_replay
            && let Some(metadata) = value.as_object()
        {
            replay
                .vertices
                .update(idx, metadata, Some(data.span), document.grid_nonfinite);
        } else if self.retain_manual_pins
            && let Some(pin_x) = value
                .get("x")
                .and_then(serde_json::Value::as_f64)
                .filter(|number| number.is_finite())
            && let Some(pin_y) = value
                .get("y")
                .and_then(serde_json::Value::as_f64)
                .filter(|number| number.is_finite())
        {
            self.nodes[idx].pin = Some(((pin_x, pin_y), data.span));
        }
        Ok(Ok(()))
    }

    fn class_copy_count<'id>(
        &self,
        targets: impl Iterator<Item = &'id str>,
        active_subgraphs: &HashMap<String, usize>,
        vertex_css: &HashMap<String, Option<FlowSubgraphVertexStyle>>,
    ) -> OperationControlResult<usize> {
        let mut copies: usize = 0;
        for (index, target) in targets.enumerate() {
            if (index + 1).is_multiple_of(128) {
                self.control.checkpoint()?;
            }
            copies = copies.saturating_add(self.class_destinations(
                target,
                active_subgraphs,
                vertex_css,
            ));
        }
        Ok(copies)
    }

    fn class_destinations(
        &self,
        target: &str,
        active_subgraphs: &HashMap<String, usize>,
        vertex_css: &HashMap<String, Option<FlowSubgraphVertexStyle>>,
    ) -> usize {
        usize::from(active_subgraphs.contains_key(target))
            + usize::from(self.seen_node_index(target).is_some())
            + usize::from(self.active_edge_index(target).is_some())
            + usize::from(vertex_css.get(target).is_some_and(Option::is_some))
    }

    fn add_class_to_target(
        &mut self,
        target: &str,
        class_name: &str,
        active_subgraphs: &HashMap<String, usize>,
    ) -> OperationControlResult<()> {
        self.control.checkpoint()?;
        if let Some(&idx) = active_subgraphs.get(target) {
            self.subgraphs[idx].classes.push(class_name.to_string());
        }
        if let Some(idx) = self.seen_node_index(target) {
            self.nodes[idx].classes.push(class_name.to_string());
        }
        if let Some(edge_index) = self.active_edge_index(target)
            && let Some(edge) = self.edges.get_mut(edge_index)
        {
            edge.classes.push(class_name.to_string());
        }
        Ok(())
    }

    fn seen_node_index(&self, id: &str) -> Option<usize> {
        self.node_index
            .get(id)
            .copied()
            .filter(|&slot| self.nodes[slot].seen)
    }

    fn active_edge_index(&self, id: &str) -> Option<usize> {
        // FlowDB finds the first matching raw ID among the edges added so far.
        self.first_edge_indices
            .get(&EdgeName::Authored(id))
            .copied()
            .filter(|&index| index < self.active_edge_count)
    }

    fn activate_edges(&mut self, count: usize) -> OperationControlResult<Result<()>> {
        let Some(edge_end) = self.active_edge_count.checked_add(count) else {
            return Ok(Err("flowchart edge replay index overflow".to_string()));
        };
        if edge_end > self.edges.len() {
            return Ok(Err(
                "flowchart edge replay diverged from the built model".to_string()
            ));
        }
        if let Some(algo) = &self.edge_defaults.interpolate
            && let Err(error) = self.retained.charge(count, algo.len(), 1)
        {
            return Ok(Err(error.into()));
        }
        for (index, edge_index) in (self.active_edge_count..edge_end).enumerate() {
            if index % 128 == 0 {
                self.control.checkpoint()?;
            }
            // FlowDB captures the default at addSingleLink; later explicit overrides still win.
            self.edges[edge_index]
                .interpolate
                .clone_from(&self.edge_defaults.interpolate);
        }
        self.active_edge_count = edge_end;
        Ok(Ok(()))
    }

    fn shape_data_document<'b>(
        documents: &'b HashMap<String, std::result::Result<ShapeDataDocument, String>>,
        yaml: &str,
    ) -> Result<&'b ShapeDataDocument> {
        match documents
            .get(yaml)
            .expect("flowchart shape data must be prepared before semantic construction")
        {
            Ok(document) => Ok(document),
            Err(error) => Err(format!("Invalid shapeData: {error}")),
        }
    }

    fn apply_shape_data_to_subgraph(
        &mut self,
        subgraph_index: usize,
        target: &str,
        value: &serde_json::Value,
    ) -> bool {
        let Some(map) = value.as_object() else {
            return false;
        };
        let Some(subgraph) = self.subgraphs.get_mut(subgraph_index) else {
            return false;
        };
        if subgraph.id != target {
            return false;
        }

        if map.is_empty() {
            return true;
        }
        let metadata = subgraph
            .metadata
            .get_or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
        let Some(metadata_map) = metadata.as_object_mut() else {
            *metadata = serde_json::Value::Object(serde_json::Map::new());
            unreachable!("subgraph metadata was replaced with an object");
        };
        for (key, item) in map {
            metadata_map.insert(key.clone(), item.clone());
        }

        #[cfg(feature = "presentation")]
        if map.contains_key("view") {
            if metadata_map.get("view").and_then(serde_json::Value::as_str) == Some("collapsed") {
                if let Some(collapsed_subgraphs) = self.collapsed_subgraphs.as_deref_mut() {
                    collapsed_subgraphs.insert(target.to_string());
                }
            } else {
                if let Some(collapsed_subgraphs) = self.collapsed_subgraphs.as_deref_mut() {
                    collapsed_subgraphs.remove(target);
                }
            }
        }
        true
    }

    fn apply_shape_data_to_edge(
        &mut self,
        edge_index: usize,
        value: &serde_json::Value,
    ) -> OperationControlResult<()> {
        let Some(map) = value.as_object() else {
            return Ok(());
        };
        self.control.checkpoint()?;
        let Some(edge) = self.edges.get_mut(edge_index) else {
            return Ok(());
        };
        for (key, value) in map {
            match key.as_str() {
                "animate" => {
                    if value.is_null() {
                        edge.animate = None;
                    } else if let Some(value) = value_to_bool(value) {
                        edge.animate = Some(value);
                    }
                }
                "animation" => {
                    if value.is_null() {
                        edge.animation = None;
                    } else if let Some(value) = value_to_string(value) {
                        edge.animation = Some(value);
                    }
                }
                "curve" => {
                    if value.is_null() {
                        edge.interpolate = None;
                    } else if let Some(value) = value_to_string(value) {
                        edge.interpolate = Some(value);
                    }
                }
                "step" => {
                    if let Some(step) = value
                        .as_f64()
                        .filter(|step| super::FlowEdge::is_valid_step(*step))
                    {
                        edge.step = Some(step);
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn ensure_authored_node(&mut self, id: &'ast str) -> usize {
        if let Some(&idx) = self.node_index.get(id) {
            self.nodes[idx].provenance = FlowNodeProvenance::Authored;
            return idx;
        }
        let idx = self.nodes.len();
        self.nodes
            .push(Node::new(Cow::Borrowed(id), FlowNodeProvenance::Authored));
        self.node_index.insert(id, idx);
        idx
    }
}

#[cfg(all(test, any(feature = "diagram-flowchart", feature = "diagram-swimlane")))]
mod tests {
    use super::super::{FlowchartBuildState, tests::parse_ast};
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn replay_edge_ids_follow_the_active_prefix_and_keep_the_first_slot() {
        let input = concat!(
            "flowchart TD\n",
            "L_A_B_C_0[Before]\n",
            "style L_A_B_C_0 fill:red\n",
            "class L_A_B_C_0 early\n",
            "linkStyle default interpolate basis\n",
            "A_B --> C\n",
            "L_A_B_C_0@{ animate: true }\n",
            "style L_A_B_C_0 fill:blue\n",
            "class L_A_B_C_0 middle\n",
            "linkStyle default interpolate linear\n",
            "A --> B_C\n",
            "linkStyle 1 stroke:green\n",
            "class L_A_B_C_0 after\n",
            "X L_A_B_C_0@--> Y\n",
            "U L_P_Q_0@--> V\n",
            "P --> Q\n",
            "L_P_Q_0@{ animate: true }\n",
            "class L_P_Q_0 namedOwner\n",
        );
        let model = parse_ast(input)
            .into_model(
                "flowchart-v2",
                &MermaidConfig::empty_object(),
                None,
                None,
                &OperationControl::new(),
            )
            .unwrap()
            .unwrap();

        let node = model
            .nodes
            .iter()
            .find(|node| node.id == "L_A_B_C_0")
            .unwrap();
        assert_eq!(node.styles, ["fill:red"]);
        assert_eq!(node.classes, ["early", "middle", "after"]);

        let [first, duplicate, fallback, named, generated] = model.edges.as_slice() else {
            panic!("expected five edges");
        };
        assert_eq!(first.id, "L_A_B_C_0");
        assert_eq!(first.classes, ["middle", "after"]);
        assert_eq!(first.animate, Some(true));
        assert_eq!(first.interpolate.as_deref(), Some("basis"));
        assert_eq!(duplicate.id, first.id);
        assert!(duplicate.classes.is_empty());
        assert_eq!(duplicate.animate, None);
        assert_eq!(duplicate.interpolate.as_deref(), Some("linear"));
        assert_eq!(duplicate.style, ["stroke:green", "fill:none"]);
        assert_eq!(fallback.id, "L_X_Y_0");
        assert!(!fallback.is_user_defined_id);
        assert_eq!(named.id, "L_P_Q_0");
        assert!(named.is_user_defined_id);
        assert_eq!(named.animate, Some(true));
        assert_eq!(named.classes, ["namedOwner"]);
        assert_eq!(generated.id, named.id);
        assert!(!generated.is_user_defined_id);
        assert_eq!(generated.animate, None);
        assert!(generated.classes.is_empty());
    }

    #[test]
    #[cfg(all(feature = "css-styles", feature = "links"))]
    fn class_and_click_lists_and_inline_classes_cancel_during_target_projection() {
        let ids = (0..256)
            .map(|index| format!("n{index}"))
            .collect::<Vec<_>>();
        let declarations = ids.join(" & ");
        let targets = ids.join(",");
        let inline = ids
            .iter()
            .map(|id| format!("{id}:::hot"))
            .collect::<Vec<_>>()
            .join(" & ");
        let config = MermaidConfig::empty_object();
        for body in [
            format!("{declarations}\nclass {targets} hot"),
            format!("{declarations}\nclick {targets} call cb()"),
            inline,
        ] {
            let source = format!("flowchart TD\n{body}\n");
            let ast = parse_ast(&source);
            let mut build = FlowchartBuildState::new(HashSet::new());
            build
                .add_statements(&ast, &OperationControl::new())
                .unwrap()
                .unwrap();
            let FlowchartBuildState {
                mut nodes,
                occurrence_slots,
                node_index,
                mut edges,
                first_edge_indices,
                ..
            } = build;
            let mut subgraphs = Vec::new();
            let mut subgraph_vertex_styles = FlowchartSubgraphStyles::default();
            let mut vertex_calls = Vec::new();
            let mut warning_facts = Vec::new();
            let mut class_defs = IndexMap::new();
            let mut tooltips = HashMap::new();
            let mut edge_defaults = EdgeDefaults {
                style: Vec::new(),
                interpolate: None,
            };
            let shape_data_documents = HashMap::new();
            let control = OperationControl::new();
            control.cancel_after_checkpoints(8);
            let mut context = FlowchartSemanticContext {
                nodes: &mut nodes,
                occurrence_slots: occurrence_slots.into_iter(),
                node_index,
                edges: &mut edges,
                first_edge_indices: &first_edge_indices,
                active_edge_count: 0,
                retained: &mut RetainedMaterialization::default(),
                subgraphs: &mut subgraphs,
                subgraph_declaration_owners: &[],
                subgraph_vertex_styles: &mut subgraph_vertex_styles,
                #[cfg(feature = "presentation")]
                collapsed_subgraphs: None,
                grid_replay: None,
                retain_manual_pins: false,
                vertex_calls: &mut vertex_calls,
                warning_facts: &mut warning_facts,
                class_defs: &mut class_defs,
                tooltips: &mut tooltips,
                edge_defaults: &mut edge_defaults,
                security_level_loose: true,
                config: &config,
                shape_data_documents: &shape_data_documents,
                control: &control,
            };
            assert!(matches!(
                apply_semantic_statements(&ast, &mut context),
                Err(merman_model::OperationCancelled { .. })
            ));
            let styled = nodes.iter().filter(|node| !node.classes.is_empty()).count();
            assert!(styled > 0 && styled < ids.len(), "{styled}");
        }
    }

    #[test]
    fn flowchart_retained_directives_reject_amplification() {
        let targets = "a,".repeat(128) + "a";
        let payload = "x".repeat(160_000);
        let positions = (0..129)
            .map(|index| index.to_string())
            .collect::<Vec<_>>()
            .join(",");
        let edges = "a --> b\n".repeat(129);
        for body in [
            format!("classDef {targets} fill:{payload}"),
            format!("class {targets} {payload}"),
            format!("{targets}:::{payload}"),
            format!("click {targets} href \"https://example.com\" \"{payload}\""),
            format!("{edges}linkStyle {positions} stroke:{payload}"),
            format!(
                "classDef {targets} fill:{}\nclassDef {targets} stroke:{}",
                &payload[..80_000],
                &payload[..80_000]
            ),
            format!("classDef {}a fill:red,stroke:blue", "a,".repeat(100_000)),
        ] {
            let ast = parse_ast(&format!("flowchart TB\na\n{body}\n"));
            let error = ast
                .into_model(
                    "flowchart-v2",
                    &MermaidConfig::empty_object(),
                    None,
                    None,
                    &OperationControl::new(),
                )
                .unwrap()
                .unwrap_err();
            assert_eq!(error, crate::flowchart::retained::LIMIT_ERROR);
        }
    }

    #[test]
    fn flowchart_click_sanitizes_once_and_link_style_deduplicates_with_last_write_winning() {
        let targets = (0..96).map(|index| format!("n{index}")).collect::<Vec<_>>();
        let tooltip = "<b>text</b>".repeat(64);
        let positions = "0,".repeat(25_000) + "0";
        let source = format!(
            "flowchart TB\n{}\nclick {} href \"https://example.com\" \"{tooltip}\" _blank\na --> b\nlinkStyle {positions} interpolate basis stroke:{}\nlinkStyle 0,0 stroke:blue\n",
            targets.join(" & "),
            targets.join(","),
            "x".repeat(80_000)
        );
        let ast = parse_ast(&source);
        let control = OperationControl::new();
        control.cancel_after_checkpoints(1_200);
        let model = ast
            .into_model(
                "flowchart-v2",
                &MermaidConfig::empty_object(),
                None,
                None,
                &control,
            )
            .unwrap()
            .unwrap();
        let expected = sanitize_text_controlled(
            &tooltip,
            &MermaidConfig::empty_object(),
            &OperationControl::new(),
        )
        .unwrap();
        assert!(!expected.is_empty());
        assert!(targets.iter().all(|id| model.tooltips[id] == expected));
        assert_eq!(model.nodes[0].link.as_deref(), Some("https://example.com/"));
        assert_eq!(model.nodes[0].link_target.as_deref(), Some("_blank"));
        assert_eq!(model.edges[0].style, ["stroke:blue", "fill:none"]);
        assert_eq!(model.edges[0].interpolate.as_deref(), Some("basis"));
    }

    #[test]
    fn flowchart_link_style_reports_first_invalid_index_before_materialization() {
        let ast = parse_ast("flowchart TB\na --> b\nlinkStyle 0,0,7,9 stroke:red\n");
        let error = ast
            .into_model(
                "flowchart-v2",
                &MermaidConfig::empty_object(),
                None,
                None,
                &OperationControl::new(),
            )
            .unwrap()
            .unwrap_err();
        assert_eq!(
            error,
            "The index 7 for linkStyle is out of bounds. Valid indices for linkStyle are between 0 and 0. (Help: Ensure that the index is within the range of existing edges.)"
        );
    }

    #[test]
    fn flowchart_rejects_empty_link_style_without_styles_or_interpolate() {
        for source in [
            "flowchart TB\na --> b\nlinkStyle 7\n",
            "flowchart TB\na --> b\nlinkStyle default\n",
        ] {
            let control = OperationControl::new();
            let lexer = crate::flowchart::FlowchartLexer::new(source).with_control(&control);
            assert!(
                crate::flowchart::parse_flowchart(lexer, &control, 500, source.len())
                    .unwrap()
                    .is_err(),
                "expected empty linkStyle rejection for {source:?}"
            );
        }
    }
}
