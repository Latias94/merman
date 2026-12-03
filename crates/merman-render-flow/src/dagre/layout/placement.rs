use std::borrow::Cow;
use std::collections::HashMap;

use dugong::graphlib::Graph;
use dugong::{EdgeLabel, GraphLabel, NodeLabel};
use merman_render_core::{
    LayoutLabel, LayoutPoint, Result, layout_work::OperationLayoutWorkControl,
};

use super::{
    DagreEdgeOccurrence, FlowchartLayoutSegmentKey, Rect, StyledClusterGeometry,
    dagre_edge_occurrence_index,
};
use crate::dagre::{child_id_snapshot_work_upper_bound, node_id_snapshot_work_upper_bound};

pub(super) struct PlaceGraphInputs<'a> {
    pub(super) extracted_graphs:
        &'a std::collections::HashMap<String, Graph<NodeLabel, EdgeLabel, GraphLabel>>,
    pub(super) subgraph_ids: &'a std::collections::HashSet<&'a str>,
    pub(super) leaf_node_ids: &'a std::collections::HashSet<&'a str>,
    pub(super) styled_clusters: &'a HashMap<String, StyledClusterGeometry>,
    pub(super) edge_occurrences: &'a [DagreEdgeOccurrence<'a>],
}

#[derive(Clone, Copy)]
pub(super) struct PlacedRecursiveCluster {
    pub(super) frame: Rect,
    pub(super) styled_footprint: Option<Rect>,
    pub(super) base_width: f64,
}

pub(super) struct PlacedDagreEdge<'graph> {
    pub(super) points: Vec<LayoutPoint>,
    pub(super) label: Option<LayoutLabel>,
    pub(super) endpoints: (&'graph str, &'graph str),
    pub(super) occurrence_index: usize,
}

#[derive(Clone, Copy)]
pub(super) struct PlacedLeaf {
    pub(super) center: (f64, f64),
    pub(super) rect: Rect,
}

pub(super) struct PlaceGraphOutputs<'a, 'graph> {
    pub(super) leaves: &'a mut HashMap<Cow<'graph, str>, PlacedLeaf>,
    pub(super) cluster_rects_from_graph: &'a mut std::collections::HashMap<String, Rect>,
    pub(super) extracted_clusters: &'a mut HashMap<String, PlacedRecursiveCluster>,
    pub(super) edge_overrides: &'a mut HashMap<FlowchartLayoutSegmentKey, PlacedDagreEdge<'graph>>,
}

pub(super) fn place_graph<'graph>(
    graph: &'graph Graph<NodeLabel, EdgeLabel, GraphLabel>,
    offset: (f64, f64),
    is_root: bool,
    inputs: &PlaceGraphInputs<'graph>,
    out: &mut PlaceGraphOutputs<'_, 'graph>,
    work_control: &mut OperationLayoutWorkControl,
) -> Result<()> {
    struct PlaceFrame<'a> {
        graph: &'a Graph<NodeLabel, EdgeLabel, GraphLabel>,
        offset: (f64, f64),
        is_root: bool,
    }

    fn subtree_rect_iterative(
        graph: &Graph<NodeLabel, EdgeLabel, GraphLabel>,
        id: &str,
        work_control: &mut OperationLayoutWorkControl,
    ) -> Result<Option<Rect>> {
        let mut visiting: std::collections::HashSet<String> = std::collections::HashSet::new();
        if !visiting.insert(id.to_string()) {
            return Ok(None);
        }
        let mut out: Option<Rect> = None;
        let child_count = child_id_snapshot_work_upper_bound(graph, id, work_control)?;
        work_control.charge_adapter(child_count)?;
        let mut stack: Vec<String> = graph.children(id).into_iter().map(str::to_string).collect();
        while let Some(node) = stack.pop() {
            work_control.charge_adapter(1)?;
            if let Some(n) = graph.node(&node)
                && let (Some(x), Some(y)) = (n.x, n.y)
            {
                let r = Rect::from_center(x, y, n.width, n.height);
                if let Some(ref mut cur) = out {
                    cur.union(r);
                } else {
                    out = Some(r);
                }
            }
            let child_count = child_id_snapshot_work_upper_bound(graph, &node, work_control)?;
            work_control
                .charge_adapter(work_control.checked_add(child_count, graph.child_count(&node))?)?;
            for child in graph.children(&node) {
                if visiting.insert(child.to_string()) {
                    stack.push(child.to_string());
                }
            }
        }
        Ok(out)
    }

    let mut stack = vec![PlaceFrame {
        graph,
        offset,
        is_root,
    }];
    while let Some(frame) = stack.pop() {
        let node_snapshot_work = node_id_snapshot_work_upper_bound(frame.graph, work_control)?;
        work_control.charge_adapter(node_snapshot_work)?;
        for id in frame.graph.nodes() {
            let Some(n) = frame.graph.node(id) else {
                continue;
            };
            let x = n.x.unwrap_or(0.0) + frame.offset.0;
            let y = n.y.unwrap_or(0.0) + frame.offset.1;
            if inputs.leaf_node_ids.contains(id) {
                out.leaves.insert(
                    Cow::Borrowed(id),
                    PlacedLeaf {
                        center: (x, y),
                        rect: Rect::from_center(x, y, n.width, n.height),
                    },
                );
            }
        }

        // Capture the layout-computed compound bounds for non-extracted clusters.
        //
        // Upstream Dagre computes compound-node geometry from border nodes and then removes the
        // border dummy nodes (`removeBorderNodes`). Our dugong parity pipeline mirrors that, so
        // prefer the compound node's own x/y/width/height when available.
        work_control.charge_adapter(node_snapshot_work)?;
        for id in frame.graph.nodes() {
            if !inputs.subgraph_ids.contains(id) {
                continue;
            }
            if inputs.extracted_graphs.contains_key(id) {
                continue;
            }
            if out.cluster_rects_from_graph.contains_key(id) {
                continue;
            }
            if let Some(n) = frame.graph.node(id)
                && let (Some(x), Some(y)) = (n.x, n.y)
                && n.width > 0.0
                && n.height > 0.0
            {
                let mut r = Rect::from_center(x, y, n.width, n.height);
                r.translate(frame.offset.0, frame.offset.1);
                out.cluster_rects_from_graph.insert(id.to_owned(), r);
                continue;
            }

            let Some(mut r) = subtree_rect_iterative(frame.graph, id, work_control)? else {
                continue;
            };
            r.translate(frame.offset.0, frame.offset.1);
            out.cluster_rects_from_graph.insert(id.to_owned(), r);
        }

        work_control.charge_adapter(frame.graph.edge_slot_count())?;
        let edge_point_work = frame
            .graph
            .edge_slots()
            .try_fold(0usize, |total, (_, _, _, edge)| {
                work_control.checked_add(total, edge.points.len())
            })?;
        let edge_snapshot_work =
            work_control.checked_add(frame.graph.edge_slot_count(), frame.graph.edge_count())?;
        let edge_work = work_control.checked_add(edge_snapshot_work, edge_point_work)?;
        work_control.charge_adapter(edge_work)?;
        for (_, tail, head, lbl) in frame.graph.edge_slots() {
            let Some(occurrence_index) = dagre_edge_occurrence_index(lbl) else {
                continue;
            };
            let Some(occurrence) = inputs.edge_occurrences.get(occurrence_index) else {
                continue;
            };
            let owner_index = occurrence.owner_index;

            if let (Some(x), Some(y)) = (lbl.x, lbl.y)
                && (lbl.width > 0.0 || lbl.height > 0.0)
            {
                let lx = x + frame.offset.0;
                let ly = y + frame.offset.1;
                out.leaves.insert(
                    Cow::Owned(format!("edge-label::{owner_index}")),
                    PlacedLeaf {
                        center: (lx, ly),
                        rect: Rect::from_center(lx, ly, lbl.width, lbl.height),
                    },
                );
            }

            if !frame.is_root {
                let points = lbl
                    .points
                    .iter()
                    .map(|p| LayoutPoint {
                        x: p.x + frame.offset.0,
                        y: p.y + frame.offset.1,
                    })
                    .collect::<Vec<_>>();
                let label_pos = match (lbl.x, lbl.y) {
                    (Some(x), Some(y)) if lbl.width > 0.0 || lbl.height > 0.0 => {
                        Some(LayoutLabel {
                            x: x + frame.offset.0,
                            y: y + frame.offset.1,
                            width: lbl.width,
                            height: lbl.height,
                        })
                    }
                    _ => None,
                };
                out.edge_overrides.insert(
                    occurrence.segment_key(),
                    PlacedDagreEdge {
                        points,
                        label: label_pos,
                        endpoints: (
                            frame.graph.node_id_by_ix(tail).expect("live edge endpoint"),
                            frame.graph.node_id_by_ix(head).expect("live edge endpoint"),
                        ),
                        occurrence_index,
                    },
                );
            }
        }

        let mut child_frames = Vec::new();
        work_control.charge_adapter(node_snapshot_work)?;
        for id in frame.graph.nodes() {
            // Only recurse into extracted graphs for leaf cluster nodes ("clusterNode" in Mermaid).
            // The recursively rendered graph itself also contains a node with the same id (the
            // parent cluster node injected before layout), which has children and must not recurse.
            if frame.graph.child_count(id) != 0 {
                continue;
            }
            let Some(child) = inputs.extracted_graphs.get(id) else {
                continue;
            };
            let Some(n) = frame.graph.node(id) else {
                continue;
            };
            let (Some(px), Some(py)) = (n.x, n.y) else {
                continue;
            };
            let parent_x = px + frame.offset.0;
            let parent_y = py + frame.offset.1;
            let Some(cnode) = child.node(id) else {
                continue;
            };
            let (Some(cx), Some(cy)) = (cnode.x, cnode.y) else {
                continue;
            };
            let footprint = Rect::from_center(parent_x, parent_y, n.width, n.height);
            let (child_offset, placed) = if let Some(geometry) = inputs.styled_clusters.get(id) {
                let offset = geometry.child_offset(parent_x, parent_y);
                let mut frame = geometry.frame;
                frame.translate(offset.0, offset.1);
                (
                    offset,
                    PlacedRecursiveCluster {
                        frame,
                        styled_footprint: Some(footprint),
                        base_width: cnode.width.max(1.0),
                    },
                )
            } else {
                (
                    (parent_x - cx, parent_y - cy),
                    PlacedRecursiveCluster {
                        frame: footprint,
                        styled_footprint: None,
                        base_width: cnode.width.max(1.0),
                    },
                )
            };
            out.extracted_clusters.insert(id.to_owned(), placed);
            child_frames.push(PlaceFrame {
                graph: child,
                offset: child_offset,
                is_root: false,
            });
        }
        for child in child_frames.into_iter().rev() {
            stack.push(child);
        }
    }
    Ok(())
}
