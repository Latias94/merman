//! Re-parent dummy chains using each endpoint's ancestor path to the LCA.

use crate::graphlib::{Graph, NodeIx};
use crate::normalize::DummyChain;
use crate::work::{checked_add, checked_mul, try_vec_with_capacity};
use crate::{EdgeLabel, GraphLabel, NodeLabel, NoopWorkControl, WorkControl, WorkError};

type LayoutGraph = Graph<NodeLabel, EdgeLabel, GraphLabel>;

pub fn parent_dummy_chains(g: &mut LayoutGraph) {
    let mut work_control = NoopWorkControl;
    let result = (|| {
        work_control.charge(base_work(g)?)?;
        let chains: Vec<_> = g
            .graph()
            .dummy_chains
            .iter()
            .filter_map(|id| {
                let start = g.node_ix(id)?;
                let original = g.node_label_by_ix(start)?.dummy_edge.original()?;
                let tail = g.node_ix(&original.key.v)?;
                let head = g.node_ix(&original.key.w)?;
                Some((start, tail, head))
            })
            .collect();
        let order = postorder(g)?;
        charge_paths(
            &order,
            chains.iter().map(|&(_, tail, head)| (tail, head)),
            &mut work_control,
        )?;
        let mut path = ParentPath::default();
        for (mut node, tail, head) in chains {
            path.prepare(g, &order, tail, head);
            while node != head {
                path.reparent(g, node);
                let Some(next) = g.first_successor_by_ix(node) else {
                    break;
                };
                node = next;
            }
        }
        Ok::<(), WorkError>(())
    })();
    result.expect("the checked no-op Dugong work control cannot reject dummy-chain work");
}

pub(crate) fn parent_indexed_chains_controlled(
    g: &mut LayoutGraph,
    chains: &[DummyChain],
    work_control: &mut dyn WorkControl,
) -> Result<(), WorkError> {
    work_control.charge(base_work(g)?)?;
    if chains.is_empty() {
        return work_control.charge(0);
    }
    let order = postorder(g)?;
    charge_paths(
        &order,
        chains.iter().map(|chain| (chain.tail, chain.head)),
        work_control,
    )?;
    let mut path = ParentPath::default();
    for chain in chains {
        path.prepare(g, &order, chain.tail, chain.head);
        for node in chain.nodes.clone() {
            path.reparent(g, node);
        }
    }
    Ok(())
}

fn base_work(g: &LayoutGraph) -> Result<usize, WorkError> {
    checked_add(checked_mul(g.node_count(), 3)?, g.edge_count())
}

fn charge_paths(
    order: &[PostorderNum],
    endpoints: impl IntoIterator<Item = (NodeIx, NodeIx)>,
    work_control: &mut dyn WorkControl,
) -> Result<(), WorkError> {
    let mut work = 0usize;
    for (tail, head) in endpoints {
        work = checked_add(
            work,
            checked_add(checked_add(order[tail].depth, order[head].depth)?, 2)?,
        )?;
    }
    work_control.charge(work)
}

#[derive(Clone, Copy, Default)]
struct PostorderNum {
    low: usize,
    lim: usize,
    depth: usize,
}

#[derive(Default)]
struct ParentPath {
    path: Vec<Option<NodeIx>>,
    lca: Option<NodeIx>,
    cursor: usize,
    ascending: bool,
}

impl ParentPath {
    fn prepare(&mut self, g: &LayoutGraph, order: &[PostorderNum], tail: NodeIx, head: NodeIx) {
        let low = order[tail].low.min(order[head].low);
        let lim = order[tail].lim.max(order[head].lim);
        self.path.clear();
        let mut parent = g.parent_by_ix(tail);
        self.lca = loop {
            self.path.push(parent);
            match parent {
                Some(ix) if order[ix].low > low || lim > order[ix].lim => {
                    parent = g.parent_by_ix(ix);
                }
                _ => break parent,
            }
        };

        let descending_start = self.path.len();
        parent = g.parent_by_ix(head);
        while let Some(ix) = parent.filter(|_| parent != self.lca) {
            self.path.push(Some(ix));
            parent = g.parent_by_ix(ix);
        }
        self.path[descending_start..].reverse();
        self.cursor = 0;
        self.ascending = true;
    }

    fn reparent(&mut self, g: &mut LayoutGraph, dummy: NodeIx) {
        let rank = g
            .node_label_by_ix(dummy)
            .and_then(|node| node.rank)
            .unwrap_or(0);
        let mut parent = self.path[self.cursor];
        if self.ascending {
            while parent != self.lca
                && parent
                    .and_then(|ix| g.node_label_by_ix(ix))
                    .and_then(|node| node.compound.as_deref())
                    .and_then(|compound| compound.max_rank)
                    .unwrap_or(i32::MAX / 2)
                    < rank
            {
                self.cursor += 1;
                parent = self.path[self.cursor];
            }
            self.ascending = parent != self.lca;
        }
        if !self.ascending {
            while self.cursor + 1 < self.path.len()
                && self.path[self.cursor + 1]
                    .and_then(|ix| g.node_label_by_ix(ix))
                    .and_then(|node| node.compound.as_deref())
                    .and_then(|compound| compound.min_rank)
                    .unwrap_or(i32::MIN / 2)
                    <= rank
            {
                self.cursor += 1;
            }
            parent = self.path[self.cursor];
        }
        if let Some(parent) = parent {
            g.set_parent_ix(dummy, parent);
        } else {
            g.clear_parent_ix(dummy);
        }
    }
}

fn postorder(g: &LayoutGraph) -> Result<Vec<PostorderNum>, WorkError> {
    let mut order = try_vec_with_capacity(g.node_slot_count())?;
    order.resize(g.node_slot_count(), PostorderNum::default());
    let mut lim = 0usize;
    let mut stack = Vec::new();
    stack.extend(g.child_slots(None).map(|ix| (ix, false, 0usize)));
    stack.reverse();
    while let Some((ix, expanded, depth)) = stack.pop() {
        if expanded {
            order[ix].lim = lim;
            lim = checked_add(lim, 1)?;
            continue;
        }
        order[ix].low = lim;
        order[ix].depth = depth;
        stack.push((ix, true, depth));
        let child_depth = checked_add(depth, 1)?;
        let first = stack.len();
        stack.extend(
            g.child_slots(Some(ix))
                .map(|child| (child, false, child_depth)),
        );
        stack[first..].reverse();
    }
    Ok(order)
}
