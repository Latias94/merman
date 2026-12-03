//! Indexed topology and rank state shared by rankers and the simplex projection.

use crate::graphlib::{EdgeIx, Graph, NodeIx};
use crate::{EdgeLabel, GraphLabel, NodeLabel, WorkError};

#[derive(Clone, Copy)]
pub(super) struct RankArc {
    pub(super) tail: NodeIx,
    pub(super) head: NodeIx,
    pub(super) weight: f64,
    pub(super) minlen: usize,
}

#[derive(Clone, Copy)]
pub(super) enum Direction {
    Incoming,
    Outgoing,
    Undirected,
}

pub(super) trait RankInput {
    fn is_directed(&self) -> bool;
    fn node_count(&self) -> usize;
    fn node_slot_count(&self) -> usize;
    fn node_order_slot_count(&self) -> usize;
    fn edge_count(&self) -> usize;
    fn edge_slot_count(&self) -> usize;
    fn array_index_node_count(&self) -> usize;
    fn pinned_array_index_adjacency_entry_count(&self) -> usize;
    fn is_adjacency_cache_current(&self) -> bool;
    fn prepare_adjacency(&mut self) -> Result<(), WorkError>;
    fn node_id_by_ix(&self, ix: NodeIx) -> Option<&str>;
    fn javascript_array_index_by_node_ix(&self, ix: NodeIx) -> Option<u32>;
    fn node_slots(&self) -> impl Iterator<Item = NodeIx> + '_;
    fn source_node_ixs(&self) -> impl Iterator<Item = NodeIx> + '_;
    fn rank_at(&self, ix: NodeIx) -> Option<i32>;
    fn set_rank_at(&mut self, ix: NodeIx, rank: i32);
    fn arcs(&self) -> impl Iterator<Item = (EdgeIx, RankArc)> + '_;
    fn arc(&self, ix: EdgeIx) -> Option<RankArc>;
    fn arc_between(&self, tail: NodeIx, head: NodeIx) -> Option<RankArc>;
    fn incident_count(&self, node: NodeIx, direction: Direction) -> usize;
    fn incident_slot(&self, node: NodeIx, direction: Direction, cursor: usize) -> Option<EdgeIx>;

    fn incident_arcs(
        &self,
        node: NodeIx,
        direction: Direction,
    ) -> impl Iterator<Item = (EdgeIx, RankArc)> + '_ {
        (0..self.incident_count(node, direction)).filter_map(move |cursor| {
            let ix = self.incident_slot(node, direction, cursor)?;
            Some((ix, self.arc(ix)?))
        })
    }

    fn validate_arcs(&self) -> Result<(), WorkError> {
        if self.arcs().any(|(_, arc)| arc.minlen > i32::MAX as usize) {
            return Err(WorkError::ArithmeticOverflow);
        }
        Ok(())
    }
}

impl RankInput for Graph<NodeLabel, EdgeLabel, GraphLabel> {
    fn is_directed(&self) -> bool {
        self.is_directed()
    }
    fn node_count(&self) -> usize {
        self.node_count()
    }
    fn node_slot_count(&self) -> usize {
        self.node_slot_count()
    }
    fn node_order_slot_count(&self) -> usize {
        self.node_order_slot_count()
    }
    fn edge_count(&self) -> usize {
        self.edge_count()
    }
    fn edge_slot_count(&self) -> usize {
        self.edge_slot_count()
    }
    fn array_index_node_count(&self) -> usize {
        self.array_index_node_count()
    }
    fn pinned_array_index_adjacency_entry_count(&self) -> usize {
        self.pinned_array_index_adjacency_entry_count()
    }
    fn is_adjacency_cache_current(&self) -> bool {
        self.is_adjacency_cache_current()
    }
    fn prepare_adjacency(&mut self) -> Result<(), WorkError> {
        self.prepare_adjacency_cache();
        Ok(())
    }
    fn node_id_by_ix(&self, ix: NodeIx) -> Option<&str> {
        self.node_id_by_ix(ix)
    }
    fn javascript_array_index_by_node_ix(&self, ix: NodeIx) -> Option<u32> {
        self.javascript_array_index_by_node_ix(ix)
    }
    fn node_slots(&self) -> impl Iterator<Item = NodeIx> + '_ {
        self.node_indices_in_object_key_order()
    }
    fn source_node_ixs(&self) -> impl Iterator<Item = NodeIx> + '_ {
        self.source_node_ixs()
    }
    fn rank_at(&self, ix: NodeIx) -> Option<i32> {
        self.node_label_by_ix(ix)?.rank
    }
    fn set_rank_at(&mut self, ix: NodeIx, rank: i32) {
        if let Some(node) = self.node_label_mut_by_ix(ix) {
            node.rank = Some(rank);
        }
    }
    fn arcs(&self) -> impl Iterator<Item = (EdgeIx, RankArc)> + '_ {
        self.edge_slots().map(|(ix, tail, head, label)| {
            (
                ix,
                RankArc {
                    tail,
                    head,
                    weight: label.weight,
                    minlen: label.minlen,
                },
            )
        })
    }
    fn arc(&self, ix: EdgeIx) -> Option<RankArc> {
        let (tail, head) = self.edge_endpoints_by_ix(ix)?;
        let label = self.edge_label_by_ix(ix)?;
        Some(RankArc {
            tail,
            head,
            weight: label.weight,
            minlen: label.minlen,
        })
    }
    fn arc_between(&self, tail: NodeIx, head: NodeIx) -> Option<RankArc> {
        self.arc(self.edge_ix_by_nodes(tail, head, None)?)
    }
    fn incident_count(&self, node: NodeIx, direction: Direction) -> usize {
        match direction {
            Direction::Incoming => self.in_edge_count_ix(node),
            Direction::Outgoing => self.out_edge_count_ix(node),
            Direction::Undirected => self.undirected_edge_count_ix(node),
        }
    }
    fn incident_slot(&self, node: NodeIx, direction: Direction, cursor: usize) -> Option<EdgeIx> {
        match direction {
            Direction::Incoming => self.in_edge_slot_at(node, cursor),
            Direction::Outgoing => self.out_edge_slot_at(node, cursor),
            Direction::Undirected => self.undirected_edge_slot_at(node, cursor),
        }
    }
}
