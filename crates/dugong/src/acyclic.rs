//! Break cycles by reversing a feedback arc set (FAS).
//!
//! This mirrors Dagre's `acyclic.js`. Mermaid uses the default (DFS-based) variant by default,
//! but can opt into the greedy strategy.

use crate::graphlib::{EdgeIx, EdgeName, Graph, NodeIx};
use crate::work::{ceil_log2, checked_add, checked_mul, checked_n_log_n, try_vec_with_capacity};
use crate::{EdgeLabel, GraphLabel, NodeLabel};
use crate::{NoopWorkControl, WorkControl, WorkError};
use rustc_hash::FxHashMap as HashMap;

#[derive(Debug, Default)]
struct ReverseNameGen {
    next_by_endpoints: HashMap<(NodeIx, NodeIx), usize>,
}

impl ReverseNameGen {
    fn next(
        &mut self,
        g: &Graph<NodeLabel, EdgeLabel, GraphLabel>,
        v: NodeIx,
        w: NodeIx,
    ) -> Result<EdgeName, WorkError> {
        let endpoints = (v, w);
        let mut next = self.next_by_endpoints.get(&endpoints).copied().unwrap_or(1);
        loop {
            let candidate = format!("rev{next}");
            if g.edge_ix_by_nodes(v, w, Some(&candidate)).is_none() {
                self.next_by_endpoints
                    .insert(endpoints, checked_add(next, 1)?);
                return Ok(candidate.into());
            }
            next = checked_add(next, 1)?;
        }
    }
}

pub fn run(g: &mut Graph<NodeLabel, EdgeLabel, GraphLabel>) {
    let mut work_control = NoopWorkControl;
    run_controlled(g, &mut work_control)
        .expect("the checked no-op Dugong work control cannot reject acyclic work");
}

pub(crate) fn run_controlled(
    g: &mut Graph<NodeLabel, EdgeLabel, GraphLabel>,
    work_control: &mut dyn WorkControl,
) -> Result<(), WorkError> {
    let fas = if g
        .graph()
        .acyclicer
        .as_deref()
        .is_some_and(|s| s == "greedy")
    {
        work_control.charge(greedy_work_units(g)?)?;
        crate::greedy_fas::greedy_fas_with_weight(g, |lbl: &EdgeLabel| {
            if !lbl.weight.is_finite() {
                return 0;
            }
            lbl.weight.round() as i64
        })
        .into_iter()
        .filter_map(|edge| g.edge_ix(&edge.v, &edge.w, edge.name.as_deref()))
        .collect()
    } else {
        let plan = dfs_work_plan(g)?;
        work_control.charge(plan.work_units)?;
        if plan.prepare_adjacency_cache {
            // `out_edges` rebuilds the CSR cache through interior mutability. Materialize it only
            // after the complete slot-backed rebuild has been admitted.
            g.prepare_adjacency_cache();
        }
        dfs_fas(g)?
    };

    let mut reverse_names = ReverseNameGen::default();
    for edge_ix in fas {
        let Some((tail, head)) = g.edge_endpoints_by_ix(edge_ix) else {
            continue;
        };
        if tail == head {
            continue;
        }
        let forward_name = g.edge_name_by_ix(edge_ix).map(|name| name.to_string());
        let Some(mut label) = g.take_edge_by_ix(edge_ix) else {
            continue;
        };
        label.forward_name = forward_name;
        label.reversed = true;

        let name = reverse_names.next(g, head, tail)?;
        g.set_edge_by_ix(head, tail, Some(name), label);
    }
    Ok(())
}

#[derive(Debug, Clone, Copy)]
struct DfsWorkPlan {
    work_units: usize,
    prepare_adjacency_cache: bool,
}

fn dfs_work_plan(g: &Graph<NodeLabel, EdgeLabel, GraphLabel>) -> Result<DfsWorkPlan, WorkError> {
    let prepare_adjacency_cache = !g.is_adjacency_cache_current();
    let edge_tombstones = g
        .edge_slot_count()
        .checked_sub(g.edge_count())
        .ok_or(WorkError::ArithmeticOverflow)?;
    let cold_csr_work = if prepare_adjacency_cache {
        // The existing two live-edge units cover CSR materialization plus the DFS edge visit.
        // A stale cache additionally initializes, prefixes, and clones the two node-slot offset
        // arrays, and scans every edge tombstone in both CSR construction passes.
        checked_add(
            checked_mul(g.node_slot_count(), 6)?,
            checked_mul(edge_tombstones, 2)?,
        )?
    } else {
        0
    };
    let work_units = checked_add(
        checked_add(g.node_order_slot_count(), checked_mul(g.edge_count(), 2)?)?,
        if prepare_adjacency_cache {
            cold_csr_work
        } else {
            g.node_slot_count()
                .saturating_sub(g.node_order_slot_count())
        },
    )?;
    Ok(DfsWorkPlan {
        work_units,
        prepare_adjacency_cache,
    })
}

fn greedy_work_units(g: &Graph<NodeLabel, EdgeLabel, GraphLabel>) -> Result<usize, WorkError> {
    let nodes = g.node_count();
    let edges = g.edge_count();
    let node_work = checked_mul(checked_n_log_n(nodes)?, 3)?;
    let edge_steps = checked_add(ceil_log2(nodes).max(1), 6)?;
    let live_work = checked_add(node_work, checked_mul(edges, edge_steps)?)?;
    let node_order_tombstones = g
        .node_order_slot_count()
        .checked_sub(nodes)
        .ok_or(WorkError::ArithmeticOverflow)?;
    let edge_tombstones = g
        .edge_slot_count()
        .checked_sub(edges)
        .ok_or(WorkError::ArithmeticOverflow)?;
    checked_add(
        live_work,
        checked_add(node_order_tombstones, edge_tombstones)?,
    )
}

pub fn undo(g: &mut Graph<NodeLabel, EdgeLabel, GraphLabel>) {
    let reversed: Vec<_> = g
        .edge_slots()
        .filter_map(|(ix, _, _, label)| label.reversed.then_some(ix))
        .collect();
    for edge_ix in reversed {
        let Some((tail, head)) = g.edge_endpoints_by_ix(edge_ix) else {
            continue;
        };
        if !g
            .edge_label_by_ix(edge_ix)
            .is_some_and(|label| label.reversed)
        {
            continue;
        }
        let Some(mut label) = g.take_edge_by_ix(edge_ix) else {
            continue;
        };
        let forward_name = label.forward_name.take();
        label.reversed = false;
        label.points.reverse();
        g.set_edge_by_ix(head, tail, forward_name.map(Into::into), label);
    }
}

fn dfs_fas(g: &Graph<NodeLabel, EdgeLabel, GraphLabel>) -> Result<Vec<EdgeIx>, WorkError> {
    // Ported from `dagre-d3-es 7.0.14`, the Dagre companion pinned by Mermaid 11.16.0.
    #[derive(Clone, Copy)]
    enum Color {
        Unseen,
        Active,
        Complete,
    }

    struct DfsFrame {
        node: NodeIx,
        next_edge: usize,
    }

    let mut colors = try_vec_with_capacity(g.node_slot_count())?;
    colors.resize(g.node_slot_count(), Color::Unseen);
    let mut frames = Vec::new();
    let mut fas = Vec::new();
    for root in g.node_indices_in_object_key_order() {
        if !matches!(colors[root], Color::Unseen) {
            continue;
        }
        colors[root] = Color::Active;
        frames.push(DfsFrame {
            node: root,
            next_edge: 0,
        });
        while let Some(frame) = frames.last_mut() {
            let edge = if g.is_directed() {
                g.out_edge_slot_at(frame.node, frame.next_edge)
            } else {
                g.undirected_edge_slot_at(frame.node, frame.next_edge)
            };
            let Some((edge_ix, (tail, head))) =
                edge.and_then(|ix| g.edge_endpoints_by_ix(ix).map(|ends| (ix, ends)))
            else {
                colors[frame.node] = Color::Complete;
                frames.pop();
                continue;
            };
            frame.next_edge += 1;
            if tail == head {
                continue;
            }
            match colors[head] {
                Color::Active => fas.push(edge_ix),
                Color::Unseen => {
                    colors[head] = Color::Active;
                    frames.push(DfsFrame {
                        node: head,
                        next_edge: 0,
                    });
                }
                Color::Complete => {}
            }
        }
    }

    Ok(fas)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graphlib::{EdgeKey, GraphOptions};

    struct RecordingWorkControl {
        used: usize,
        max: usize,
    }

    impl RecordingWorkControl {
        fn unlimited() -> Self {
            Self {
                used: 0,
                max: usize::MAX,
            }
        }
    }

    impl WorkControl for RecordingWorkControl {
        fn charge(&mut self, units: usize) -> Result<(), WorkError> {
            let next = self
                .used
                .checked_add(units)
                .ok_or(WorkError::ArithmeticOverflow)?;
            if next > self.max {
                return Err(WorkError::Interrupted);
            }
            self.used = next;
            Ok(())
        }
    }

    fn cycle_graph(
        acyclicer: &str,
        edge_tombstones: usize,
    ) -> Graph<NodeLabel, EdgeLabel, GraphLabel> {
        let mut graph = Graph::new(GraphOptions {
            multigraph: true,
            ..Default::default()
        });
        graph.set_graph(GraphLabel {
            acyclicer: Some(acyclicer.to_string()),
            ..Default::default()
        });
        for id in ["a", "b", "c"] {
            graph.set_node(id, NodeLabel::default());
        }
        for (from, to) in [("a", "b"), ("b", "c")] {
            graph.set_edge_with_label(
                from,
                to,
                EdgeLabel {
                    minlen: 1,
                    weight: 1.0,
                    ..Default::default()
                },
            );
        }
        let mut dead_edges = Vec::with_capacity(edge_tombstones);
        for index in 0..edge_tombstones {
            let name = format!("dead-{index}");
            let key = EdgeKey::new("a", "a", Some(name.clone()));
            graph.set_edge_named("a", "a", Some(name), Some(EdgeLabel::default()));
            dead_edges.push(key);
        }
        graph.set_edge_with_label(
            "c",
            "a",
            EdgeLabel {
                minlen: 1,
                weight: 1.0,
                ..Default::default()
            },
        );
        for key in dead_edges {
            assert!(graph.remove_edge_key(&key));
        }
        assert_eq!(
            graph.edge_slot_count(),
            graph.edge_count() + edge_tombstones
        );
        graph
    }

    fn run_and_measure(
        mut graph: Graph<NodeLabel, EdgeLabel, GraphLabel>,
    ) -> (usize, Vec<EdgeKey>) {
        let mut control = RecordingWorkControl::unlimited();
        run_controlled(&mut graph, &mut control).unwrap();
        (control.used, graph.edge_keys())
    }

    #[test]
    fn dfs_precharges_both_stale_csr_tombstone_scans() {
        let tombstones = 7;
        let dense = cycle_graph("dfs", 0);
        let sparse = cycle_graph("dfs", tombstones);
        assert!(!dense.is_adjacency_cache_current());
        assert!(!sparse.is_adjacency_cache_current());

        let (dense_work, dense_edges) = run_and_measure(dense);
        let (sparse_work, sparse_edges) = run_and_measure(sparse);

        assert_eq!(sparse_work, dense_work + 2 * tombstones);
        assert_eq!(sparse_edges, dense_edges);
    }

    #[test]
    fn dfs_does_not_recharge_an_already_materialized_sparse_cache() {
        let dense = cycle_graph("dfs", 0);
        let sparse = cycle_graph("dfs", 7);
        dense.prepare_adjacency_cache();
        sparse.prepare_adjacency_cache();

        let (dense_work, dense_edges) = run_and_measure(dense);
        let (sparse_work, sparse_edges) = run_and_measure(sparse);

        assert_eq!(sparse_work, dense_work);
        assert_eq!(sparse_edges, dense_edges);
    }

    #[test]
    fn dfs_precharges_dense_colors_even_with_a_warm_sparse_cache() {
        let dense = cycle_graph_with_numeric_nodes(false);
        let sparse = cycle_graph_with_numeric_nodes(true);
        assert_eq!(sparse.node_slot_count(), dense.node_slot_count() + 1);
        assert_eq!(
            sparse.node_order_slot_count(),
            dense.node_order_slot_count()
        );
        assert_eq!(sparse.edge_slot_count(), dense.edge_slot_count());

        let dense_cold = dfs_work_plan(&dense).unwrap();
        let sparse_cold = dfs_work_plan(&sparse).unwrap();
        assert_eq!(sparse_cold.work_units, dense_cold.work_units + 6);

        dense.prepare_adjacency_cache();
        sparse.prepare_adjacency_cache();
        let dense_warm = dfs_work_plan(&dense).unwrap();
        let sparse_warm = dfs_work_plan(&sparse).unwrap();
        assert_eq!(sparse_warm.work_units, dense_warm.work_units + 1);

        let (dense_work, dense_edges) = run_and_measure(dense);
        let (sparse_work, sparse_edges) = run_and_measure(sparse);
        assert_eq!(sparse_work, dense_work + 1);
        assert_eq!(sparse_edges, dense_edges);
    }

    #[test]
    fn dfs_rejection_precedes_cache_materialization_and_graph_mutation() {
        let mut graph = cycle_graph("dfs", 3);
        let initial_edges = graph.edge_keys();
        let plan = dfs_work_plan(&graph).unwrap();
        let mut control = RecordingWorkControl {
            used: 0,
            max: plan.work_units - 1,
        };

        assert_eq!(
            run_controlled(&mut graph, &mut control),
            Err(WorkError::Interrupted)
        );
        assert_eq!(graph.edge_keys(), initial_edges);
        assert!(!graph.is_adjacency_cache_current());
        assert_eq!(control.used, 0);
    }

    #[test]
    fn greedy_precharges_the_complete_edge_slot_scan() {
        let tombstones = 7;
        let (dense_work, dense_edges) = run_and_measure(cycle_graph("greedy", 0));
        let (sparse_work, sparse_edges) = run_and_measure(cycle_graph("greedy", tombstones));

        assert_eq!(sparse_work, dense_work + tombstones);
        assert_eq!(sparse_edges, dense_edges);
    }

    fn cycle_graph_with_numeric_nodes(
        leave_interior_tombstone: bool,
    ) -> Graph<NodeLabel, EdgeLabel, GraphLabel> {
        let mut graph = Graph::new(GraphOptions {
            multigraph: true,
            ..Default::default()
        });
        graph.set_graph(GraphLabel {
            acyclicer: Some("dfs".to_string()),
            ..Default::default()
        });
        let node_ids: &[&str] = if leave_interior_tombstone {
            &["0", "1", "2", "3"]
        } else {
            &["0", "2", "3"]
        };
        for id in node_ids {
            graph.set_node(*id, NodeLabel::default());
        }
        if leave_interior_tombstone {
            assert!(graph.remove_node("1"));
        }
        for (from, to) in [("0", "2"), ("2", "3"), ("3", "0")] {
            graph.set_edge_with_label(
                from,
                to,
                EdgeLabel {
                    minlen: 1,
                    weight: 1.0,
                    ..Default::default()
                },
            );
        }
        graph
    }
}
