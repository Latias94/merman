//! Source-faithful labels and frozen Flowchart render facts.

use super::{
    FlowEdge, FlowNode, FlowSubgraph, FlowchartLabelSourceOwner, FlowchartModel,
    FlowchartRenderLabelSources, FlowchartSubgraphStyles,
};
use crate::grid::{GridInlinePlacements, GridPlacementOwner};
use crate::{OperationControl, OperationControlResult};
use rustc_hash::{FxHashMap, FxHashSet};

/// Frozen render facts and a shared view of canonical authored subgraph CSS.
#[doc(hidden)]
#[derive(Debug, Clone, Default)]
pub struct FlowchartRenderContext {
    labels: FlowchartRenderLabelSources,
    styles: FlowchartSubgraphStyles,
    collapsed_subgraphs: FxHashSet<String>,
    collapsed_replacements: FxHashMap<String, String>,
    subgraph_color_ordinals: FxHashMap<String, usize>,
    node_dom_indices: FxHashMap<String, usize>,
    grid_placements: GridInlinePlacements,
    agentflow_connector_start: Option<usize>,
}

use super::render_graph::{RenderEdge, RenderGraph, RenderNode};
impl FlowchartRenderContext {
    #[inline]
    pub fn render_node_label<'a>(&'a self, node: &'a RenderNode) -> Option<&'a str> {
        self.labels.node_source(&node.id).or(node.label.as_deref())
    }
    #[inline]
    pub fn render_edge_label<'a>(&'a self, i: usize, edge: &'a RenderEdge) -> Option<&'a str> {
        self.labels.edge_source(i).or(edge.label.as_deref())
    }

    /// Inherits canonical labels and CSS without adding collapse facts or source-assigned IDs.
    /// The canonical model already accounts for the shared allocations.
    pub fn from_render_graph(model: &RenderGraph) -> Self {
        Self {
            labels: model.label_sources.clone(),
            styles: model.subgraph_vertex_styles.clone(),
            ..Self::default()
        }
    }

    pub fn from_model(model: &FlowchartModel) -> Self {
        Self {
            labels: model.label_sources.clone(),
            styles: model.subgraph_vertex_styles.clone(),
            ..Self::default()
        }
    }

    /// Checks the relationships represented by these completed output facts.
    ///
    /// The caller admits model complexity and retained context before allocating these linear
    /// indexes. Registration history and hidden-container ancestry cannot be recovered from the
    /// projected graph; this method does not authenticate that history or impose a DOM upper bound.
    pub fn validate_for_model_controlled(
        &self,
        model: &FlowchartModel,
        control: &OperationControl,
    ) -> OperationControlResult<Result<(), &'static str>> {
        self.validate_rows(
            &model.nodes,
            |node| node.id.as_str(),
            model.edges.len(),
            &model.subgraphs,
            &model.label_sources,
            &model.subgraph_vertex_styles,
            control,
        )
    }
    pub(crate) fn validate_for_graph_controlled(
        &self,
        model: &RenderGraph,
        control: &OperationControl,
    ) -> OperationControlResult<Result<(), &'static str>> {
        self.validate_rows(
            &model.nodes,
            |node| node.id.as_str(),
            model.edges.len(),
            &model.subgraphs,
            &model.label_sources,
            &model.subgraph_vertex_styles,
            control,
        )
    }
    pub(crate) fn retained_bytes_for_graph(&self, model: &RenderGraph) -> usize {
        self.retained_bytes_with_labels(self.labels.unshared_retained_bytes(&model.label_sources))
    }
    #[allow(clippy::too_many_arguments)]
    fn validate_rows<N>(
        &self,
        nodes: &[N],
        id: impl Fn(&N) -> &str,
        edge_count: usize,
        subgraphs: &[FlowSubgraph],
        labels: &FlowchartRenderLabelSources,
        styles: &FlowchartSubgraphStyles,
        control: &OperationControl,
    ) -> OperationControlResult<Result<(), &'static str>> {
        control.checkpoint()?;
        let mut node_ids = FxHashSet::default();
        if labels.has_node_sources()
            || self.labels.has_node_sources()
            || !self.collapsed_replacements.is_empty()
            || !self.node_dom_indices.is_empty()
        {
            for node in nodes {
                control.checkpoint()?;
                node_ids.insert(id(node));
            }
        }
        let mut subgraph_ids = FxHashSet::default();
        if !self.collapsed_subgraphs.is_empty()
            || !self.collapsed_replacements.is_empty()
            || !self.subgraph_color_ordinals.is_empty()
            || !self.node_dom_indices.is_empty()
        {
            for subgraph in subgraphs {
                control.checkpoint()?;
                subgraph_ids.insert(subgraph.id.as_str());
            }
        }

        if let Err(message) =
            labels.validate_with_node_ids(edge_count, subgraphs, &node_ids, control)?
        {
            return Ok(Err(message));
        }
        if !self.labels.shares_storage_with(labels) {
            if let Err(message) = self
                .labels
                .validate_with_node_ids(edge_count, subgraphs, &node_ids, control)?
            {
                return Ok(Err(message));
            }
            if let Err(message) = self
                .labels
                .validate_compatible_with_controlled(labels, control)?
            {
                return Ok(Err(message));
            }
        }
        if let Err(message) = styles.validate_subgraphs_controlled(subgraphs, control)? {
            return Ok(Err(message));
        }
        if let Err(message) = self
            .styles
            .validate_subgraphs_controlled(subgraphs, control)?
        {
            return Ok(Err(message));
        }

        for id in &self.collapsed_subgraphs {
            control.checkpoint()?;
            if !subgraph_ids.contains(id.as_str()) {
                return Ok(Err(
                    "flowchart collapsed subgraph refers to an unknown subgraph",
                ));
            }
        }
        for (id, replacement) in &self.collapsed_replacements {
            control.checkpoint()?;
            // All canonical nodes remain in the identity domain even when collapse hides them.
            if !node_ids.contains(id.as_str()) && !subgraph_ids.contains(id.as_str()) {
                return Ok(Err(
                    "flowchart collapsed replacement refers to an unknown node or subgraph",
                ));
            }
            if !self.collapsed_subgraphs.contains(replacement) {
                return Ok(Err(
                    "flowchart collapsed replacement target is not a collapsed subgraph",
                ));
            }
            if id == replacement {
                return Ok(Err("flowchart collapsed replacement targets itself"));
            }
        }

        let mut palette_ordinals = FxHashSet::default();
        for (id, ordinal) in &self.subgraph_color_ordinals {
            control.checkpoint()?;
            if !subgraph_ids.contains(id.as_str()) {
                return Ok(Err(
                    "flowchart palette ordinal refers to an unknown subgraph",
                ));
            }
            if *ordinal >= subgraph_ids.len() {
                return Ok(Err("flowchart palette ordinal is out of range"));
            }
            if !palette_ordinals.insert(*ordinal) {
                return Ok(Err("flowchart palette ordinals must be distinct"));
            }
        }
        let mut dom_ordinals = FxHashSet::default();
        for (id, ordinal) in &self.node_dom_indices {
            control.checkpoint()?;
            if !node_ids.contains(id.as_str()) && !subgraph_ids.contains(id.as_str()) {
                return Ok(Err(
                    "flowchart DOM ordinal refers to an unknown node or subgraph",
                ));
            }
            if !dom_ordinals.insert(*ordinal) {
                return Ok(Err("flowchart DOM ordinals must be distinct"));
            }
        }
        let id_for_owner = |owner| match owner {
            GridPlacementOwner::Vertex(slot) if self.grid_node_owner(slot) == owner => {
                nodes.get(slot).map(&id)
            }
            GridPlacementOwner::Vertex(_) => None,
            GridPlacementOwner::Connector(slot) => self
                .agentflow_connector_start
                .and_then(|start| start.checked_add(slot))
                .and_then(|slot| nodes.get(slot))
                .map(&id),
            GridPlacementOwner::Subgraph(slot) => {
                subgraphs.get(slot).map(|graph| graph.id.as_str())
            }
        };
        if let Err(message) = self
            .grid_placements
            .validate_owners_controlled(id_for_owner, control)?
        {
            return Ok(Err(message));
        }
        control.checkpoint()?;
        Ok(Ok(()))
    }

    /// Freezes source-authored collapse facts alongside the model's shared label and CSS tables.
    #[doc(hidden)]
    pub fn from_render_graph_controlled(
        model: &RenderGraph,
        control: &OperationControl,
    ) -> OperationControlResult<Self> {
        Self::from_source(
            &model.label_sources,
            &model.subgraph_vertex_styles,
            &model.subgraphs,
            control,
        )
    }
    /// Freezes source-authored collapse facts alongside the model's shared label and CSS tables.
    #[doc(hidden)]
    pub fn from_source_model_controlled(
        model: &FlowchartModel,
        control: &OperationControl,
    ) -> OperationControlResult<Self> {
        Self::from_source(
            &model.label_sources,
            &model.subgraph_vertex_styles,
            &model.subgraphs,
            control,
        )
    }
    fn from_source(
        labels: &FlowchartRenderLabelSources,
        styles: &FlowchartSubgraphStyles,
        subgraphs: &[FlowSubgraph],
        control: &OperationControl,
    ) -> OperationControlResult<Self> {
        let mut collapsed = FxHashSet::default();
        for group in subgraphs {
            control.checkpoint()?;
            if group
                .metadata
                .as_ref()
                .and_then(|data| data.get("view"))
                .and_then(serde_json::Value::as_str)
                == Some("collapsed")
            {
                collapsed.insert(group.id.clone());
            }
        }
        Ok(Self::new(
            labels.clone(),
            styles.clone(),
            collapsed,
            subgraphs,
        ))
    }

    /// Freezes label, CSS, and collapse facts for the supplied canonical subgraph order.
    pub fn new(
        labels: FlowchartRenderLabelSources,
        styles: FlowchartSubgraphStyles,
        collapsed_subgraphs: FxHashSet<String>,
        subgraphs: &[FlowSubgraph],
    ) -> Self {
        let collapsed_replacements = build_collapsed_replacements(&collapsed_subgraphs, subgraphs);
        Self {
            labels,
            styles,
            collapsed_subgraphs,
            collapsed_replacements,
            subgraph_color_ordinals: build_subgraph_color_ordinals(subgraphs),
            ..Self::default()
        }
    }

    /// Installs the validated inline placements from the family's successful replay.
    pub fn set_grid_placements(&mut self, placements: GridInlinePlacements) {
        self.grid_placements = placements;
    }

    /// Borrows the sparse inline Grid placements in family owner slots.
    pub fn grid_placements(&self) -> &GridInlinePlacements {
        &self.grid_placements
    }

    /// Resolves a slot in `FlowchartModel::nodes` to the underlying Grid owner.
    pub fn grid_node_owner(&self, node_slot: usize) -> GridPlacementOwner {
        match self
            .agentflow_connector_start
            .and_then(|start| node_slot.checked_sub(start))
        {
            Some(slot) => GridPlacementOwner::Connector(slot),
            None => GridPlacementOwner::Vertex(node_slot),
        }
    }

    #[cfg(feature = "diagram-agentflow")]
    pub(in crate::families) fn set_agentflow_grid_placements(
        &mut self,
        placements: GridInlinePlacements,
        connector_start: usize,
    ) {
        self.set_grid_placements(placements);
        self.agentflow_connector_start = Some(connector_start);
    }

    #[inline]
    pub fn has_node_dom_indices(&self) -> bool {
        !self.node_dom_indices.is_empty()
    }

    #[inline]
    pub fn has_collapsed_replacements(&self) -> bool {
        !self.collapsed_replacements.is_empty()
    }

    /// Replaces the family-assigned DOM ordinals as one complete indexed data set.
    pub fn set_node_dom_indices(&mut self, indices: impl IntoIterator<Item = (String, usize)>) {
        self.node_dom_indices = indices.into_iter().collect();
    }

    /// Returns a parser-assigned DOM ordinal when the family owns node registration.
    #[doc(hidden)]
    #[inline]
    pub fn node_dom_index(&self, id: &str) -> Option<usize> {
        self.node_dom_indices.get(id).copied()
    }

    /// Replaces the visible-container mapping with the family's complete frozen result.
    pub fn set_collapsed_replacements(
        &mut self,
        replacements: impl IntoIterator<Item = (String, String)>,
    ) {
        self.collapsed_replacements = replacements.into_iter().collect();
    }

    /// Replaces the palette ordinals with the family's complete frozen result.
    pub fn set_subgraph_color_ordinals(
        &mut self,
        ordinals: impl IntoIterator<Item = (String, usize)>,
    ) {
        self.subgraph_color_ordinals = ordinals.into_iter().collect();
    }

    /// Returns the container's palette ordinal, independent of model storage order.
    #[doc(hidden)]
    pub fn subgraph_color_ordinal(&self, id: &str) -> Option<usize> {
        self.subgraph_color_ordinals.get(id).copied()
    }

    #[doc(hidden)]
    pub fn node_label_for_render<'a>(&'a self, node: &'a FlowNode) -> Option<&'a str> {
        self.labels.node_label_for_render(node)
    }

    #[doc(hidden)]
    pub fn svg_text_source(&self, owner: FlowchartLabelSourceOwner<'_>) -> Option<&str> {
        self.labels.svg_text_source(owner)
    }

    #[doc(hidden)]
    /// Returns the source-faithful label for one edge at its semantic model ordinal.
    ///
    /// The ordinal is required because Mermaid permits duplicate edge ids.
    pub fn edge_label_for_render<'a>(
        &'a self,
        semantic_index: usize,
        edge: &'a FlowEdge,
    ) -> Option<&'a str> {
        self.labels.edge_label_for_render(semantic_index, edge)
    }

    #[doc(hidden)]
    pub fn subgraph_title_for_render<'a>(
        &'a self,
        declaration_ordinal: usize,
        subgraph: &'a FlowSubgraph,
    ) -> &'a str {
        self.labels
            .subgraph_title_for_render(declaration_ordinal, subgraph)
    }

    #[doc(hidden)]
    pub fn effective_subgraph_css<'a>(
        &'a self,
        declaration_ordinal: usize,
        subgraph: &'a FlowSubgraph,
    ) -> (&'a [String], &'a [String]) {
        self.styles
            .effective_subgraph_css(declaration_ordinal, subgraph)
    }

    #[doc(hidden)]
    pub fn contains_subgraph_vertex(&self, id: &str) -> bool {
        self.styles.contains_subgraph_vertex(id)
    }

    /// Returns whether the parser attached Mermaid's collapsed view to this subgraph.
    #[doc(hidden)]
    pub fn is_subgraph_collapsed(&self, id: &str) -> bool {
        self.collapsed_subgraphs.contains(id)
    }

    /// Returns the visible collapsed subgraph that replaces this node, when the node is hidden
    /// beneath a collapsed subgraph. The visible collapsed subgraph itself is not replaced.
    #[doc(hidden)]
    #[inline]
    pub fn collapsed_replacement(&self, id: &str) -> Option<&str> {
        self.collapsed_replacements.get(id).map(String::as_str)
    }

    pub fn retained_bytes(&self) -> usize {
        self.retained_bytes_with_labels(self.labels.retained_bytes())
    }

    fn retained_bytes_with_labels(&self, label_bytes: usize) -> usize {
        label_bytes
            .saturating_add(self.grid_placements.retained_bytes())
            .saturating_add(
                self.collapsed_subgraphs
                    .iter()
                    .map(String::len)
                    .sum::<usize>(),
            )
            .saturating_add(self.collapsed_replacements.iter().fold(
                0usize,
                |total, (id, replacement)| {
                    total
                        .saturating_add(id.len())
                        .saturating_add(replacement.len())
                },
            ))
            .saturating_add(
                self.subgraph_color_ordinals
                    .keys()
                    .chain(self.node_dom_indices.keys())
                    .fold(0usize, |total, id| {
                        total
                            .saturating_add(id.len())
                            .saturating_add(std::mem::size_of::<usize>())
                    }),
            )
    }

    /// Counts context text not already owned by this model's shared label allocation.
    pub fn retained_bytes_for_model(&self, model: &FlowchartModel) -> usize {
        self.retained_bytes_with_labels(self.labels.unshared_retained_bytes(&model.label_sources))
    }
}

fn build_subgraph_color_ordinals(subgraphs: &[FlowSubgraph]) -> FxHashMap<String, usize> {
    let ids: FxHashSet<&str> = subgraphs.iter().map(|graph| graph.id.as_str()).collect();
    let mut forest = crate::ContainmentForest::new();
    for graph in subgraphs.iter().rev() {
        for child in &graph.nodes {
            if ids.contains(child.as_str()) {
                forest.set_parent(child.as_str(), graph.id.as_str());
            }
        }
    }
    let mut children: FxHashMap<&str, Vec<&str>> = FxHashMap::default();
    for graph in subgraphs {
        if let Some(parent) = forest.parent_of(graph.id.as_str()) {
            children.entry(parent).or_default().push(graph.id.as_str());
        }
    }
    // Jison stores containers when they close. A containment preorder restores declaration
    // order and keeps each slot stable when the same container is rendered collapsed.
    let mut pending: Vec<_> = subgraphs
        .iter()
        .rev()
        .filter(|graph| !forest.contains_child(graph.id.as_str()))
        .map(|graph| graph.id.as_str())
        .collect();
    let mut ordinals = FxHashMap::default();
    while let Some(id) = pending.pop() {
        if ordinals.contains_key(id) {
            continue;
        }
        ordinals.insert(id.to_owned(), ordinals.len());
        if let Some(children) = children.get(id) {
            pending.extend(children.iter().rev().copied());
        }
    }
    ordinals
}

fn build_collapsed_replacements(
    collapsed_subgraphs: &FxHashSet<String>,
    subgraphs: &[FlowSubgraph],
) -> FxHashMap<String, String> {
    if collapsed_subgraphs.is_empty() {
        return FxHashMap::default();
    }
    let subgraph_ids: FxHashSet<&str> = subgraphs.iter().map(|sg| sg.id.as_str()).collect();
    let mut forest = crate::ContainmentForest::new();
    for subgraph in subgraphs.iter().rev() {
        for child in &subgraph.nodes {
            if subgraph_ids.contains(child.as_str()) {
                forest.set_parent(child.as_str(), subgraph.id.as_str());
            }
        }
    }

    // ContainmentForest already rejected cycle-closing assignments. Cache misses as
    // well as hits so an entirely expanded branch also costs one walk in total.
    let mut ancestors = FxHashMap::default();
    let mut path = Vec::new();
    let mut replacements = FxHashMap::default();
    for subgraph in subgraphs {
        let mut current = Some(subgraph.id.as_str());
        let mut outermost = None;
        while let Some(id) = current {
            if let Some(&known) = ancestors.get(id) {
                outermost = known;
                break;
            }
            path.push(id);
            current = forest.parent_of(id);
        }
        while let Some(id) = path.pop() {
            if outermost.is_none() && collapsed_subgraphs.contains(id) {
                outermost = Some(id);
            }
            ancestors.insert(id, outermost);
        }
        let Some(ancestor) = outermost else {
            continue;
        };
        if subgraph.id != ancestor {
            replacements.insert(subgraph.id.clone(), ancestor.to_string());
        }
        for child in &subgraph.nodes {
            if child == ancestor {
                continue;
            }
            if subgraph_ids.contains(child.as_str())
                && forest.parent_of(child.as_str()) != Some(subgraph.id.as_str())
            {
                continue;
            }
            replacements.insert(child.clone(), ancestor.to_string());
        }
    }
    replacements
}

#[cfg(test)]
mod collapsed_tests {
    use super::*;

    fn group(id: usize, child: usize) -> FlowSubgraph {
        FlowSubgraph {
            id: id.to_string(),
            nodes: vec![child.to_string()],
            title: String::new(),
            dir: None,
            has_explicit_dir: false,
            label_type: None,
            classes: Vec::new(),
            styles: Vec::new(),
            metadata: None,
        }
    }

    #[test]
    fn deepest_first_walk_caches_the_outermost_collapse() {
        let groups: Vec<_> = (1..=20_000).map(|i| group(i, i - 1)).collect();
        let collapsed = ["1", "4096", "19999"]
            .map(str::to_owned)
            .into_iter()
            .collect();
        let replacements = build_collapsed_replacements(&collapsed, &groups);
        assert_eq!(replacements.len(), 19_999);
        assert!(replacements.values().all(|id| id == "19999"));
    }

    #[test]
    fn cycle_closing_and_self_parent_assignments_are_ignored() {
        let groups = [group(1, 2), group(2, 3), group(3, 1), group(4, 4)];
        let collapsed = ["1", "2", "4"].map(str::to_owned).into_iter().collect();
        let replacements = build_collapsed_replacements(&collapsed, &groups);
        assert_eq!(replacements.len(), 2);
        assert_eq!(replacements["1"], "2");
        assert_eq!(replacements["3"], "2");
    }
}

#[cfg(test)]
#[path = "presentation_tests.rs"]
mod tests;
