//! Operation-local ownership of generated Flowchart-family SVG identifiers.
//!
//! Semantic Mermaid identifiers remain observable through `data-id`/`data-et`. They are not used
//! as generated DOM identifiers because nodes, clusters, lanes, edges, accessibility metadata,
//! filters, markers, root-theme resources, and prepared-text labels all share one SVG namespace.

use merman_model::families::flowchart::render_graph::RenderNodeIndex;
use merman_render_core::{LayoutNode, SwimlaneLaneLayout, SwimlaneNodeLayout, svg_css::SvgId};
use rustc_hash::{FxHashMap, FxHashSet};

use super::{FlowchartDocumentId, FlowchartDocumentScope};
use crate::projection::{FlowchartEdgeKey, FlowchartRenderEdgeRef};

/// Stores the document scope and the SVG-specific owner indices.
#[derive(Debug)]
pub struct FlowchartDocumentIds {
    scope: FlowchartDocumentScope,
    edge_ids: FxHashSet<FlowchartEdgeKey>,
    lane_ids: FxHashMap<String, usize>,
    synthetic_label_ids: FxHashMap<String, usize>,
}

#[derive(Clone, Copy)]
pub struct FlowchartDocumentIdRequest<'plan, 'data> {
    pub diagram_id: SvgId<'plan>,
    pub edge_order: &'plan [FlowchartRenderEdgeRef<'data>],
    pub node_dom_index: &'plan FxHashMap<&'data str, usize>,
    pub subgraph_index_by_id: &'plan FxHashMap<&'data str, usize>,
    pub layout_nodes: &'data [LayoutNode],
    pub swimlane_nodes: Option<&'data [SwimlaneNodeLayout]>,
    pub swimlane_lanes: Option<&'data [SwimlaneLaneLayout]>,
}

/// Generated IDs with borrowed node and subgraph ordinals from the SVG context.
#[derive(Clone, Copy)]
pub struct FlowchartDocumentIdView<'a> {
    ids: &'a FlowchartDocumentIds,
    frozen: Option<&'a RenderNodeIndex>,
    node_dom_index: &'a FxHashMap<&'a str, usize>,
    subgraph_index_by_id: &'a FxHashMap<&'a str, usize>,
}

impl<'plan> FlowchartDocumentIdRequest<'plan, '_> {
    pub fn view(self, ids: &'plan FlowchartDocumentIds) -> FlowchartDocumentIdView<'plan> {
        self.view_with_index(ids, None)
    }

    pub(crate) fn view_with_index(
        self,
        ids: &'plan FlowchartDocumentIds,
        frozen: Option<&'plan RenderNodeIndex>,
    ) -> FlowchartDocumentIdView<'plan> {
        FlowchartDocumentIdView {
            ids,
            frozen,
            node_dom_index: self.node_dom_index,
            subgraph_index_by_id: self.subgraph_index_by_id,
        }
    }
}

impl FlowchartDocumentIds {
    pub fn prepare(request: FlowchartDocumentIdRequest<'_, '_>) -> Self {
        Self::prepare_with_index(request, None)
    }

    pub(crate) fn prepare_with_index(
        request: FlowchartDocumentIdRequest<'_, '_>,
        frozen: Option<&RenderNodeIndex>,
    ) -> Self {
        let scope = FlowchartDocumentScope::new(request.diagram_id);

        let edge_ids = request.edge_order.iter().map(|edge| edge.key).collect();

        let lane_ids = request
            .swimlane_lanes
            .into_iter()
            .flatten()
            .enumerate()
            .map(|(lane_index, lane)| (lane.id.clone(), lane_index))
            .collect();

        let mut synthetic_label_ids = FxHashMap::default();
        let swimlane_node_count = request.swimlane_nodes.map_or(0, |nodes| nodes.len());
        let layout_ids = request.layout_nodes.iter().map(|node| Some(&node.id));
        let swimlane_label_ids = request
            .swimlane_nodes
            .into_iter()
            .flatten()
            .map(|node| node.is_edge_label.then_some(&node.id));
        for (index, id) in layout_ids.chain(swimlane_label_ids).enumerate() {
            let Some(id) = id else {
                continue;
            };
            if frozen.is_some_and(|index| index.dom_ordinal(id).is_some())
                || request.node_dom_index.contains_key(id.as_str())
                || request.subgraph_index_by_id.contains_key(id.as_str())
            {
                continue;
            }
            if synthetic_label_ids.is_empty() {
                synthetic_label_ids.reserve(request.layout_nodes.len() + swimlane_node_count);
            }
            synthetic_label_ids.entry(id.clone()).or_insert(index);
        }

        Self {
            scope,
            edge_ids,
            lane_ids,
            synthetic_label_ids,
        }
    }

    #[cfg(test)]
    fn compact_owner_count(&self) -> usize {
        self.edge_ids.len() + self.lane_ids.len() + self.synthetic_label_ids.len()
    }

    #[cfg(test)]
    fn compact_owner_payload_bytes(&self) -> usize {
        self.edge_ids.len() * std::mem::size_of::<FlowchartEdgeKey>()
            + (self.lane_ids.len() + self.synthetic_label_ids.len())
                * std::mem::size_of::<(String, usize)>()
    }
}

impl<'a> FlowchartDocumentIdView<'a> {
    pub fn scope(self) -> &'a FlowchartDocumentScope {
        &self.ids.scope
    }

    pub fn edge(self, key: FlowchartEdgeKey) -> Option<FlowchartDocumentId<'a>> {
        self.ids.edge_ids.contains(&key).then(|| {
            self.ids
                .scope
                .edge(key.semantic_index(), key.self_loop_segment_order())
        })
    }

    pub fn node(self, raw_id: &str) -> Option<FlowchartDocumentId<'a>> {
        // A collapsed group can be an edge endpoint with a node ordinal. Its subgraph
        // ordinal owns the ID so it cannot alias a parser-owned node or connector.
        if let Some(&ordinal) = self.subgraph_index_by_id.get(raw_id) {
            return Some(self.ids.scope.subgraph_node(ordinal));
        }
        self.frozen
            .and_then(|index| index.dom_ordinal(raw_id))
            .or_else(|| self.node_dom_index.get(raw_id))
            .map(|&ordinal| self.ids.scope.node(ordinal))
    }

    pub fn cluster(self, raw_id: &str) -> Option<FlowchartDocumentId<'a>> {
        self.subgraph_index_by_id
            .get(raw_id)
            .map(|&ordinal| self.ids.scope.cluster(ordinal))
    }

    pub fn lane(self, raw_id: &str) -> Option<FlowchartDocumentId<'a>> {
        self.ids
            .lane_ids
            .get(raw_id)
            .map(|&ordinal| self.ids.scope.lane(ordinal))
    }

    pub fn synthetic_label(self, raw_id: &str) -> Option<FlowchartDocumentId<'a>> {
        self.ids
            .synthetic_label_ids
            .get(raw_id)
            .map(|&ordinal| self.ids.scope.synthetic_label(ordinal))
    }

    pub fn icon_scope(self, raw_node_id: &str) -> Option<String> {
        // Iconify needs the unescaped logical prefix. Its renderer handles XML and CSS escaping.
        self.node(raw_node_id).map(|id| format!("{id}-icon"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use merman_model::families::flowchart::render_graph::RenderEdge as FlowEdge;

    const DOCUMENT_NAMESPACE: &str = "merman-flowchart-document";

    #[test]
    fn collapsed_subgraph_endpoint_does_not_alias_a_parser_owned_node_ordinal() {
        let node_dom_index = FxHashMap::from_iter([("outer", 0), ("api", 0)]);
        let subgraph_index_by_id = FxHashMap::from_iter([("outer", 0)]);
        let request = FlowchartDocumentIdRequest {
            diagram_id: SvgId::new("agentflow").unwrap(),
            edge_order: &[],
            node_dom_index: &node_dom_index,
            subgraph_index_by_id: &subgraph_index_by_id,
            layout_nodes: &[],
            swimlane_nodes: None,
            swimlane_lanes: None,
        };
        let document_ids = FlowchartDocumentIds::prepare(request);
        let ids = request.view(&document_ids);

        assert_eq!(
            ids.node("outer").unwrap().to_string(),
            "agentflow-merman-flowchart-document-node-subgraph-0"
        );
        assert_eq!(
            ids.node("api").unwrap().to_string(),
            "agentflow-merman-flowchart-document-node-0"
        );
        assert!(ids.cluster("api").is_none());
        assert_ne!(
            ids.node("outer").unwrap().to_string(),
            ids.cluster("outer").unwrap().to_string()
        );
    }

    #[test]
    fn synthetic_label_ordinals_preserve_layout_priority_and_swimlane_row_offsets() {
        let layout_nodes = ["semantic", "shared", "shared"].map(|id| LayoutNode {
            id: id.to_owned(),
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 0.0,
            is_cluster: false,
            label_width: None,
            label_height: None,
        });
        let swimlane_nodes =
            [("plain", false), ("shared", true), ("generated", true)].map(|(id, is_edge_label)| {
                SwimlaneNodeLayout {
                    id: id.to_owned(),
                    label: String::new(),
                    label_type: String::new(),
                    shape: String::new(),
                    parent_id: None,
                    top_lane_id: None,
                    x: 0.0,
                    y: 0.0,
                    width: 0.0,
                    height: 0.0,
                    label_width: 0.0,
                    label_height: 0.0,
                    layer: 0,
                    order: 0,
                    is_edge_label,
                }
            });
        let request = FlowchartDocumentIdRequest {
            diagram_id: SvgId::new("diagram").unwrap(),
            edge_order: &[],
            node_dom_index: &FxHashMap::from_iter([("semantic", 0)]),
            subgraph_index_by_id: &FxHashMap::default(),
            layout_nodes: &layout_nodes,
            swimlane_nodes: Some(&swimlane_nodes),
            swimlane_lanes: None,
        };
        let document_ids = FlowchartDocumentIds::prepare(request);
        let ids = request.view(&document_ids);

        assert!(ids.synthetic_label("plain").is_none());
        assert!(ids.synthetic_label("semantic").is_none());
        assert_eq!(
            ids.synthetic_label("shared").unwrap().to_string(),
            "diagram-merman-flowchart-document-synthetic-label-1"
        );
        assert_eq!(
            ids.synthetic_label("generated").unwrap().to_string(),
            "diagram-merman-flowchart-document-synthetic-label-5"
        );
    }

    fn edge(id: String) -> FlowEdge {
        FlowEdge {
            id: id.into(),
            from: "A".into(),
            to: "B".into(),
            label: None,
            label_type: None,
            edge_type: None,
            arrow: "arrow_point".into(),
            start_marker: Default::default(),
            end_marker: Default::default(),
            is_user_defined_id: false,
            stroke: None,
            stroke_kind: Default::default(),
            visibility: Default::default(),
            interpolate: None,
            classes: Vec::new(),
            style: Vec::new(),
            animate: None,
            animation: None,
            step: None,
            length: 1,
        }
    }

    #[test]
    fn long_scope_is_retained_once_independently_of_owner_count() {
        const EDGE_COUNT: usize = 128;
        const NODE_COUNT: usize = 128;
        const CLUSTER_COUNT: usize = 32;
        const SYNTHETIC_COUNT: usize = 64;

        let diagram_id = format!("scope-v1_{}", "d".repeat(16 * 1024));
        let edges = (0..EDGE_COUNT)
            .map(|index| edge(format!("edge-{index}")))
            .collect::<Vec<_>>();
        let edge_order = edges
            .iter()
            .enumerate()
            .map(|(index, edge)| FlowchartRenderEdgeRef {
                key: FlowchartEdgeKey::new(index),
                edge,
            })
            .collect::<Vec<_>>();
        let node_names = (0..NODE_COUNT)
            .map(|index| format!("node-{index}"))
            .collect::<Vec<_>>();
        let node_dom_index = node_names
            .iter()
            .enumerate()
            .map(|(index, id)| (id.as_str(), index))
            .collect::<FxHashMap<_, _>>();
        let cluster_names = (0..CLUSTER_COUNT)
            .map(|index| format!("cluster-{index}"))
            .collect::<Vec<_>>();
        let subgraph_index_by_id = cluster_names
            .iter()
            .enumerate()
            .map(|(index, id)| (id.as_str(), index))
            .collect::<FxHashMap<_, _>>();
        let layout_nodes = (0..SYNTHETIC_COUNT)
            .map(|index| LayoutNode {
                id: format!("synthetic-{index}"),
                x: 0.0,
                y: 0.0,
                width: 0.0,
                height: 0.0,
                is_cluster: false,
                label_width: None,
                label_height: None,
            })
            .collect::<Vec<_>>();

        let request = FlowchartDocumentIdRequest {
            diagram_id: SvgId::new(&diagram_id).unwrap(),
            edge_order: &edge_order,
            node_dom_index: &node_dom_index,
            subgraph_index_by_id: &subgraph_index_by_id,
            layout_nodes: &layout_nodes,
            swimlane_nodes: None,
            swimlane_lanes: None,
        };
        let document_ids = FlowchartDocumentIds::prepare(request);
        let ids = request.view(&document_ids);

        assert_eq!(
            document_ids.compact_owner_count(),
            EDGE_COUNT + SYNTHETIC_COUNT
        );
        assert_eq!(
            ids.scope().as_str().len(),
            diagram_id.len() + DOCUMENT_NAMESPACE.len() + 1
        );
        let largest_compact_entry =
            std::mem::size_of::<(String, usize)>().max(std::mem::size_of::<FlowchartEdgeKey>());
        assert!(
            document_ids.compact_owner_payload_bytes()
                <= document_ids.compact_owner_count() * largest_compact_entry,
            "the inline owner payload is independent of the document namespace length"
        );
        assert_eq!(
            ids.edge(FlowchartEdgeKey::new(EDGE_COUNT - 1))
                .expect("prepared edge id")
                .to_string(),
            format!("{diagram_id}-{DOCUMENT_NAMESPACE}-edge-{}", EDGE_COUNT - 1)
        );
        assert_eq!(
            ids.synthetic_label(&format!("synthetic-{}", SYNTHETIC_COUNT - 1))
                .expect("prepared synthetic label id")
                .to_string(),
            format!(
                "{diagram_id}-{DOCUMENT_NAMESPACE}-synthetic-label-{}",
                SYNTHETIC_COUNT - 1
            )
        );
        let expected_icon_scope = format!("{diagram_id}-{DOCUMENT_NAMESPACE}-node-0-icon");
        assert_eq!(
            ids.icon_scope("node-0").as_deref(),
            Some(expected_icon_scope.as_str()),
            "Iconify must receive the unescaped logical document id bytes"
        );
    }

    #[test]
    fn self_loop_segments_have_distinct_document_ids_under_one_semantic_owner() {
        let source_edge = edge("authored".to_owned());
        let edge_order = [
            FlowchartEdgeKey::new(0),
            FlowchartEdgeKey::self_loop_segment(0, 0),
            FlowchartEdgeKey::self_loop_segment(0, 1),
            FlowchartEdgeKey::self_loop_segment(0, 2),
        ]
        .map(|key| FlowchartRenderEdgeRef {
            key,
            edge: &source_edge,
        });
        let request = FlowchartDocumentIdRequest {
            diagram_id: SvgId::new("diagram").unwrap(),
            edge_order: &edge_order,
            node_dom_index: &FxHashMap::default(),
            subgraph_index_by_id: &FxHashMap::default(),
            layout_nodes: &[],
            swimlane_nodes: None,
            swimlane_lanes: None,
        };
        let document_ids = FlowchartDocumentIds::prepare(request);
        let ids = request.view(&document_ids);
        let document_ids = edge_order
            .iter()
            .map(|edge| ids.edge(edge.key).unwrap().to_string())
            .collect::<Vec<_>>();
        assert_eq!(
            document_ids.iter().collect::<FxHashSet<_>>().len(),
            edge_order.len()
        );
        assert!(document_ids[0].ends_with("-edge-0"));
        for (order, id) in document_ids[1..].iter().enumerate() {
            assert!(id.ends_with(&format!("-edge-0-segment-{order}")));
        }
        assert!(ids.edge(FlowchartEdgeKey::new(1)).is_none());
        assert!(
            ids.edge(FlowchartEdgeKey::self_loop_segment(0, 3))
                .is_none()
        );
    }
}
