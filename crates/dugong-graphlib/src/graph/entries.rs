//! Internal storage entries for [`Graph`](super::Graph).

use super::EdgeKey;
use std::{cell::OnceCell, hash::BuildHasher, sync::Arc};

pub type NodeIx = usize;
pub type EdgeIx = usize;
pub type EdgeName = Arc<str>;

#[derive(Debug, Clone)]
pub(in crate::graph) struct NodeEntry<N> {
    pub(in crate::graph) id: Arc<str>,
    pub(in crate::graph) label: N,
}

#[derive(Debug, Clone)]
pub(in crate::graph) struct EdgeEntry<E> {
    pub(in crate::graph) key: OnceCell<Box<EdgeKey>>,
    pub(in crate::graph) name: Option<EdgeName>,
    pub(in crate::graph) v_ix: NodeIx,
    pub(in crate::graph) w_ix: NodeIx,
    pub(in crate::graph) label: E,
}

impl<E> EdgeEntry<E> {
    pub(in crate::graph) fn key<N>(&self, nodes: &[Option<NodeEntry<N>>]) -> &EdgeKey {
        self.key.get_or_init(|| Box::new(self.owned_key(nodes)))
    }

    pub(in crate::graph) fn owned_key<N>(&self, nodes: &[Option<NodeEntry<N>>]) -> EdgeKey {
        let id = |ix: NodeIx| {
            nodes[ix]
                .as_ref()
                .expect("live edge endpoint")
                .id
                .to_string()
        };
        EdgeKey {
            v: id(self.v_ix),
            w: id(self.w_ix),
            name: self.name.as_deref().map(str::to_owned),
        }
    }

    pub(in crate::graph) fn hash(&self) -> u64 {
        edge_hash(self.v_ix, self.w_ix, self.name.as_deref())
    }
}

pub(in crate::graph) fn edge_hash(tail: NodeIx, head: NodeIx, name: Option<&str>) -> u64 {
    rustc_hash::FxBuildHasher.hash_one((tail, head, name))
}
