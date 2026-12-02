use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;

use super::complexity::StateRecords;
use super::{StateDocument, StateLinks, StateRecord, StateRelation, StateStyleClass};
use crate::resources::ModelComplexity;

#[derive(Debug, Clone, Default)]
pub struct StateDiagramRenderModel {
    /// Canonical statements and document relationships; nested JSON is an explicit projection.
    pub document: StateDocument,
    pub direction: String,
    pub acc_title: Option<String>,
    pub acc_descr: Option<String>,
    pub nodes: Vec<StateDiagramRenderNode>,
    pub edges: Vec<StateDiagramRenderEdge>,
    pub relations: Vec<StateRelation>,
    pub links: HashMap<String, StateLinks>,
    pub states: HashMap<String, StateRecord>,
    pub style_classes: IndexMap<String, StateStyleClass>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StateModelFields<'a> {
    direction: &'a str,
    #[serde(rename = "accTitle")]
    acc_title: &'a Option<String>,
    #[serde(rename = "accDescr")]
    acc_descr: &'a Option<String>,
    nodes: &'a [StateDiagramRenderNode],
    edges: &'a [StateDiagramRenderEdge],
    relations: &'a [StateRelation],
    links: &'a HashMap<String, StateLinks>,
    states: StateRecords<'a>,
    #[serde(rename = "styleClasses")]
    style_classes: &'a IndexMap<String, StateStyleClass>,
}

impl StateDiagramRenderModel {
    fn fields(&self) -> StateModelFields<'_> {
        StateModelFields {
            direction: &self.direction,
            acc_title: &self.acc_title,
            acc_descr: &self.acc_descr,
            nodes: &self.nodes,
            edges: &self.edges,
            relations: &self.relations,
            links: &self.links,
            states: StateRecords {
                states: &self.states,
                include_documents: false,
            },
            style_classes: &self.style_classes,
        }
    }

    pub fn model_complexity(&self) -> ModelComplexity {
        let mut result = ModelComplexity::from_serializable(&self.fields());
        let documents = self.document.complexities();
        for state in self.states.values() {
            if let Some(doc) = state.doc.and_then(|id| documents.get(id.0)).copied() {
                result.items = result.items.saturating_add(doc.items);
                result.text_bytes = result.text_bytes.saturating_add(doc.text_bytes);
                // The old wire shape places a document array below root, states map and state.
                result.nesting_depth = result.nesting_depth.max(2usize.saturating_add(doc.depth));
            }
        }
        result.nesting_depth = result.nesting_depth.max(self.authored_parent_depth());
        result
    }

    fn authored_parent_depth(&self) -> usize {
        if !self.nodes.iter().any(|node| node.parent_id.is_some()) {
            return 0;
        }
        let mut slots = HashMap::new();
        let mut parents = Vec::new();
        if slots.try_reserve(self.nodes.len()).is_err()
            || parents.try_reserve_exact(self.nodes.len()).is_err()
        {
            return usize::MAX;
        }
        for (slot, node) in self.nodes.iter().enumerate() {
            slots.insert(node.id.as_str(), slot);
        }
        parents.extend(self.nodes.iter().map(|node| {
            node.parent_id
                .as_deref()
                .and_then(|id| slots.get(id).copied())
        }));
        Self::effective_parent_depth(&parents, || Ok(()), || usize::MAX, |_| 0)
            .unwrap_or_else(|depth| depth)
    }

    /// Validates the final ordinal forest and returns the largest number of parent links.
    #[doc(hidden)]
    pub fn effective_parent_depth<E>(
        parents: &[Option<usize>],
        mut on_step: impl FnMut() -> Result<(), E>,
        allocation_failure: impl Fn() -> E,
        invalid_parent: impl Fn(usize) -> E,
    ) -> Result<usize, E> {
        const VISITING: usize = usize::MAX;
        on_step()?;
        let mut depths = Vec::new();
        depths
            .try_reserve_exact(parents.len())
            .map_err(|_| allocation_failure())?;
        depths.resize(parents.len(), 0);
        let mut path = Vec::new();
        let mut maximum = 0;
        for start in 0..parents.len() {
            on_step()?;
            let mut next = Some(start);
            let mut depth = loop {
                let Some(slot) = next else { break 0 };
                match depths[slot] {
                    VISITING => return Err(invalid_parent(slot)),
                    0 => {
                        on_step()?;
                        path.try_reserve(1).map_err(|_| allocation_failure())?;
                        path.push(slot);
                        depths[slot] = VISITING;
                        next = parents[slot];
                        if next.is_some_and(|parent| parent >= parents.len()) {
                            return Err(invalid_parent(slot));
                        }
                    }
                    depth => break depth,
                }
            };
            while let Some(slot) = path.pop() {
                on_step()?;
                depth += 1;
                depths[slot] = depth;
            }
            maximum = maximum.max(depth);
        }
        Ok(maximum.saturating_sub(1))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StateDiagramRenderNode {
    pub id: String,
    #[serde(default, rename = "labelStyle")]
    pub label_style: String,
    #[serde(default)]
    pub label: Option<Value>,
    #[serde(default)]
    pub description: Option<Vec<String>>,
    #[serde(default, rename = "domId")]
    pub dom_id: String,
    #[serde(default, rename = "isGroup")]
    pub is_group: bool,
    #[serde(default, rename = "type")]
    pub node_type: Option<String>,
    #[serde(default, rename = "parentId")]
    pub parent_id: Option<String>,
    #[serde(default, rename = "cssClasses")]
    pub css_classes: String,
    #[serde(default, rename = "cssCompiledStyles")]
    pub css_compiled_styles: Vec<String>,
    #[serde(default, rename = "cssStyles")]
    pub css_styles: Vec<String>,
    #[serde(default)]
    pub dir: Option<String>,
    // Kept as parser-internal provenance for the ASCII adapter. Mermaid 11.17.2 no longer
    // exposes this rollback-era field in the render model or compatibility JSON.
    #[serde(skip)]
    pub explicit_dir: Option<bool>,
    #[serde(default)]
    pub padding: Option<f64>,
    /// True when `padding` comes from the parser's default. Direct models leave this false.
    #[serde(skip)]
    pub padding_is_parser_default: bool,
    #[serde(default)]
    pub rx: Option<f64>,
    #[serde(default)]
    pub ry: Option<f64>,
    pub shape: String,
    #[serde(default)]
    pub position: Option<String>,
    /// Palette slot assigned to composite state containers by Mermaid's depth-first data fetcher.
    #[serde(default, rename = "colorIndex")]
    pub color_index: Option<usize>,
    /// Width at which state labels wrap; populated from `state.wrappingWidth`.
    #[serde(default, rename = "wrappingWidth")]
    pub wrapping_width: Option<f64>,
    /// Minimum label width for non-container state nodes; populated from `state.minNodeWidth`.
    #[serde(default, rename = "minWidth")]
    pub min_width: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct StateDiagramRenderEdge {
    pub id: String,
    pub start: String,
    pub end: String,
    #[serde(default)]
    pub classes: String,
    #[serde(default, rename = "arrowTypeEnd")]
    pub arrow_type_end: String,
    #[serde(default)]
    pub label: String,
}
