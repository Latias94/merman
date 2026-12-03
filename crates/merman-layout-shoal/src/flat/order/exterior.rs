use super::{Face, Fenwick, Order, Ports, crossings, snapshot};
use crate::flat::{Component, Expanded, Kind, acyclic::Orientation, to_canonical_port};
use crate::work::{LayoutResult, Work, filled, reserved};
use crate::{Graph, PortSideHint, Side, WorkError};

// Exact crossing rechecks stay out of the large or heavily expanded paths.
const MAX_EDGES: usize = 96;
const MAX_VERTICES: usize = 256;

#[derive(Debug)]
pub(in crate::flat) struct ExteriorLane {
    pub(in crate::flat) edge: usize,
    pub(in crate::flat) right: bool,
}

/// For a chain of compound boxes, the stitched contacts already define the corridor order.
/// Give returning edges a continuous exterior column before ordering the caption ranks.
fn compound_returns(
    g: &mut Expanded,
    orientation: &Orientation,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    let mut candidates = Vec::new();
    for (edge, &reversed) in orientation.reversed.iter().enumerate() {
        work.visit(1)?;
        if !reversed {
            continue;
        }
        let chain = &g.chains[edge];
        if chain.len() < 3 {
            continue;
        }
        let (first, last) = ranks(g, edge);
        work.visit(last - first)?;
        if !g.layers[first + 1..last].iter().any(|row| {
            row.first()
                .is_some_and(|&v| g.kind[v as usize] == Kind::Node)
        }) {
            continue;
        }
        let start = g.pred.at(chain[1])[0] as usize;
        let end = g.succ.at(chain[chain.len() - 2])[0] as usize;
        let start = g.source_offset[start] / g.width[chain[0] as usize].max(1.0);
        let end = g.target_offset[end] / g.width[chain[chain.len() - 1] as usize].max(1.0);
        crate::work::push(&mut candidates, (edge, start.midpoint(end)))?;
    }
    if candidates.is_empty() {
        return Ok(());
    }
    work.charge_sort(candidates.len())?;
    candidates.sort_unstable_by(|&(a, first), &(b, second)| {
        g.chains[b]
            .len()
            .cmp(&g.chains[a].len())
            .then_with(|| second.abs().total_cmp(&first.abs()))
            .then(a.cmp(&b))
    });
    g.exterior_lanes
        .try_reserve_exact(candidates.len())
        .map_err(|_| crate::LayoutError::AllocationLimit)?;
    g.exterior_lanes
        .extend(candidates.into_iter().map(|(edge, bias)| ExteriorLane {
            edge,
            right: bias > 0.0,
        }));
    Ok(())
}

pub(in crate::flat) fn compound_corridors(
    g: &mut Expanded,
    c: &Component,
    orientation: &Orientation,
    graph: &Graph,
    work: &mut Work<'_>,
) -> LayoutResult<Option<u64>> {
    if !c.group_proxies || c.boundaries || c.pinned || !c.loops.is_empty() {
        return Ok(None);
    }
    work.visit(c.nodes.len() + g.rank.len() + g.direct.len() + c.links.len())?;
    if g.direct.contains(&true)
        || !c.nodes.iter().all(|node| node.solver.group_proxy)
        || !g.layers.iter().all(|rank| rank.iter().filter(|&&v| g.kind[v as usize] == Kind::Node).count() <= 1)
        || !c.links.iter().zip(&orientation.reversed).all(|(link, &reversed)| {
            let edge = graph.edges[link.edge as usize];
            let mut ports = [edge.source_port, edge.target_port];
            if reversed {
                ports.swap(0, 1);
            }
            ports.into_iter().zip([Side::Bottom, Side::Top]).all(|(port, side)| {
                matches!(to_canonical_port(graph.direction, port), PortSideHint::FixedOffset { side: actual, .. } if actual == side)
            })
        })
    {
        return Ok(None);
    }
    compound_returns(g, orientation, work)?;
    work.charge(g.rank.len())?;
    let mut lanes = filled(g.rank.len(), 0i64)?;
    for (slot, lane) in g.exterior_lanes.iter().enumerate() {
        let bias = i64::try_from(g.exterior_lanes.len() - slot)
            .map_err(|_| WorkError::ArithmeticOverflow)?;
        let chain = &g.chains[lane.edge];
        work.visit(chain.len())?;
        for &v in &chain[1..chain.len() - 1] {
            lanes[v as usize] = if lane.right { bias } else { -bias };
        }
    }
    for chain in &g.chains {
        work.visit(1)?;
        if chain.len() == 2 || lanes[chain[1] as usize] != 0 {
            continue;
        }
        // Expanded rows list any real vertex before the dummy and label vertices.
        if chain.len() != 3
            || g.layers[g.rank[chain[1] as usize] as usize]
                .first()
                .is_some_and(|&v| g.kind[v as usize] == Kind::Node)
        {
            g.exterior_lanes.clear();
            return Ok(None);
        }
    }
    work.charge(g.rank.len())?;
    let mut keys = filled(g.rank.len(), [0.0; 2])?;
    for (id, key) in keys.iter_mut().enumerate().skip(c.nodes.len()) {
        if lanes[id] == 0 {
            let start = g.pred.at(id as u32)[0] as usize;
            let finish = g.succ.at(id as u32)[0] as usize;
            *key = [g.source_offset[start], g.target_offset[finish]];
        }
    }
    // A parallel bundle can incur a crossing only if its two contact orders disagree.
    // Following either end attains that lower bound; the other end orders ties.
    for row in &mut g.layers {
        work.charge_sort(row.len())?;
        row.sort_unstable_by(|&a, &b| {
            let (a, b) = (a as usize, b as usize);
            lanes[a]
                .cmp(&lanes[b])
                .then(super::numeric_cmp(keys[a][0], keys[b][0]))
                .then(super::numeric_cmp(keys[a][1], keys[b][1]))
                .then(a.cmp(&b))
        });
        work.check()?;
    }
    let ports = Ports {
        source: Face::new(g, false, work)?,
        target: Face::new(g, true, work)?,
    };
    let order = Order::from_rows(g, &ports, work)?;
    crossings(&order, &ports, &mut Fenwick::default(), work).map(Some)
}

pub(in crate::flat) fn reserve_exterior_lanes(
    g: &mut Expanded,
    c: &Component,
    orientation: &Orientation,
    base: u64,
    caption_retry: Option<&mut Option<super::CaptionOrder>>,
    work: &mut Work<'_>,
) -> LayoutResult<u64> {
    if c.links.len() > MAX_EDGES || g.rank.len() > MAX_VERTICES || c.links.len() < c.nodes.len() {
        return Ok(base);
    }
    let Some((order, lanes, count)) = order_lanes(g, c, orientation, base, work)? else {
        return Ok(base);
    };
    // A caption tier can be inserted into the ordinary strand order. Exterior
    // lanes must be reassigned after insertion because their spans can change.
    if let Some(retry) = caption_retry {
        *retry = super::CaptionOrder::capture(g, c.nodes.len(), base, work)?;
    }
    work.charge(order.ids.len())?;
    for (rank, row) in g.layers.iter_mut().enumerate() {
        row.copy_from_slice(&order.ids[order.range(rank)]);
    }
    g.exterior_lanes = lanes;
    Ok(count)
}

/// A forward edge is a bypass only if its target is reachable by a different forward path.
struct BypassTargets {
    words: usize,
    rows: Vec<u64>,
}

impl BypassTargets {
    fn contains(&self, from: u32, to: u32) -> bool {
        let to = to as usize;
        self.rows[from as usize * self.words + to / 64] & (1 << (to % 64)) != 0
    }
}

fn bypass_targets(
    c: &Component,
    orientation: &Orientation,
    work: &mut Work<'_>,
) -> LayoutResult<BypassTargets> {
    // The caller bounds the entire expanded graph, including its real vertices.
    let nodes = c.nodes.len();
    let words = nodes.div_ceil(64);
    let len = nodes * words;
    work.charge(len * 3)?;
    let mut successors = filled(len, 0u64)?;
    work.visit(c.links.len())?;
    for (link, &reversed) in c.links.iter().zip(&orientation.reversed) {
        if !reversed {
            let to = link.to as usize;
            successors[link.from as usize * words + to / 64] |= 1 << (to % 64);
        }
    }
    let mut reachable = reserved(len)?;
    reachable.extend_from_slice(&successors);
    let mut bypass = filled(len, 0u64)?;
    for &node in orientation.topo.iter().rev() {
        let first = node as usize * words;
        work.visit(words * 2)?;
        for (word, &peers) in successors[first..first + words].iter().enumerate() {
            let mut peers = peers;
            while peers != 0 {
                let peer = word * 64 + peers.trailing_zeros() as usize;
                peers &= peers - 1;
                work.visit(words)?;
                for (at, from) in bypass[first..first + words]
                    .iter_mut()
                    .zip(&reachable[peer * words..][..words])
                {
                    *at |= *from;
                }
            }
        }
        for (at, from) in reachable[first..first + words]
            .iter_mut()
            .zip(&bypass[first..first + words])
        {
            *at |= *from;
        }
    }
    Ok(BypassTargets {
        words,
        rows: bypass,
    })
}

fn order_lanes(
    g: &Expanded,
    c: &Component,
    orientation: &Orientation,
    mut count: u64,
    work: &mut Work<'_>,
) -> LayoutResult<Option<(Order, Vec<ExteriorLane>, u64)>> {
    work.charge(g.chains.len() + g.layers.len() + 1)?;
    let mut occupied = reserved(g.layers.len() + 1)?;
    occupied.push(0);
    for row in &g.layers {
        work.visit(row.len() + 1)?;
        let node = row.iter().any(|&v| g.kind[v as usize] == Kind::Node);
        occupied.push(occupied.last().unwrap() + usize::from(node));
    }
    let mut candidates = reserved(g.chains.len())?;
    let mut bypass = None;
    for (edge, chain) in g.chains.iter().enumerate() {
        work.visit(1)?;
        if g.direct[edge] || chain.len() < 3 {
            continue;
        }
        // Adjacent edges with a label or a lens already have a separate lane in that gap.
        let (first, last) = ranks(g, edge);
        let spanned = occupied[last] - occupied[first + 1];
        let reversed = orientation.reversed[edge];
        if !reversed {
            if spanned < 2 {
                continue;
            }
            if bypass.is_none() {
                bypass = Some(bypass_targets(c, orientation, work)?);
            }
            let link = c.links[edge];
            if !bypass.as_ref().unwrap().contains(link.from, link.to) {
                continue;
            }
        } else if spanned == 0 {
            continue;
        }
        candidates.push(edge);
    }
    if candidates.is_empty() {
        return Ok(None);
    }
    work.sort(&mut candidates, |&a, &b| {
        let ends = |edge: usize| {
            let chain = &g.chains[edge];
            (chain[0], *chain.last().unwrap())
        };
        orientation.reversed[b]
            .cmp(&orientation.reversed[a])
            .then(g.chains[b].len().cmp(&g.chains[a].len()))
            .then(ends(a).cmp(&ends(b)))
            .then(a.cmp(&b))
    })?;

    let ports = Ports {
        source: Face::new(g, false, work)?,
        target: Face::new(g, true, work)?,
    };
    let mut order = Order::from_rows(g, &ports, work)?;
    let mut accepted = snapshot(&order.ids, work)?;
    let mut trial = snapshot(&order.ids, work)?;
    work.charge(candidates.len())?;
    let mut lanes: Vec<ExteriorLane> = reserved(candidates.len())?;
    work.charge(order.ranks())?;
    let mut reservations = filled(order.ranks(), [0usize; 2])?;
    let mixed =
        orientation.reversed[candidates[0]] && !orientation.reversed[*candidates.last().unwrap()];
    let linear_feedback =
        candidates.len() <= 8 || candidates.len().saturating_mul(candidates.len()) <= order.ranks();
    let mut feedback = (mixed && !linear_feedback)
        .then(|| OverlapCounts::new(order.ranks(), work))
        .transpose()?;
    for edge in candidates {
        let chain = &g.chains[edge];
        let position = |id: u32| {
            let row = &g.layers[g.rank[id as usize] as usize];
            if row.len() == 1 {
                0.5
            } else {
                order.place[id as usize].pos as f64 / (row.len() - 1) as f64
            }
        };
        let end_bias = (position(chain[0]) + position(*chain.last().unwrap())) * 0.5;
        let bends = &chain[1..chain.len() - 1];
        work.visit(bends.len())?;
        let bend_bias = bends.iter().map(|&v| position(v)).sum::<f64>() / bends.len() as f64;
        let mut right = end_bias + bend_bias >= 1.0;
        let (first, last) = ranks(g, edge);
        let rows = first + 1..last;
        let bends_range = order.start[rows.start]..order.start[rows.end];
        if mixed && !orientation.reversed[edge] {
            let [left, right_count] = if let Some(index) = &feedback {
                index.overlaps(first, last, work)?
            } else {
                let mut counts = [0; 2];
                for lane in &lanes {
                    work.visit(1)?;
                    if !orientation.reversed[lane.edge] {
                        break;
                    }
                    let (lane_first, lane_last) = ranks(g, lane.edge);
                    if lane_first < last && first < lane_last {
                        counts[usize::from(lane.right)] += 1;
                    }
                }
                counts
            };
            if left != right_count {
                right = right_count < left;
            }
        }
        let mut best = None;
        for (attempt, side) in [right, !right].into_iter().enumerate() {
            // Already accepted exterior lanes form contiguous prefixes and suffixes.
            // Insert the new lane on the inside of these reserved slots.
            let trial_count = place_lane(
                g,
                &mut order,
                &ports,
                bends,
                (&reservations, side),
                count,
                work,
            )?;
            if trial_count <= count && best.is_none_or(|(score, _)| trial_count < score) {
                best = Some((trial_count, side));
                work.visit(bends_range.len())?;
                trial[bends_range.clone()].copy_from_slice(&order.ids[bends_range.clone()]);
            }
            if trial_count == 0 {
                break;
            }
            if attempt == 0 {
                order.restore_rows(&accepted, rows.clone(), &ports, work)?;
            }
        }
        if let Some((trial_count, right)) = best {
            count = trial_count;
            work.visit(bends_range.len())?;
            accepted[bends_range.clone()].copy_from_slice(&trial[bends_range]);
            work.visit(rows.len())?;
            for reserved in &mut reservations[rows.clone()] {
                reserved[usize::from(right)] += 1;
            }
            if orientation.reversed[edge]
                && let Some(index) = &mut feedback
            {
                index.insert(first, last, usize::from(right), work)?;
            }
            lanes.push(ExteriorLane { edge, right });
        }
        order.restore_rows(&accepted, rows, &ports, work)?;
    }
    Ok((!lanes.is_empty()).then_some((order, lanes, count)))
}

struct OverlapCounts(Vec<[[usize; 2]; 2]>);

impl OverlapCounts {
    fn new(ranks: usize, work: &mut Work<'_>) -> LayoutResult<Self> {
        work.charge(ranks)?;
        Ok(Self(filled(ranks, [[0; 2]; 2])?))
    }

    fn insert(
        &mut self,
        first: usize,
        last: usize,
        side: usize,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        for (endpoint, mut rank) in [first, last].into_iter().enumerate() {
            while rank < self.0.len() {
                work.visit(1)?;
                self.0[rank][endpoint][side] += 1;
                rank |= rank + 1;
            }
        }
        Ok(())
    }

    fn overlaps(&self, first: usize, last: usize, work: &mut Work<'_>) -> LayoutResult<[usize; 2]> {
        let mut counts = [[0; 2]; 2];
        for (endpoint, mut end) in [last, first + 1].into_iter().enumerate() {
            while end > 0 {
                work.visit(1)?;
                let [left, right] = self.0[end - 1][endpoint];
                counts[endpoint][0] += left;
                counts[endpoint][1] += right;
                end &= end - 1;
            }
        }
        let [[left_starts, right_starts], [left_ends, right_ends]] = counts;
        Ok([left_starts - left_ends, right_starts - right_ends])
    }
}

fn ranks(g: &Expanded, edge: usize) -> (usize, usize) {
    let chain = &g.chains[edge];
    (
        g.rank[chain[0] as usize] as usize,
        g.rank[*chain.last().unwrap() as usize] as usize,
    )
}

fn place_lane(
    g: &Expanded,
    order: &mut Order,
    ports: &Ports<'_>,
    bends: &[u32],
    (reservations, right): (&[[usize; 2]], bool),
    mut crossings: u64,
    work: &mut Work<'_>,
) -> LayoutResult<u64> {
    for &v in bends {
        let rank = g.rank[v as usize] as usize;
        let range = order.range(rank);
        work.visit(1)?;
        let reserved = reservations[rank][usize::from(right)];
        let at = order.place[v as usize].pos;
        let target = if right {
            range.len() - 1 - reserved
        } else {
            reserved
        };
        let moving_right = at < target;
        for offset in 0..at.abs_diff(target) {
            work.visit(1)?;
            let slot = range.start
                + if moving_right {
                    at + offset
                } else {
                    at - offset - 1
                };
            let peer = order.ids[slot + usize::from(moving_right)];
            // The moving vertex is an edge waypoint, with one segment on either face.
            // Swapping adjacent vertices changes only the crossings between their
            // incidences, even if the neighboring rank was moved earlier in the trial.
            for (incoming, face, opposite) in [
                (true, &ports.target, &ports.source),
                (false, &ports.source, &ports.target),
            ] {
                let own = face.at(v);
                debug_assert!(own.len() <= 1);
                let [own] = own else { continue };
                let others = face.at(peer);
                work.visit(others.len())?;
                let key = |edge: usize| {
                    let position = order.place[face.peer[edge] as usize];
                    let first = if incoming {
                        position.source
                    } else {
                        position.target
                    };
                    first + opposite.local[edge] as usize
                };
                let own = key(*own);
                let mut removed = 0;
                let mut added = 0;
                for &edge in others {
                    let other = key(edge);
                    let (before, after) = if moving_right {
                        (own, other)
                    } else {
                        (other, own)
                    };
                    removed += u64::from(before > after);
                    added += u64::from(before < after);
                }
                crossings = crossings - removed + added;
            }
            order.swap(slot, ports);
        }
    }
    Ok(crossings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flat::{prepare_component, validate};
    use crate::{EdgeSpec, NodeId, NodeSpec, NoopWorkControl, Options, Size};

    #[test]
    fn moving_an_exterior_strand_matches_a_full_crossing_recount() {
        let graph = Graph {
            nodes: (0..6)
                .map(|i| {
                    NodeSpec::new(
                        Size {
                            width: 32.,
                            height: 24.,
                        },
                        i,
                    )
                })
                .collect(),
            edges: [
                (0, 1),
                (1, 2),
                (2, 3),
                (3, 4),
                (4, 5),
                (0, 5),
                (0, 4),
                (1, 4),
                (2, 5),
                (5, 0),
                (4, 1),
            ]
            .into_iter()
            .map(|(a, b)| EdgeSpec::new(NodeId(a).into(), NodeId(b).into()))
            .collect(),
            ..Graph::default()
        };
        let options = Options::default();
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let components = validate::components(&graph, &options, &mut work).unwrap();
        let mut g = Expanded::default();
        crate::flat::expand_component(&components[0], &graph, &options, &mut work, &mut g).unwrap();
        let ports = Ports {
            source: Face::new(&g, false, &mut work).unwrap(),
            target: Face::new(&g, true, &mut work).unwrap(),
        };
        let mut order = Order::from_rows(&g, &ports, &mut work).unwrap();
        let mut tree = Fenwick::default();
        let mut count = crossings(&order, &ports, &mut tree, &mut work).unwrap();
        let reservations = vec![[0; 2]; order.ranks()];
        for chain in g.chains.iter().filter(|chain| chain.len() > 2) {
            for side in [true, false] {
                count = place_lane(
                    &g,
                    &mut order,
                    &ports,
                    &chain[1..chain.len() - 1],
                    (&reservations, side),
                    count,
                    &mut work,
                )
                .unwrap();
                assert_eq!(
                    count,
                    crossings(&order, &ports, &mut tree, &mut work).unwrap()
                );
            }
        }
    }

    #[test]
    fn feedback_columns_survive_both_old_and_machine_word_size_boundaries() {
        for count in [48, 49, 64, 65] {
            let mut graph = Graph::default();
            for ordinal in 0..count {
                graph.nodes.push(NodeSpec::new(
                    Size {
                        width: 36.,
                        height: 24.,
                    },
                    ordinal,
                ));
            }
            let edge = |from, to| EdgeSpec::new(NodeId(from).into(), NodeId(to).into());
            graph
                .edges
                .extend((0..count - 1).map(|from| edge(from, from + 1)));
            graph.edges.extend([edge(count - 1, 0), edge(0, count - 1)]);
            let options = Options::default();
            let mut control = NoopWorkControl;
            let mut work = Work::new(&mut control);
            let components = validate::components(&graph, &options, &mut work).unwrap();
            let mut expanded = Expanded::default();
            let (orientation, _) =
                prepare_component(&components[0], &graph, &options, &mut work, &mut expanded)
                    .unwrap();
            let feedback = count as usize - 1;
            assert!(orientation.reversed[feedback]);
            assert!(
                expanded
                    .exterior_lanes
                    .iter()
                    .any(|lane| lane.edge == feedback),
                "{count} nodes"
            );
            assert!(
                bypass_targets(&components[0], &orientation, &mut work)
                    .unwrap()
                    .contains(0, count - 1)
            );
        }
    }
}
