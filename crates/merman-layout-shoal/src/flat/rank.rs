//! Feasible integer ranks and boundary orientation/normalization for a component.

use super::{BoundaryRank, Csr, Link, acyclic};
use crate::work::{LayoutResult, Work, filled, reserved};
use crate::{LayoutError, NodeSpec, Options, RankPolicy, WorkError};

pub(super) fn orient(
    nodes: &[NodeSpec],
    links: &[Link],
    boundaries: bool,
    options: &Options,
    work: &mut Work<'_>,
) -> LayoutResult<acyclic::Orientation> {
    if !boundaries {
        return acyclic::orient(nodes, links, options.cycle_policy, work);
    }
    work.charge(links.len())?;
    let mut directed = reserved(links.len())?;
    for &link in links {
        work.visit(1)?;
        let from = nodes[link.from as usize].solver.boundary;
        let to = nodes[link.to as usize].solver.boundary;
        if from.is_some() && from == to {
            return Err(LayoutError::InvalidInput(
                "edge joins ports on the same boundary rank",
            ));
        }
        let flip = from == Some(BoundaryRank::End) || to == Some(BoundaryRank::Start);
        directed.push(if flip { link.flipped() } else { link });
    }
    let mut orientation = acyclic::orient(nodes, &directed, options.cycle_policy, work)?;
    for ((back, original), arc) in orientation.reversed.iter_mut().zip(links).zip(directed) {
        work.visit(1)?;
        *back ^= original.from != arc.from;
    }
    Ok(orientation)
}

fn normalize_boundaries(
    nodes: &[NodeSpec],
    arcs: &[Link],
    rank: &mut [u64],
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    let (mut low, mut high) = (u64::MAX, 0);
    let (mut before, mut after) = (0, 0);
    for (node, &value) in nodes.iter().zip(rank.iter()) {
        work.visit(1)?;
        match node.solver.boundary {
            Some(BoundaryRank::Start) => before = 1,
            Some(BoundaryRank::End) => after = 1,
            None => {
                low = low.min(value);
                high = high.max(value);
            }
        }
    }
    if low == u64::MAX {
        low = 0;
        after = 0;
    }
    let mut through = 0;
    for arc in arcs {
        work.visit(1)?;
        let (from, to) = (arc.from as usize, arc.to as usize);
        let span = u64::from(arc.span.max(1));
        match (nodes[from].solver.boundary, nodes[to].solver.boundary) {
            (Some(BoundaryRank::Start), None) => {
                before = before.max(span.saturating_sub(rank[to] - low))
            }
            (None, Some(BoundaryRank::End)) => {
                after = after.max(span.saturating_sub(high - rank[from]))
            }
            (Some(BoundaryRank::Start), Some(BoundaryRank::End)) => through = through.max(span),
            _ => {}
        }
    }
    let end = (high - low)
        .checked_add(before)
        .and_then(|v| v.checked_add(after))
        .ok_or(WorkError::ArithmeticOverflow)?
        .max(through);
    for (node, value) in nodes.iter().zip(rank) {
        work.visit(1)?;
        *value = match node.solver.boundary {
            Some(BoundaryRank::Start) => 0,
            Some(BoundaryRank::End) => end,
            None => (*value - low) + before,
        };
    }
    Ok(())
}

struct Dag<'a> {
    arcs: &'a [Link],
    pred: Csr,
    succ: Csr,
}

pub(super) fn assign(
    n: usize,
    arcs: &[Link],
    topo: &[u32],
    policy: RankPolicy,
    nodes: Option<&[NodeSpec]>,
    boundaries: bool,
    work: &mut Work<'_>,
) -> LayoutResult<Vec<u64>> {
    let dag = Dag {
        arcs,
        pred: Csr::new(n, arcs.iter().map(|e| e.to), work)?,
        succ: Csr::new(n, arcs.iter().map(|e| e.from), work)?,
    };
    work.charge(n)?;
    let mut rank = filled(n, 0_u64)?;
    if boundaries && let Some(nodes) = nodes {
        for (value, node) in rank.iter_mut().zip(nodes) {
            work.visit(1)?;
            *value = u64::from(node.solver.boundary != Some(BoundaryRank::Start));
        }
    }
    for &v in topo {
        work.visit(1)?;
        for &id in dag.succ.at(v) {
            work.visit(1)?;
            let edge = &arcs[id as usize];
            let lower = rank[v as usize]
                .checked_add(u64::from(edge.span.max(1)))
                .ok_or(WorkError::ArithmeticOverflow)?;
            rank[edge.to as usize] = rank[edge.to as usize].max(lower);
        }
    }
    if arcs.is_empty() && !boundaries {
        return Ok(rank);
    }
    for pass in 0..8 {
        let mut changed = false;
        for i in 0..n {
            let v = topo[if pass % 2 == 0 { n - 1 - i } else { i }];
            let next = dag.tightened(v, &rank, work)?;
            changed |= rank[v as usize] != next;
            rank[v as usize] = next;
        }
        if !changed {
            break;
        }
    }
    if let RankPolicy::BoundedNetworkSimplex { max_pivots } = policy
        && max_pivots > 0
        && n.saturating_add(arcs.len()) <= 500
    {
        simplex(&dag, &mut rank, max_pivots, work)?;
    }
    if let Some(nodes) = nodes
        && !arcs.is_empty()
    {
        adjust_zero_slack_hints(&dag, nodes, topo, &mut rank, work)?;
    }
    if boundaries && let Some(nodes) = nodes {
        normalize_boundaries(nodes, arcs, &mut rank, work)?;
    }
    Ok(rank)
}

/// Move hinted nodes within their feasible interval `[lo, hi]` only when doing so has zero
/// impact on weighted edge length (`in_weight == out_weight`), preserving prior rank bands.
fn adjust_zero_slack_hints(
    dag: &Dag<'_>,
    nodes: &[NodeSpec],
    topo: &[u32],
    rank: &mut [u64],
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    // The linear scan of `nodes` is already covered by `work.charge(n)` in `assign`.
    let hinted = nodes
        .iter()
        .filter(|node| node.solver.boundary.is_none() && node.order_rank().is_some())
        .count();
    if hinted == 0 {
        return Ok(());
    }
    work.charge(hinted)?;
    let mut deltas = reserved(hinted)?;
    for (v, node) in nodes.iter().enumerate() {
        work.visit(1)?;
        if node.solver.boundary.is_none()
            && let Some(hint_rank) = node.order_rank()
        {
            deltas.push(i128::from(rank[v]) - i128::from(hint_rank));
        }
    }
    work.charge_sort(deltas.len())?;
    deltas.sort_unstable();
    let mut modal_delta = 0i128;
    let mut best_count = 0usize;
    for chunk in deltas.chunk_by(|a, b| a == b) {
        work.visit(1)?;
        let count = chunk.len();
        let delta = chunk[0];
        if count > best_count
            || (count == best_count && (delta.abs(), delta) < (modal_delta.abs(), modal_delta))
        {
            best_count = count;
            modal_delta = delta;
        }
    }
    let mut moved_editor = false;
    let n = topo.len();
    for pass in 0..4 {
        let mut changed = false;
        for i in 0..n {
            let v = topo[if pass % 2 == 0 { i } else { n - 1 - i }];
            let idx = v as usize;
            let node = &nodes[idx];
            if node.solver.boundary.is_some() {
                continue;
            }
            let Some(hint_rank) = node.order_rank() else {
                continue;
            };
            let preds = dag.pred.at(v);
            let succs = dag.succ.at(v);
            if preds.is_empty() || succs.is_empty() {
                continue;
            }
            work.visit(preds.len() + succs.len() + 1)?;
            let mut lo = 0u64;
            let mut in_weight = 0.0_f64;
            for &id in preds {
                let e = &dag.arcs[id as usize];
                lo = lo.max(rank[e.from as usize].saturating_add(u64::from(e.span.max(1))));
                in_weight += f64::from(e.weight);
            }
            let mut hi = u64::MAX;
            let mut out_weight = 0.0_f64;
            for &id in succs {
                let e = &dag.arcs[id as usize];
                hi = hi.min(rank[e.to as usize].saturating_sub(u64::from(e.span.max(1))));
                out_weight += f64::from(e.weight);
            }
            if in_weight > 0.0 && in_weight == out_weight && lo < hi {
                let target = (i128::from(hint_rank) + modal_delta)
                    .clamp(i128::from(lo), i128::from(hi)) as u64;
                if target != rank[idx] {
                    rank[idx] = target;
                    changed = true;
                    moved_editor |= node.editor_order_hint().is_some();
                }
            }
        }
        if !changed {
            break;
        }
    }
    if moved_editor {
        work.editor_choice = true;
    }
    Ok(())
}

impl Dag<'_> {
    fn tightened(&self, v: u32, rank: &[u64], work: &mut Work<'_>) -> LayoutResult<u64> {
        work.visit(1)?;
        let current = rank[v as usize];
        let (mut low, mut high) = (0, u64::MAX);
        let (mut incoming, mut outgoing) = (0.0, 0.0);
        let (mut before, mut after) = (0.0, 0.0);
        for &id in self.pred.at(v) {
            work.visit(1)?;
            let e = &self.arcs[id as usize];
            let other = rank[e.from as usize];
            low = low.max(other + u64::from(e.span.max(1)));
            incoming += f64::from(e.weight);
            before += (current - other) as f64 * f64::from(e.weight);
        }
        for &id in self.succ.at(v) {
            work.visit(1)?;
            let e = &self.arcs[id as usize];
            let other = rank[e.to as usize];
            high = high.min(other - u64::from(e.span.max(1)));
            outgoing += f64::from(e.weight);
            after += (other - current) as f64 * f64::from(e.weight);
        }
        Ok(if outgoing > incoming {
            high
        } else if incoming > outgoing {
            low
        } else if incoming > 0.0 {
            // On a flat objective, balance the mean spans. Round toward the current rank so an
            // odd integral gap cannot oscillate between two equally good positions.
            let shift = (after - before) / (2.0 * incoming);
            if shift >= 0.0 {
                current.saturating_add(shift as u64).min(high)
            } else {
                current.saturating_sub((-shift) as u64).max(low)
            }
        } else {
            current
        })
    }
}

const NONE: usize = usize::MAX;

fn slack(edge: &Link, rank: &[i64]) -> i64 {
    rank[edge.to as usize] - rank[edge.from as usize] - i64::from(edge.span.max(1))
}

// A tight spanning forest is a feasible network-simplex basis. Every pivot removes one tree
// constraint, shifts its subtree to the next tight constraint, and installs that entering edge.
struct Basis {
    tree: Vec<bool>,
    parent: Vec<usize>,
    via: Vec<usize>,
    preorder: Vec<usize>,
    stack: Vec<usize>,
    start: Vec<usize>,
    size: Vec<usize>,
    gradient: Vec<f64>,
}

impl Basis {
    fn new(n: usize, m: usize, work: &mut Work<'_>) -> LayoutResult<Self> {
        work.charge(n * 7 + m)?; // Simplex is admitted only for n + m <= 1000.
        Ok(Self {
            tree: filled(m, false)?,
            parent: filled(n, NONE)?,
            via: filled(n, NONE)?,
            preorder: reserved(n)?,
            stack: reserved(n)?,
            start: filled(n, 0)?,
            size: filled(n, 0)?,
            gradient: filled(n, 0.0)?,
        })
    }

    fn make_feasible(
        &mut self,
        dag: &Dag<'_>,
        rank: &mut [i64],
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        let arcs = dag.arcs;
        let mut visited = 0usize;
        let mut shifted = false;
        for root in 0..rank.len() {
            if self.parent[root] != NONE {
                continue;
            }
            self.parent[root] = root;
            visited += 1;
            self.preorder.clear();
            self.preorder.push(root);
            self.stack.clear();
            self.stack.push(root);
            loop {
                // Grow the spanning component greedily along already-tight edges in O(V + E).
                while let Some(v) = self.stack.pop() {
                    work.visit(1)?;
                    for &id in dag.pred.at(v as u32).iter().chain(dag.succ.at(v as u32)) {
                        work.visit(1)?;
                        let id = id as usize;
                        let edge = &arcs[id];
                        let other = if edge.from as usize == v {
                            edge.to
                        } else {
                            edge.from
                        } as usize;
                        if self.parent[other] == NONE && slack(edge, rank) == 0 {
                            self.tree[id] = true;
                            self.parent[other] = root;
                            visited += 1;
                            self.preorder.push(other);
                            self.stack.push(other);
                        }
                    }
                }
                if visited == rank.len() {
                    return Ok(shifted);
                }
                let mut best: Option<(i64, usize, usize, i64)> = None;
                for (id, edge) in arcs.iter().enumerate() {
                    work.visit(1)?;
                    let (a, b) = (edge.from as usize, edge.to as usize);
                    let a_in = self.parent[a] != NONE;
                    if a_in == (self.parent[b] != NONE) {
                        continue;
                    }
                    let gap = slack(edge, rank);
                    if best.is_none_or(|(old, ..)| gap < old) {
                        best = Some((
                            gap,
                            id,
                            if a_in { b } else { a },
                            if a_in { gap } else { -gap },
                        ));
                        if gap == 0 {
                            break;
                        }
                    }
                }
                let Some((_, id, added, shift)) = best else {
                    break;
                };
                if shift != 0 {
                    shifted = true;
                    for &v in &self.preorder {
                        work.visit(1)?;
                        rank[v] += shift;
                    }
                }
                self.tree[id] = true;
                self.parent[added] = root;
                visited += 1;
                self.preorder.push(added);
                self.stack.push(added);
            }
        }
        Ok(shifted)
    }

    /// Subtree sums of the node gradients give all tree cut derivatives in one traversal.
    fn leaving(
        &mut self,
        dag: &Dag<'_>,
        slope: &[f64],
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<(usize, usize, i64)>> {
        self.parent.fill(NONE);
        self.size.fill(1);
        self.gradient.copy_from_slice(slope);
        self.preorder.clear();
        for root in 0..slope.len() {
            if self.parent[root] != NONE {
                continue;
            }
            self.parent[root] = root;
            self.stack.push(root);
            while let Some(v) = self.stack.pop() {
                work.visit(1)?;
                self.start[v] = self.preorder.len();
                self.preorder.push(v);
                for &id in dag.pred.at(v as u32).iter().chain(dag.succ.at(v as u32)) {
                    work.visit(1)?;
                    let id = id as usize;
                    if !self.tree[id] {
                        continue;
                    }
                    let e = &dag.arcs[id];
                    let other = if e.from as usize == v { e.to } else { e.from } as usize;
                    if self.parent[other] == NONE {
                        self.parent[other] = v;
                        self.via[other] = id;
                        self.stack.push(other);
                    }
                }
            }
        }
        let mut leaving: Option<(usize, usize, i64)> = None;
        for &v in self.preorder.iter().rev() {
            work.visit(1)?;
            let parent = self.parent[v];
            if parent == v {
                continue;
            }
            let id = self.via[v];
            let sign = if dag.arcs[id].to as usize == v { 1 } else { -1 };
            if self.gradient[v] * (sign as f64) < 0.0 && leaving.is_none_or(|(old, ..)| id < old) {
                leaving = Some((id, v, sign));
            }
            self.size[parent] += self.size[v];
            self.gradient[parent] += self.gradient[v];
        }
        Ok(leaving)
    }

    fn pivot(
        &mut self,
        dag: &Dag<'_>,
        rank: &mut [i64],
        slope: &[f64],
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        let Some((leave, child, sign)) = self.leaving(dag, slope, work)? else {
            return Ok(false);
        };
        let subtree = self.start[child]..self.start[child] + self.size[child];
        let mut enter = None;
        for (id, e) in dag.arcs.iter().enumerate() {
            work.visit(1)?;
            let tail_in = subtree.contains(&self.start[e.from as usize]);
            let head_in = subtree.contains(&self.start[e.to as usize]);
            if tail_in == head_in || tail_in != (sign > 0) {
                continue;
            }
            let gap = slack(e, rank);
            if enter.is_none_or(|(old, _)| gap < old) {
                enter = Some((gap, id));
            }
        }
        let Some((gap, enter)) = enter else {
            return Ok(false);
        };
        for &v in &self.preorder[subtree] {
            work.visit(1)?;
            rank[v] += sign * gap;
        }
        self.tree[leave] = false;
        self.tree[enter] = true;
        Ok(true)
    }
}

fn simplex(
    dag: &Dag<'_>,
    rank: &mut [u64],
    max_pivots: u32,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    let n = rank.len();
    if n < 3 || dag.arcs.len() < 3 {
        return Ok(());
    }
    work.charge(2 * n)?;
    // This small-graph policy bounds any tight path by (n-1) * u32::MAX, well within i64.
    let mut trial = reserved(n)?;
    trial.extend(rank.iter().map(|&r| r as i64));
    let mut slope = filled(n, 0.0)?;
    let mut baseline = 0.0;
    for e in dag.arcs {
        work.visit(1)?;
        let weight = f64::from(e.weight);
        baseline += weight * slack(e, &trial) as f64;
        slope[e.to as usize] += weight;
        slope[e.from as usize] -= weight;
    }
    if baseline == 0.0 {
        return Ok(());
    }
    let mut basis = Basis::new(n, dag.arcs.len(), work)?;
    let shifted = basis.make_feasible(dag, &mut trial, work)?;
    let mut pivoted = false;
    for _ in 0..max_pivots {
        if !basis.pivot(dag, &mut trial, &slope, work)? {
            break;
        }
        pivoted = true;
    }
    if !shifted && !pivoted {
        return Ok(());
    }
    let mut score = 0.0;
    for e in dag.arcs {
        work.visit(1)?;
        score += f64::from(e.weight) * slack(e, &trial) as f64;
    }
    if score < baseline {
        let origin = trial.iter().copied().min().unwrap_or(0);
        for (out, value) in rank.iter_mut().zip(trial) {
            *out = (value - origin) as u64;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NoopWorkControl;

    fn edge(from: u32, to: u32, span: u32, weight: u32) -> Link {
        Link {
            from,
            to,
            edge: 0,
            span,
            weight: weight as f32,
        }
    }

    fn run(n: usize, arcs: &[Link], policy: RankPolicy) -> Vec<u64> {
        let topo = (0..n as u32).collect::<Vec<_>>();
        assign(
            n,
            arcs,
            &topo,
            policy,
            None,
            false,
            &mut Work::new(&mut NoopWorkControl),
        )
        .unwrap()
    }

    fn objective(arcs: &[Link], ranks: &[u64]) -> u64 {
        arcs.iter()
            .map(|e| {
                let length = ranks[e.to as usize]
                    .checked_sub(ranks[e.from as usize])
                    .unwrap();
                assert!(length >= u64::from(e.span.max(1)), "{e:?} {ranks:?}");
                length * e.weight as u64
            })
            .sum()
    }

    #[test]
    fn simplex_can_move_a_tight_block_that_no_single_vertex_can_improve() {
        let arcs = [edge(0, 3, 4, 1), edge(1, 2, 1, 10), edge(2, 3, 1, 1)];
        let initial = run(4, &arcs, RankPolicy::TightenedLongestPath);
        assert_eq!(initial, [0, 0, 1, 4]);
        assert_eq!(
            initial,
            run(
                4,
                &arcs,
                RankPolicy::BoundedNetworkSimplex { max_pivots: 0 }
            )
        );
        let optimal = run(
            4,
            &arcs,
            RankPolicy::BoundedNetworkSimplex { max_pivots: 10 },
        );
        assert_eq!(optimal, [0, 2, 3, 4]);
        assert!(objective(&arcs, &optimal) < objective(&arcs, &initial));
    }

    #[test]
    fn negative_cut_exchanges_a_tight_tree_edge_for_the_minimum_slack_edge() {
        let arcs = [edge(0, 1, 1, 1), edge(0, 2, 3, 1), edge(1, 2, 1, 10)];
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let dag = Dag {
            arcs: &arcs,
            pred: Csr::new(3, arcs.iter().map(|e| e.to), &mut work).unwrap(),
            succ: Csr::new(3, arcs.iter().map(|e| e.from), &mut work).unwrap(),
        };
        let mut basis = Basis::new(3, 3, &mut work).unwrap();
        basis.tree.copy_from_slice(&[true, true, false]);
        let mut ranks = [0, 1, 3];
        let slope = [-2.0, -9.0, 11.0];
        assert!(basis.pivot(&dag, &mut ranks, &slope, &mut work).unwrap());
        assert_eq!(ranks, [0, 2, 3]);
        assert_eq!(basis.tree, [false, true, true]);
        assert!(!basis.pivot(&dag, &mut ranks, &slope, &mut work).unwrap());
    }

    #[test]
    fn fractional_weights_move_a_tight_block_across_two_maximum_spans() {
        let mut arcs = [
            edge(0, 1, u32::MAX, 1),
            edge(1, 4, u32::MAX, 1),
            edge(2, 3, 1, 1),
            edge(3, 4, 1, 1),
            edge(5, 6, 7, 1),
        ];
        for (arc, weight) in arcs.iter_mut().zip([0.03125, 0.25, 0.75, 0.125, 0.5]) {
            arc.weight = weight;
        }
        let ranks = run(
            7,
            &arcs,
            RankPolicy::BoundedNetworkSimplex { max_pivots: 8 },
        );
        let span = u64::from(u32::MAX);
        assert_eq!(ranks[4] - ranks[0], 2 * span);
        for arc in arcs {
            assert_eq!(
                ranks[arc.to as usize] - ranks[arc.from as usize],
                u64::from(arc.span)
            );
        }
    }

    // A connected tight-tree optimum has span at most (n-1) times the largest minimum length.
    // Translation lets the same enumeration cover disconnected graphs and isolated vertices.
    fn exhaustive(arcs: &[Link], r: &mut [u64], v: usize, ceiling: u64) -> u64 {
        if v == r.len() {
            return objective(arcs, r);
        }
        let lo = arcs
            .iter()
            .filter(|e| e.to as usize == v)
            .map(|e| r[e.from as usize] + u64::from(e.span.max(1)))
            .max()
            .unwrap_or(0);
        (lo..=ceiling)
            .map(|x| {
                r[v] = x;
                exhaustive(arcs, r, v + 1, ceiling)
            })
            .min()
            .unwrap_or(u64::MAX)
    }

    #[test]
    fn bounded_simplex_matches_exhaustive_integer_rankings_on_small_random_dags() {
        let mut state = 20261123_u32;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state
        };
        for n in 2..=5 {
            for _ in 0..60 {
                let mut arcs = Vec::new();
                for a in 0..n as u32 {
                    for b in a + 1..n as u32 {
                        if next() % 3 != 0 {
                            arcs.push(edge(a, b, next() % 3, 1 + next() % 9));
                        }
                        if next() % 9 == 0 {
                            arcs.push(edge(a, b, 1 + next() % 2, 1 + next() % 9));
                        }
                    }
                }
                let best = exhaustive(&arcs, &mut vec![0; n], 0, 2 * (n as u64 - 1));
                let tight = objective(&arcs, &run(n, &arcs, RankPolicy::TightenedLongestPath));
                for pivots in [1, 64] {
                    let rank = run(
                        n,
                        &arcs,
                        RankPolicy::BoundedNetworkSimplex { max_pivots: pivots },
                    );
                    let cost = objective(&arcs, &rank);
                    assert!(cost <= tight && cost >= best, "{arcs:?} {rank:?}");
                    if pivots == 64 {
                        assert_eq!(cost, best, "{arcs:?} {rank:?}");
                    }
                }
            }
        }
    }

    mod boundary_tests {
        use crate::flat::{self, BoundaryRank, Expanded, Kind, prepare_component, validate};
        use crate::work::Work;
        use crate::{
            CyclePolicy, Direction, EdgeSpec, Graph, NodeId, NodeSpec, NoopWorkControl, Options,
            OrderHint, PortSideHint, RankPolicy, Side, Size,
        };

        fn node(seq: u32) -> NodeSpec {
            NodeSpec::new(
                Size {
                    width: 80.,
                    height: 40.,
                },
                seq,
            )
        }

        fn port(seq: u32, rank: BoundaryRank, key: f64) -> NodeSpec {
            let mut port = NodeSpec::new(Size::default(), seq);
            port.solver.boundary = Some(rank);
            port.order_hint = Some(OrderHint {
                rank: 0,
                cross_key: key,
            });
            port
        }

        fn edge(from: usize, to: usize) -> EdgeSpec {
            EdgeSpec::new(NodeId(from as u32).into(), NodeId(to as u32).into())
        }

        #[test]
        fn true_ports_share_extreme_ranks_on_disconnected_islands_and_survive_both_fas_policies() {
            use BoundaryRank::{End, Start};
            let mut graph = Graph {
                nodes: vec![
                    node(0),
                    node(1),
                    node(2),
                    node(3),
                    port(4, Start, 0.),
                    port(5, Start, 1.),
                    port(6, End, 0.),
                    port(7, End, 1.),
                ],
                ..Graph::default()
            };
            graph.nodes[3].size = Size::default();
            let pairs = [
                (0, 1),
                (1, 2),
                (2, 0),
                (0, 4),
                (5, 3),
                (2, 6),
                (7, 3),
                (1, 1),
            ];
            graph.edges.extend(pairs.map(|(a, b)| edge(a, b)));
            for cycle_policy in [CyclePolicy::SccGreedyFas, CyclePolicy::SccDfs] {
                for rank_policy in [
                    RankPolicy::TightenedLongestPath,
                    RankPolicy::BoundedNetworkSimplex { max_pivots: 64 },
                ] {
                    let options = Options {
                        cycle_policy,
                        rank_policy,
                        ..Options::default()
                    };
                    let mut control = NoopWorkControl;
                    let mut work = Work::new(&mut control);
                    let components = validate::components(&graph, &options, &mut work).unwrap();
                    assert_eq!(components.len(), 1);
                    let mut g = Expanded::default();
                    let (orientation, _) =
                        prepare_component(&components[0], &graph, &options, &mut work, &mut g)
                            .unwrap();
                    assert_eq!(orientation.cyclic_sccs, 1);
                    let flips: Vec<_> = flat::rank_spans_with_constraints(
                        &graph.nodes,
                        &pairs,
                        &[],
                        &options,
                        &mut work,
                    )
                    .unwrap()
                    .into_iter()
                    .map(|span| span < 0)
                    .collect();
                    assert_eq!(&flips[..7], orientation.reversed);
                    assert_eq!(&flips[3..], [true, false, false, true, false]);
                    assert_eq!(g.layers[0], [4, 5]);
                    assert_eq!(g.layers.last().unwrap(), &[6, 7]);
                    assert_eq!(
                        &g.kind[3..8],
                        [
                            Kind::Node,
                            Kind::StartPort,
                            Kind::StartPort,
                            Kind::EndPort,
                            Kind::EndPort
                        ]
                    );
                    let last = g.rank[6];
                    assert!(g.rank[..4].iter().all(|&rank| rank > 0 && rank < last));
                    assert_eq!(g.rank[..4].iter().min(), Some(&1));
                    assert_eq!(g.rank[..4].iter().max(), Some(&(last - 1)));
                }
            }
        }

        #[test]
        fn boundary_normalization_preserves_large_minimum_spans_and_rejects_same_face_arcs() {
            let mut graph = Graph {
                nodes: vec![
                    port(0, BoundaryRank::Start, 0.),
                    node(1),
                    port(2, BoundaryRank::End, 0.),
                ],
                edges: vec![edge(1, 0), edge(2, 1), edge(2, 0)],
                ..Graph::default()
            };
            graph.edges[0].min_rank_span = u32::MAX;
            graph.edges[1].min_rank_span = u32::MAX;
            let options = Options::default();
            let mut control = NoopWorkControl;
            let mut work = Work::new(&mut control);
            let mut g = Expanded::default();
            let c = validate::components(&graph, &options, &mut work).unwrap();
            prepare_component(&c[0], &graph, &options, &mut work, &mut g).unwrap();
            let span = u64::from(u32::MAX);
            assert_eq!(g.logical_rank, [0, span, 2 * span]);
            graph.nodes[2].solver.boundary = Some(BoundaryRank::Start);
            assert!(matches!(
                flat::rank_spans_with_constraints(
                    &graph.nodes,
                    &[(2, 0)],
                    &[],
                    &options,
                    &mut work
                ),
                Err(crate::LayoutError::InvalidInput(_))
            ));
        }

        #[test]
        fn fixed_port_hints_and_lateral_pins_survive_crossing_reduction() {
            let mut graph = Graph::default();
            graph.nodes.extend((0..3).map(node));
            for id in 0..3 {
                graph.nodes[id].solver.pin = id as i8 - 1;
                graph
                    .nodes
                    .push(port(3 + id as u32, BoundaryRank::Start, -(id as f64)));
            }
            graph
                .nodes
                .extend((0..3).map(|i| port(i + 6, BoundaryRank::End, f64::from(i))));
            for id in 0..3 {
                graph.edges.extend([edge(3 + id, id), edge(id, 6 + id)]);
            }
            let options = Options::default();
            let mut control = NoopWorkControl;
            let mut work = Work::new(&mut control);
            let c = validate::components(&graph, &options, &mut work).unwrap();
            let mut g = Expanded::default();
            let (_, crossings) =
                prepare_component(&c[0], &graph, &options, &mut work, &mut g).unwrap();
            assert_eq!(crossings, 3);
            assert_eq!(g.layers, [vec![5, 4, 3], vec![0, 1, 2], vec![6, 7, 8]]);
            for node in &mut graph.nodes[3..6] {
                node.order_hint = None;
            }
            let c = validate::components(&graph, &options, &mut work).unwrap();
            let (_, crossings) =
                prepare_component(&c[0], &graph, &options, &mut work, &mut g).unwrap();
            assert_eq!(crossings, 0);
            assert_eq!(g.layers[0], [3, 4, 5]);
        }

        fn fan(direction: Direction) -> Graph {
            let mut graph = Graph {
                direction,
                nodes: vec![
                    node(0),
                    port(1, BoundaryRank::Start, 0.),
                    port(2, BoundaryRank::Start, 1.),
                    port(3, BoundaryRank::End, 0.),
                    port(4, BoundaryRank::End, 1.),
                ],
                edges: vec![edge(1, 0), edge(0, 2), edge(0, 3), edge(4, 0)],
                ..Graph::default()
            };
            let contact = |side, offset| PortSideHint::FixedOffset {
                side: flat::physical_side(direction, side),
                offset,
            };
            graph.edges[0].target_port = contact(Side::Top, -1.);
            graph.edges[1].source_port = contact(Side::Top, 1.);
            graph.edges[2].source_port = contact(Side::Bottom, -1.);
            graph.edges[3].target_port = contact(Side::Bottom, 1.);
            graph
        }

        #[test]
        fn aligned_boundary_routes_use_the_settled_attachment_and_port_gap_in_four_directions() {
            let mut options = Options::default();
            options.spacing.rank = 100.;
            options.spacing.port_sep = 13.;
            options.spacing.edge = 10.;
            for direction in [
                Direction::Down,
                Direction::Up,
                Direction::Right,
                Direction::Left,
            ] {
                let graph = fan(direction);
                let drawing = crate::layout(&graph, &options).unwrap();
                let horizontal = matches!(direction, Direction::Right | Direction::Left);
                let cross = |x, y| if horizontal { y } else { x };
                let center = drawing.nodes[0].center();
                let axis = cross(center.x, center.y);
                for (i, geometry) in drawing.edges.iter().enumerate() {
                    let at = axis + if i % 2 == 0 { -1. } else { 1. };
                    assert!(
                        geometry.points.iter().all(|p| cross(p.x, p.y) == at),
                        "{direction:?} {geometry:?}"
                    );
                    let a = geometry.points.first().unwrap();
                    let b = geometry.points.last().unwrap();
                    assert_eq!(
                        (a.x - b.x).abs() + (a.y - b.y).abs(),
                        options.spacing.port_sep
                    );
                    let p = drawing.nodes[i + 1].center();
                    assert_eq!(cross(p.x, p.y), at);
                    assert_eq!(geometry.reversed_for_ranking, i == 1 || i == 3);
                }
            }
        }

        #[test]
        fn a_boundary_row_with_reversed_attachments_keeps_its_complete_hint_order() {
            let mut graph = fan(Direction::Down);
            graph.edges[0].target_port = PortSideHint::FixedOffset {
                side: Side::Top,
                offset: 1.,
            };
            graph.edges[1].source_port = PortSideHint::FixedOffset {
                side: Side::Top,
                offset: -1.,
            };
            let options = Options::default();
            let drawing = crate::layout(&graph, &options).unwrap();
            assert!(drawing.nodes[2].x - drawing.nodes[1].x >= options.spacing.edge);
            let axis = drawing.nodes[0].center().x;
            assert_eq!(
                (drawing.nodes[3].x, drawing.nodes[4].x),
                (axis - 1., axis + 1.)
            );
        }

        #[test]
        fn free_attachments_slide_before_boundary_vertices_take_their_final_coordinates() {
            let mut graph = fan(Direction::Down);
            graph.nodes.truncate(3);
            graph.edges.truncate(2);
            graph.nodes[0].size.width = 160.;
            graph.nodes[0].port_span = Some(120.);
            graph.edges[0].target_port = PortSideHint::Auto;
            graph.edges[1].source_port = PortSideHint::Auto;
            let options = Options::default();
            let mut control = NoopWorkControl;
            let mut work = Work::new(&mut control);
            let components = validate::components(&graph, &options, &mut work).unwrap();
            let c = &components[0];
            let mut g = Expanded::default();
            let (o, _) = prepare_component(c, &graph, &options, &mut work, &mut g).unwrap();
            let mut x =
                flat::position::assign(&mut g, c, Some(&o), &graph, &options, &mut work).unwrap();
            assert_eq!(g.target_offset, [-8., 8.]);
            x.copy_from_slice(&[0., -100., 100.]);
            flat::refine::refine(&mut g, c, &o, &graph, &options, &mut x, &mut work).unwrap();
            assert_eq!(g.target_offset, [-20., 20.]);
            assert_eq!(x, [0., -20., 20.]);
            assert!(g.keep.iter().all(|keep| *keep));
        }
    }
}
