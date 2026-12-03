//! Nesting graph construction for compound graphs.
//!
//! This mirrors Dagre's `nesting-graph.js`: it creates a synthetic root, adds border nodes for
//! clusters, and injects nesting edges so the ranker sees a connected graph.

use crate::graphlib::{EdgeIx, Graph, NodeIx};
use crate::work::{checked_add, checked_mul, checked_unparented_leaf_parent_batch_work};
use crate::{DummyKind, EdgeLabel, GraphLabel, NodeLabel};
use crate::{NoopWorkControl, WorkControl, WorkError};
use rustc_hash::FxHashMap;
use rustc_hash::FxHashSet;
use std::collections::VecDeque;

#[derive(Default)]
struct DummyNodeIdGen {
    next_suffix: FxHashMap<&'static str, usize>,
}

impl DummyNodeIdGen {
    fn unique_id(
        &mut self,
        g: &Graph<NodeLabel, EdgeLabel, GraphLabel>,
        prefix: &'static str,
    ) -> Result<String, WorkError> {
        let suffix = match self.next_suffix.get(&prefix).copied() {
            Some(v) => v,
            None => {
                if !g.has_node(prefix) {
                    self.next_suffix.insert(prefix, 1);
                    return Ok(prefix.to_string());
                }
                self.next_suffix.insert(prefix, 1);
                1
            }
        };

        // Keep the exact legacy naming scheme (`prefix`, `prefix1`, `prefix2`, ...) but avoid
        // scanning from `1` on every call (which is O(n^2) with repeated allocations).
        let mut next = suffix;
        loop {
            let id = format!("{prefix}{next}");
            if !g.has_node(&id) {
                self.next_suffix.insert(prefix, checked_add(next, 1)?);
                return Ok(id);
            }
            next = checked_add(next, 1)?;
        }
    }
}

fn add_dummy_node(
    g: &mut Graph<NodeLabel, EdgeLabel, GraphLabel>,
    ids: &mut DummyNodeIdGen,
    dummy: DummyKind,
    mut label: NodeLabel,
    name: &'static str,
) -> Result<(NodeIx, String), WorkError> {
    let id = ids.unique_id(g, name)?;
    label.dummy = Some(dummy);
    let node_ix = g.set_node_ref_ix(&id, label);
    Ok((node_ix, id))
}

fn add_border_node(
    g: &mut Graph<NodeLabel, EdgeLabel, GraphLabel>,
    ids: &mut DummyNodeIdGen,
    prefix: &'static str,
) -> Result<(NodeIx, String), WorkError> {
    add_dummy_node(
        g,
        ids,
        DummyKind::Border,
        NodeLabel {
            width: 0.0,
            height: 0.0,
            ..Default::default()
        },
        prefix,
    )
}

fn tree_depths(
    g: &Graph<NodeLabel, EdgeLabel, GraphLabel>,
) -> Result<FxHashMap<NodeIx, usize>, WorkError> {
    let mut depths = FxHashMap::default();
    let mut stack: Vec<_> = g.child_slots(None).map(|node| (node, 1)).collect();
    stack.reverse();

    while let Some((node, depth)) = stack.pop() {
        depths.insert(node, depth);
        let first_child = stack.len();
        for child in g.child_slots(Some(node)) {
            stack.push((child, checked_add(depth, 1)?));
        }
        stack[first_child..].reverse();
    }

    Ok(depths)
}

enum NestingDfsFrame {
    Enter(NodeIx),
    LinkChild {
        parent: NodeIx,
        top: NodeIx,
        bottom: NodeIx,
        child: NodeIx,
    },
    LinkRoot {
        node: NodeIx,
        top: NodeIx,
    },
}

fn add_root_leaf_edge(
    g: &mut Graph<NodeLabel, EdgeLabel, GraphLabel>,
    ctx: &NestingDfsCtx<'_>,
    node: NodeIx,
) {
    if node != ctx.root {
        g.set_edge_by_ix(
            ctx.root,
            node,
            None,
            EdgeLabel {
                weight: 0.0,
                minlen: ctx.node_sep,
                ..Default::default()
            },
        );
    }
}

fn add_child_nesting_edges(
    g: &mut Graph<NodeLabel, EdgeLabel, GraphLabel>,
    ctx: &NestingDfsCtx<'_>,
    parent: NodeIx,
    top: NodeIx,
    bottom: NodeIx,
    child: NodeIx,
) -> Result<(), WorkError> {
    let child_id = g.node_id_by_ix(child).expect("live nesting child");
    let borders = g
        .node_label_by_ix(child)
        .and_then(|node| node.compound.as_deref());
    let child_top = borders.and_then(|borders| borders.border_top.as_deref());
    let child_bottom = borders
        .and_then(|borders| borders.border_bottom.as_deref())
        .unwrap_or(child_id)
        .to_string();
    let this_weight = if child_top.is_some() {
        ctx.weight
    } else {
        2.0 * ctx.weight
    };
    let child_top = child_top.unwrap_or(child_id).to_string();
    let minlen = if child_top != child_bottom {
        1usize
    } else {
        let dv = ctx.depths.get(&parent).copied().unwrap_or(1);
        checked_add(ctx.height.saturating_sub(dv), 1)?
    };

    g.set_edge_with_label(
        g.node_id_by_ix(top).expect("live top border").to_owned(),
        child_top,
        EdgeLabel {
            weight: this_weight,
            minlen,
            nesting_edge: true,
            ..Default::default()
        },
    );
    g.set_edge_with_label(
        child_bottom,
        g.node_id_by_ix(bottom)
            .expect("live bottom border")
            .to_owned(),
        EdgeLabel {
            weight: this_weight,
            minlen,
            nesting_edge: true,
            ..Default::default()
        },
    );
    Ok(())
}

fn add_root_cluster_edge(
    g: &mut Graph<NodeLabel, EdgeLabel, GraphLabel>,
    ctx: &NestingDfsCtx<'_>,
    node: NodeIx,
    top: NodeIx,
) -> Result<(), WorkError> {
    if g.parent_by_ix(node).is_none() {
        let dv = ctx.depths.get(&node).copied().unwrap_or(1);
        g.set_edge_by_ix(
            ctx.root,
            top,
            None,
            EdgeLabel {
                weight: 0.0,
                minlen: checked_add(ctx.height, dv)?,
                nesting_edge: true,
                ..Default::default()
            },
        );
    }
    Ok(())
}

fn nesting_dfs(
    g: &mut Graph<NodeLabel, EdgeLabel, GraphLabel>,
    ctx: &NestingDfsCtx<'_>,
    ids: &mut DummyNodeIdGen,
    parent_assignments: &mut Vec<(usize, usize)>,
) -> Result<(), WorkError> {
    let mut stack: Vec<_> = g.child_slots(None).map(NestingDfsFrame::Enter).collect();
    stack.reverse();

    while let Some(frame) = stack.pop() {
        match frame {
            NestingDfsFrame::Enter(node) => {
                if g.child_count_by_ix(node) == 0 {
                    add_root_leaf_edge(g, ctx, node);
                    continue;
                }

                let (top, top_id) = add_border_node(g, ids, "_bt")?;
                let (bottom, bottom_id) = add_border_node(g, ids, "_bb")?;
                parent_assignments.push((top, node));
                parent_assignments.push((bottom, node));

                if let Some(lbl) = g.node_label_mut_by_ix(node) {
                    let compound = lbl.compound_mut();
                    compound.border_top = Some(top_id);
                    compound.border_bottom = Some(bottom_id);
                }

                stack.push(NestingDfsFrame::LinkRoot { node, top });
                let first_child = stack.len();
                for child in g.child_slots(Some(node)) {
                    stack.push(NestingDfsFrame::Enter(child));
                    stack.push(NestingDfsFrame::LinkChild {
                        parent: node,
                        top,
                        bottom,
                        child,
                    });
                }
                stack[first_child..].reverse();
            }
            NestingDfsFrame::LinkChild {
                parent,
                top,
                bottom,
                child,
            } => add_child_nesting_edges(g, ctx, parent, top, bottom, child)?,
            NestingDfsFrame::LinkRoot { node, top } => add_root_cluster_edge(g, ctx, node, top)?,
        }
    }
    Ok(())
}

struct NestingDfsCtx<'a> {
    root: NodeIx,
    node_sep: usize,
    weight: f64,
    height: usize,
    depths: &'a FxHashMap<NodeIx, usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct NestingWorkPlan {
    execution_work_units: usize,
    border_parent_assignment_count: usize,
}

fn checked_nesting_work_plan(
    g: &Graph<NodeLabel, EdgeLabel, GraphLabel>,
) -> Result<NestingWorkPlan, WorkError> {
    let mut clusters = 0usize;
    let mut child_links = 0usize;
    let mut hierarchy_order_slots = g.root_child_order_slot_count();
    let mut arithmetic_error = None;

    g.for_each_node(|id, _node| {
        if arithmetic_error.is_some() {
            return;
        }
        let children = g.child_count(id);
        let result = (|| {
            if children != 0 {
                clusters = checked_add(clusters, 1)?;
                child_links = checked_add(child_links, children)?;
            }
            hierarchy_order_slots =
                checked_add(hierarchy_order_slots, g.child_order_slot_count(id))?;
            Ok(())
        })();
        if let Err(error) = result {
            arithmetic_error = Some(error);
        }
    });
    if let Some(error) = arithmetic_error {
        return Err(error);
    }

    let border_parent_assignment_count = checked_mul(clusters, 2)?;
    let derived_nodes = checked_add(1, border_parent_assignment_count)?;
    let derived_edges = checked_add(
        checked_mul(child_links, 2)?,
        checked_mul(g.node_count(), 2)?,
    )?;
    let future_node_slots = checked_add(g.node_slot_count(), derived_nodes)?;
    let parent_work = checked_unparented_leaf_parent_batch_work(
        future_node_slots,
        border_parent_assignment_count,
        0,
    )?;
    let existing_node_work = checked_mul(g.node_order_slot_count(), 5)?;
    let derived_node_work = checked_mul(derived_nodes, 8)?;
    let hierarchy_work = checked_mul(hierarchy_order_slots, 2)?;
    let node_work = checked_add(
        checked_add(existing_node_work, derived_node_work)?,
        hierarchy_work,
    )?;
    let edge_work = checked_mul(checked_add(g.edge_slot_count(), derived_edges)?, 4)?;
    let execution_work_units = checked_add(checked_add(node_work, edge_work)?, parent_work)?;

    Ok(NestingWorkPlan {
        execution_work_units,
        border_parent_assignment_count,
    })
}

fn checked_scaled_minlen_and_weight_plan(
    g: &Graph<NodeLabel, EdgeLabel, GraphLabel>,
    node_sep: usize,
) -> Result<(Vec<(EdgeIx, usize)>, f64), WorkError> {
    let mut scaled_minlen = Vec::with_capacity(g.edge_count());
    let mut weight = 1.0;
    for (ix, _, _, edge) in g.edge_slots() {
        scaled_minlen.push((ix, checked_mul(edge.minlen, node_sep.max(1))?));
        weight += edge.weight;
    }
    Ok((scaled_minlen, weight))
}

pub fn run(g: &mut Graph<NodeLabel, EdgeLabel, GraphLabel>) {
    let mut work_control = NoopWorkControl;
    run_controlled(g, &mut work_control)
        .expect("the checked no-op Dugong work control cannot reject nesting work");
}

pub(crate) fn run_controlled(
    g: &mut Graph<NodeLabel, EdgeLabel, GraphLabel>,
    work_control: &mut dyn WorkControl,
) -> Result<(), WorkError> {
    // The first tranche admits the ordered node scan used to derive exact amplification counts.
    // The graph is still untouched if either this scan or the complete execution tranche fails.
    work_control.charge(g.node_order_slot_count())?;
    let work_plan = checked_nesting_work_plan(g)?;
    work_control.charge(work_plan.execution_work_units)?;

    let depths = tree_depths(g)?;
    let height = depths
        .values()
        .copied()
        .max()
        .unwrap_or(1)
        .saturating_sub(1);
    let node_sep = checked_add(checked_mul(2, height)?, 1)?;

    let (scaled_minlen, weight) = checked_scaled_minlen_and_weight_plan(g, node_sep)?;

    let mut ids = DummyNodeIdGen::default();
    let (root, root_id) = add_dummy_node(
        g,
        &mut ids,
        DummyKind::NestingRoot,
        NodeLabel {
            ..Default::default()
        },
        "_root",
    )?;
    g.graph_mut().nesting_root = Some(root_id);
    for (ix, minlen) in scaled_minlen {
        if let Some(edge) = g.edge_label_mut_by_ix(ix) {
            edge.minlen = minlen;
        }
    }

    let ctx = NestingDfsCtx {
        root,
        node_sep,
        weight,
        height,
        depths: &depths,
    };

    let mut parent_assignments = Vec::with_capacity(work_plan.border_parent_assignment_count);
    nesting_dfs(g, &ctx, &mut ids, &mut parent_assignments)?;
    debug_assert_eq!(
        parent_assignments.len(),
        work_plan.border_parent_assignment_count
    );
    if !parent_assignments.is_empty() {
        g.try_set_unparented_leaf_parents_ix(&parent_assignments)
            .expect("fresh nesting borders must satisfy the construction-only parent batch");
    }

    g.graph_mut().node_rank_factor = Some(node_sep);

    // Dagre assumes the nesting graph pass makes the graph connected before ranking.
    // Our upstream parity tests include cases where the input graph is not fully connected
    // by the nesting edges alone (e.g. edges incident on cluster nodes). Connect any
    // remaining components through the nesting root so network-simplex does not panic.
    for representative in components_outside_root(g, root) {
        g.set_edge_by_ix(
            root,
            representative,
            None,
            EdgeLabel {
                weight: 0.0,
                minlen: node_sep.max(1),
                nesting_edge: true,
                ..Default::default()
            },
        );
    }
    Ok(())
}

fn components_outside_root(
    g: &Graph<NodeLabel, EdgeLabel, GraphLabel>,
    root: NodeIx,
) -> Vec<NodeIx> {
    let mut seen = FxHashSet::default();
    let mut representatives = Vec::new();
    let mut queue = VecDeque::new();
    for start in g.node_indices_in_object_key_order() {
        if !seen.insert(start) {
            continue;
        }
        let mut contains_root = false;
        queue.push_back(start);
        while let Some(node) = queue.pop_front() {
            contains_root |= node == root;
            let mut visit = |neighbor| {
                if seen.insert(neighbor) {
                    queue.push_back(neighbor);
                }
            };
            if g.is_directed() {
                g.for_each_pinned_successor_ix(node, &mut visit);
                g.for_each_pinned_predecessor_ix(node, visit);
            } else {
                g.for_each_neighbor_ix(node, visit);
            }
        }
        if !contains_root {
            representatives.push(start);
        }
    }
    representatives
}

pub fn cleanup(g: &mut Graph<NodeLabel, EdgeLabel, GraphLabel>) {
    let root = g.graph().nesting_root.clone();
    if let Some(root) = root {
        let _ = g.remove_node(&root);
        g.graph_mut().nesting_root = None;
    }

    let to_remove: Vec<_> = g
        .edge_slots()
        .filter_map(|(ix, _, _, edge)| edge.nesting_edge.then_some(ix))
        .collect();
    for ix in to_remove {
        g.take_edge_by_ix(ix);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graphlib::GraphOptions;

    #[derive(Default)]
    struct RejectSecondCharge {
        calls: Vec<usize>,
    }

    impl WorkControl for RejectSecondCharge {
        fn charge(&mut self, units: usize) -> Result<(), WorkError> {
            self.calls.push(units);
            if self.calls.len() == 2 {
                Err(WorkError::Interrupted)
            } else {
                Ok(())
            }
        }
    }

    #[test]
    fn controlled_nesting_rejects_after_planning_before_mutation() {
        let mut graph = Graph::new(GraphOptions {
            compound: true,
            multigraph: true,
            ..GraphOptions::default()
        });
        graph.set_graph(GraphLabel::default());
        graph.set_default_node_label(NodeLabel::default);
        graph.set_default_edge_label(EdgeLabel::default);
        graph.set_parent("leaf", "cluster");
        graph.set_edge_with_label(
            "source",
            "leaf",
            EdgeLabel {
                minlen: 2,
                weight: 3.0,
                ..EdgeLabel::default()
            },
        );

        let before_nodes = graph.node_ids();
        let before_edges = graph.edge_keys();
        let before_children = graph
            .children("cluster")
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let before_edge = graph
            .edge("source", "leaf", None)
            .cloned()
            .expect("fixture edge");
        let planning_work = graph.node_order_slot_count();
        let mut work_control = RejectSecondCharge::default();

        let error = run_controlled(&mut graph, &mut work_control).unwrap_err();

        assert_eq!(error, WorkError::Interrupted);
        assert_eq!(work_control.calls.len(), 2);
        assert_eq!(work_control.calls[0], planning_work);
        assert_eq!(graph.node_ids(), before_nodes);
        assert_eq!(graph.edge_keys(), before_edges);
        assert_eq!(graph.children("cluster"), before_children);
        assert_eq!(graph.edge("source", "leaf", None), Some(&before_edge));
        assert_eq!(graph.graph().nesting_root, None);
    }

    #[test]
    fn nesting_parent_batch_preserves_graphlib_child_creation_order() {
        let mut graph = Graph::new(GraphOptions {
            compound: true,
            multigraph: true,
            ..GraphOptions::default()
        });
        graph.set_graph(GraphLabel::default());
        graph.set_default_node_label(NodeLabel::default);
        graph.set_default_edge_label(EdgeLabel::default);
        graph.set_parent("first", "cluster");
        graph.set_parent("second", "cluster");

        run(&mut graph);

        let cluster = graph.node("cluster").unwrap().compound.as_deref().unwrap();
        let top = cluster.border_top.as_deref().expect("top border");
        let bottom = cluster.border_bottom.as_deref().expect("bottom border");
        assert_eq!(
            graph.children("cluster"),
            vec!["first", "second", top, bottom]
        );
    }

    #[test]
    fn disconnected_components_keep_their_first_object_key() {
        let mut graph = Graph::new(GraphOptions::default());
        for id in ["ordinary", "10", "3", "2", "1", "root"] {
            graph.set_node(id, NodeLabel::default());
        }
        graph.set_edge("10", "2");
        graph.set_edge("1", "root");
        graph.set_edge("ordinary", "3");

        let root = graph.node_ix("root").unwrap();
        let representatives: Vec<_> = components_outside_root(&graph, root)
            .into_iter()
            .map(|node_ix| graph.node_id_by_ix(node_ix).unwrap())
            .collect();

        assert_eq!(representatives, ["2", "3"]);
    }
}
