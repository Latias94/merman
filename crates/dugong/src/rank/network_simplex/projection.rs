//! Leaf and edge-endpoint projection from the directed private layout graph.

use super::super::input::{Direction, RankArc, RankInput};
use super::{RankError, simplify_work_units_for, solve_simplified_controlled};
use crate::graphlib::{EdgeIx, Graph, NodeIx};
use crate::util::SimplifiedEdges;
use crate::work::{checked_add, try_vec_with_capacity};
use crate::{EdgeLabel, GraphLabel, NodeLabel, WorkControl, WorkError};

type RankGraph = Graph<NodeLabel, EdgeLabel, GraphLabel>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Outside,
    Leaf,
    Implicit,
    RankedLeaf(i32),
}

pub(crate) struct LeafRankProjection {
    slots: Vec<(usize, Role)>,
    numeric_nodes: usize,
}

impl LeafRankProjection {
    fn collect(graph: &RankGraph) -> Result<Self, WorkError> {
        let mut roles = try_vec_with_capacity(graph.node_slot_count())?;
        roles.resize(graph.node_slot_count(), Role::Outside);
        let mut slots = try_vec_with_capacity(graph.node_count())?;

        for source in graph.node_indices_in_object_key_order() {
            if graph.child_count_by_ix(source) == 0 {
                roles[source] = Role::Leaf;
                if graph.javascript_array_index_by_node_ix(source).is_none() {
                    slots.push((source, Role::Leaf));
                }
            }
        }
        for (_, tail, head, _) in graph.edge_slots() {
            for source in [tail, head] {
                if roles[source] == Role::Outside {
                    roles[source] = Role::Implicit;
                    if graph.javascript_array_index_by_node_ix(source).is_none() {
                        slots.push((source, Role::Implicit));
                    }
                }
            }
        }

        let ordinary_nodes = slots.len();
        for source in graph
            .node_indices_in_object_key_order()
            .take(graph.array_index_node_count())
        {
            if roles[source] != Role::Outside {
                slots.push((source, roles[source]));
            }
        }
        let numeric_nodes = slots.len() - ordinary_nodes;
        slots.rotate_right(numeric_nodes);
        Ok(Self {
            slots,
            numeric_nodes,
        })
    }

    fn simplify<'a>(&'a self, graph: &'a RankGraph) -> Result<ProjectedRanks<'a>, WorkError> {
        let mut slots = try_vec_with_capacity(graph.node_slot_count())?;
        slots.resize(graph.node_slot_count(), usize::MAX);
        let mut ranks = try_vec_with_capacity(self.slots.len())?;
        for (projected, &(source, role)) in self.slots.iter().enumerate() {
            slots[source] = projected;
            ranks.push(if role == Role::Leaf {
                graph.node_label_by_ix(source).and_then(|node| node.rank)
            } else {
                None
            });
        }
        let mut edges = SimplifiedEdges::default();
        for (_, tail, head, label) in graph.edge_slots() {
            edges.push(slots[tail], slots[head], label.weight, label.minlen);
        }
        let (pairs, arcs) = edges.into_parts();
        let mut numeric_entries = 0;
        for &(tail, head, _, _) in &arcs {
            numeric_entries = checked_add(
                numeric_entries,
                usize::from(tail < self.numeric_nodes) + usize::from(head < self.numeric_nodes),
            )?;
        }
        Ok(ProjectedRanks {
            source: graph,
            slots: &self.slots,
            numeric_nodes: self.numeric_nodes,
            numeric_entries,
            ranks,
            arcs,
            pairs,
            incoming: Csr::default(),
            outgoing: Csr::default(),
        })
    }

    fn stage(&mut self, ranks: Vec<Option<i32>>) {
        for (projected, (_, role)) in self.slots.iter_mut().enumerate() {
            if *role == Role::Leaf
                && let Some(rank) = ranks[projected]
            {
                *role = Role::RankedLeaf(rank);
            }
        }
    }

    pub(crate) fn publish(self, graph: &mut RankGraph) {
        for (source, role) in self.slots {
            if let Role::RankedLeaf(rank) = role
                && let Some(node) = graph.node_label_mut_by_ix(source)
            {
                node.rank = Some(rank);
            }
        }
    }
}

#[derive(Default)]
struct Csr {
    offsets: Vec<usize>,
    entries: Vec<EdgeIx>,
}

impl Csr {
    fn build_both(
        nodes: usize,
        edges: &[(NodeIx, NodeIx, f64, usize)],
    ) -> Result<(Self, Self), WorkError> {
        let offset_count = checked_add(nodes, 1)?;
        let new_csr = || -> Result<Self, WorkError> {
            let mut offsets = try_vec_with_capacity(offset_count)?;
            offsets.resize(offset_count, 0);
            let mut entries = try_vec_with_capacity(edges.len())?;
            entries.resize(edges.len(), 0);
            Ok(Self { offsets, entries })
        };
        let mut incoming = new_csr()?;
        let mut outgoing = new_csr()?;
        for &(tail, head, _, _) in edges {
            incoming.offsets[head + 1] += 1;
            outgoing.offsets[tail + 1] += 1;
        }
        for ix in 1..offset_count {
            incoming.offsets[ix] += incoming.offsets[ix - 1];
            outgoing.offsets[ix] += outgoing.offsets[ix - 1];
        }
        for (ix, &(tail, head, _, _)) in edges.iter().enumerate() {
            incoming.entries[incoming.offsets[head]] = ix;
            incoming.offsets[head] += 1;
            outgoing.entries[outgoing.offsets[tail]] = ix;
            outgoing.offsets[tail] += 1;
        }
        for csr in [&mut incoming, &mut outgoing] {
            csr.offsets.rotate_right(1);
            csr.offsets[0] = 0;
        }
        Ok((incoming, outgoing))
    }

    fn at(&self, node: NodeIx) -> &[EdgeIx] {
        self.offsets
            .get(node..node.saturating_add(2))
            .map_or(&[], |bounds| &self.entries[bounds[0]..bounds[1]])
    }
}

struct ProjectedRanks<'a> {
    source: &'a RankGraph,
    slots: &'a [(NodeIx, Role)],
    numeric_nodes: usize,
    numeric_entries: usize,
    ranks: Vec<Option<i32>>,
    arcs: Vec<(NodeIx, NodeIx, f64, usize)>,
    pairs: std::collections::BTreeMap<(NodeIx, NodeIx), EdgeIx>,
    incoming: Csr,
    outgoing: Csr,
}

impl ProjectedRanks<'_> {
    fn incident(&self, node: NodeIx, direction: Direction) -> &[EdgeIx] {
        match direction {
            Direction::Incoming => self.incoming.at(node),
            Direction::Outgoing => self.outgoing.at(node),
            Direction::Undirected => &[],
        }
    }
}

impl RankInput for ProjectedRanks<'_> {
    fn is_directed(&self) -> bool {
        true
    }
    fn node_count(&self) -> usize {
        self.slots.len()
    }
    fn node_slot_count(&self) -> usize {
        self.slots.len()
    }
    fn node_order_slot_count(&self) -> usize {
        self.slots.len()
    }
    fn edge_count(&self) -> usize {
        self.arcs.len()
    }
    fn edge_slot_count(&self) -> usize {
        self.arcs.len()
    }
    fn array_index_node_count(&self) -> usize {
        self.numeric_nodes
    }
    fn pinned_array_index_adjacency_entry_count(&self) -> usize {
        self.numeric_entries
    }
    fn is_adjacency_cache_current(&self) -> bool {
        !self.incoming.offsets.is_empty()
    }
    fn prepare_adjacency(&mut self) -> Result<(), WorkError> {
        (self.incoming, self.outgoing) = Csr::build_both(self.slots.len(), &self.arcs)?;
        Ok(())
    }
    fn node_id_by_ix(&self, ix: NodeIx) -> Option<&str> {
        self.source.node_id_by_ix(self.slots.get(ix)?.0)
    }
    fn javascript_array_index_by_node_ix(&self, ix: NodeIx) -> Option<u32> {
        if ix < self.numeric_nodes {
            self.source
                .javascript_array_index_by_node_ix(self.slots[ix].0)
        } else {
            None
        }
    }
    fn node_slots(&self) -> impl Iterator<Item = NodeIx> + '_ {
        0..self.slots.len()
    }
    fn source_node_ixs(&self) -> impl Iterator<Item = NodeIx> + '_ {
        self.node_slots()
            .filter(|&ix| self.incoming.at(ix).is_empty())
    }
    fn rank_at(&self, ix: NodeIx) -> Option<i32> {
        self.ranks.get(ix).copied().flatten()
    }
    fn set_rank_at(&mut self, ix: NodeIx, rank: i32) {
        self.ranks[ix] = Some(rank);
    }
    fn arcs(&self) -> impl Iterator<Item = (EdgeIx, RankArc)> + '_ {
        self.arcs
            .iter()
            .enumerate()
            .map(|(ix, &(tail, head, weight, minlen))| {
                (
                    ix,
                    RankArc {
                        tail,
                        head,
                        weight,
                        minlen,
                    },
                )
            })
    }
    fn arc(&self, ix: EdgeIx) -> Option<RankArc> {
        let &(tail, head, weight, minlen) = self.arcs.get(ix)?;
        Some(RankArc {
            tail,
            head,
            weight,
            minlen,
        })
    }
    fn arc_between(&self, tail: NodeIx, head: NodeIx) -> Option<RankArc> {
        self.arc(*self.pairs.get(&(tail, head))?)
    }
    fn incident_count(&self, node: NodeIx, direction: Direction) -> usize {
        self.incident(node, direction).len()
    }
    fn incident_slot(&self, node: NodeIx, direction: Direction, cursor: usize) -> Option<EdgeIx> {
        self.incident(node, direction).get(cursor).copied()
    }
    fn incident_arcs(
        &self,
        node: NodeIx,
        direction: Direction,
    ) -> impl Iterator<Item = (EdgeIx, RankArc)> + '_ {
        self.incident(node, direction)
            .iter()
            .filter_map(|&ix| Some((ix, self.arc(ix)?)))
    }
}

pub(crate) fn rank_leaf_projection_controlled(
    graph: &RankGraph,
    work_control: &mut dyn WorkControl,
) -> Result<LeafRankProjection, RankError> {
    debug_assert!(graph.is_directed());
    let mut projection = LeafRankProjection::collect(graph)?;
    work_control.charge(simplify_work_units_for(
        projection.slots.len(),
        projection.numeric_nodes,
        graph.directed_array_index_adjacency_entry_count(),
        graph.edge_slot_count(),
        graph.edge_count(),
    )?)?;
    graph.validate_arcs()?;
    let mut simplified = projection.simplify(graph)?;
    solve_simplified_controlled(&mut simplified, work_control, |_, work_control| {
        work_control.charge(projection.slots.len())?;
        Ok(())
    })?;
    projection.stage(simplified.ranks);
    Ok(projection)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graphlib::GraphOptions;

    struct Limit {
        remaining: usize,
        attempted: Vec<usize>,
    }

    impl WorkControl for Limit {
        fn charge(&mut self, units: usize) -> Result<(), WorkError> {
            self.attempted.push(units);
            self.remaining = self
                .remaining
                .checked_sub(units)
                .ok_or(WorkError::Interrupted)?;
            Ok(())
        }
    }

    #[test]
    fn projected_simplification_preserves_slots_labels_and_canonical_edge_order() {
        let mut graph = RankGraph::new(GraphOptions {
            compound: true,
            multigraph: true,
            directed: true,
        });
        for (position, id) in [
            "late",
            "10",
            "omitted",
            "root",
            "early",
            "2",
            "a",
            "b",
            "c",
            "d",
            "e",
            "01",
            "4294967295",
        ]
        .into_iter()
        .enumerate()
        {
            graph.set_node(
                id,
                NodeLabel {
                    rank: Some(position as i32),
                    ..NodeLabel::default()
                },
            );
        }
        for (child, parent) in [
            ("a", "late"),
            ("b", "10"),
            ("c", "omitted"),
            ("d", "early"),
            ("e", "2"),
        ] {
            graph.set_parent(child, parent);
        }
        graph.set_edge_named("root", "a", Some("retired"), None);
        for (tail, head, name, weight, minlen) in [
            ("early", "2", "first", 1e16, 0),
            ("root", "b", "zero", -0.0, 0),
            ("early", "2", "second", 1.0, 7),
            ("10", "late", "late", 2.0, 2),
            ("early", "2", "third", -1e16, 4),
            ("2", "early", "reverse", 3.0, 3),
            ("e", "01", "ordinary", 6.0, 3),
        ] {
            graph.set_edge_named(
                tail,
                head,
                Some(name),
                Some(EdgeLabel {
                    weight,
                    minlen,
                    ..EdgeLabel::default()
                }),
            );
        }
        assert!(graph.remove_edge("root", "a", Some("retired")));
        assert!(graph.edge_slot_count() > graph.edge_count());

        let legacy_view = crate::util::as_non_compound_graph(&graph);
        let expected = crate::util::simplify(&legacy_view);
        let projection = LeafRankProjection::collect(&graph).unwrap();
        let mut actual = projection.simplify(&graph).unwrap();
        actual.prepare_adjacency().unwrap();
        assert_eq!(projection.slots.len(), legacy_view.node_count());
        assert_eq!(
            projection.numeric_nodes,
            legacy_view.array_index_node_count()
        );
        assert_eq!(legacy_view.edge_slot_count(), graph.edge_count());
        assert_eq!(
            legacy_view.directed_array_index_adjacency_entry_count(),
            graph.directed_array_index_adjacency_entry_count()
        );
        let ids: Vec<_> = actual
            .node_slots()
            .map(|ix| actual.node_id_by_ix(ix).unwrap())
            .collect();
        assert_eq!(
            ids,
            [
                "2",
                "10",
                "root",
                "a",
                "b",
                "c",
                "d",
                "e",
                "01",
                "4294967295",
                "early",
                "late"
            ]
        );
        assert_eq!(ids, expected.node_ids());
        for (ix, &id) in ids.iter().enumerate() {
            assert_eq!(Some(ix), expected.node_ix(id));
            assert_eq!(actual.rank_at(ix), expected.node(id).unwrap().rank);
            for (direction, want) in [
                (Direction::Incoming, expected.in_edges(id, None)),
                (Direction::Outgoing, expected.out_edges(id, None)),
            ] {
                let ends: Vec<_> = actual
                    .incident_arcs(ix, direction)
                    .map(|(_, arc)| (ids[arc.tail], ids[arc.head]))
                    .collect();
                assert_eq!(
                    ends,
                    want.iter()
                        .map(|key| (key.v.as_str(), key.w.as_str()))
                        .collect::<Vec<_>>()
                );
            }
        }
        assert_eq!(actual.edge_count(), expected.edge_count());
        for (slot, actual) in actual.arcs() {
            let key = expected.edge_key_by_ix(slot).unwrap();
            assert_eq!(
                (ids[actual.tail], ids[actual.head]),
                (key.v.as_str(), key.w.as_str())
            );
            let expected = expected.edge_by_key(key).unwrap();
            assert_eq!(actual.minlen, expected.minlen);
            assert_eq!(actual.weight.to_bits(), expected.weight.to_bits());
        }
        let slot = |id| ids.iter().position(|&key| key == id).unwrap();
        assert_eq!(actual.rank_at(slot("2")), None);
        assert_eq!(actual.rank_at(slot("early")), None);
        assert_eq!(
            actual.arc_between(slot("early"), slot("2")).unwrap().minlen,
            7
        );
        assert_eq!(
            actual.arc_between(slot("root"), slot("b")).unwrap().minlen,
            1
        );
    }

    #[test]
    fn simplify_admission_precedes_projection_minlen_arithmetic_errors() {
        use super::super::{network_simplex_controlled, simplify_work_units};

        let mut graph = RankGraph::new(GraphOptions::default());
        graph.set_edge_with_label("2", "10", EdgeLabel::default());
        graph.set_edge_with_label(
            "10",
            "2",
            EdgeLabel {
                minlen: i32::MAX as usize + 1,
                ..EdgeLabel::default()
            },
        );
        assert!(graph.remove_edge("2", "10", None));
        assert_eq!(graph.edge_slot_count(), 2);
        assert_eq!(graph.edge_count(), 1);
        let quote = simplify_work_units(&crate::util::as_non_compound_graph(&graph)).unwrap();
        let projection_quote = quote + 2;
        assert_eq!(simplify_work_units(&graph).unwrap(), projection_quote);
        for (remaining, error) in [
            (quote - 1, WorkError::Interrupted),
            (quote, WorkError::ArithmeticOverflow),
        ] {
            let limit = || Limit {
                remaining,
                attempted: Vec::new(),
            };
            let mut legacy = limit();
            let mut candidate = Limit {
                remaining: remaining + 2,
                attempted: Vec::new(),
            };
            let mut copy = crate::util::as_non_compound_graph(&graph);
            assert_eq!(
                network_simplex_controlled(&mut copy, &mut legacy),
                Err(RankError::Work(error))
            );
            assert_eq!(
                rank_leaf_projection_controlled(&graph, &mut candidate).err(),
                Some(RankError::Work(error))
            );
            assert_eq!(legacy.attempted, [quote]);
            assert_eq!(candidate.attempted, [projection_quote]);
            assert_eq!(
                candidate.remaining,
                legacy.remaining + if remaining < quote { 2 } else { 0 }
            );
        }
    }
}
