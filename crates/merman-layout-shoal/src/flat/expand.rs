//! Build the proper layered graph over occupied ranks. Numeric gaps stay in `logical_rank`.

use super::acyclic::Orientation;
use super::{
    BoundaryRank, Component, Expanded, Kind, Link, canonical_size, label_place, rank,
    to_canonical_port,
};
use crate::scratch::clear_reserve;
use crate::work::{LayoutResult, Work, filled, push, reserved};
use crate::{
    Direction, EdgeSpec, Graph, LayoutError, NodeSpec, Options, PortSideHint, Side, Size, WorkError,
};
use std::borrow::Cow;

struct ProxyPorts<'a> {
    nodes: &'a [NodeSpec],
    reversed: &'a [bool],
    clearance: f64,
}

impl ProxyPorts<'_> {
    fn separated(
        self,
        arcs: &[Link],
        ranks: &[u64],
        graph: &Graph,
        work: &mut Work<'_>,
    ) -> LayoutResult<Vec<(u32, u32)>> {
        let mut lanes = Vec::new();
        for (i, arc) in arcs.iter().enumerate() {
            work.visit(1)?;
            let (from, to) = (arc.from as usize, arc.to as usize);
            if (!self.nodes[from].solver.group_proxy && !self.nodes[to].solver.group_proxy)
                || ranks[to].checked_sub(ranks[from]) != Some(1)
            {
                continue;
            }
            let spec = graph
                .edges
                .get(arc.edge as usize)
                .ok_or(LayoutError::InvalidInput("invalid global edge occurrence"))?;
            let ports = proxy_contacts(spec, self.reversed[i], graph.direction);
            push(&mut lanes, ((arc.from, arc.to), ports))?;
        }
        work.charge_sort(lanes.len())?;
        lanes.sort_unstable_by(|(pa, a), (pb, b)| {
            let src = |p: &Option<[(f64, f64); 2]>| p.map_or(f64::NEG_INFINITY, |p| p[0].0);
            pa.cmp(pb).then_with(|| src(a).total_cmp(&src(b)))
        });
        let mut separated = Vec::new();
        for bundle in lanes.chunk_by(|a, b| a.0 == b.0) {
            work.visit(bundle.len())?;
            if bundle.len() >= 2
                && bundle.windows(2).all(|pair| {
                    let (Some(left), Some(right)) = (pair[0].1, pair[1].1) else {
                        return false;
                    };
                    left.into_iter()
                        .zip(right)
                        .all(|((a_off, a_half), (b_off, b_half))| {
                            b_off > a_off && b_off - a_off >= a_half + self.clearance + b_half
                        })
                })
            {
                push(&mut separated, bundle[0].0)?;
            }
        }
        Ok(separated)
    }
}

fn proxy_contacts(
    edge: &EdgeSpec,
    reversed: bool,
    direction: Direction,
) -> Option<[(f64, f64); 2]> {
    if edge.label.is_some() || edge.start_label.is_some() || edge.end_label.is_some() {
        return None;
    }
    let mut ends = [
        (edge.source_port, edge.start_marker.width * 0.5),
        (edge.target_port, edge.end_marker.width * 0.5),
    ];
    if reversed {
        ends.swap(0, 1);
    }
    let fixed = |(port, half), face| match to_canonical_port(direction, port) {
        PortSideHint::FixedOffset { side, offset } if side == face => Some((offset, half)),
        _ => None,
    };
    Some([fixed(ends[0], Side::Bottom)?, fixed(ends[1], Side::Top)?])
}

fn add(a: usize, b: usize) -> LayoutResult<usize> {
    a.checked_add(b).ok_or(WorkError::ArithmeticOverflow.into())
}

fn count(value: usize) -> LayoutResult<u32> {
    u32::try_from(value).map_err(|_| WorkError::ArithmeticOverflow.into())
}

fn rows<T: Default>(vec: &mut Vec<T>, len: usize) -> LayoutResult<()> {
    vec.truncate(len);
    vec.try_reserve_exact(len - vec.len())
        .map_err(|_| LayoutError::AllocationLimit)?;
    vec.resize_with(len, T::default);
    Ok(())
}

pub(super) fn oriented<'a>(
    links: Cow<'a, [Link]>,
    rev: &[bool],
    work: &mut Work<'_>,
) -> LayoutResult<Cow<'a, [Link]>> {
    work.charge(links.len())?;
    if !rev.contains(&true) {
        return Ok(links);
    }
    let arcs = match links {
        Cow::Borrowed(links) => {
            let mut arcs = reserved(links.len())?;
            for (&link, &back) in links.iter().zip(rev) {
                work.visit(1)?;
                arcs.push(if back { link.flipped() } else { link });
            }
            arcs
        }
        Cow::Owned(mut arcs) => {
            for (arc, &back) in arcs.iter_mut().zip(rev) {
                work.visit(1)?;
                if back {
                    *arc = arc.flipped();
                }
            }
            arcs
        }
    };
    Ok(Cow::Owned(arcs))
}

pub(super) struct Ranking<'a> {
    pub(super) orientation: Orientation,
    pub(super) arcs: Cow<'a, [Link]>,
    pub(super) raw: Vec<u64>,
}

impl<'a> Ranking<'a> {
    pub(super) fn new(
        c: &'a Component,
        options: &Options,
        work: &mut Work<'_>,
    ) -> LayoutResult<Self> {
        let links = if c.constraints.is_empty() {
            Cow::Borrowed(c.links.as_slice())
        } else {
            let len = add(c.links.len(), c.constraints.len())?;
            work.charge(len)?;
            let mut links = reserved(len)?;
            links.extend_from_slice(&c.links);
            // Constraint declarations follow physical occurrences in cycle tie-breaking.
            let first = c.links.last().map_or(0, |link| link.edge + 1);
            for (i, &constraint) in c.constraints.iter().enumerate() {
                work.visit(1)?;
                links.push(constraint.rank_link(first + i as u32));
            }
            Cow::Owned(links)
        };
        let orientation = rank::orient(&c.nodes, &links, c.boundaries, options, work)?;
        Self::assign(c, links, orientation, options, work)
    }

    fn assign(
        c: &Component,
        links: Cow<'a, [Link]>,
        mut orientation: Orientation,
        options: &Options,
        work: &mut Work<'_>,
    ) -> LayoutResult<Self> {
        let n = c.nodes.len();
        count(n)?;
        count(links.len())?;
        if orientation.topo.len() != n || orientation.reversed.len() != links.len() {
            return Err(LayoutError::InvalidInput("incomplete edge orientation"));
        }
        let arcs = oriented(links, &orientation.reversed, work)?;
        let raw = rank::assign(
            n,
            &arcs,
            &orientation.topo,
            options.rank_policy,
            Some(c.nodes.as_slice()),
            c.boundaries,
            work,
        )?;
        orientation.reversed.truncate(c.links.len());
        Ok(Self {
            orientation,
            arcs,
            raw,
        })
    }
}

/// Insert one shared obstacle tier only in a gap between consecutive occupied node ranks.
/// An existing empty logical slot can host it without changing any distance downstream.
fn sublayers(
    raw: &[u64],
    arcs: &[Link],
    graph: &Graph,
    proxies: Option<ProxyPorts<'_>>,
    (inline, deferred): (Option<label_place::GapPolicy<'_>>, &[bool]),
    g: &mut Expanded,
    work: &mut Work<'_>,
) -> LayoutResult<Vec<u32>> {
    let n = raw.len();
    work.charge(n.checked_mul(3).ok_or(WorkError::ArithmeticOverflow)?)?;
    let order = &mut g.rank_order;
    order.clear();
    if raw.is_sorted() {
        // Equal ranks already have ascending vertex indices. Preserve sort admission.
        work.charge_sort(n)?;
        if n > 1 {
            work.check()?;
        }
    } else {
        clear_reserve(order, n)?;
        order.extend(0..n);
        work.sort(order, |&a, &b| raw[a].cmp(&raw[b]).then(a.cmp(&b)))?;
    }
    let mut occupied = std::mem::take(&mut g.occupied);
    clear_reserve(&mut occupied, n)?;
    clear_reserve(&mut g.rank, n)?;
    g.rank.resize(n, 0);
    for i in 0..n {
        let v = order.get(i).copied().unwrap_or(i);
        work.visit(1)?;
        if occupied.last() != Some(&raw[v]) {
            occupied.push(raw[v]);
        }
        g.rank[v] = count(occupied.len() - 1)?;
    }
    g.separated_proxies = match proxies {
        Some(proxies) => proxies.separated(arcs, raw, graph, work)?,
        None => Vec::new(),
    };
    work.charge(add(occupied.len(), arcs.len())?)?;
    let mut split = std::mem::take(&mut g.split_ranks);
    clear_reserve(&mut split, occupied.len())?;
    split.resize(occupied.len(), false);
    let mut label_counts = Vec::new();
    if let Some(policy) = &inline
        && !policy.restored.is_empty()
    {
        work.charge(occupied.len())?;
        label_counts = filled(occupied.len(), 0_u8)?;
        for &rank in policy.restored {
            work.visit(1)?;
            // A long edge's fallback can use an existing rank. Only a short edge
            // needs to insert a tier when inline placement in this gap fails.
            label_counts[rank as usize] = label_place::MAX_LABELS_IN_GAP;
        }
    }
    let busy = if let Some(policy) = &inline
        && graph.direction.axis() == crate::Axis::Horizontal
        && policy.reversed.contains(&true)
    {
        // A caption shares an already occupied channel when a feedback run and another
        // through edge both span the gap. Reserve a label tier before ordering that channel.
        work.charge(occupied.len())?;
        let mut changes = filled(occupied.len(), [0i64; 2])?;
        for (index, edge) in arcs.iter().enumerate() {
            work.visit(1)?;
            let [a, b] = [edge.from, edge.to].map(|v| g.rank[v as usize] as usize);
            if b > a + 1 && !is_deferred(deferred, edge.edge) {
                let kind = usize::from(policy.reversed[index]);
                changes[a][kind] += 1;
                changes[b][kind] -= 1;
            }
        }
        work.charge(changes.len())?;
        let mut running = [0; 2];
        let mut busy = reserved(changes.len())?;
        for [forward, back] in changes {
            running[0] += forward;
            running[1] += back;
            busy.push(running[1] > 0 && running[0] + running[1] > 1);
        }
        busy
    } else {
        Vec::new()
    };
    g.inline_labels.clear();
    g.has_parallel_links = false;
    g.has_local_parallel_links = false;
    let repeated_edge = if arcs.len() >= 2 {
        work.charge(n)?;
        let mut first = filled(n, u32::MAX)?;
        let mut need_multi = false;
        let mut repeated = Vec::new();
        for (index, edge) in arcs.iter().enumerate() {
            work.visit(1)?;
            if is_deferred(deferred, edge.edge) {
                continue;
            }
            let slot = &mut first[edge.from as usize];
            if *slot == u32::MAX {
                *slot = edge.to;
            } else if *slot == edge.to {
                if repeated.is_empty() {
                    work.charge(arcs.len())?;
                    repeated = filled(arcs.len(), false)?;
                }
                repeated[index] = true;
            } else {
                need_multi = true;
            }
        }
        if need_multi {
            let count = add(n, 1)?;
            work.charge(count)?;
            let mut start = filled(count, 0u32)?;
            for edge in arcs {
                work.visit(1)?;
                if !is_deferred(deferred, edge.edge) {
                    start[edge.from as usize + 1] += 1;
                }
            }
            for i in 1..count {
                work.visit(1)?;
                start[i] += start[i - 1];
            }
            work.charge(start[n] as usize)?;
            let mut entries = filled(start[n] as usize, 0u32)?;
            for (index, edge) in arcs.iter().enumerate() {
                work.visit(1)?;
                if !is_deferred(deferred, edge.edge) {
                    let cursor = &mut start[edge.from as usize];
                    entries[*cursor as usize] = index as u32;
                    *cursor += 1;
                }
            }
            start.copy_within(..n, 1);
            start[0] = 0;
            // Reuse `first` as a per-source timestamp table for O(n + m) duplicate detection.
            work.visit(n)?;
            first.fill(u32::MAX);
            for u in 0..n {
                work.visit(1)?;
                let slice = &entries[start[u] as usize..start[u + 1] as usize];
                if slice.len() < 2 {
                    continue;
                }
                let stamp = u as u32;
                for &idx in slice {
                    work.visit(1)?;
                    let to = arcs[idx as usize].to as usize;
                    if first[to] == stamp {
                        if repeated.is_empty() {
                            work.charge(arcs.len())?;
                            repeated = filled(arcs.len(), false)?;
                        }
                        repeated[idx as usize] = true;
                    } else {
                        first[to] = stamp;
                    }
                }
            }
        }
        repeated
    } else {
        Vec::new()
    };
    for (index, edge) in arcs.iter().enumerate() {
        work.visit(1)?;
        if is_deferred(deferred, edge.edge) {
            continue;
        }
        let spec = graph
            .edges
            .get(edge.edge as usize)
            .ok_or(LayoutError::InvalidInput("invalid global edge occurrence"))?;
        let (a, b) = (g.rank[edge.from as usize], g.rank[edge.to as usize]);
        if b <= a {
            return Err(LayoutError::InvalidInput("edge opposes its ranking order"));
        }
        let adjacent = b - a == 1;
        let gap = (a + (b - a - 1) / 2) as usize;
        let ends = (edge.from, edge.to);
        let repeated = repeated_edge.get(index).copied().unwrap_or(false);
        g.has_parallel_links |= repeated;
        if repeated
            && !g.has_local_parallel_links
            && let (crate::Endpoint::Node(source), crate::Endpoint::Node(target)) =
                (spec.source, spec.target)
        {
            g.has_local_parallel_links = graph.nodes[source.0 as usize].allows_local_routing()
                && graph.nodes[target.0 as usize].allows_local_routing();
        }
        if let Some(size) = spec.label {
            if split[gap]
                || busy.get(gap).copied().unwrap_or(false)
                || !inline.as_ref().is_some_and(|policy| {
                    policy.admits(size, spec, graph.direction, index, edge.from)
                })
                || occupied[gap + 1] - occupied[gap] != 1
                || g.inline_labels.len() == label_place::MAX_LABELS
            {
                split[gap] |= adjacent;
                continue;
            }
            if label_counts.is_empty() {
                work.charge(occupied.len())?;
                label_counts = filled(occupied.len(), 0_u8)?;
            }
            if label_counts[gap] == label_place::MAX_LABELS_IN_GAP {
                split[gap] |= adjacent;
                continue;
            }
            label_counts[gap] += 1;
            work.charge(1)?;
            push(
                &mut g.inline_labels,
                label_place::InlineLabel {
                    edge: index,
                    gap: gap as u32,
                    competing: false,
                },
            )?;
        }
        if adjacent && !split[gap] {
            split[gap] = repeated && !g.separate_ports(ends, work)?;
        }
    }
    if !g.inline_labels.is_empty() {
        work.charge(g.inline_labels.len())?;
        g.inline_labels.retain_mut(|label| {
            label.competing = label_counts[label.gap as usize] > 1;
            !split[label.gap as usize]
        });
    }
    let splits = split.iter().filter(|&&yes| yes).count();
    let levels = add(occupied.len(), splits)?;
    count(levels)?;
    work.charge(add(add(levels, occupied.len())?, splits)?)?;
    clear_reserve(&mut g.logical_rank, levels)?;
    clear_reserve(&mut g.inserted_ranks, splits)?;
    let mut real = std::mem::take(&mut g.real_ranks);
    clear_reserve(&mut real, occupied.len())?;
    let mut extra = 0_u64;
    for (i, &r) in occupied.iter().enumerate() {
        work.visit(1)?;
        let start = r.checked_add(extra).ok_or(WorkError::ArithmeticOverflow)?;
        real.push(count(g.logical_rank.len())?);
        g.logical_rank.push(start);
        if split[i] {
            let gap = occupied[i + 1] - r;
            if gap == 1 {
                g.inserted_ranks.push(count(g.logical_rank.len())?);
                extra += 1;
            }
            g.logical_rank.push(
                start
                    .checked_add((gap / 2).max(1))
                    .ok_or(WorkError::ArithmeticOverflow)?,
            );
        }
    }
    for r in &mut g.rank {
        work.visit(1)?;
        *r = real[*r as usize];
    }
    g.occupied = occupied;
    g.split_ranks = split;
    Ok(real)
}

fn dummy_budget(
    arcs: &[Link],
    g: &mut Expanded,
    cap: usize,
    deferred: &[bool],
    work: &mut Work<'_>,
) -> LayoutResult<(usize, usize)> {
    let m = arcs.len();
    work.charge(m)?;
    clear_reserve(&mut g.direct, m)?;
    g.direct.resize(m, false);
    let interior = |e: &Link| g.rank[e.to as usize] - g.rank[e.from as usize] - 1;
    // Both the occurrence count and the dense rank count are bounded by u32 before this sum.
    let mut total = 0_u64;
    let mut retained = m;
    for (i, e) in arcs.iter().enumerate() {
        work.visit(1)?;
        if is_deferred(deferred, e.edge) {
            g.direct[i] = true;
            retained -= 1;
        } else {
            total += u64::from(interior(e));
        }
    }
    if total > cap as u64 {
        work.charge(m)?;
        let mut longest = reserved(m)?;
        longest.extend((0..m).filter(|&i| !g.direct[i] && interior(&arcs[i]) != 0));
        work.sort(&mut longest, |&a, &b| {
            interior(&arcs[b])
                .cmp(&interior(&arcs[a]))
                .then(arcs[a].edge.cmp(&arcs[b].edge))
        })?;
        for i in longest {
            work.visit(1)?;
            if total <= cap as u64 {
                break;
            }
            g.direct[i] = true;
            total -= u64::from(interior(&arcs[i]));
            retained -= 1;
        }
    }
    let dummies = usize::try_from(total).map_err(|_| WorkError::ArithmeticOverflow)?;
    Ok((dummies, add(retained, dummies)?))
}

pub(super) fn is_deferred(deferred: &[bool], occurrence: u32) -> bool {
    deferred.get(occurrence as usize).copied().unwrap_or(false)
}

/// Count layer occupancy by interval differences before allocating the member arrays. If every
/// edge that needed a sublayer was downgraded, remove that empty row from the dense indices.
fn prepare_layers(
    arcs: &[Link],
    real: &mut [u32],
    g: &mut Expanded,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    let len = g.logical_rank.len();
    work.charge(len.checked_mul(3).ok_or(WorkError::ArithmeticOverflow)?)?;
    let mut delta = filled(len, 0_i64)?;
    let mut members = filled(len, 0_usize)?;
    let mut dense = filled(len, u32::MAX)?;
    for &r in &g.rank {
        work.visit(1)?;
        members[r as usize] += 1;
    }
    for (i, e) in arcs.iter().enumerate() {
        work.visit(1)?;
        if !g.direct[i] {
            let (a, b) = (
                g.rank[e.from as usize] as usize,
                g.rank[e.to as usize] as usize,
            );
            delta[a + 1] += 1;
            delta[b] -= 1;
        }
    }
    let mut running = 0_i64;
    let mut used = 0;
    for i in 0..len {
        work.visit(1)?;
        running += delta[i];
        let size = add(members[i], running as usize)?;
        if size > 0 {
            dense[i] = count(used)?;
            members[used] = size;
            g.logical_rank[used] = g.logical_rank[i];
            used += 1;
        }
    }
    g.logical_rank.truncate(used);
    work.visit(g.inserted_ranks.len())?;
    g.inserted_ranks.retain_mut(|rank| {
        *rank = dense[*rank as usize];
        *rank != u32::MAX
    });
    debug_assert!(g.inserted_ranks.windows(2).all(|pair| pair[0] < pair[1]));
    rows(&mut g.layers, used)?;
    for (layer, size) in g.layers.iter_mut().zip(members) {
        clear_reserve(layer, size)?;
    }
    for r in g.rank.iter_mut().chain(real) {
        work.visit(1)?;
        *r = dense[*r as usize];
        debug_assert_ne!(*r, u32::MAX);
    }
    Ok(())
}

fn label_layer(
    a: u32,
    b: u32,
    real: &[u32],
    logical: &[u64],
    reversed: bool,
    start: f64,
    end: f64,
) -> u32 {
    if b - a == 2 {
        return a + 1;
    }
    let candidates = &real[real.partition_point(|&r| r <= a)..real.partition_point(|&r| r < b)];
    let (lo, hi) = (logical[a as usize], logical[b as usize]);
    let middle = lo + (hi - lo) / 2;
    let middle = if end > start {
        middle.saturating_sub(1)
    } else if start > end {
        middle + 1
    } else {
        middle
    };
    let i = candidates.partition_point(|&r| logical[r as usize] < middle);
    match (
        i.checked_sub(1).map(|j| candidates[j]),
        candidates.get(i).copied(),
    ) {
        (Some(x), Some(y)) => {
            let left = logical[x as usize].abs_diff(middle);
            let right = logical[y as usize].abs_diff(middle);
            if left < right || left == right && !reversed {
                x
            } else {
                y
            }
        }
        (Some(r), None) | (None, Some(r)) => r,
        (None, None) => a + 1,
    }
}

fn offset(direction: crate::Direction, port: PortSideHint) -> f64 {
    match super::to_canonical_port(direction, port) {
        PortSideHint::FixedOffset {
            side: crate::Side::Top | crate::Side::Bottom,
            offset,
        } => offset,
        _ => 0.0,
    }
}

pub(super) fn build(
    component: &Component,
    ranking: &Ranking<'_>,
    graph: &Graph,
    options: &Options,
    (restored_labels, deferred): (&[u32], &[bool]),
    work: &mut Work<'_>,
    g: &mut Expanded,
) -> LayoutResult<()> {
    g.generation = g.generation.wrapping_add(1);
    if g.generation == 0 {
        g.generation = 1;
    }
    let nodes = component.nodes.as_slice();
    let orientation = &ranking.orientation;
    let n = nodes.len();
    let m = component.links.len();
    let (arcs, constraints) = ranking.arcs.split_at(m);
    if constraints.is_empty() {
        g.constraint_succ.start.clear();
        g.constraint_succ.entries.clear();
    } else {
        g.constraint_succ
            .rebuild(n, constraints.iter().map(|link| link.from), work)?;
        for target in &mut g.constraint_succ.entries {
            work.visit(1)?;
            *target = constraints[*target as usize].to;
        }
    }
    let proxies = component.group_proxies.then_some(ProxyPorts {
        nodes,
        reversed: &orientation.reversed,
        clearance: options.spacing.edge,
    });
    let inline = options.inline_labels
        && graph.groups.is_empty()
        && !component.boundaries
        && !component.pinned
        && !component.group_proxies;
    let mut real = sublayers(
        &ranking.raw,
        arcs,
        graph,
        proxies,
        (
            inline.then_some(label_place::GapPolicy {
                spacing: options.spacing,
                restored: restored_labels,
                nodes,
                reversed: &orientation.reversed,
                routing: options.routing,
            }),
            deferred,
        ),
        g,
        work,
    )?;
    let (dummies, segments) = dummy_budget(arcs, g, options.caps.max_dummies, deferred, work)?;
    work.visit(g.inline_labels.len())?;
    g.inline_labels.retain(|label| !g.direct[label.edge]);
    let vertices = add(n, dummies)?;
    count(vertices)?;
    count(segments)?;
    // Admit all SoA columns, the nested memberships and the complete chains before growing them.
    let vertex_units = vertices
        .checked_mul(5)
        .ok_or(WorkError::ArithmeticOverflow)?;
    let segment_units = segments
        .checked_mul(5)
        .ok_or(WorkError::ArithmeticOverflow)?;
    let edge_units = add(
        m.checked_mul(4).ok_or(WorkError::ArithmeticOverflow)?,
        dummies,
    )?;
    work.charge(add(add(vertex_units, segment_units)?, edge_units)?)?;
    prepare_layers(arcs, &mut real, g, work)?;
    g.rank
        .try_reserve_exact(dummies)
        .map_err(|_| LayoutError::AllocationLimit)?;
    clear_reserve(&mut g.width, vertices)?;
    clear_reserve(&mut g.height, vertices)?;
    clear_reserve(&mut g.kind, vertices)?;
    clear_reserve(&mut g.from, segments)?;
    clear_reserve(&mut g.to, segments)?;
    clear_reserve(&mut g.weight, segments)?;
    clear_reserve(&mut g.source_offset, segments)?;
    clear_reserve(&mut g.target_offset, segments)?;
    clear_reserve(&mut g.label_vertex, m)?;
    clear_reserve(&mut g.chain_edges, m)?;
    rows(&mut g.chains, m)?;
    for (v, node) in nodes.iter().enumerate() {
        work.visit(1)?;
        let size = canonical_size(graph.direction, node.size);
        g.width.push(size.width);
        g.height.push(size.height);
        g.kind.push(match node.solver.boundary {
            None => Kind::Node,
            Some(BoundaryRank::Start) => Kind::StartPort,
            Some(BoundaryRank::End) => Kind::EndPort,
        });
        g.layers[g.rank[v] as usize].push(v as u32);
    }
    let mut inline = g.inline_labels.iter().map(|label| label.edge).peekable();
    for (i, e) in arcs.iter().enumerate() {
        work.visit(1)?;
        g.chain_edges.push(e.edge);
        let (a, b) = (g.rank[e.from as usize], g.rank[e.to as usize]);
        let chain = &mut g.chains[i];
        if g.direct[i] {
            *chain = super::EdgeChain::Pair([e.from, e.to]);
            g.label_vertex.push(None);
            continue;
        }

        let spec = &graph.edges[e.edge as usize];
        let reversed = orientation.reversed[i];
        let (mut source_port, mut target_port) = (spec.source_port, spec.target_port);
        let (mut start, mut end) = (spec.start_marker.length, spec.end_marker.length);
        if reversed {
            std::mem::swap(&mut source_port, &mut target_port);
            std::mem::swap(&mut start, &mut end);
        }
        let mut label_vertex = None;
        let label = if let Some(size) = spec.label
            && inline.next_if_eq(&i).is_none()
        {
            work.visit(3 * (real.len().ilog2() as usize + 1))?;
            Some((
                label_layer(a, b, &real, &g.logical_rank, reversed, start, end),
                canonical_size(graph.direction, size),
            ))
        } else {
            None
        };
        if b == a + 1 {
            *chain = super::EdgeChain::Pair([e.from, e.to]);
        } else {
            if matches!(chain, super::EdgeChain::Pair(_)) {
                *chain = super::EdgeChain::default();
            }
            let super::EdgeChain::Long(vertices) = chain else {
                unreachable!()
            };
            clear_reserve(vertices, add((b - a) as usize, 1)?)?;
            vertices.push(e.from);
            for r in a + 1..b {
                work.visit(1)?;
                let v = g.rank.len() as u32;
                let (kind, size) = match label {
                    Some((chosen, size)) if chosen == r => {
                        label_vertex = Some(v);
                        (Kind::Label, size)
                    }
                    _ => (Kind::Dummy, Size::default()),
                };
                g.rank.push(r);
                g.width.push(size.width);
                g.height.push(size.height);
                g.kind.push(kind);
                g.layers[r as usize].push(v);
                vertices.push(v);
            }
            vertices.push(e.to);
        }
        g.label_vertex.push(label_vertex);
        for pair in chain.windows(2) {
            work.visit(1)?;
            g.from.push(pair[0]);
            g.to.push(pair[1]);
            g.weight.push(e.weight);
            g.source_offset.push(if pair[0] == e.from {
                offset(graph.direction, source_port)
            } else {
                0.0
            });
            g.target_offset.push(if pair[1] == e.to {
                offset(graph.direction, target_port)
            } else {
                0.0
            });
        }
    }
    g.real_ranks = real;
    g.pred.rebuild(vertices, g.to.iter().copied(), work)?;
    g.succ.rebuild(vertices, g.from.iter().copied(), work)
}

#[cfg(test)]
#[path = "expand/proxy/tests.rs"]
mod proxy_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Direction, EdgeSpec, Endpoint, NodeId, NodeSpec, NoopWorkControl, Side, WorkControl,
    };

    fn build(
        nodes: &[NodeSpec],
        links: &[Link],
        orientation: &Orientation,
        graph: &Graph,
        options: &Options,
        work: &mut Work<'_>,
        g: &mut Expanded,
    ) -> LayoutResult<()> {
        let c = Component {
            nodes: nodes.to_vec(),
            links: links.to_vec(),
            ..Default::default()
        };
        let orientation = Orientation {
            topo: orientation.topo.clone(),
            reversed: orientation.reversed.clone(),
            cyclic_sccs: orientation.cyclic_sccs,
        };
        let ranking = Ranking::assign(&c, Cow::Borrowed(&c.links), orientation, options, work)?;
        super::build(&c, &ranking, graph, options, (&[], &[]), work, g)
    }

    fn shape(w: f64, h: f64) -> Size {
        Size {
            width: w,
            height: h,
        }
    }
    fn input(n: u32, pairs: &[(u32, u32, u32)]) -> (Graph, Vec<Link>, Orientation) {
        let mut graph = Graph {
            nodes: (0..n)
                .map(|i| NodeSpec::new(shape(12.0, 23.0), i))
                .collect(),
            ..Default::default()
        };
        let mut links = Vec::new();
        for (id, &(from, to, span)) in pairs.iter().enumerate() {
            let mut e = EdgeSpec::new(Endpoint::Node(NodeId(from)), Endpoint::Node(NodeId(to)));
            e.min_rank_span = span;
            links.push(Link {
                from,
                to,
                span,
                weight: e.weight,
                edge: id as u32,
            });
            graph.edges.push(e);
        }
        let order = Orientation {
            topo: (0..n).collect(),
            reversed: links.iter().map(|e| e.from > e.to).collect(),
            cyclic_sccs: 0,
        };
        (graph, links, order)
    }

    #[test]
    fn huge_minimum_spans_keep_their_u64_distances_and_a_single_label_obstacle() {
        let (mut graph, links, order) = input(3, &[(0, 1, u32::MAX), (1, 2, u32::MAX)]);
        graph.edges[0].label = Some(shape(5.0, 12.0));
        let mut g = Expanded::default();
        let mut options = Options::default();
        options.caps.max_dummies = usize::MAX;
        build(
            &graph.nodes,
            &links,
            &order,
            &graph,
            &options,
            &mut Work::new(&mut NoopWorkControl),
            &mut g,
        )
        .unwrap();
        let m = u64::from(u32::MAX);
        assert_eq!(g.logical_rank, [0, m / 2, m, 2 * m]);
        assert!(g.inserted_ranks.is_empty());
        assert_eq!(g.rank, [0, 2, 3, 1]);
        assert_eq!(g.kind, [Kind::Node, Kind::Node, Kind::Node, Kind::Label]);
        assert_eq!(g.chains, [vec![0, 3, 1], vec![1, 2]]);
    }

    #[test]
    fn antiparallel_occurrences_share_a_tier_and_keep_global_measurements_and_fixed_ports() {
        let (mut graph, mut links, order) = input(2, &[(1, 0, 1), (0, 1, 1)]);
        graph.direction = Direction::Left;
        let spec = &mut graph.edges[0];
        spec.source_port = PortSideHint::FixedOffset {
            side: Side::Left,
            offset: 3.5,
        };
        spec.target_port = PortSideHint::FixedOffset {
            side: Side::Right,
            offset: -2.0,
        };
        spec.label = Some(shape(31.0, 7.0));
        graph
            .edges
            .insert(0, EdgeSpec::new(NodeId(1).into(), NodeId(1).into()));
        for e in &mut links {
            e.edge += 1;
        }
        let mut g = Expanded::default();
        build(
            &graph.nodes,
            &links,
            &order,
            &graph,
            &Options::default(),
            &mut Work::new(&mut NoopWorkControl),
            &mut g,
        )
        .unwrap();
        assert_eq!(g.logical_rank, [0, 1, 2]);
        assert_eq!(g.inserted_ranks, [1]);
        assert_eq!(g.label_vertex, [Some(2), None]);
        assert_eq!(g.kind, [Kind::Node, Kind::Node, Kind::Label, Kind::Dummy]);
        assert_eq!((g.width[0], g.height[0]), (23.0, 12.0));
        assert_eq!((g.width[2], g.height[2]), (7.0, 31.0));
        assert_eq!(g.chains, [vec![0, 2, 1], vec![0, 3, 1]]);
        assert_eq!(g.source_offset, [-2.0, 0.0, 0.0, 0.0]);
        assert_eq!(g.target_offset, [0.0, 3.5, 0.0, 0.0]);
        assert_eq!(g.pred.at(1), [1, 3]);
        assert_eq!(g.succ.at(0), [0, 2]);
    }

    #[test]
    fn a_lateral_fixed_offset_does_not_shift_the_expand_chain_across_its_rank() {
        for (direction, source, target) in [
            (Direction::Up, Side::Left, Side::Right),
            (Direction::Left, Side::Top, Side::Bottom),
        ] {
            let (mut graph, links, order) = input(2, &[(1, 0, 3)]);
            graph.direction = direction;
            graph.edges[0].source_port = PortSideHint::FixedOffset {
                side: source,
                offset: 8.,
            };
            graph.edges[0].target_port = PortSideHint::FixedOffset {
                side: target,
                offset: -4.,
            };
            let mut g = Expanded::default();
            build(
                &graph.nodes,
                &links,
                &order,
                &graph,
                &Options::default(),
                &mut Work::new(&mut NoopWorkControl),
                &mut g,
            )
            .unwrap();
            assert!(
                g.source_offset
                    .iter()
                    .chain(&g.target_offset)
                    .all(|&offset| offset == 0.)
            );
        }
    }

    #[test]
    fn asymmetric_markers_select_existing_middle_ranks_in_the_ranked_direction() {
        let (mut graph, links, order) = input(
            6,
            &[
                (0, 1, 1),
                (1, 2, 1),
                (2, 3, 1),
                (3, 4, 1),
                (4, 5, 1),
                (0, 5, 1),
                (5, 0, 1),
                (5, 0, 1),
            ],
        );
        for spec in &mut graph.edges[5..] {
            spec.label = Some(shape(8.0, 4.0));
        }
        graph.edges[5].end_marker.length = 18.0;
        graph.edges[6].start_marker.length = 18.0;
        graph.edges[7].end_marker.length = 18.0;
        let mut g = Expanded::default();
        let options = Options {
            inline_labels: false,
            ..Options::default()
        };
        build(
            &graph.nodes,
            &links,
            &order,
            &graph,
            &options,
            &mut Work::new(&mut NoopWorkControl),
            &mut g,
        )
        .unwrap();
        assert_eq!(g.logical_rank, [0, 1, 2, 3, 4, 5]);
        for (edge, expected) in [(5, 1), (6, 1), (7, 3)] {
            let label = g.label_vertex[edge].unwrap();
            assert_eq!(g.rank[label as usize], expected);
            assert_eq!(g.chains[edge][expected as usize], label);
        }
    }

    #[test]
    fn labeled_long_links_set_and_reset_parallel_detection() {
        let (mut graph, links, mut order) =
            input(4, &[(0, 1, 1), (1, 2, 1), (2, 3, 1), (0, 3, 1), (3, 0, 1)]);
        for spec in &mut graph.edges[3..] {
            spec.label = Some(shape(8.0, 4.0));
        }
        let options = Options {
            inline_labels: false,
            ..Options::default()
        };
        let mut g = Expanded::default();
        for (links, expected) in [(links.as_slice(), true), (&links[..4], false)] {
            order.reversed.truncate(links.len());
            build(
                &graph.nodes,
                links,
                &order,
                &graph,
                &options,
                &mut Work::new(&mut NoopWorkControl),
                &mut g,
            )
            .unwrap();
            assert_eq!(g.has_parallel_links, expected);
            assert_eq!(g.logical_rank, [0, 1, 2, 3]);
        }
    }

    #[test]
    fn cap_removes_longest_chains_first_and_retains_their_semantic_label_for_routing() {
        let (mut graph, links, order) = input(
            6,
            &[
                (0, 1, 1),
                (1, 2, 1),
                (2, 3, 1),
                (3, 4, 1),
                (4, 5, 1),
                (0, 5, 1),
                (1, 4, 1),
            ],
        );
        graph.edges[5].label = Some(shape(9.0, 4.0));
        graph.edges[6].label = Some(shape(6.0, 3.0));
        let mut options = Options {
            inline_labels: false,
            ..Options::default()
        };
        options.caps.max_dummies = 2;
        let mut g = Expanded::default();
        build(
            &graph.nodes,
            &links,
            &order,
            &graph,
            &options,
            &mut Work::new(&mut NoopWorkControl),
            &mut g,
        )
        .unwrap();
        assert_eq!(g.direct, [false, false, false, false, false, true, false]);
        assert_eq!(g.chains[5], [0, 5]);
        assert!(g.label_vertex[5].is_none() && graph.edges[links[5].edge as usize].label.is_some());
        assert_eq!(g.rank.len(), 8);
        let label = g.label_vertex[6].unwrap() as usize;
        assert!(
            g.layers[g.rank[label] as usize]
                .iter()
                .any(|&v| g.kind[v as usize] == Kind::Node)
        );
        assert!(!g.succ.at(0).iter().any(|&e| g.to[e as usize] == 5));
    }

    struct Meter {
        used: u64,
        limit: u64,
    }
    impl WorkControl for Meter {
        fn check(&mut self) -> Result<(), WorkError> {
            Ok(())
        }
        fn charge(&mut self, units: u64) -> Result<(), WorkError> {
            if units > self.limit - self.used {
                return Err(WorkError::Interrupted);
            }
            self.used += units;
            Ok(())
        }
    }

    #[test]
    fn reused_workspace_recovers_from_interrupted_expansion_and_drops_empty_tiers() {
        let (graph, links, order) = input(3, &[(0, 1, 1), (0, 1, 1), (1, 2, 1)]);
        let mut g = Expanded::default();
        let run = |g: &mut Expanded, cap: usize, limit: u64| {
            let mut opts = Options::default();
            opts.caps.max_dummies = cap;
            let mut ctl = Meter { used: 0, limit };
            let mut work = Work::new(&mut ctl);
            build(&graph.nodes, &links, &order, &graph, &opts, &mut work, g)?;
            work.finish()?;
            Ok::<_, LayoutError>(ctl.used)
        };
        let exact = run(&mut g, 2, u64::MAX).unwrap();
        let old = g.width.as_ptr();
        for limit in [0, exact / 2, exact - 1] {
            assert_eq!(
                run(&mut g, 2, limit),
                Err(LayoutError::Work(WorkError::Interrupted))
            );
            assert_eq!(run(&mut g, 2, exact).unwrap(), exact);
            assert_eq!(g.width.as_ptr(), old);
            assert_eq!(g.kind.len(), 5);
        }
        run(&mut g, 0, u64::MAX).unwrap();
        assert_eq!(g.logical_rank, [0, 2, 3]);
        assert!(g.inserted_ranks.is_empty());
        assert!(g.layers.iter().all(|r| !r.is_empty()));
        assert_eq!(g.rank, [0, 1, 2]);
        assert_eq!(g.direct, [true, true, false]);
        assert_eq!(g.chains, [vec![0, 1], vec![0, 1], vec![1, 2]]);
        assert_eq!(g.from, [1]);
        assert_eq!(g.to, [2]);
    }

    #[test]
    fn random_multigraph_chains_match_their_rank_constraints_and_segment_indices() {
        let mut state = 7531_u32;
        let mut next = || {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            state
        };
        let mut g = Expanded::default();
        for _ in 0..120 {
            let n = 3 + next() % 12;
            let mut pairs = Vec::new();
            for _ in 0..n * 2 {
                let a = next() % n;
                let b = (a + 1 + next() % (n - 1)) % n;
                pairs.push((a, b, next() % 5));
            }
            let (mut graph, arcs, order) = input(n, &pairs);
            for spec in &mut graph.edges {
                if next() % 3 == 0 {
                    spec.label = Some(shape(0.0, 4.0));
                }
            }
            let mut o = Options::default();
            o.caps.max_dummies = (next() % 24) as usize;
            build(
                &graph.nodes,
                &arcs,
                &order,
                &graph,
                &o,
                &mut Work::new(&mut NoopWorkControl),
                &mut g,
            )
            .unwrap();
            assert!(g.kind.len() - n as usize <= o.caps.max_dummies);
            assert!(g.logical_rank.windows(2).all(|r| r[0] < r[1]));
            assert_eq!(g.layers.iter().map(Vec::len).sum::<usize>(), g.rank.len());
            let mut segment = 0;
            for (i, e) in arcs.iter().enumerate() {
                let a = e.from.min(e.to);
                let b = e.from.max(e.to);
                assert_eq!(
                    (g.chains[i].first(), g.chains[i].last()),
                    (Some(&a), Some(&b))
                );
                let dist = g.logical_rank[g.rank[b as usize] as usize]
                    - g.logical_rank[g.rank[a as usize] as usize];
                assert!(dist >= u64::from(e.span.max(1)));
                if g.direct[i] {
                    assert_eq!(g.chains[i].len(), 2);
                    continue;
                }
                assert_eq!(g.label_vertex[i].is_some(), graph.edges[i].label.is_some());
                for p in g.chains[i].windows(2) {
                    assert_eq!((g.from[segment], g.to[segment]), (p[0], p[1]));
                    assert_eq!(g.rank[p[1] as usize], g.rank[p[0] as usize] + 1);
                    assert!(
                        g.pred.at(p[1]).contains(&(segment as u32))
                            && g.succ.at(p[0]).contains(&(segment as u32))
                    );
                    segment += 1;
                }
            }
            assert_eq!(segment, g.from.len());
        }
    }
}
