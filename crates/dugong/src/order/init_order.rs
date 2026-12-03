use super::OrderNodeRange;
use crate::WorkError;
use crate::graphlib::{Graph, NodeIx};
use crate::work::{checked_layer_count, try_vec_with_capacity};
use rustc_hash::FxHashSet as HashSet;

/// Assigns the initial order, returning an empty matrix if its rank span exceeds the layout limit.
pub fn init_order<N, E, G>(g: &Graph<N, E, G>) -> Vec<Vec<String>>
where
    N: Default + OrderNodeRange + 'static,
    E: Default + 'static,
    G: Default,
{
    try_init_order_ix(g)
        .unwrap_or_default()
        .into_iter()
        .map(|layer| {
            layer
                .into_iter()
                .map(|node_ix| {
                    g.node_id_by_ix(node_ix)
                        .expect("live ordering node")
                        .to_owned()
                })
                .collect()
        })
        .collect()
}

pub(super) fn try_init_order_ix<N, E, G>(g: &Graph<N, E, G>) -> Result<Vec<Vec<NodeIx>>, WorkError>
where
    N: Default + OrderNodeRange + 'static,
    E: Default + 'static,
    G: Default,
{
    let mut simple_nodes: Vec<_> = g
        .node_indices_in_object_key_order()
        .filter(|&node_ix| g.child_count_by_ix(node_ix) == 0)
        .collect();
    let rank_of = |node_ix| g.node_label_by_ix(node_ix).and_then(|node| node.rank());

    let max_rank = simple_nodes
        .iter()
        .copied()
        .filter_map(rank_of)
        .max()
        .unwrap_or(i32::MIN);
    let rank_count = checked_layer_count((i64::from(max_rank) + 1).max(0))?;
    if rank_count == 0 {
        return Ok(Vec::new());
    }
    let mut layers = try_vec_with_capacity(rank_count)?;
    layers.resize_with(rank_count, Vec::new);

    // `simple_nodes` already follows pinned Graphlib's JavaScript object-key enumeration.
    // Rust's stable `sort_by_key` therefore preserves the official relative order within a rank
    // without a second ID vector or an auxiliary String-keyed position map.
    simple_nodes.sort_by_key(|&node_ix| rank_of(node_ix).unwrap_or(i32::MAX));
    let mut visited = HashSet::default();
    let mut stack = Vec::new();
    for start in simple_nodes {
        stack.push(start);
        while let Some(node_ix) = stack.pop() {
            if !visited.insert(node_ix) {
                continue;
            }

            let Some(rank) = rank_of(node_ix) else {
                continue;
            };
            if let Some(layer) = layers.get_mut(rank.max(0) as usize) {
                layer.push(node_ix);
            }

            let first_successor = stack.len();
            if g.is_directed() {
                g.for_each_pinned_successor_ix(node_ix, |successor| stack.push(successor));
            } else {
                let id = g.node_id_by_ix(node_ix).expect("live ordering node");
                stack.extend(g.successors(id).into_iter().filter_map(|id| g.node_ix(id)));
            }
            stack[first_successor..].reverse();
        }
    }

    Ok(layers)
}
