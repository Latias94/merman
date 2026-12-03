//! Dagre graph construction, cluster extraction, and layout projection for State.

use super::config::{StateConfigView, normalize_dir, state_node_is_effective_group};
use super::layout_input::{
    note_group_owner_id, state_hidden_prefixes, validate_state_parent_cycles,
};
use super::measure::{edge_label_metrics, state_node_dimensions, title_label_metrics};
use super::{StateDiagramLayout, StateNode, state_value_to_label_text};
use crate::dagre_debug::{DagreDebugEdgeLabel, DagreDebugGraph};
use dugong::graphlib::{Graph, GraphOptions};
use dugong::{EdgeLabel, GraphLabel, LabelPos, NodeLabel, RankDir};
use euclid::Size2D;
use merman_model::families::state::StateDiagramRenderModel as StateDiagramModel;
use merman_render_core::config::ConfigLookup;
use merman_render_core::dagre_geometry::compact_self_loop_geometry;
use merman_render_core::euclid_box::Box2 as Rect;
use merman_render_core::graph_layout::{dagre_rankdir as rankdir, direction_from_rank};
use merman_render_core::layout_work::OperationLayoutWorkControl;
use merman_render_core::shape_intersection::{Outline, intersect_node_outline};
use merman_render_core::text::{TextMeasurer, WrapMode};
use merman_render_core::{
    Bounds, Error, LayoutCluster, LayoutEdge, LayoutLabel, LayoutNode, LayoutPoint, Result,
};
use serde_json::Value;
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};

struct PreparedGraph {
    graph: Graph<NodeLabel, EdgeLabel, GraphLabel>,
    extracted: BTreeMap<String, PreparedGraph>,
    root_cluster_id: Option<String>,
}

trait StatePreparationWorkControl {
    fn charge(&mut self, units: usize) -> Result<()>;
    fn checked_mul(&self, left: usize, right: usize) -> Result<usize>;
}

impl StatePreparationWorkControl for OperationLayoutWorkControl {
    fn charge(&mut self, units: usize) -> Result<()> {
        self.charge_adapter(units)
    }

    fn checked_mul(&self, left: usize, right: usize) -> Result<usize> {
        OperationLayoutWorkControl::checked_mul(self, left, right)
    }
}

#[derive(Default)]
struct NoopStatePreparationWorkControl;

impl StatePreparationWorkControl for NoopStatePreparationWorkControl {
    fn charge(&mut self, _units: usize) -> Result<()> {
        Ok(())
    }

    fn checked_mul(&self, left: usize, right: usize) -> Result<usize> {
        left.checked_mul(right).ok_or_else(|| Error::InvalidModel {
            message: "state preparation work overflowed".to_string(),
        })
    }
}

impl Drop for PreparedGraph {
    fn drop(&mut self) {
        let extracted = std::mem::take(&mut self.extracted);
        let mut stack: Vec<PreparedGraph> = extracted.into_values().collect();
        while let Some(mut graph) = stack.pop() {
            let children = std::mem::take(&mut graph.extracted);
            stack.extend(children.into_values());
        }
    }
}

#[derive(Debug, Clone)]
struct EdgeSegment {
    original_id: String,
    logical_self_loop_id: Option<String>,
    segment: i32,
    original_from: String,
    original_to: String,
    from_cluster: Option<String>,
    to_cluster: Option<String>,
    points: Vec<LayoutPoint>,
    label: Option<LayoutLabel>,
}

#[derive(Debug, Clone)]
struct LayoutFragments {
    nodes: HashMap<String, LayoutNode>,
    edge_segments: Vec<EdgeSegment>,
}

struct StateDagreInput<'model> {
    graph: Graph<NodeLabel, EdgeLabel, GraphLabel>,
    edge_metadata: StateDagreEdgeMetadataTable<'model>,
    rankdir: RankDir,
    dagre_id_by_semantic_id: HashMap<String, String>,
    note_group_canonical_by_semantic_id: HashMap<String, String>,
    dir_by_dagre_id: HashMap<String, Option<RankDir>>,
    wrap_mode: WrapMode,
    wrapping_width: f64,
}

#[derive(Clone)]
struct StateDagreEdgeMetadata<'model> {
    original_id: Cow<'model, str>,
    original_from: &'model str,
    original_to: &'model str,
    logical_self_loop_id: Option<&'model str>,
    segment: u8,
    from_cluster: Option<String>,
    to_cluster: Option<String>,
}

#[derive(Default)]
struct StateDagreEdgeMetadataTable<'model>(Vec<StateDagreEdgeMetadata<'model>>);

impl<'model> StateDagreEdgeMetadataTable<'model> {
    fn attach(
        &mut self,
        label: &mut EdgeLabel,
        metadata: StateDagreEdgeMetadata<'model>,
        work_control: Option<&OperationLayoutWorkControl>,
    ) -> Result<()> {
        let Ok(index) = u32::try_from(self.0.len()) else {
            if let Some(work_control) = work_control {
                work_control.checkpoint()?;
                return Err(work_control.record_arithmetic_overflow().into());
            }
            return Err(Error::InvalidModel {
                message: "State Dagre edge owner index overflowed".to_string(),
            });
        };
        if self.0.try_reserve(1).is_err() {
            if let Some(work_control) = work_control {
                work_control.checkpoint()?;
            }
            return Err(Error::LayoutAllocationFailed { backend: "dagre" });
        }
        self.0.push(metadata);
        label.owner_index = Some(index);
        Ok(())
    }

    fn get(&self, owner_index: Option<u32>) -> Result<&StateDagreEdgeMetadata<'model>> {
        owner_index
            .and_then(|index| usize::try_from(index).ok())
            .and_then(|index| self.0.get(index))
            .ok_or_else(|| Error::InvalidModel {
                message: "missing State Dagre edge metadata".to_string(),
            })
    }
}

fn extract_descendants<Edge: Default + 'static>(
    graph: &Graph<NodeLabel, Edge, GraphLabel>,
    id: &str,
    out: &mut Vec<String>,
) {
    let mut visited: HashSet<String> = HashSet::new();
    let mut stack: Vec<String> = graph
        .children(id)
        .iter()
        .rev()
        .map(|s| s.to_string())
        .collect();
    while let Some(node) = stack.pop() {
        if !visited.insert(node.clone()) {
            continue;
        }
        out.push(node.clone());
        let children = graph.children(&node);
        for child in children.iter().rev() {
            stack.push(child.to_string());
        }
    }
}

fn is_descendant(descendants: &HashMap<String, HashSet<String>>, id: &str, ancestor: &str) -> bool {
    descendants
        .get(ancestor)
        .is_some_and(|set| set.contains(id))
}

fn has_common_edge<W: StatePreparationWorkControl>(
    graph: &Graph<NodeLabel, EdgeLabel, GraphLabel>,
    cluster_id: &str,
    leaf_id: &str,
    work_control: &mut W,
) -> Result<bool> {
    // Preserve State's existing layout-work admission for each anchor candidate.
    let edge_scan_work = work_control.checked_mul(graph.edge_slot_count(), 2)?;
    work_control.charge(edge_scan_work)?;
    let (Some(cluster_ix), Some(leaf_ix)) = (graph.node_ix(cluster_id), graph.node_ix(leaf_id))
    else {
        return Ok(false);
    };
    // Mermaid rewrites the source of a cluster edge to its leaf and keeps the target.
    // Incoming edges only match when they already start at that leaf.
    if graph.has_pinned_successor_ix(leaf_ix, cluster_ix) {
        return Ok(true);
    }
    graph.try_has_common_pinned_successor_ix(cluster_ix, leaf_ix, || Ok(()))
}

fn find_non_cluster_child<W: StatePreparationWorkControl>(
    graph: &Graph<NodeLabel, EdgeLabel, GraphLabel>,
    id: &str,
    cluster_id: &str,
    work_control: &mut W,
) -> Result<Option<String>> {
    let children = graph.children(id);
    if children.is_empty() {
        return Ok(Some(id.to_string()));
    }
    let mut reserve: Option<String> = None;
    let mut visited: HashSet<String> = HashSet::new();
    let mut stack: Vec<String> = children.iter().rev().map(|s| s.to_string()).collect();
    while let Some(node) = stack.pop() {
        if !visited.insert(node.clone()) {
            continue;
        }
        let children = graph.children(&node);
        if !children.is_empty() {
            for child in children.iter().rev() {
                stack.push(child.to_string());
            }
            continue;
        }
        if has_common_edge(graph, cluster_id, &node, work_control)? {
            reserve = Some(node);
        } else {
            return Ok(Some(node));
        }
    }
    Ok(reserve)
}

fn state_is_node_in_extractable_cluster(
    graph: &Graph<NodeLabel, EdgeLabel, GraphLabel>,
    node_id: &str,
    root_id: &str,
    external: &HashMap<String, bool>,
) -> bool {
    let mut parent = graph.parent(node_id);
    while let Some(parent_id) = parent {
        if parent_id == root_id {
            break;
        }
        if external
            .get(parent_id)
            .is_some_and(|has_external| !*has_external)
        {
            return true;
        }
        parent = graph.parent(parent_id);
    }
    false
}

fn state_find_safe_anchor_node<W: StatePreparationWorkControl>(
    graph: &Graph<NodeLabel, EdgeLabel, GraphLabel>,
    cluster_id: &str,
    excluded_cluster: &str,
    descendants: &HashMap<String, HashSet<String>>,
    external: &HashMap<String, bool>,
    work_control: &mut W,
) -> Result<Option<String>> {
    work_control.charge(graph.node_slot_count())?;
    for child in graph.children(cluster_id) {
        if child == excluded_cluster || is_descendant(descendants, child, excluded_cluster) {
            continue;
        }

        let Some(candidate) = find_non_cluster_child(graph, child, cluster_id, work_control)?
        else {
            continue;
        };
        if !state_is_node_in_extractable_cluster(graph, &candidate, cluster_id, external) {
            return Ok(Some(candidate));
        }
    }
    Ok(None)
}

fn prepare_graph(
    graph: Graph<NodeLabel, EdgeLabel, GraphLabel>,
    edge_metadata: &mut StateDagreEdgeMetadataTable<'_>,
    cluster_dir: &impl Fn(&str) -> Option<RankDir>,
    root_cluster_id: Option<String>,
    work_control: &mut OperationLayoutWorkControl,
) -> Result<PreparedGraph> {
    let mut root = PreparedGraph {
        graph,
        extracted: BTreeMap::new(),
        root_cluster_id,
    };

    let mut stack: Vec<Vec<String>> = vec![Vec::new()];
    while let Some(path) = stack.pop() {
        let prepared = prepared_graph_at_path_mut(&mut root, &path)?;
        let mut child_ids =
            prepare_graph_one_level(prepared, edge_metadata, cluster_dir, work_control)?;
        child_ids.reverse();
        for child_id in child_ids {
            let mut child_path = path.clone();
            child_path.push(child_id);
            stack.push(child_path);
        }
    }

    Ok(root)
}

fn prepared_graph_at_path_mut<'a>(
    root: &'a mut PreparedGraph,
    path: &[String],
) -> Result<&'a mut PreparedGraph> {
    let mut current = root;
    for id in path {
        current = current
            .extracted
            .get_mut(id)
            .ok_or_else(|| Error::InvalidModel {
                message: format!("missing prepared cluster graph: {id}"),
            })?;
    }
    Ok(current)
}

fn prepare_graph_one_level(
    prepared: &mut PreparedGraph,
    edge_metadata: &mut StateDagreEdgeMetadataTable<'_>,
    cluster_dir: &impl Fn(&str) -> Option<RankDir>,
    work_control: &mut OperationLayoutWorkControl,
) -> Result<Vec<String>> {
    let graph = &mut prepared.graph;
    let cluster_ids: Vec<String> = graph
        .node_ids()
        .into_iter()
        .filter(|id| !graph.children(id).is_empty())
        .collect();

    let mut descendants: HashMap<String, HashSet<String>> = HashMap::new();
    let mut external: HashMap<String, bool> =
        cluster_ids.iter().map(|id| (id.clone(), false)).collect();

    work_control.charge(graph.edge_slot_count())?;
    let edge_keys = graph.edge_keys();
    if !edge_keys.is_empty() {
        for id in &cluster_ids {
            let mut vec: Vec<String> = Vec::new();
            work_control.charge(graph.node_slot_count())?;
            extract_descendants(graph, id, &mut vec);
            descendants.insert(id.clone(), vec.into_iter().collect());
        }

        for id in &cluster_ids {
            work_control.charge(edge_keys.len())?;
            for e in &edge_keys {
                let d1 = is_descendant(&descendants, &e.v, id);
                let d2 = is_descendant(&descendants, &e.w, id);
                if d1 ^ d2 {
                    external.insert(id.clone(), true);
                    break;
                }
            }
        }
    }

    let mut anchor: HashMap<String, String> = HashMap::new();
    if !edge_keys.is_empty() {
        for id in &cluster_ids {
            let Some(a) = find_non_cluster_child(graph, id, id, work_control)? else {
                continue;
            };
            anchor.insert(id.clone(), a);
        }
    }

    // Match Mermaid 11.16's anchor stabilization before cluster edges are rebound. The first
    // leaf selected by findNonClusterChild can live inside a sibling cluster that the extractor
    // later replaces with a placeholder. Prefer an ancestor that survives extraction, or a safe
    // sibling leaf for a directly outgoing cluster edge.
    for id in &cluster_ids {
        let Some(non_cluster_child) = anchor.get(id).cloned() else {
            continue;
        };

        if let Some(parent) = graph.parent(&non_cluster_child).map(str::to_string)
            && parent != *id
            && external
                .get(&parent)
                .is_some_and(|has_external| !*has_external)
        {
            anchor.insert(id.clone(), parent);
        }

        work_control.charge(edge_keys.len())?;
        let has_direct_outgoing_edge = edge_keys.iter().any(|edge| edge.v == *id);
        let needs_safe_anchor = external.get(id).copied().unwrap_or(false)
            && has_direct_outgoing_edge
            && state_is_node_in_extractable_cluster(graph, &non_cluster_child, id, &external);
        if needs_safe_anchor
            && let Some(excluded_cluster) = graph.parent(&non_cluster_child).map(str::to_string)
            && let Some(safe_anchor) = state_find_safe_anchor_node(
                graph,
                id,
                &excluded_cluster,
                &descendants,
                &external,
                work_control,
            )?
        {
            anchor.insert(id.clone(), safe_anchor);
        }
    }

    // Adjust edges that touch cluster ids by rewriting them to anchor nodes.
    //
    // Match Mermaid `adjustClustersAndEdges(graph)`: edges incident on cluster nodes are removed
    // and re-inserted even when their endpoints do not change. This affects edge insertion order
    // and can change deterministic tie-breaking in Dagre's acyclic pass.
    for key in edge_keys {
        let mut from_cluster: Option<String> = None;
        let mut to_cluster: Option<String> = None;
        let mut v = key.v.clone();
        let mut w = key.w.clone();

        let touches_cluster =
            cluster_ids.iter().any(|c| c == &v) || cluster_ids.iter().any(|c| c == &w);
        if !touches_cluster {
            continue;
        }

        if cluster_ids.iter().any(|c| c == &v)
            && *external.get(&v).unwrap_or(&false)
            && let Some(a) = anchor.get(&v)
        {
            from_cluster = Some(v.clone());
            v = a.clone();
        }
        if cluster_ids.iter().any(|c| c == &w)
            && *external.get(&w).unwrap_or(&false)
            && let Some(a) = anchor.get(&w)
        {
            to_cluster = Some(w.clone());
            w = a.clone();
        }

        let Some(mut new_label) = graph.edge_by_key(&key).cloned() else {
            continue;
        };
        let _ = graph.remove_edge_key(&key);

        if from_cluster.is_some() || to_cluster.is_some() {
            let mut metadata = edge_metadata.get(new_label.owner_index)?.clone();
            metadata.from_cluster = from_cluster.or(metadata.from_cluster);
            metadata.to_cluster = to_cluster.or(metadata.to_cluster);
            edge_metadata.attach(&mut new_label, metadata, Some(work_control))?;
        }
        graph.set_edge_named(v, w, key.name.clone(), Some(new_label));
    }

    // Extract clusters without external connections into subgraphs for nested layout. Mermaid
    // 11.17.2 does not let an explicit direction override the external-connection guard.
    //
    // Mermaid@11.12.2 `dagre-wrapper` extractor does not require clusters to be root-level. It
    // extracts any cluster node that has children and no external connections, then relies on the
    // nested render pass to (optionally) inject the cluster root node back into the subgraph
    // for sizing/padding.
    let mut candidate_roots: Vec<String> = Vec::new();
    for id in graph.node_ids() {
        if graph.children(&id).is_empty() {
            continue;
        }
        if *external.get(&id).unwrap_or(&false) {
            continue;
        }
        candidate_roots.push(id);
    }
    fn cluster_depth(g: &Graph<NodeLabel, EdgeLabel, GraphLabel>, id: &str) -> usize {
        let mut depth = 0usize;
        let mut cur = id;
        while let Some(parent) = g.parent(cur) {
            depth += 1;
            cur = parent;
            if depth > 128 {
                break;
            }
        }
        depth
    }
    candidate_roots.sort_by(|a, b| {
        cluster_depth(graph, a)
            .cmp(&cluster_depth(graph, b))
            .then(a.cmp(b))
    });

    let mut child_ids = Vec::new();
    for cluster_id in candidate_roots {
        if !graph.has_node(&cluster_id) || graph.children(&cluster_id).is_empty() {
            continue;
        }
        let parent_dir = graph.graph().rankdir;
        // Mermaid keeps nested state graphs in the same rank direction by default. Only apply
        // a different direction when explicitly requested by the cluster itself.
        let dir = cluster_dir(&cluster_id).unwrap_or(parent_dir);
        let nodesep = graph.graph().nodesep;
        let ranksep = graph.graph().ranksep + 25.0;
        let marginx = graph.graph().marginx;
        let marginy = graph.graph().marginy;

        let mut subgraph = extract_cluster_graph(&cluster_id, graph, work_control)?;
        subgraph.graph_mut().rankdir = dir;
        subgraph.graph_mut().nodesep = nodesep;
        subgraph.graph_mut().ranksep = ranksep;
        subgraph.graph_mut().marginx = marginx;
        subgraph.graph_mut().marginy = marginy;

        prepared.extracted.insert(
            cluster_id.clone(),
            PreparedGraph {
                graph: subgraph,
                extracted: BTreeMap::new(),
                root_cluster_id: Some(cluster_id.clone()),
            },
        );
        child_ids.push(cluster_id);
    }

    Ok(child_ids)
}

fn extract_cluster_graph<Edge: Clone + Default + 'static, W: StatePreparationWorkControl>(
    cluster_id: &str,
    graph: &mut Graph<NodeLabel, Edge, GraphLabel>,
    work_control: &mut W,
) -> Result<Graph<NodeLabel, Edge, GraphLabel>> {
    if graph.children(cluster_id).is_empty() {
        return Err(Error::InvalidModel {
            message: format!("cluster has no children: {cluster_id}"),
        });
    }

    // Mermaid's cluster extractor uses a somewhat surprising copy algorithm:
    // - It walks leaf nodes in a deterministic-but-mutation-sensitive order.
    // - For each leaf, it calls `graph.edges(node)` (Graphlib ignores the argument and returns
    //   *all* edges), inserting edges opportunistically while the source graph is being mutated.
    //
    // This affects edge insertion order in the extracted graph and can change Dagre's cycle
    // breaking tie-breakers (notably for cyclic-special self-loop expansions). Mirror that
    // behavior for parity.
    let mut descendants: Vec<String> = Vec::new();
    work_control.charge(graph.node_slot_count())?;
    extract_descendants(graph, cluster_id, &mut descendants);
    let descendants_set: HashSet<String> = descendants.iter().cloned().collect();

    let mut sub = Graph::<NodeLabel, Edge, GraphLabel>::new(GraphOptions {
        directed: true,
        multigraph: true,
        compound: true,
    });

    struct CopyFrame {
        current_cluster_id: String,
        nodes: Vec<String>,
        next_index: usize,
    }

    let root_nodes: Vec<String> = graph
        .children(cluster_id)
        .iter()
        .map(|s| s.to_string())
        .collect();
    let mut stack = vec![CopyFrame {
        current_cluster_id: cluster_id.to_string(),
        nodes: root_nodes,
        next_index: 0,
    }];

    while !stack.is_empty() {
        let frame_idx = stack.len() - 1;
        let Some((node, current_cluster_id)) = ({
            let frame = &mut stack[frame_idx];
            if frame.next_index >= frame.nodes.len() {
                None
            } else {
                let node = frame.nodes[frame.next_index].clone();
                frame.next_index += 1;
                Some((node, frame.current_cluster_id.clone()))
            }
        }) else {
            stack.pop();
            continue;
        };

        if !graph.has_node(&node) {
            continue;
        }

        if !graph.children(&node).is_empty() {
            let mut child_nodes: Vec<String> = graph
                .children(&node)
                .iter()
                .map(|s| s.to_string())
                .collect();
            if node != cluster_id {
                child_nodes.push(node.clone());
            }
            stack.push(CopyFrame {
                current_cluster_id: node,
                nodes: child_nodes,
                next_index: 0,
            });
            continue;
        }

        let data = graph.node(&node).cloned().unwrap_or_default();
        work_control.charge(1)?;
        sub.set_node(node.clone(), data);

        if let Some(parent) = graph.parent(&node)
            && parent != cluster_id
        {
            sub.set_parent(node.clone(), parent.to_string());
        }
        if current_cluster_id != cluster_id && node != current_cluster_id {
            sub.set_parent(node.clone(), current_cluster_id);
        }

        // NOTE: Mermaid uses `graph.edges(node)` but Graphlib ignores the argument and
        // returns all edges. Mirror that by iterating the full edge set each time.
        work_control.charge(graph.edge_slot_count())?;
        let edge_keys = graph.edge_keys();
        for ek in edge_keys {
            if ek.v == cluster_id || ek.w == cluster_id {
                continue;
            }
            let Some(label) = graph.edge_by_key(&ek).cloned() else {
                continue;
            };
            let v_inside = descendants_set.contains(&ek.v);
            let w_inside = descendants_set.contains(&ek.w);
            if !v_inside && !w_inside {
                continue;
            }
            if v_inside && w_inside {
                sub.set_edge_named(ek.v, ek.w, ek.name, Some(label));
                continue;
            }

            // `edgeInCluster` in Mermaid intentionally admits either endpoint. Since 11.16,
            // cross-boundary edges are kept in the outer graph and rebound to the extracted root
            // instead of auto-creating the external endpoint inside the child graph.
            let outer_v = if v_inside {
                cluster_id.to_string()
            } else {
                ek.v
            };
            let outer_w = if w_inside {
                cluster_id.to_string()
            } else {
                ek.w
            };
            graph.set_edge_named(outer_v, outer_w, ek.name, Some(label));
        }

        let _ = graph.remove_node(&node);
    }

    Ok(sub)
}

/// Debug-only helper: extracts a cluster subgraph the same way `prepare_graph(...)` does.
#[doc(hidden)]
pub fn debug_extract_state_diagram_cluster_graph(
    graph: &mut DagreDebugGraph,
    cluster_id: &str,
) -> Result<DagreDebugGraph> {
    let mut work_control = NoopStatePreparationWorkControl;
    extract_cluster_graph(cluster_id, graph, &mut work_control)
}

fn inject_root_cluster_node(g: &mut Graph<NodeLabel, EdgeLabel, GraphLabel>, root_id: &str) {
    if !g.has_node(root_id) {
        g.set_node(
            root_id.to_string(),
            NodeLabel {
                width: 1.0,
                height: 1.0,
                ..Default::default()
            },
        );
    }

    let node_ids: Vec<String> = g.node_ids().into_iter().map(|s| s.to_string()).collect();
    for v in node_ids {
        if v == root_id {
            continue;
        }
        if g.parent(&v).is_none() {
            g.set_parent(v, root_id.to_string());
        }
    }
}

fn layout_prepared(
    prepared: &mut PreparedGraph,
    edge_metadata: &StateDagreEdgeMetadataTable<'_>,
    work_control: &mut OperationLayoutWorkControl,
) -> Result<(LayoutFragments, Rect)> {
    let mut stack: Vec<(Vec<String>, bool)> = vec![(Vec::new(), false)];
    let mut completed: HashMap<Vec<String>, (LayoutFragments, Rect)> = HashMap::new();

    while let Some((path, visited)) = stack.pop() {
        let child_ids: Vec<String> = {
            let node = prepared_graph_at_path_mut(prepared, &path)?;
            node.extracted.keys().cloned().collect()
        };

        if visited {
            let mut extracted_fragments = HashMap::new();
            for child_id in child_ids {
                let mut child_path = path.clone();
                child_path.push(child_id.clone());
                let Some(result) = completed.remove(&child_path) else {
                    return Err(Error::InvalidModel {
                        message: format!("missing prepared cluster layout: {child_id}"),
                    });
                };
                extracted_fragments.insert(child_id, result);
            }

            let node = prepared_graph_at_path_mut(prepared, &path)?;
            let result =
                layout_prepared_node(node, edge_metadata, extracted_fragments, work_control)?;
            completed.insert(path, result);
            continue;
        }

        stack.push((path.clone(), true));
        for child_id in child_ids.into_iter().rev() {
            let mut child_path = path.clone();
            child_path.push(child_id);
            stack.push((child_path, false));
        }
    }

    completed
        .remove(&Vec::new())
        .ok_or_else(|| Error::InvalidModel {
            message: "missing prepared root layout".to_string(),
        })
}

fn layout_prepared_node(
    prepared: &mut PreparedGraph,
    edge_metadata: &StateDagreEdgeMetadataTable<'_>,
    extracted_fragments: HashMap<String, (LayoutFragments, Rect)>,
    work_control: &mut OperationLayoutWorkControl,
) -> Result<(LayoutFragments, Rect)> {
    if let Some(root_id) = prepared.root_cluster_id.clone() {
        // Mermaid's dagre-wrapper nested render pass injects the parent cluster node into the
        // extracted graph and parents top-level nodes to it. This is required for Dagre’s
        // compound border nodes to yield the same “outer padding” used by upstream when sizing
        // clusterNode placeholders via `updateNodeBounds(...)`.
        inject_root_cluster_node(&mut prepared.graph, &root_id);
    }

    let mut fragments = LayoutFragments {
        nodes: HashMap::new(),
        edge_segments: Vec::new(),
    };

    for (id, (_sub_frag, bounds)) in &extracted_fragments {
        let Some(n) = prepared.graph.node_mut(id) else {
            return Err(Error::InvalidModel {
                message: format!("missing cluster placeholder node: {id}"),
            });
        };
        n.width = bounds.width().max(1.0);
        n.height = bounds.height().max(1.0);
    }

    // State diagrams use Mermaid's unified Dagre renderer, so use Dugong's canonical pipeline
    // here (edge label proxies, BK positioning, etc.).
    let solved = {
        #[cfg(feature = "benchmark-stages")]
        let _stage = merman_model::benchmark_stages::enter(
            merman_model::benchmark_stages::Stage::LayoutSolve,
        );
        dugong::layout_controlled(&mut prepared.graph, work_control)
    };
    solved.map_err(|error| work_control.map_dugong_error(error))?;

    for id in prepared.graph.node_ids() {
        let Some(n) = prepared.graph.node(&id) else {
            continue;
        };
        fragments.nodes.insert(
            id.clone(),
            LayoutNode {
                id: id.clone(),
                x: n.x.unwrap_or(0.0),
                y: n.y.unwrap_or(0.0),
                width: n.width,
                height: n.height,
                is_cluster: false,
                label_width: None,
                label_height: None,
            },
        );
    }

    for key in prepared.graph.edge_keys() {
        let Some(e) = prepared.graph.edge_by_key(&key) else {
            continue;
        };
        let metadata = edge_metadata.get(e.owner_index)?;

        // Mermaid's dagre wrapper emits "edgeLabel" placeholder groups even when the visible
        // label is empty. Dagre still assigns an `(x, y)` label position for those edges, and the
        // placeholders can affect the root `svg.getBBox()` (and therefore `viewBox/max-width`).
        //
        // Preserve the label center even when `width/height` are 0 so downstream renderers can
        // place the placeholders like upstream.
        let label = match (e.x, e.y) {
            (Some(x), Some(y)) => Some(LayoutLabel {
                x,
                y,
                width: e.width.max(0.0),
                height: e.height.max(0.0),
            }),
            _ => None,
        };

        let points = e
            .points
            .iter()
            .map(|p| LayoutPoint { x: p.x, y: p.y })
            .collect::<Vec<_>>();

        fragments.edge_segments.push(EdgeSegment {
            original_id: metadata.original_id.to_string(),
            logical_self_loop_id: metadata.logical_self_loop_id.map(str::to_owned),
            segment: i32::from(metadata.segment),
            original_from: metadata.original_from.to_owned(),
            original_to: metadata.original_to.to_owned(),
            from_cluster: metadata.from_cluster.clone(),
            to_cluster: metadata.to_cluster.clone(),
            points,
            label,
        });
    }

    // Merge extracted fragments into this graph, translating them by the cluster placeholder
    // position.
    for (cluster_id, (mut sub_frag, sub_bounds)) in extracted_fragments {
        let Some(cluster_node) = fragments.nodes.get(&cluster_id).cloned() else {
            return Err(Error::InvalidModel {
                message: format!("missing cluster placeholder layout: {cluster_id}"),
            });
        };
        let (sub_cx, sub_cy) = sub_bounds.center();
        let dx = cluster_node.x - sub_cx;
        let dy = cluster_node.y - sub_cy;

        for n in sub_frag.nodes.values_mut() {
            n.x += dx;
            n.y += dy;
        }
        for seg in &mut sub_frag.edge_segments {
            for p in &mut seg.points {
                p.x += dx;
                p.y += dy;
            }
            if let Some(l) = seg.label.as_mut() {
                l.x += dx;
                l.y += dy;
            }
        }

        fragments.nodes.extend(sub_frag.nodes);
        fragments.edge_segments.extend(sub_frag.edge_segments);
    }

    let mut points: Vec<(f64, f64)> = Vec::new();
    for n in fragments.nodes.values() {
        let r = Rect::from_center(n.x, n.y, n.width, n.height);
        points.push((r.min_x(), r.min_y()));
        points.push((r.max_x(), r.max_y()));
    }
    for e in &fragments.edge_segments {
        for p in &e.points {
            points.push((p.x, p.y));
        }
        if let Some(l) = &e.label {
            let r = Rect::from_center(l.x, l.y, l.width, l.height);
            points.push((r.min_x(), r.min_y()));
            points.push((r.max_x(), r.max_y()));
        }
    }
    let bounds = Bounds::from_points(points)
        .map(|b| Rect::from_min_max(b.min_x, b.min_y, b.max_x, b.max_y))
        .unwrap_or_else(|| Rect::from_min_max(0.0, 0.0, 0.0, 0.0));

    Ok((fragments, bounds))
}

fn merge_edge_segments(mut segments: Vec<EdgeSegment>) -> Vec<LayoutEdge> {
    segments.sort_by(|a, b| {
        a.original_id
            .cmp(&b.original_id)
            .then_with(|| a.segment.cmp(&b.segment))
    });

    let mut out: Vec<LayoutEdge> = Vec::new();
    let mut i = 0usize;
    while i < segments.len() {
        let id = segments[i].original_id.clone();
        let from = segments[i].original_from.clone();
        let to = segments[i].original_to.clone();

        let mut from_cluster = segments[i].from_cluster.clone();
        let mut to_cluster = segments[i].to_cluster.clone();

        let mut points: Vec<LayoutPoint> = Vec::new();
        let mut label: Option<LayoutLabel> = None;

        while i < segments.len() && segments[i].original_id == id {
            let seg = &segments[i];
            if from_cluster.is_none() {
                from_cluster = seg.from_cluster.clone();
            }
            if to_cluster.is_none() {
                to_cluster = seg.to_cluster.clone();
            }
            if label.is_none() {
                label = seg.label.clone();
            }

            for (idx, p) in seg.points.iter().enumerate() {
                if points.is_empty() {
                    points.push(p.clone());
                    continue;
                }
                if idx == 0
                    && points.last().is_some_and(|last| {
                        (last.x - p.x).abs() < 1e-9 && (last.y - p.y).abs() < 1e-9
                    })
                {
                    continue;
                }
                points.push(p.clone());
            }

            i += 1;
        }

        out.push(LayoutEdge {
            id,
            from,
            to,
            from_cluster,
            to_cluster,
            points,
            label,
            start_label_left: None,
            start_label_right: None,
            end_label_left: None,
            end_label_right: None,
            start_marker: None,
            end_marker: None,
            stroke_dasharray: None,
        });
    }

    out
}

fn merge_self_loop_segment_fallback(id: String, mut segments: Vec<EdgeSegment>) -> LayoutEdge {
    segments.sort_by_key(|segment| segment.segment);
    let first = &segments[0];
    let from = first.original_from.clone();
    let to = first.original_to.clone();
    let from_cluster = segments
        .iter()
        .find_map(|segment| segment.from_cluster.clone());
    let to_cluster = segments
        .iter()
        .find_map(|segment| segment.to_cluster.clone());
    let label = segments
        .iter()
        .find(|segment| segment.segment == 1)
        .and_then(|segment| segment.label.clone())
        .or_else(|| segments.iter().find_map(|segment| segment.label.clone()));

    let mut points = Vec::new();
    for segment in &segments {
        for point in &segment.points {
            if points.last().is_some_and(|last: &LayoutPoint| {
                (last.x - point.x).abs() < 1e-9 && (last.y - point.y).abs() < 1e-9
            }) {
                continue;
            }
            points.push(point.clone());
        }
    }

    LayoutEdge {
        id,
        from,
        to,
        from_cluster,
        to_cluster,
        points,
        label,
        start_label_left: None,
        start_label_right: None,
        end_label_left: None,
        end_label_right: None,
        start_marker: None,
        end_marker: None,
        stroke_dasharray: None,
    }
}

fn compact_self_loop_edges(
    segments: Vec<EdgeSegment>,
    nodes: &HashMap<&str, &LayoutNode>,
    rankdir: RankDir,
    mut charge: impl FnMut(usize) -> Result<()>,
) -> Result<Vec<LayoutEdge>> {
    let mut groups: BTreeMap<String, Vec<EdgeSegment>> = BTreeMap::new();
    let mut passthrough = Vec::new();
    for segment in segments {
        let Some(id) = segment.logical_self_loop_id.clone() else {
            passthrough.push(segment);
            continue;
        };
        groups.entry(id).or_default().push(segment);
    }

    let mut edges = Vec::with_capacity(groups.len());
    for (id, mut segments) in groups {
        charge(1)?;
        segments.sort_by_key(|segment| segment.segment);
        let is_complete_group =
            segments.len() == 3 && segments.iter().map(|segment| segment.segment).eq([0, 1, 2]);
        if !is_complete_group {
            edges.push(merge_self_loop_segment_fallback(id, segments));
            continue;
        }

        let first = &segments[0];
        let from = first.original_from.clone();
        let to = first.original_to.clone();
        if from != to
            || segments
                .iter()
                .any(|segment| segment.original_from != from || segment.original_to != to)
        {
            edges.push(merge_self_loop_segment_fallback(id, segments));
            continue;
        }
        let Some((node_x, node_y, node_width, node_height)) = nodes
            .get(from.as_str())
            .map(|node| (node.x, node.y, node.width, node.height))
        else {
            edges.push(merge_self_loop_segment_fallback(id, segments));
            continue;
        };

        let helper_ids = [
            format!("{from}---{from}---1"),
            format!("{from}---{from}---2"),
        ];
        charge(helper_ids.len())?;
        let mut hints: Vec<LayoutPoint> = helper_ids
            .iter()
            .filter_map(|id| {
                nodes.get(id.as_str()).map(|node| LayoutPoint {
                    x: node.x,
                    y: node.y,
                })
            })
            .collect();
        if hints.is_empty() {
            hints.extend(
                segments
                    .iter()
                    .flat_map(|segment| segment.points.iter().cloned()),
            );
        }

        let mut label = segments
            .iter()
            .find(|segment| segment.segment == 1)
            .and_then(|segment| segment.label.clone())
            .or_else(|| segments.iter().find_map(|segment| segment.label.clone()));
        let label_width = label.as_ref().map_or(0.0, |label| label.width);
        let label_height = label.as_ref().map_or(0.0, |label| label.height);
        let geometry = compact_self_loop_geometry(
            &LayoutPoint {
                x: node_x,
                y: node_y,
            },
            Size2D::new(node_width, node_height),
            rankdir,
            &hints,
            0.0,
            Size2D::new(label_width, label_height),
        );

        if let Some(label) = label.as_mut() {
            label.x = geometry.label_center.x;
            label.y = geometry.label_center.y;
        }

        edges.push(LayoutEdge {
            id,
            from,
            to,
            from_cluster: segments
                .iter()
                .find_map(|segment| segment.from_cluster.clone()),
            to_cluster: segments
                .iter()
                .find_map(|segment| segment.to_cluster.clone()),
            points: geometry.points,
            label,
            start_label_left: None,
            start_label_right: None,
            end_label_left: None,
            end_label_right: None,
            start_marker: None,
            end_marker: None,
            stroke_dasharray: None,
        });
    }

    edges.extend(merge_edge_segments(passthrough));
    Ok(edges)
}

fn dagre_id_for_node(n: &StateNode) -> String {
    if n.dom_id.trim().is_empty() {
        n.id.clone()
    } else {
        n.dom_id.clone()
    }
}

fn build_state_diagram_dagre_input<'model>(
    model: &'model StateDiagramModel,
    effective_config: &dyn ConfigLookup,
    style_plan: &super::StateStylePlan,
    measurer: &dyn TextMeasurer,
    label_sidecar: Option<&super::StateLabelSidecarBuilder>,
    mut work_control: Option<&mut OperationLayoutWorkControl>,
) -> Result<StateDagreInput<'model>> {
    // Mermaid accepts some historical "floating note" syntaxes in the parser but does not render them.
    // Keep them in the semantic model/snapshots, but exclude them from layout so they do not shift
    // visible nodes/edges (and therefore do not affect root viewBox/max-width parity).
    let containment = style_plan.containment();
    let fallback_hidden;
    let hidden_prefixes = if let Some(forest) = containment {
        forest.hidden()
    } else {
        fallback_hidden = state_hidden_prefixes(model);
        &fallback_hidden
    };

    // The semantic model keeps one generated note group per note so side-specific note metadata
    // remains observable. Mermaid's layout graph, however, uses one physical parent cluster per
    // state and lets the last note declaration replace that cluster's metadata. Keep both layers
    // explicit: map all generated groups for an owner to the last declaration's layout identity.
    let mut note_group_canonical_by_semantic_id: HashMap<String, String> = HashMap::new();
    if let Some(forest) = containment {
        for (slot, node) in model.nodes.iter().enumerate() {
            if node.shape == "noteGroup" {
                let canonical = &model.nodes[forest.canonical_slot(slot)];
                note_group_canonical_by_semantic_id.insert(node.id.clone(), canonical.id.clone());
            }
        }
    } else {
        let groups = model.nodes.iter().filter_map(|node| {
            if node.shape == "noteGroup" {
                note_group_owner_id(&node.id).map(|owner| (owner, &node.id))
            } else {
                None
            }
        });
        let last_by_owner: HashMap<_, _> = groups.clone().collect();
        for (owner, id) in groups {
            note_group_canonical_by_semantic_id.insert(id.clone(), last_by_owner[owner].clone());
        }
    }

    let mut raw_dagre_id_by_semantic_id: HashMap<String, String> = HashMap::new();
    for n in &model.nodes {
        raw_dagre_id_by_semantic_id.insert(n.id.clone(), dagre_id_for_node(n));
    }
    let mut dagre_id_by_semantic_id: HashMap<String, String> = HashMap::new();
    let mut dir_by_dagre_id = HashMap::new();
    for n in &model.nodes {
        let layout_semantic_id = note_group_canonical_by_semantic_id
            .get(&n.id)
            .unwrap_or(&n.id);
        let dagre_id = raw_dagre_id_by_semantic_id
            .get(layout_semantic_id)
            .cloned()
            .unwrap_or_else(|| dagre_id_for_node(n));
        dagre_id_by_semantic_id.insert(n.id.clone(), dagre_id.clone());
        dir_by_dagre_id.insert(
            dagre_id,
            n.dir.as_deref().map(direction_from_rank).map(rankdir),
        );
    }

    let settings = StateConfigView::new(effective_config)
        .layout_settings(&model.direction, style_plan.compatibility());
    let diagram_dir = rankdir(settings.direction);
    let wrap_mode = settings.wrap_mode;
    let wrapping_width = settings.wrapping_width;

    if let Some(work_control) = work_control.as_deref_mut() {
        let helper_count = work_control.checked_mul(
            model
                .edges
                .iter()
                .filter(|edge| edge.start == edge.end)
                .count(),
            2,
        )?;
        let parent_count = work_control.checked_add(
            model
                .nodes
                .iter()
                .filter(|node| node.parent_id.is_some())
                .count(),
            helper_count,
        )?;
        if parent_count != 0 {
            let slots = work_control.checked_add(
                work_control.checked_mul(model.nodes.len(), 2)?,
                work_control.checked_mul(model.edges.len(), 4)?,
            )?;
            // Dagre alone assembles this actual-ID forest. Include forward placeholders and
            // helpers in a conservative scratch/batch bound before the parent plan is allocated.
            let height =
                usize::BITS as usize - slots.saturating_sub(1).leading_zeros() as usize + 1;
            let parent_work = work_control.checked_mul(
                work_control.checked_add(slots, parent_count)?,
                work_control.checked_mul(height, 12)?,
            )?;
            work_control.charge_adapter(parent_work)?;
        }
    }

    let mut graph = Graph::<NodeLabel, EdgeLabel, GraphLabel>::new(GraphOptions {
        directed: true,
        multigraph: true,
        compound: true,
    });
    // Mermaid 11.16's Dagre adapter leaves `ranker` unset, so Dagre uses `network-simplex`.
    graph.set_graph(GraphLabel {
        rankdir: diagram_dir,
        nodesep: settings.node_spacing,
        ranksep: settings.rank_spacing,
        marginx: 8.0,
        marginy: 8.0,
        ..Default::default()
    });

    // Pre-size nodes (leaf nodes only). Cluster nodes start with a tiny placeholder size.
    // Mermaid's renderer interleaves `setNode` and `setParent` for each node. Graphlib inserts a
    // parent that has not been seen yet when `setParent` runs, so preserving this operation order
    // is observable in Dagre's insertion-order tie breaking.
    // Ensure referenced parents at that same point, but defer ownership until the actual layout
    // IDs (including intentional note-group merges) and helper nodes form one checked forest.
    let mut parent_assignments = Vec::new();
    let mut last_parent_assignment = HashMap::new();
    for (slot, n) in model.nodes.iter().enumerate() {
        if hidden_prefixes.is_hidden(n.id.as_str()) {
            continue;
        }
        let dagre_id = dagre_id_by_semantic_id
            .get(&n.id)
            .cloned()
            .unwrap_or_else(|| n.id.clone());
        let node_label = if state_node_is_effective_group(n) {
            NodeLabel {
                width: 1.0,
                height: 1.0,
                ..Default::default()
            }
        } else {
            let (w, h) = state_node_dimensions(n, &settings, style_plan, measurer, label_sidecar)?;

            NodeLabel {
                width: w.max(1.0),
                height: h.max(1.0),
                ..Default::default()
            }
        };

        graph.set_node(dagre_id.clone(), node_label);
        if let Some(parent) = containment
            .map_or(n.parent_id.as_deref(), |forest| forest.parent(model, slot))
            .filter(|parent| !hidden_prefixes.is_hidden(parent))
        {
            let parent_id = dagre_id_by_semantic_id
                .get(parent)
                .cloned()
                .unwrap_or_else(|| parent.to_owned());
            graph.ensure_node_ref(&parent_id);
            if let (Some(child), Some(parent)) =
                (graph.node_ix(&dagre_id), graph.node_ix(&parent_id))
            {
                last_parent_assignment.insert(child, parent_assignments.len());
                parent_assignments.push((child, parent));
            }
        }
    }

    // Add edges. For self-loops, split into 3 edges with 2 tiny dummy nodes (Mermaid wrapper
    // behavior).
    let mut edge_metadata = StateDagreEdgeMetadataTable::default();
    for e in &model.edges {
        if hidden_prefixes.is_hidden(e.id.as_str())
            || hidden_prefixes.is_hidden(e.start.as_str())
            || hidden_prefixes.is_hidden(e.end.as_str())
        {
            continue;
        }
        let canonical_label = e.label.trim();
        let (lw, lh) = edge_label_metrics(
            &e.id,
            canonical_label,
            measurer,
            style_plan.transition_label_typography(),
            wrap_mode,
            label_sidecar,
        );
        let mut base = EdgeLabel {
            width: lw,
            height: lh,
            labelpos: LabelPos::C,
            labeloffset: 10.0,
            minlen: 1,
            weight: 1.0,
            ..Default::default()
        };
        let mut bind_metadata =
            |label: &mut EdgeLabel, original_id, segment, logical_self_loop_id| {
                edge_metadata.attach(
                    label,
                    StateDagreEdgeMetadata {
                        original_id,
                        original_from: &e.start,
                        original_to: &e.end,
                        logical_self_loop_id,
                        segment,
                        from_cluster: None,
                        to_cluster: None,
                    },
                    work_control.as_deref(),
                )
            };

        if e.start != e.end {
            bind_metadata(&mut base, Cow::Borrowed(e.id.as_str()), 0, None)?;
            let start_id = dagre_id_by_semantic_id
                .get(&e.start)
                .cloned()
                .unwrap_or_else(|| e.start.clone());
            let end_id = dagre_id_by_semantic_id
                .get(&e.end)
                .cloned()
                .unwrap_or_else(|| e.end.clone());
            graph.set_edge_named(start_id, end_id, Some(e.id.clone()), Some(base));
            continue;
        }

        let node_id = e.start.clone();
        let node_dagre_id = dagre_id_by_semantic_id
            .get(&node_id)
            .cloned()
            .unwrap_or_else(|| node_id.clone());
        let id1 = format!("{node_id}-cyclic-special-1");
        let idm = format!("{node_id}-cyclic-special-mid");
        let id2 = format!("{node_id}-cyclic-special-2");
        // Mermaid uses fixed self-loop helper node ids (`${nodeId}---${nodeId}---{1|2}`), not
        // per-edge ids. This means multiple self-loop transitions on the same node collide in the
        // layout graph; match upstream behavior for parity.
        let special1 = format!("{node_id}---{node_id}---1");
        let special2 = format!("{node_id}---{node_id}---2");

        graph.set_node(
            special1.clone(),
            NodeLabel {
                // Mermaid's renderer initially seeds these dummy nodes with `10x10`, but then
                // `labelRect` renders them as `0.1x0.1` and `updateNodeBounds(...)` overwrites
                // `node.width/height` *before* Dagre layout runs.
                //
                // Mirror the effective size seen by Dagre to keep cyclic self-loop layouts and
                // root viewBox parity stable.
                width: 0.1,
                height: 0.1,
                ..Default::default()
            },
        );
        graph.set_node(
            special2.clone(),
            NodeLabel {
                width: 0.1,
                height: 0.1,
                ..Default::default()
            },
        );
        let parent = graph
            .node_ix(&node_dagre_id)
            .and_then(|child| last_parent_assignment.get(&child))
            .map(|&index| parent_assignments[index].1);
        if let Some(parent) = parent {
            for helper in [&special1, &special2] {
                if let Some(child) = graph.node_ix(helper) {
                    last_parent_assignment.insert(child, parent_assignments.len());
                    parent_assignments.push((child, parent));
                }
            }
        }

        let loop_id = Some(e.id.as_str());
        let mut edge1 = base.clone();
        edge1.width = 0.0;
        edge1.height = 0.0;
        bind_metadata(&mut edge1, Cow::Owned(id1), 0, loop_id)?;

        let mut edge_mid = base.clone();
        bind_metadata(&mut edge_mid, Cow::Owned(idm), 1, loop_id)?;

        let mut edge2 = base;
        edge2.width = 0.0;
        edge2.height = 0.0;
        bind_metadata(&mut edge2, Cow::Owned(id2), 2, loop_id)?;

        // Mermaid uses different edge *names* (graphlib multigraph keys) from the edge `.id`
        // property for cyclic-special helper edges. This impacts edge iteration order and can
        // affect Dagre's cycle-breaking tie-breakers. Mermaid 11.16 corrected the third helper
        // edge name to use the same `cyclic-special` spelling as the first two segments.
        let name1 = format!("{node_id}-cyclic-special-0");
        let name_mid = format!("{node_id}-cyclic-special-1");
        let name2 = format!("{node_id}-cyclic-special-2");

        graph.set_edge_named(
            node_dagre_id.clone(),
            special1.clone(),
            Some(name1),
            Some(edge1),
        );
        graph.set_edge_named(special1, special2.clone(), Some(name_mid), Some(edge_mid));
        graph.set_edge_named(special2, node_dagre_id, Some(name2), Some(edge2));
    }

    if let Some(work_control) = work_control {
        // A label callback may have terminated the operation since the prepaid adapter tranche.
        // Preserve that terminal before attempting the batch or reporting malformed model data.
        work_control.checked_add(0, 0)?;
    }
    // Repeated semantic rows and note groups may share a layout ID. Retain its last parent
    // assignment in mutation order, preserving Graphlib's child ordering and overwrite semantics.
    let mut ordinal = 0;
    parent_assignments.retain(|(child, _)| {
        let keep = last_parent_assignment.get(child) == Some(&ordinal);
        ordinal += 1;
        keep
    });
    if let Err(error) = graph.try_set_unparented_parents_ix(&parent_assignments) {
        let message = match error {
            dugong::graphlib::GraphError::ParentCycle {
                child_ix,
                parent_ix,
            } => format!(
                "state layout parent cycle setting {} as parent of {}",
                graph.node_id_by_ix(parent_ix).unwrap_or("<removed>"),
                graph.node_id_by_ix(child_ix).unwrap_or("<removed>"),
            ),
            error => format!("invalid state layout parent assignments: {error}"),
        };
        return Err(Error::InvalidModel { message });
    }

    Ok(StateDagreInput {
        graph,
        edge_metadata,
        rankdir: diagram_dir,
        dagre_id_by_semantic_id,
        note_group_canonical_by_semantic_id,
        dir_by_dagre_id,
        wrap_mode,
        wrapping_width,
    })
}

/// Runs State Dagre using the work control already charged for State adapter admission.
pub fn layout(
    model: &StateDiagramModel,
    effective_config: &dyn ConfigLookup,
    style_plan: &super::StateStylePlan,
    measurer: &dyn TextMeasurer,
    label_sidecar: Option<&super::StateLabelSidecarBuilder>,
    work_control: &mut OperationLayoutWorkControl,
) -> Result<StateDiagramLayout> {
    let fallback_hidden;
    let hidden_prefixes = if let Some(forest) = style_plan.containment() {
        forest.hidden()
    } else {
        validate_state_parent_cycles(model)?;
        fallback_hidden = state_hidden_prefixes(model);
        &fallback_hidden
    };
    let StateDagreInput {
        graph,
        mut edge_metadata,
        rankdir,
        dagre_id_by_semantic_id,
        note_group_canonical_by_semantic_id,
        dir_by_dagre_id,
        wrap_mode,
        wrapping_width,
    } = build_state_diagram_dagre_input(
        model,
        effective_config,
        style_plan,
        measurer,
        label_sidecar,
        Some(&mut *work_control),
    )?;

    let cluster_dir = |id: &str| dir_by_dagre_id.get(id).copied().flatten();
    let mut prepared = prepare_graph(graph, &mut edge_metadata, &cluster_dir, None, work_control)?;
    let (fragments, _layout_bounds) = layout_prepared(&mut prepared, &edge_metadata, work_control)?;

    let semantic_ids: HashSet<&str> = model
        .nodes
        .iter()
        .filter(|n| !hidden_prefixes.is_hidden(n.id.as_str()))
        .map(|n| n.id.as_str())
        .collect();

    // Build output nodes from semantic nodes only.
    let mut out_nodes: Vec<LayoutNode> = Vec::new();
    for n in &model.nodes {
        if hidden_prefixes.is_hidden(n.id.as_str()) {
            continue;
        }
        let dagre_id = dagre_id_by_semantic_id
            .get(&n.id)
            .map(|s| s.as_str())
            .unwrap_or(n.id.as_str());
        let Some(pos) = fragments.nodes.get(dagre_id) else {
            return Err(Error::InvalidModel {
                message: format!("missing positioned node: {}", n.id),
            });
        };

        if !state_node_is_effective_group(n) {
            out_nodes.push(LayoutNode {
                id: n.id.clone(),
                x: pos.x,
                y: pos.y,
                width: pos.width,
                height: pos.height,
                is_cluster: false,
                label_width: None,
                label_height: None,
            });
        }
    }

    // Preserve Mermaid's hidden self-loop helper nodes (`${nodeId}---${nodeId}---{1|2}`).
    //
    // These nodes are not part of the semantic model and are not rendered as visible nodes, but
    // Mermaid's SVG output uses their positioned bounding boxes to place `0.1 x 0.1` placeholder
    // rects which can affect `svg.getBBox()` and therefore the root `viewBox/max-width`.
    let mut helper_ids: HashSet<String> = HashSet::new();
    for e in &model.edges {
        if hidden_prefixes.is_hidden(e.id.as_str())
            || hidden_prefixes.is_hidden(e.start.as_str())
            || hidden_prefixes.is_hidden(e.end.as_str())
        {
            continue;
        }
        if e.start != e.end {
            continue;
        }
        let node_id = e.start.as_str();
        helper_ids.insert(format!("{node_id}---{node_id}---1"));
        helper_ids.insert(format!("{node_id}---{node_id}---2"));
    }
    for id in helper_ids {
        let Some(pos) = fragments.nodes.get(&id) else {
            continue;
        };
        out_nodes.push(LayoutNode {
            id,
            x: pos.x,
            y: pos.y,
            width: pos.width,
            height: pos.height,
            is_cluster: false,
            label_width: None,
            label_height: None,
        });
    }

    let mut clusters: Vec<LayoutCluster> = Vec::new();
    for n in &model.nodes {
        if hidden_prefixes.is_hidden(n.id.as_str()) {
            continue;
        }
        if !state_node_is_effective_group(n) {
            continue;
        }
        if note_group_canonical_by_semantic_id
            .get(&n.id)
            .is_some_and(|canonical| canonical != &n.id)
        {
            continue;
        }
        let dagre_id = dagre_id_by_semantic_id
            .get(&n.id)
            .map(|s| s.as_str())
            .unwrap_or(n.id.as_str());
        let Some(pos) = fragments.nodes.get(dagre_id) else {
            return Err(Error::InvalidModel {
                message: format!("missing positioned cluster node: {}", n.id),
            });
        };

        let mut title = n
            .label
            .as_ref()
            .map(state_value_to_label_text)
            .unwrap_or_default();
        if title.trim().is_empty() {
            title = n.id.clone();
        }
        let node_style = style_plan.node(&n.id);
        let pad = node_style
            .and_then(super::StateNodeStylePlan::padding_override)
            .or(n.padding)
            .unwrap_or(8.0)
            .max(0.0);
        let cluster_label_typography = node_style
            .map(super::StateNodeStylePlan::resolved_cluster_label_typography)
            .unwrap_or_else(|| style_plan.composite_label_typography());
        let (tw, th) = if title.trim().is_empty() {
            (0.0, 0.0)
        } else if n.shape == "noteGroup" {
            let request = super::StateLabelMetricsRequest {
                owner: super::StateLabelOwner::ClusterTitle(&n.id),
                text: &title,
                source_kind: super::StateLabelSourceKind::Markdown,
                measurer,
                typography: cluster_label_typography,
                max_width_px: Some(wrapping_width),
                wrap_mode,
            };
            let measurement = label_sidecar.map_or_else(
                || {
                    super::measure_state_markdown_label(
                        &title,
                        measurer,
                        cluster_label_typography.text_style(),
                        Some(wrapping_width),
                        wrap_mode,
                    )
                },
                |sidecar| sidecar.measure_for_layout(request),
            );
            (measurement.metrics.width, measurement.metrics.height)
        } else {
            title_label_metrics(
                super::StateLabelOwner::ClusterTitle(&n.id),
                &title,
                measurer,
                cluster_label_typography,
                wrap_mode,
                label_sidecar,
            )
        };

        // Mermaid expands cluster width to ensure the title fits, but does not re-run Dagre after
        // that adjustment (so child node positions remain unchanged).
        let min_cluster_width = if title.trim().is_empty() {
            0.0
        } else {
            (tw + pad).max(0.0)
        };
        let rect = Rect::from_center(pos.x, pos.y, pos.width.max(min_cluster_width), pos.height);
        let (cx, cy) = rect.center();

        let title_label = LayoutLabel {
            x: cx,
            // Layout labels describe normalized boxes, independent of the SVG text recipe.
            y: rect.min_y() + 1.0 + th / 2.0,
            width: tw,
            height: th,
        };

        let diff = match n.shape.as_str() {
            "divider" => -pad,
            "noteGroup" => 0.0,
            _ => {
                let padded_label_width = tw + pad;
                if rect.width() <= padded_label_width {
                    (padded_label_width - rect.width()) / 2.0 - pad
                } else {
                    -pad
                }
            }
        };
        let offset_y = if n.shape == "roundedWithTitle" {
            th - pad / 2.0
        } else {
            0.0
        };

        let requested_dir = n.dir.as_ref().map(|s| normalize_dir(s));
        let effective_dir = requested_dir
            .clone()
            .unwrap_or_else(|| normalize_dir(&model.direction));

        clusters.push(LayoutCluster {
            id: n.id.clone(),
            x: cx,
            y: cy,
            width: rect.width(),
            height: rect.height(),
            diff,
            offset_y,
            title,
            title_label,
            requested_dir,
            effective_dir,
            padding: pad,
            title_margin_top: 0.0,
            title_margin_bottom: 0.0,
        });

        out_nodes.push(LayoutNode {
            id: n.id.clone(),
            x: cx,
            y: cy,
            width: rect.width(),
            height: rect.height(),
            is_cluster: true,
            label_width: None,
            label_height: None,
        });
    }

    out_nodes.sort_by(|a, b| a.id.cmp(&b.id));
    clusters.sort_by(|a, b| a.id.cmp(&b.id));
    work_control.charge_adapter(out_nodes.len())?;
    let mut layout_nodes = HashMap::with_capacity(out_nodes.len());
    for node in &out_nodes {
        layout_nodes.entry(node.id.as_str()).or_insert(node);
    }

    let (self_loop_segments, regular_segments): (Vec<_>, Vec<_>) = fragments
        .edge_segments
        .into_iter()
        .filter(|segment| {
            semantic_ids.contains(segment.original_from.as_str())
                && semantic_ids.contains(segment.original_to.as_str())
        })
        .partition(|segment| segment.logical_self_loop_id.is_some());
    let mut out_edges = merge_edge_segments(regular_segments);
    out_edges.extend(compact_self_loop_edges(
        self_loop_segments,
        &layout_nodes,
        rankdir,
        |units| work_control.charge_adapter(units),
    )?);

    // Mermaid 12's drawRect uses a rectangular intersection even when its visible
    // corners are rounded. Polygon intersection no longer adds the historical half pixel.
    {
        if layout_nodes.len() != out_nodes.len() {
            layout_nodes.extend(out_nodes.iter().map(|node| (node.id.as_str(), node)));
        }
        let semantic_nodes: HashMap<&str, &StateNode> = model
            .nodes
            .iter()
            .map(|node| (node.id.as_str(), node))
            .collect();
        for edge in &mut out_edges {
            if edge.points.len() < 2 || edge.from == edge.to {
                continue;
            }
            let endpoints = [
                (edge.from.as_str(), 0, 1),
                (
                    edge.to.as_str(),
                    edge.points.len() - 1,
                    edge.points.len() - 2,
                ),
            ];
            // Read both targets before modifying endpoints (two-point paths share them).
            let targets = [
                edge.points[endpoints[0].2].clone(),
                edge.points[endpoints[1].2].clone(),
            ];
            for ((id, endpoint, _), target) in endpoints.into_iter().zip(targets) {
                let (Some(&node), Some(&semantic)) = (layout_nodes.get(id), semantic_nodes.get(id))
                else {
                    continue;
                };
                let outline = match semantic.shape.as_str() {
                    "stateStart" | "stateEnd" => Outline::Ellipse,
                    "choice" => Outline::Diamond,
                    _ => Outline::Rect,
                };
                let hit = intersect_node_outline(node, outline, &target);
                if hit.x.is_finite() && hit.y.is_finite() {
                    edge.points[endpoint] = hit;
                }
            }
        }
    }
    out_edges.sort_by(|a, b| a.id.cmp(&b.id));

    let bounds = {
        let mut points: Vec<(f64, f64)> = Vec::new();
        for n in &out_nodes {
            let r = Rect::from_center(n.x, n.y, n.width, n.height);
            points.push((r.min_x(), r.min_y()));
            points.push((r.max_x(), r.max_y()));
        }
        for e in &out_edges {
            for p in &e.points {
                points.push((p.x, p.y));
            }
            if let Some(l) = &e.label {
                let r = Rect::from_center(l.x, l.y, l.width, l.height);
                points.push((r.min_x(), r.min_y()));
                points.push((r.max_x(), r.max_y()));
            }
        }
        Bounds::from_points(points)
    };

    Ok(StateDiagramLayout {
        uses_elk_adapter_dom: false,
        elk_edge_paths: HashMap::new(),
        nodes: out_nodes,
        edges: out_edges,
        clusters,
        bounds,
    })
}

/// Builds the debug graph using the style selected by the facade.
#[doc(hidden)]
pub fn debug_build_state_diagram_dagre_graph(
    model: &StateDiagramModel,
    effective_config: &Value,
    style_plan: &super::StateStylePlan,
    measurer: &dyn TextMeasurer,
) -> Result<DagreDebugGraph> {
    let StateDagreInput {
        graph,
        edge_metadata,
        ..
    } = build_state_diagram_dagre_input(model, effective_config, style_plan, measurer, None, None)?;
    graph.try_map_edge_labels(|mut layout| {
        let metadata = edge_metadata.get(layout.owner_index.take())?;
        let mut extras = BTreeMap::from([
            (
                "originalId".to_string(),
                Value::from(metadata.original_id.as_ref()),
            ),
            (
                "originalFrom".to_string(),
                Value::from(metadata.original_from),
            ),
            ("originalTo".to_string(), Value::from(metadata.original_to)),
            ("segment".to_string(), Value::from(metadata.segment)),
        ]);
        if let Some(id) = metadata.logical_self_loop_id {
            extras.insert("selfLoopId".to_string(), Value::from(id));
        }
        if let Some(cluster) = metadata.from_cluster.as_deref() {
            extras.insert("fromCluster".to_string(), Value::from(cluster));
        }
        if let Some(cluster) = metadata.to_cluster.as_deref() {
            extras.insert("toCluster".to_string(), Value::from(cluster));
        }
        Ok(DagreDebugEdgeLabel {
            layout,
            extras: extras.into(),
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use merman_core::{MermaidEngine, ParseOptions};
    use merman_model::presentation::RenderSemanticModel;
    use merman_model::{OperationControl, OperationPhase};
    use merman_render_core::resources::{
        OperationWorkMeter, RenderResourcePolicy, ResourceLimitId,
    };
    use merman_render_core::text::DeterministicTextMeasurer;
    use std::sync::Arc;

    #[test]
    fn common_edges_keep_directed_membership_without_changing_graph_order() {
        let mut graph = Graph::new(GraphOptions {
            directed: true,
            multigraph: true,
            compound: true,
        });
        for (from, to, name) in [
            ("C", "X", "outer-first"),
            ("A", "X", "same-target"),
            ("C", "X", "outer-parallel"),
            ("B", "C", "return"),
            ("C", "D", "outgoing-only"),
            ("Y", "C", "incoming"),
            ("Y", "D", "same-predecessor"),
            ("C", "C", "loop"),
        ] {
            graph.set_edge_named(from, to, Some(name.to_owned()), None);
        }
        let edge_order = graph.edge_keys();
        let mut work_control = NoopStatePreparationWorkControl;

        for (leaf, expected) in [("A", true), ("B", true), ("D", false), ("missing", false)] {
            assert_eq!(
                has_common_edge(&graph, "C", leaf, &mut work_control).unwrap(),
                expected,
                "{leaf}"
            );
        }
        assert!(!graph.is_adjacency_cache_current());
        assert_eq!(graph.edge_keys(), edge_order);
    }

    #[test]
    fn common_edges_preserve_slot_budget_and_cancellation() {
        let mut graph = Graph::new(GraphOptions {
            directed: true,
            multigraph: true,
            compound: true,
        });
        graph.set_edge("C", "removed");
        graph.set_edge("C", "X");
        graph.set_edge("A", "X");
        assert!(graph.remove_edge("C", "removed", None));
        assert_eq!((graph.edge_slot_count(), graph.edge_count()), (3, 2));
        let work = 6;
        let policy = |limit| {
            RenderResourcePolicy::constrained()
                .with_limit(ResourceLimitId::MaxLayoutWorkUnits, limit)
                .unwrap()
        };

        let control = OperationControl::new();
        control.cancel_after_checkpoints(2);
        let meter = Arc::new(OperationWorkMeter::new_with_control(policy(work), control));
        let mut work_control = OperationLayoutWorkControl::new(Arc::clone(&meter));
        assert!(has_common_edge(&graph, "C", "A", &mut work_control).unwrap());
        assert_eq!(meter.used(), work);

        let meter = Arc::new(OperationWorkMeter::new(policy(work - 1)));
        let mut work_control = OperationLayoutWorkControl::new(Arc::clone(&meter));
        let error = has_common_edge(&graph, "C", "A", &mut work_control).unwrap_err();
        let Error::ResourceLimitExceeded(limit) = error else {
            panic!("expected layout work rejection, got {error:?}");
        };
        assert_eq!(limit.limit, "max_layout_work_units");
        assert_eq!((limit.actual, limit.max, meter.used()), (work, work - 1, 0));

        for successful_checks in 0..2 {
            let control = OperationControl::new();
            control.cancel_after_checkpoints(successful_checks);
            let meter = Arc::new(OperationWorkMeter::new_with_control(
                policy(work - 1),
                control,
            ));
            let mut work_control = OperationLayoutWorkControl::new(Arc::clone(&meter));
            let error = has_common_edge(&graph, "C", "A", &mut work_control).unwrap_err();
            let Error::Cancelled(cancelled) = error else {
                panic!("expected cancellation before accounting, got {error:?}");
            };
            assert_eq!(cancelled.phase, OperationPhase::Layout);
            assert_eq!(meter.used(), 0);
        }
    }

    #[test]
    fn common_edges_keep_parallel_feedback_routes_and_prepared_edge_order() {
        let source = "\
stateDiagram-v2
state C {
  A
  B
}
C --> X: outer one
A --> X: first child path
C --> X: outer two
X --> B: return
B --> Y: exit
Y --> X: loop
";
        let parsed = MermaidEngine::new()
            .parse_diagram_for_render_model_sync(source, ParseOptions::default())
            .unwrap()
            .unwrap()
            .into_presentation();
        let RenderSemanticModel::State(model) = parsed.model() else {
            panic!("expected State render model");
        };
        let [
            outer_one,
            first_child,
            outer_two,
            return_edge,
            exit,
            loop_edge,
        ] = model.edges.as_slice()
        else {
            panic!("expected six authored transitions");
        };
        let config = parsed.metadata().effective_config.as_value();
        let style_plan = super::super::StateStylePlan::resolve_classic(model, config, true);
        let StateDagreInput {
            graph,
            mut edge_metadata,
            dagre_id_by_semantic_id,
            ..
        } = build_state_diagram_dagre_input(
            model,
            config,
            &style_plan,
            &DeterministicTextMeasurer::default(),
            None,
            None,
        )
        .unwrap();
        let [cluster, a, b, x, y] =
            ["C", "A", "B", "X", "Y"].map(|id| dagre_id_by_semantic_id[id].as_str());
        let mut work_control = OperationLayoutWorkControl::new(Arc::new(OperationWorkMeter::new(
            RenderResourcePolicy::constrained(),
        )));
        let mut prepared = prepare_graph(
            graph,
            &mut edge_metadata,
            &|_| None,
            None,
            &mut work_control,
        )
        .expect("prepared State Dagre input");
        assert!(prepared.extracted.is_empty());
        assert_eq!(
            prepared
                .graph
                .edges()
                .map(|edge| (
                    edge.v.as_str(),
                    edge.w.as_str(),
                    edge.name.as_deref().unwrap()
                ))
                .collect::<Vec<_>>(),
            [
                (a, x, first_child.id.as_str()),
                (x, b, return_edge.id.as_str()),
                (b, y, exit.id.as_str()),
                (y, x, loop_edge.id.as_str()),
                (b, x, outer_one.id.as_str()),
                (b, x, outer_two.id.as_str()),
            ]
        );

        let (fragments, _) = layout_prepared(&mut prepared, &edge_metadata, &mut work_control)
            .expect("solved State Dagre routes");
        assert_eq!(fragments.edge_segments.len(), model.edges.len());
        for edge in &model.edges {
            let solved = fragments
                .edge_segments
                .iter()
                .find(|segment| segment.original_id == edge.id)
                .expect("route for each authored transition");
            assert_eq!(solved.original_from, edge.start);
            assert_eq!(solved.original_to, edge.end);
            assert_eq!(
                solved.from_cluster.as_deref(),
                (edge.start == "C").then_some(cluster)
            );
            assert!(solved.points.len() >= 2);
        }
    }

    #[test]
    fn state_dagre_input_interleaves_child_parent_insertion_like_mermaid() {
        let source = include_str!(
            "../../../../fixtures/state/stress_state_batch5_concurrency_four_regions_long_titles_061.mmd"
        );
        let parsed = MermaidEngine::new()
            .parse_diagram_for_render_model_sync(source, ParseOptions::default())
            .expect("parse state fixture")
            .expect("detect state fixture")
            .into_presentation();
        let RenderSemanticModel::State(model) = parsed.model() else {
            panic!("expected State render model");
        };
        // This fixture has no explicit layout override, so its debug graph uses Dagre style.
        let style_plan = super::super::StateStylePlan::resolve_classic(
            model,
            parsed.metadata().effective_config.as_value(),
            true,
        );
        let input = build_state_diagram_dagre_input(
            model,
            parsed.metadata().effective_config.as_value(),
            &style_plan,
            &DeterministicTextMeasurer::default(),
            None,
            None,
        )
        .expect("build State Dagre input");

        let r1_id = &input.dagre_id_by_semantic_id["r1"];
        let divider2_id = &input.dagre_id_by_semantic_id["divider-id-2"];
        let region_id = input.graph.parent(r1_id).expect("r1 compound parent");

        let model_index = |dagre_id: &str| {
            model
                .nodes
                .iter()
                .position(|node| dagre_id_for_node(node) == dagre_id)
                .unwrap_or_else(|| panic!("missing model node {dagre_id}"))
        };
        assert!(
            model_index(r1_id) < model_index(divider2_id)
                && model_index(divider2_id) < model_index(region_id),
            "the fixture must keep the compound parent later than its first child and divider2"
        );

        let node_ids = input.graph.node_ids();
        let graph_index = |id: &str| {
            node_ids
                .iter()
                .position(|candidate| candidate == id)
                .unwrap_or_else(|| panic!("missing Dagre node {id}"))
        };
        assert_eq!(
            graph_index(region_id),
            graph_index(r1_id) + 1,
            "setParent must implicitly insert the unseen region immediately after r1"
        );
        assert!(
            graph_index(region_id) < graph_index(divider2_id),
            "the implicitly inserted parent must participate in upstream insertion-order ties"
        );
    }

    #[test]
    fn state_dagre_debug_preserves_route_identity_through_ordered_extraction() {
        let source =
            "stateDiagram-v2\nstate Group {\n  A --> B\n  B --> B: loop\n}\nOutside --> A\n";
        let parsed = MermaidEngine::new()
            .parse_diagram_for_render_model_sync(source, ParseOptions::default())
            .expect("parse State source")
            .expect("detect State source")
            .into_presentation();
        let RenderSemanticModel::State(model) = parsed.model() else {
            panic!("expected State render model");
        };
        let [inside, self_loop, outside] = model.edges.as_slice() else {
            panic!("expected three transitions");
        };
        let config = parsed.metadata().effective_config.as_value();
        let style_plan = super::super::StateStylePlan::resolve_classic(model, config, true);
        let mut graph = debug_build_state_diagram_dagre_graph(
            model,
            config,
            &style_plan,
            &DeterministicTextMeasurer::default(),
        )
        .unwrap();
        let keys = graph.edge_keys();
        assert_eq!(
            keys.iter()
                .map(|key| key.name.as_deref().unwrap())
                .collect::<Vec<_>>(),
            [
                inside.id.as_str(),
                "B-cyclic-special-0",
                "B-cyclic-special-1",
                "B-cyclic-special-2",
                outside.id.as_str(),
            ]
        );
        let cluster =
            dagre_id_for_node(model.nodes.iter().find(|node| node.id == "Group").unwrap());
        let outside_label = graph.edge_by_key(&keys[4]).unwrap().clone();
        let extracted = debug_extract_state_diagram_cluster_graph(&mut graph, &cluster).unwrap();
        assert_eq!(extracted.edge_keys().as_slice(), &keys[..4]);
        assert_eq!(graph.edge_count(), 1);
        let rebound = graph
            .edge(&keys[4].v, &cluster, keys[4].name.as_deref())
            .unwrap();
        assert_eq!(rebound, &outside_label);
        assert!(std::sync::Arc::ptr_eq(
            &rebound.extras,
            &outside_label.extras
        ));
        let middle = extracted.edge_by_key(&keys[2]).unwrap();
        assert_eq!(middle.owner_index, None);
        assert_eq!(
            serde_json::to_value(middle.extras.as_ref()).unwrap(),
            serde_json::json!({
                "originalId": "B-cyclic-special-mid",
                "originalFrom": "B",
                "originalTo": "B",
                "segment": 1,
                "selfLoopId": self_loop.id.as_str(),
            })
        );
    }

    #[test]
    fn state_dagre_rebinding_an_extracted_edge_keeps_the_copied_owner_unchanged() {
        let source = "stateDiagram-v2\nstate Outer {\n  state Inner {\n    A\n  }\n  B\n}\nA --> B\nInner --> B\n";
        let parsed = MermaidEngine::new()
            .parse_diagram_for_render_model_sync(source, ParseOptions::default())
            .expect("parse State source")
            .expect("detect State source")
            .into_presentation();
        let RenderSemanticModel::State(model) = parsed.model() else {
            panic!("expected State render model");
        };
        let config = parsed.metadata().effective_config.as_value();
        let style_plan = super::super::StateStylePlan::resolve_classic(model, config, true);
        let StateDagreInput {
            mut graph,
            mut edge_metadata,
            dagre_id_by_semantic_id,
            ..
        } = build_state_diagram_dagre_input(
            model,
            config,
            &style_plan,
            &DeterministicTextMeasurer::default(),
            None,
            None,
        )
        .expect("build State Dagre input");
        let [outer, inner, leaf, target] =
            ["Outer", "Inner", "A", "B"].map(|id| dagre_id_by_semantic_id[id].as_str());
        let transition = model
            .edges
            .iter()
            .find(|edge| edge.start == "Inner")
            .unwrap();
        let name = Some(transition.id.as_str());
        let copied_label = graph.edge(inner, target, name).unwrap().clone();
        let mut work_control = OperationLayoutWorkControl::new(Arc::new(OperationWorkMeter::new(
            RenderResourcePolicy::constrained(),
        )));
        let extracted = extract_cluster_graph(outer, &mut graph, &mut work_control).unwrap();
        assert_eq!(
            extracted.edge(inner, target, name).unwrap().owner_index,
            copied_label.owner_index
        );
        let prepared = prepare_graph(
            extracted,
            &mut edge_metadata,
            &|_| None,
            None,
            &mut work_control,
        )
        .unwrap();
        let rebound = prepared.graph.edge(leaf, target, name).unwrap();

        assert_ne!(rebound.owner_index, copied_label.owner_index);
        let previous = edge_metadata.get(copied_label.owner_index).unwrap();
        let current = edge_metadata.get(rebound.owner_index).unwrap();
        assert_eq!(previous.from_cluster, None);
        assert_eq!(current.from_cluster.as_deref(), Some(inner));
        assert_eq!(current.original_id.as_ref(), transition.id.as_str());
        assert_eq!((current.original_from, current.original_to), ("Inner", "B"));
    }

    fn self_loop_segment(original_id: &str, segment: i32) -> EdgeSegment {
        EdgeSegment {
            original_id: original_id.to_string(),
            logical_self_loop_id: Some("edge1".to_string()),
            segment,
            original_from: "A".to_string(),
            original_to: "A".to_string(),
            from_cluster: None,
            to_cluster: None,
            points: vec![
                LayoutPoint { x: 0.0, y: 0.0 },
                LayoutPoint {
                    x: f64::from(segment + 1),
                    y: f64::from(segment + 1),
                },
            ],
            label: None,
        }
    }

    fn layout_node(id: &str) -> LayoutNode {
        LayoutNode {
            id: id.to_string(),
            x: 0.0,
            y: 0.0,
            width: 40.0,
            height: 30.0,
            is_cluster: false,
            label_width: None,
            label_height: None,
        }
    }

    #[test]
    fn safe_anchor_avoids_extractable_sibling_cluster() {
        let mut graph: Graph<NodeLabel, EdgeLabel, GraphLabel> = Graph::new(GraphOptions {
            multigraph: true,
            compound: true,
            directed: true,
        });
        for id in ["P", "I", "a", "b", "x", "y"] {
            graph.set_node(id.to_string(), NodeLabel::default());
        }
        graph.set_parent("I", "P");
        graph.set_parent("a", "I");
        graph.set_parent("b", "P");
        graph.set_edge_named("b", "x", Some("edge0".to_string()), None);
        graph.set_edge_named("P", "y", Some("edge1".to_string()), None);

        let descendants = HashMap::from([
            (
                "P".to_string(),
                HashSet::from(["I".to_string(), "a".to_string(), "b".to_string()]),
            ),
            ("I".to_string(), HashSet::from(["a".to_string()])),
        ]);
        let external = HashMap::from([("P".to_string(), true), ("I".to_string(), false)]);
        let mut work_control = NoopStatePreparationWorkControl;

        assert!(state_is_node_in_extractable_cluster(
            &graph, "a", "P", &external
        ));
        assert_eq!(
            state_find_safe_anchor_node(
                &graph,
                "P",
                "I",
                &descendants,
                &external,
                &mut work_control,
            )
            .expect("unbounded anchor search"),
            Some("b".to_string())
        );
    }

    #[test]
    fn compact_self_loops_keep_exact_paths_with_linear_index_probes() {
        for count in [256, 512] {
            let mut nodes = Vec::new();
            let mut segments = Vec::new();
            for index in 0..count {
                let id = format!("state{index:03}");
                let x = f64::from(index) * 128.0;
                let mut node = layout_node(&id);
                node.x = x;
                nodes.push(node);
                for (helper, y) in [(1, -10.0), (2, 10.0)] {
                    let mut node = layout_node(&format!("{id}---{id}---{helper}"));
                    node.x = x + 100.0;
                    node.y = y;
                    nodes.push(node);
                }
                for ordinal in [2, 0, 1] {
                    let mut segment = self_loop_segment(&id, ordinal);
                    segment.logical_self_loop_id = Some(format!("loop{index:03}"));
                    segment.original_from.clone_from(&id);
                    segment.original_to.clone_from(&id);
                    segments.push(segment);
                }
            }
            let nodes = nodes.iter().map(|node| (node.id.as_str(), node)).collect();
            let mut probes = 0;
            let edges = compact_self_loop_edges(segments, &nodes, RankDir::TB, |units| {
                probes += units;
                Ok(())
            })
            .unwrap();
            assert_eq!(edges.len(), count as usize);
            assert_eq!(probes, 3 * count as usize);
            for (index, edge) in edges.iter().enumerate() {
                assert_eq!(edge.from, format!("state{index:03}"));
                assert_eq!(edge.from, edge.to);
                let x = index as f64 * 128.0;
                let points: Vec<_> = edge
                    .points
                    .iter()
                    .map(|point| (point.x - x, point.y))
                    .collect();
                assert_eq!(
                    points,
                    [(20.0, -18.0), (44.0, -18.0), (44.0, 18.0), (20.0, 18.0)]
                );
            }
        }
    }

    #[test]
    fn compact_self_loop_keeps_incomplete_helpers_out_of_public_layout() {
        let edges = compact_self_loop_edges(
            vec![
                self_loop_segment("A-cyclic-special-1", 0),
                self_loop_segment("A-cyclic-special-mid", 1),
            ],
            &HashMap::from([("A", &layout_node("A"))]),
            RankDir::TB,
            |_| Ok(()),
        )
        .unwrap();

        assert_eq!(edges.len(), 1);
        assert_eq!(edges[0].id, "edge1");
        assert_eq!(edges[0].from, "A");
        assert_eq!(edges[0].to, "A");
        assert!(edges.iter().all(|edge| !edge.id.contains("cyclic-special")));
    }

    #[test]
    fn compact_self_loop_keeps_helpers_private_when_bounds_are_missing() {
        let edges = compact_self_loop_edges(
            vec![
                self_loop_segment("A-cyclic-special-1", 0),
                self_loop_segment("A-cyclic-special-mid", 1),
                self_loop_segment("A-cyclic-special-2", 2),
            ],
            &HashMap::new(),
            RankDir::TB,
            |_| Ok(()),
        )
        .unwrap();

        assert_eq!(edges.len(), 1);
        assert_eq!(edges[0].id, "edge1");
        assert_eq!(edges[0].from, "A");
        assert_eq!(edges[0].to, "A");
        assert!(edges.iter().all(|edge| !edge.id.contains("cyclic-special")));
    }
}
