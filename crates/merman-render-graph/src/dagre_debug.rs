//! Dagre diagnostic graph labels owned by the renderer rather than the layout solver.

use dugong::graphlib::Graph;
use dugong::{EdgeLabel, GraphLabel, NodeLabel};
use serde_json::Value;
use std::collections::BTreeMap;
use std::ops::Deref;
use std::sync::Arc;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct DagreDebugEdgeLabel {
    pub layout: EdgeLabel,
    pub extras: Arc<BTreeMap<String, Value>>,
}

impl Deref for DagreDebugEdgeLabel {
    type Target = EdgeLabel;

    fn deref(&self) -> &Self::Target {
        &self.layout
    }
}

pub type DagreDebugGraph = Graph<NodeLabel, DagreDebugEdgeLabel, GraphLabel>;
