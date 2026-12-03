use super::OutlineSizeResolver;
use crate::{LayoutPoint, SwimlaneDirection, SwimlaneTitleRect};
use indexmap::IndexMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkingNodeKind {
    Group,
    Content,
    EdgeLabel,
    Dummy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProducerLaneRole {
    Pool,
    Lane,
}

#[derive(Debug, Clone)]
pub struct WorkingNode {
    pub id: String,
    pub label: String,
    pub label_type: String,
    pub shape: String,
    pub producer_lane_role: Option<ProducerLaneRole>,
    pub kind: WorkingNodeKind,
    pub parent_id: Option<String>,
    pub top_lane_id: Option<String>,
    pub requested_dir: Option<String>,
    pub padding: f64,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub label_width: f64,
    pub label_height: f64,
    pub layer: usize,
    pub order: usize,
    pub content_top: Option<f64>,
    pub title_rect: Option<SwimlaneTitleRect>,
}

impl WorkingNode {
    pub(super) fn drawn_size(&self, outline_size: Option<OutlineSizeResolver>) -> (f64, f64) {
        if let Some(size) = outline_size.and_then(|resolve| resolve(&self.shape)) {
            return size;
        }
        (self.width, self.height)
    }

    pub fn is_group(&self) -> bool {
        self.kind == WorkingNodeKind::Group
    }

    pub(super) fn is_layout_node(&self) -> bool {
        matches!(self.kind, WorkingNodeKind::Content | WorkingNodeKind::Dummy)
    }
}

#[derive(Debug, Clone)]
pub struct WorkingEdge {
    pub id: String,
    pub from: String,
    pub to: String,
    pub reference_id: String,
    pub label_node_id: Option<String>,
    pub reversed_for_layout: bool,
    pub points: Vec<LayoutPoint>,
}

impl WorkingEdge {
    pub(super) fn layout_key(&self) -> String {
        format!("{}:{}->{}", self.id, self.from, self.to)
    }
}

#[derive(Debug, Clone)]
pub struct WorkingLayout {
    pub direction: SwimlaneDirection,
    pub nodes: IndexMap<String, WorkingNode>,
    pub graph_edges: Vec<WorkingEdge>,
    pub original_edges: Vec<WorkingEdge>,
    pub top_lane_order: Vec<String>,
}

struct NodeGeometry {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    content_top: Option<f64>,
    title_rect: Option<SwimlaneTitleRect>,
    label_owner: Option<(Option<String>, Option<String>)>,
}

pub(super) struct WorkingGeometryTransaction<'a> {
    pub(super) layout: &'a mut WorkingLayout,
    rollback: Option<(Vec<NodeGeometry>, Vec<Vec<LayoutPoint>>)>,
}

impl WorkingGeometryTransaction<'_> {
    pub(super) fn commit(mut self) {
        self.rollback = None;
    }
}

impl Drop for WorkingGeometryTransaction<'_> {
    fn drop(&mut self) {
        let Some((nodes, paths)) = self.rollback.take() else {
            return;
        };
        for (node, saved) in self.layout.nodes.values_mut().zip(nodes) {
            node.x = saved.x;
            node.y = saved.y;
            node.width = saved.width;
            node.height = saved.height;
            node.content_top = saved.content_top;
            node.title_rect = saved.title_rect;
            if let Some((parent_id, top_lane_id)) = saved.label_owner {
                node.parent_id = parent_id;
                node.top_lane_id = top_lane_id;
            }
        }
        for (edge, points) in self.layout.original_edges.iter_mut().zip(paths) {
            edge.points = points;
        }
    }
}

impl WorkingLayout {
    pub(super) fn geometry_transaction(&mut self) -> WorkingGeometryTransaction<'_> {
        let mut nodes: Vec<_> = self
            .nodes
            .values()
            .map(|node| NodeGeometry {
                x: node.x,
                y: node.y,
                width: node.width,
                height: node.height,
                content_top: node.content_top,
                title_rect: node.title_rect.clone(),
                label_owner: None,
            })
            .collect();
        for id in self
            .original_edges
            .iter()
            .filter_map(|edge| edge.label_node_id.as_deref())
        {
            if let Some((slot, _, node)) = self.nodes.get_full(id) {
                nodes[slot]
                    .label_owner
                    .get_or_insert_with(|| (node.parent_id.clone(), node.top_lane_id.clone()));
            }
        }
        let paths = self
            .original_edges
            .iter()
            .map(|edge| edge.points.clone())
            .collect();
        WorkingGeometryTransaction {
            layout: self,
            rollback: Some((nodes, paths)),
        }
    }

    pub fn refresh_top_lane_ids(&mut self) {
        let lanes = super::lanes::LaneModel::new(&self.nodes);
        for node in self.nodes.values_mut() {
            node.top_lane_id = lanes.lane_of(&node.id).map(str::to_string);
        }
    }

    pub(super) fn top_lane_of(&self, id: &str) -> Option<&str> {
        self.nodes
            .get(id)
            .and_then(|node| node.top_lane_id.as_deref())
    }

    pub(super) fn children_of<'a>(
        &'a self,
        parent_id: &'a str,
    ) -> impl Iterator<Item = &'a WorkingNode> {
        self.nodes
            .values()
            .filter(move |node| node.parent_id.as_deref() == Some(parent_id))
    }
}
