//! Greedy feedback arc set (FAS) selection.
//!
//! Ported from Dagre's `greedy-fas.js`. This is used by `acyclic` when `acyclicer=greedy`.

use crate::graphlib::{EdgeKey, Graph};
use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};
use std::collections::{BTreeMap, VecDeque, hash_map::Entry};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BucketKind {
    Sink,
    Source,
    Score(i128),
}

#[derive(Default)]
struct RemainingDegree {
    in_degree: usize,
    out_degree: usize,
    in_weight: i128,
    out_weight: i128,
}

struct AggregatedEdge<'a> {
    weight: i128,
    keys: Vec<&'a EdgeKey>,
}

#[derive(Debug, Default)]
struct SparseBuckets {
    sink: VecDeque<(String, u128)>,
    source: VecDeque<(String, u128)>,
    scores: BTreeMap<i128, VecDeque<(String, u128)>>,
    current: HashMap<String, (BucketKind, u128)>,
    next_generation: u128,
}

impl SparseBuckets {
    fn assign(&mut self, v: &str, degree: &RemainingDegree) {
        let kind = if degree.out_degree == 0 {
            BucketKind::Sink
        } else if degree.in_degree == 0 {
            BucketKind::Source
        } else {
            BucketKind::Score(degree.out_weight.saturating_sub(degree.in_weight))
        };
        let generation = self.next_generation;
        self.next_generation = self.next_generation.saturating_add(1);
        let entry = (v.to_string(), generation);
        match kind {
            BucketKind::Sink => self.sink.push_front(entry),
            BucketKind::Source => self.source.push_front(entry),
            BucketKind::Score(score) => self.scores.entry(score).or_default().push_front(entry),
        }
        self.current.insert(v.to_string(), (kind, generation));
    }

    fn pop_sink(&mut self, alive: &HashSet<String>) -> Option<String> {
        pop_valid_bucket(&mut self.sink, BucketKind::Sink, &self.current, alive)
    }

    fn pop_source(&mut self, alive: &HashSet<String>) -> Option<String> {
        pop_valid_bucket(&mut self.source, BucketKind::Source, &self.current, alive)
    }

    fn pop_highest_score(&mut self, alive: &HashSet<String>) -> Option<String> {
        loop {
            let score = self.scores.keys().next_back().copied()?;
            let popped = self.scores.get_mut(&score).and_then(|queue| {
                pop_valid_bucket(queue, BucketKind::Score(score), &self.current, alive)
            });
            let empty = self.scores.get(&score).is_none_or(VecDeque::is_empty);
            if empty {
                self.scores.remove(&score);
            }
            if popped.is_some() {
                return popped;
            }
        }
    }

    fn remove(&mut self, v: &str) {
        self.current.remove(v);
    }
}

fn pop_valid_bucket(
    bucket: &mut VecDeque<(String, u128)>,
    kind: BucketKind,
    current: &HashMap<String, (BucketKind, u128)>,
    alive: &HashSet<String>,
) -> Option<String> {
    while let Some((v, generation)) = bucket.pop_back() {
        if alive.contains(&v) && current.get(&v) == Some(&(kind, generation)) {
            return Some(v);
        }
    }
    None
}

pub fn greedy_fas<N, E, G>(g: &Graph<N, E, G>) -> Vec<EdgeKey>
where
    N: Default + 'static,
    E: Default + 'static,
    G: Default,
{
    greedy_fas_with_weight(g, |_| 1)
}

pub fn greedy_fas_with_weight<N, E, G>(
    g: &Graph<N, E, G>,
    weight_fn: impl Fn(&E) -> i64,
) -> Vec<EdgeKey>
where
    N: Default + 'static,
    E: Default + 'static,
    G: Default,
{
    if g.node_count() <= 1 {
        return Vec::new();
    }

    // Aggregate multi-edges into a simple graph with summed weights.
    //
    // Note: Upstream Dagre preserves Graphlib's JavaScript property-enumeration order for
    // `g.nodes()` / `g.edges()` and the derived `inEdges(v)` / `outEdges(v)` traversals.
    // GreedyFAS is sensitive to that order because it uses stable queues
    // (`List.enqueue` + `List.dequeue`).
    //
    // For parity, keep node initialization in `g.node_ids()` order and keep the aggregated
    // adjacency order based on the *first occurrence* of each `(v, w)` in `g.edges()`.
    let node_ids = g.node_ids();
    let mut degrees: HashMap<String, RemainingDegree> = node_ids
        .iter()
        .map(|id| (id.clone(), RemainingDegree::default()))
        .collect();

    let mut edges: HashMap<(&str, &str), AggregatedEdge<'_>> = HashMap::default();
    let mut edge_order = Vec::new();

    for e in g.edges() {
        let w = i128::from(g.edge_by_key(e).map(&weight_fn).unwrap_or(1));
        let key = (e.v.as_str(), e.w.as_str());
        match edges.entry(key) {
            Entry::Vacant(v) => {
                v.insert(AggregatedEdge {
                    weight: w,
                    keys: vec![e],
                });
                edge_order.push(key);
                degrees.get_mut(&e.v).unwrap().out_degree += 1;
                degrees.get_mut(&e.w).unwrap().in_degree += 1;
            }
            Entry::Occupied(mut o) => {
                let edge = o.get_mut();
                edge.weight = edge.weight.saturating_add(w);
                edge.keys.push(e);
            }
        }
        let source = degrees.get_mut(&e.v).unwrap();
        source.out_weight = source.out_weight.saturating_add(w);
        let target = degrees.get_mut(&e.w).unwrap();
        target.in_weight = target.in_weight.saturating_add(w);
    }

    let mut buckets = SparseBuckets::default();
    for v in &node_ids {
        buckets.assign(v, &degrees[v]);
    }

    // Build adjacency for the aggregated graph (for efficient updates).
    let mut in_edges: HashMap<String, Vec<(String, i128)>> = HashMap::default();
    let mut out_edges: HashMap<String, Vec<(String, i128)>> = HashMap::default();
    for (v, w) in edge_order {
        let wgt = edges[&(v, w)].weight;
        out_edges
            .entry(v.to_string())
            .or_default()
            .push((w.to_string(), wgt));
        in_edges
            .entry(w.to_string())
            .or_default()
            .push((v.to_string(), wgt));
    }

    let mut alive: HashSet<String> = node_ids.iter().cloned().collect();
    let mut results: Vec<(String, String)> = Vec::new();

    struct Work<'a> {
        alive: &'a mut HashSet<String>,
        buckets: &'a mut SparseBuckets,
        degrees: &'a mut HashMap<String, RemainingDegree>,
        in_edges: &'a HashMap<String, Vec<(String, i128)>>,
        out_edges: &'a HashMap<String, Vec<(String, i128)>>,
    }

    impl Work<'_> {
        fn remove_node(&mut self, v: &str) {
            self.remove_node_inner(v, None);
        }

        fn remove_node_collect_predecessors(&mut self, v: &str, preds: &mut Vec<(String, String)>) {
            self.remove_node_inner(v, Some(preds));
        }

        fn remove_node_inner(
            &mut self,
            v: &str,
            collect_predecessors: Option<&mut Vec<(String, String)>>,
        ) {
            if !self.alive.remove(v) {
                return;
            }

            if let Some(preds) = collect_predecessors
                && let Some(ins) = self.in_edges.get(v)
            {
                for (u, _) in ins {
                    if self.alive.contains(u) {
                        preds.push((u.clone(), v.to_string()));
                    }
                }
            }

            if let Some(ins) = self.in_edges.get(v) {
                for (u, wgt) in ins {
                    if !self.alive.contains(u) {
                        continue;
                    }
                    let degree = self.degrees.get_mut(u).unwrap();
                    degree.out_degree -= 1;
                    degree.out_weight = degree.out_weight.saturating_sub(*wgt);
                    self.buckets.assign(u, degree);
                }
            }

            if let Some(outs) = self.out_edges.get(v) {
                for (w, wgt) in outs {
                    if !self.alive.contains(w) {
                        continue;
                    }
                    let degree = self.degrees.get_mut(w).unwrap();
                    degree.in_degree -= 1;
                    degree.in_weight = degree.in_weight.saturating_sub(*wgt);
                    self.buckets.assign(w, degree);
                }
            }

            self.degrees.remove(v);
            self.buckets.remove(v);
        }
    }

    let mut work = Work {
        alive: &mut alive,
        buckets: &mut buckets,
        degrees: &mut degrees,
        in_edges: &in_edges,
        out_edges: &out_edges,
    };

    while !work.alive.is_empty() {
        // Drain sinks (out == 0).
        while let Some(v) = work.buckets.pop_sink(&*work.alive) {
            work.remove_node(&v);
        }

        // Drain sources (in == 0).
        while let Some(v) = work.buckets.pop_source(&*work.alive) {
            work.remove_node(&v);
        }

        if work.alive.is_empty() {
            break;
        }

        // Pick a node from the highest non-extreme bucket and collect its predecessor edges.
        let picked = work.buckets.pop_highest_score(&*work.alive);

        let Some(v) = picked else {
            // Should not happen, but avoid an infinite loop.
            let v = node_ids
                .iter()
                .find(|id| work.alive.contains(*id))
                .cloned()
                .or_else(|| work.alive.iter().next().cloned());
            let Some(v) = v else {
                break;
            };
            work.remove_node(&v);
            continue;
        };

        let mut preds: Vec<(String, String)> = Vec::new();
        work.remove_node_collect_predecessors(&v, &mut preds);
        results.extend(preds);
    }

    // Expand multi-edges back to concrete edge keys from the original graph.
    let mut out: Vec<EdgeKey> = Vec::new();
    for (v, w) in results {
        out.extend(
            edges[&(v.as_str(), w.as_str())]
                .keys
                .iter()
                .map(|&key| key.clone()),
        );
    }
    out
}
