use crate::families::flowchart::FlowEdgeDefaults;
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Source-authored style, interaction, and label facts, excluded from Mermaid compatibility JSON.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AgentflowAuthoredStyles {
    #[serde(default)]
    pub nodes: HashMap<String, AgentflowNodeAttributes>,
    #[serde(default)]
    pub edges: HashMap<String, AgentflowEdgeAttributes>,
    #[serde(default)]
    pub subgraph_classes: HashMap<String, Vec<String>>,
    #[serde(default)]
    pub subgraph_label_types: HashMap<String, String>,
    #[serde(default)]
    pub class_defs: IndexMap<String, Vec<String>>,
    #[serde(default)]
    pub edge_defaults: Option<FlowEdgeDefaults>,
    #[serde(default)]
    pub tooltips: HashMap<String, String>,
}

/// Authored label kind, classes, CSS, and admitted interaction for a node.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AgentflowNodeAttributes {
    #[serde(default)]
    pub label_type: Option<String>,
    pub classes: Vec<String>,
    pub styles: Vec<String>,
    pub link: Option<String>,
    pub link_target: Option<String>,
    pub have_callback: bool,
}

/// Authored label kind, classes, CSS, curve, and animation for an edge.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AgentflowEdgeAttributes {
    #[serde(default)]
    pub label_type: Option<String>,
    pub classes: Vec<String>,
    pub styles: Vec<String>,
    pub interpolate: Option<String>,
    pub animate: Option<bool>,
    pub animation: Option<String>,
}

impl AgentflowAuthoredStyles {
    /// Borrows the canonical CSS declaration lists without building a Flowchart model.
    #[doc(hidden)]
    pub fn declaration_styles(&self) -> impl Iterator<Item = &[String]> {
        self.class_defs
            .values()
            .map(Vec::as_slice)
            .chain(self.nodes.values().map(|node| node.styles.as_slice()))
            .chain(self.edges.values().map(|edge| edge.styles.as_slice()))
            .chain(self.edge_defaults.iter().map(|edge| edge.style.as_slice()))
    }

    pub fn node_label_type(&self, id: &str) -> Option<&str> {
        self.nodes
            .get(id)
            .map(|node| node.label_type.as_deref().unwrap_or("text"))
    }

    pub fn edge_label_type(&self, id: &str) -> Option<&str> {
        self.edges
            .get(id)
            .and_then(|edge| edge.label_type.as_deref())
    }
}
