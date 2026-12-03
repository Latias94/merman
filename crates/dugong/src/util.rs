//! Miscellaneous helpers from Dagre's `util.js`.
//!
//! Note: upstream sometimes `throw`s on invalid inputs. In this Rust port we prefer best-effort
//! behavior (no panics on user-controlled input) so downstream libraries can render diagrams
//! without crashing.

use crate::graphlib::{Graph, GraphOptions};
use crate::work::{checked_layer_count, try_vec_with_capacity};
use crate::{EdgeLabel, GraphLabel, LayoutError, NodeLabel, Point, WorkError};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

pub fn simplify<N, G>(g: &Graph<N, EdgeLabel, G>) -> Graph<N, EdgeLabel, G>
where
    N: Default + Clone + 'static,
    G: Default + Clone,
{
    let mut simplified: Graph<N, EdgeLabel, G> = Graph::new(GraphOptions {
        multigraph: false,
        compound: false,
        ..Default::default()
    });
    simplified.set_graph(g.graph().clone());

    for v in g.node_ids() {
        if let Some(lbl) = g.node(&v) {
            simplified.set_node(v, lbl.clone());
        }
    }

    let mut edges = SimplifiedEdges::default();
    g.for_each_edge_ix(|tail, head, _, label| edges.push(tail, head, label.weight, label.minlen));
    edges.insert(g, &mut simplified);
    simplified
}

type EdgePairIndex = BTreeMap<(usize, usize), usize>;
type SimplifiedEdge = (usize, usize, f64, usize);

#[derive(Default)]
pub(crate) struct SimplifiedEdges {
    // Pinned Dagre creates each simplified edge at the first occurrence of its endpoint pair and
    // only updates the label for later parallel edges. Preserve that insertion order explicitly;
    // sorting endpoint pairs changes network-simplex tie-breaking because `g.edges()` is ordered.
    by_pair: EdgePairIndex,
    in_order: Vec<SimplifiedEdge>,
}

impl SimplifiedEdges {
    pub(crate) fn into_parts(self) -> (EdgePairIndex, Vec<SimplifiedEdge>) {
        (self.by_pair, self.in_order)
    }

    pub(crate) fn push(&mut self, tail: usize, head: usize, weight: f64, minlen: usize) {
        if let Some(&position) = self.by_pair.get(&(tail, head)) {
            let entry = &mut self.in_order[position];
            entry.2 += weight;
            entry.3 = entry.3.max(minlen);
        } else {
            self.by_pair.insert((tail, head), self.in_order.len());
            self.in_order.push((tail, head, weight, minlen.max(1)));
        }
    }

    pub(crate) fn insert<N, G>(
        self,
        source: &Graph<N, EdgeLabel, G>,
        simplified: &mut Graph<N, EdgeLabel, G>,
    ) where
        N: Default + 'static,
        G: Default,
    {
        for (tail, head, weight, minlen) in self.in_order {
            let Some(tail_id) = source.node_id_by_ix(tail) else {
                continue;
            };
            let Some(head_id) = source.node_id_by_ix(head) else {
                continue;
            };
            simplified.set_edge_with_label(
                tail_id.to_string(),
                head_id.to_string(),
                EdgeLabel {
                    weight,
                    minlen,
                    ..Default::default()
                },
            );
        }
    }
}

pub fn as_non_compound_graph<N, E, G>(g: &Graph<N, E, G>) -> Graph<N, E, G>
where
    N: Default + Clone + 'static,
    E: Default + Clone + 'static,
    G: Default + Clone,
{
    let mut simplified: Graph<N, E, G> = Graph::new(GraphOptions {
        multigraph: g.options().multigraph,
        compound: false,
        ..Default::default()
    });
    simplified.set_graph(g.graph().clone());

    for v in g.node_ids() {
        if g.children(&v).is_empty()
            && let Some(lbl) = g.node(&v)
        {
            simplified.set_node(v, lbl.clone());
        }
    }

    for e in g.edges() {
        if let Some(lbl) = g.edge_by_key(e) {
            simplified.set_edge_named(e.v.clone(), e.w.clone(), e.name.clone(), Some(lbl.clone()));
        }
    }

    simplified
}

pub fn successor_weights<G>(
    g: &Graph<NodeLabel, EdgeLabel, G>,
) -> BTreeMap<String, BTreeMap<String, f64>>
where
    G: Default,
{
    let mut out: BTreeMap<String, BTreeMap<String, f64>> = BTreeMap::new();
    for v in g.node_ids() {
        let mut map: BTreeMap<String, f64> = BTreeMap::new();
        for e in g.out_edges(&v, None) {
            let w = e.w.clone();
            let weight = g.edge_by_key(&e).map(|lbl| lbl.weight).unwrap_or(0.0);
            *map.entry(w).or_insert(0.0) += weight;
        }
        out.insert(v, map);
    }
    out
}

pub fn predecessor_weights<G>(
    g: &Graph<NodeLabel, EdgeLabel, G>,
) -> BTreeMap<String, BTreeMap<String, f64>>
where
    G: Default,
{
    let mut out: BTreeMap<String, BTreeMap<String, f64>> = BTreeMap::new();
    for v in g.node_ids() {
        let mut map: BTreeMap<String, f64> = BTreeMap::new();
        for e in g.in_edges(&v, None) {
            let u = e.v.clone();
            let weight = g.edge_by_key(&e).map(|lbl| lbl.weight).unwrap_or(0.0);
            *map.entry(u).or_insert(0.0) += weight;
        }
        out.insert(v, map);
    }
    out
}

pub fn intersect_rect(rect: Rect, point: Point) -> Point {
    let x = rect.x;
    let y = rect.y;

    let dx = point.x - x;
    let dy = point.y - y;
    let mut w = rect.width / 2.0;
    let mut h = rect.height / 2.0;

    // The canonical layout pipeline detects this source error before calling the helper and
    // returns `LayoutError::DegenerateEdgeGeometry`. Keep this lower-level geometry utility total
    // for direct callers that intentionally need a deterministic fallback point.
    if dx == 0.0 && dy == 0.0 {
        return Point { x: x + w, y };
    }

    let (sx, sy) = if dy.abs() * w > dx.abs() * h {
        if dy < 0.0 {
            h = -h;
        }
        (h * dx / dy, h)
    } else {
        if dx < 0.0 {
            w = -w;
        }
        // A zero-width rectangle can align with the vertical ray without reaching the
        // top/bottom branch. Its horizontal-side intersection remains at the center.
        let sy = if dx == 0.0 { 0.0 } else { w * dy / dx };
        (w, sy)
    };

    Point {
        x: x + sx,
        y: y + sy,
    }
}

/// Builds a dense layer matrix. Returns an empty matrix if its rank span exceeds the
/// supported limit or its storage cannot be reserved. See [`try_build_layer_matrix`].
pub fn build_layer_matrix<E, G>(g: &Graph<NodeLabel, E, G>) -> Vec<Vec<String>>
where
    E: Default + 'static,
    G: Default,
{
    try_build_layer_matrix(g).unwrap_or_default()
}

/// Builds a dense matrix with nodes in stable `order` within each rank.
///
/// Negative ranks are shifted to start at zero. Nonnegative ranks keep their original indices,
/// including leading empty layers. A matrix requiring more than 1,000,000 layers or a failed
/// matrix reservation returns `LayoutError::Work(WorkError::AllocationLimit)`.
pub fn try_build_layer_matrix<E, G>(
    g: &Graph<NodeLabel, E, G>,
) -> Result<Vec<Vec<String>>, LayoutError>
where
    E: Default + 'static,
    G: Default,
{
    let Some((min_rank, max_rank)) = rank_bounds(g) else {
        return Ok(Vec::new());
    };
    let shift = -i64::from(min_rank.min(0));
    let len = checked_layer_count(i64::from(max_rank) + shift + 1)?;
    let mut layers = try_vec_with_capacity::<Vec<(usize, String)>>(len)?;
    layers.resize_with(len, Vec::new);

    for id in g.nodes() {
        let Some(node) = g.node(id) else {
            continue;
        };
        let Some(rank) = node.rank else {
            continue;
        };
        let idx = usize::try_from(i64::from(rank) + shift).expect("rank is within layer span");
        let layer = &mut layers[idx];
        layer
            .try_reserve(1)
            .map_err(|_| WorkError::AllocationLimit)?;
        layer.push((node.order.unwrap_or(0), id.to_string()));
    }

    let mut matrix = try_vec_with_capacity(len)?;
    for mut layer in layers {
        layer.sort_by_key(|(order, _)| *order);
        let mut ids = try_vec_with_capacity(layer.len())?;
        ids.extend(layer.into_iter().map(|(_, id)| id));
        matrix.push(ids);
    }
    Ok(matrix)
}

fn rank_bounds<E, G>(g: &Graph<NodeLabel, E, G>) -> Option<(i32, i32)>
where
    E: Default + 'static,
    G: Default,
{
    let mut bounds: Option<(i32, i32)> = None;
    g.for_each_node(|_id, node| {
        if let Some(rank) = node.rank {
            bounds = Some(bounds.map_or((rank, rank), |(min, max)| (min.min(rank), max.max(rank))));
        }
    });
    bounds
}

pub fn normalize_ranks<E, G>(g: &mut Graph<NodeLabel, E, G>)
where
    E: Default + 'static,
    G: Default,
{
    let mut min_rank: i32 = i32::MAX;
    g.for_each_node(|_id, n| {
        if let Some(rank) = n.rank {
            min_rank = min_rank.min(rank);
        }
    });
    if min_rank == i32::MAX {
        return;
    }
    shift_ranks(g, min_rank);
}

pub(crate) fn normalize_ranks_for_layout<E, G>(
    g: &mut Graph<NodeLabel, E, G>,
) -> Result<(), WorkError>
where
    E: Default + 'static,
    G: Default,
{
    if let Some((min_rank, max_rank)) = rank_bounds(g) {
        checked_layer_count(i64::from(max_rank) - i64::from(min_rank) + 1)?;
        shift_ranks(g, min_rank);
    }
    Ok(())
}

fn shift_ranks<E, G>(g: &mut Graph<NodeLabel, E, G>, min_rank: i32)
where
    E: Default + 'static,
    G: Default,
{
    g.for_each_node_mut(|_id, node| {
        if let Some(rank) = node.rank {
            node.rank = Some(rank - min_rank);
        }
    });
}

pub fn remove_empty_ranks(g: &mut Graph<NodeLabel, EdgeLabel, GraphLabel>) {
    let Some(factor) = g.graph().node_rank_factor.filter(|&f| f > 0) else {
        return;
    };

    let mut offset: i32 = i32::MAX;
    g.for_each_node(|_id, n| {
        if let Some(rank) = n.rank {
            offset = offset.min(rank);
        }
    });
    if offset == i32::MAX {
        return;
    }

    let mut ranked_nodes: Vec<(u64, String)> = Vec::with_capacity(g.node_count());
    g.for_each_node(|id, n| {
        let Some(rank) = n.rank else {
            return;
        };
        let idx = u64::try_from(i64::from(rank) - i64::from(offset)).unwrap_or(0);
        ranked_nodes.push((idx, id.to_string()));
    });
    ranked_nodes.sort_by_key(|(rank, _id)| *rank);

    fn multiples_in_range(start: u64, end: u64, factor: u64) -> u64 {
        if start > end {
            return 0;
        }
        let through_end = end / factor + 1;
        let before_start = if start == 0 {
            0
        } else {
            (start - 1) / factor + 1
        };
        through_end - before_start
    }

    let factor = u64::try_from(factor).unwrap_or(u64::MAX);
    let mut delta = 0i64;
    let mut previous_rank: Option<u64> = None;
    let mut cursor = 0usize;
    while cursor < ranked_nodes.len() {
        let rank_index = ranked_nodes[cursor].0;
        if let Some(previous_rank) = previous_rank {
            let start = previous_rank.saturating_add(1);
            let end = rank_index.saturating_sub(1);
            if start <= end {
                let empty = end - start + 1;
                let preserved = multiples_in_range(start, end, factor);
                delta -= i64::try_from(empty - preserved).unwrap_or(i64::MAX);
            }
        }

        let mut next = cursor + 1;
        while next < ranked_nodes.len() && ranked_nodes[next].0 == rank_index {
            next += 1;
        }
        if delta != 0 {
            for (_rank, id) in &ranked_nodes[cursor..next] {
                if let Some(node) = g.node_mut(id)
                    && let Some(rank) = node.rank
                {
                    let adjusted = i64::from(rank) + delta;
                    if let Ok(adjusted) = i32::try_from(adjusted) {
                        node.rank = Some(adjusted);
                    }
                }
            }
        }
        previous_rank = Some(rank_index);
        cursor = next;
    }
}

static UNIQUE_ID_COUNTER: AtomicUsize = AtomicUsize::new(0);

pub fn unique_id(prefix: impl ToString) -> String {
    let id = UNIQUE_ID_COUNTER.fetch_add(1, Ordering::Relaxed) + 1;
    format!("{}{}", prefix.to_string(), id)
}

pub fn range(limit: i32) -> Vec<i32> {
    range_with(0, limit, 1)
}

pub fn range_start(start: i32, limit: i32) -> Vec<i32> {
    range_with(start, limit, 1)
}

pub fn range_with(start: i32, limit: i32, step: i32) -> Vec<i32> {
    if step == 0 {
        return Vec::new();
    }
    let mut out: Vec<i32> = Vec::new();
    let mut i = start;
    if step > 0 {
        while i < limit {
            out.push(i);
            i += step;
        }
    } else {
        while limit < i {
            out.push(i);
            i += step;
        }
    }
    out
}

pub fn map_values<K, V, R>(obj: &BTreeMap<K, V>, f: impl Fn(&V, &K) -> R) -> BTreeMap<K, R>
where
    K: Ord + Clone,
{
    obj.iter().map(|(k, v)| (k.clone(), f(v, k))).collect()
}
