//! Order caches for compound leaf probes, inline-caption retries, and flat width trials.

use super::exterior::ExteriorLane;
use crate::flat::{
    self, Expanded, Link, acyclic::Orientation, expand::Ranking, run_packed_with_order,
    run_with_detail,
};
use crate::scratch::capacity_bytes;
use crate::work::{LayoutResult, Work, filled, reserved};
use crate::{
    Direction, Endpoint, Graph, LayoutDetail, LayoutError, LayoutOutput, Options, PackingPolicy,
    PortSideHint, ShapeContourHint, Spacing, WidthPolicy, WorkError,
};
use std::borrow::Cow;
use std::mem::{swap, take};

const ENTRY_WEIGHT: usize = 4368;
crate::scratch::retention_weights! {
    Entry => ENTRY_WEIGHT,
    crate::NodeSpec => 216,
    crate::EdgeSpec => 184,
    crate::RankConstraint => 20,
}

#[cfg_attr(not(feature = "compound"), allow(dead_code))]
const MAX_BYTES: usize = 64 * 1024;

type Tier = (u64, bool);

/// A physical caption tier can be added without moving an occupied logical rank. A vertex
/// on an existing tier is identified by its real node or by the edge strand through that tier.
fn tiers(g: &Expanded) -> impl Iterator<Item = Tier> {
    let mut inserted = g.inserted_ranks.iter().copied().peekable();
    let mut shift = 0;
    g.logical_rank
        .iter()
        .enumerate()
        .map(move |(rank, &logical)| {
            let split = inserted.next_if_eq(&(rank as u32)).is_some();
            shift += u64::from(split);
            (logical - shift, split)
        })
}

fn strands(g: &Expanded, nodes: usize, work: &mut Work<'_>) -> LayoutResult<Vec<usize>> {
    work.charge(g.rank.len())?;
    let mut strands = reserved(g.rank.len())?;
    strands.extend(0..g.rank.len());
    for (edge, chain) in g.chains.iter().enumerate() {
        work.visit(chain.len())?;
        let strand = nodes
            .checked_add(edge)
            .ok_or(WorkError::ArithmeticOverflow)?;
        for &v in &chain[1..chain.len() - 1] {
            strands[v as usize] = strand;
        }
    }
    Ok(strands)
}

pub(in crate::flat) struct CaptionOrder {
    /// `(tier, start, len)` indexing sorted `(strand, slot)` slices in `slots`.
    rows: Vec<(Tier, usize, usize)>,
    slots: Vec<(usize, usize)>,
    crossings: u64,
}

impl CaptionOrder {
    pub(in crate::flat) fn capture(
        g: &Expanded,
        nodes: usize,
        crossings: u64,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Self>> {
        work.visit(g.direct.len())?;
        if g.direct.contains(&true) {
            return Ok(None);
        }
        let strands = strands(g, nodes, work)?;
        work.charge(g.layers.len() + g.rank.len())?;
        let mut rows = reserved(g.layers.len())?;
        let mut slots = reserved(g.rank.len())?;
        for (tier, row) in tiers(g).zip(&g.layers) {
            work.visit(row.len() + 1)?;
            let start = slots.len();
            for (slot, &v) in row.iter().enumerate() {
                slots.push((strands[v as usize], slot));
            }
            work.charge_sort(row.len())?;
            slots[start..].sort_unstable_by_key(|&(strand, _)| strand);
            rows.push((tier, start, row.len()));
        }
        Ok(Some(Self {
            rows,
            slots,
            crossings,
        }))
    }

    pub(in crate::flat) fn try_clone(&self, work: &mut Work<'_>) -> LayoutResult<Self> {
        work.charge(self.rows.len() + self.slots.len())?;
        let mut rows = reserved(self.rows.len())?;
        rows.extend_from_slice(&self.rows);
        let mut slots = reserved(self.slots.len())?;
        slots.extend_from_slice(&self.slots);
        Ok(Self {
            rows,
            slots,
            crossings: self.crossings,
        })
    }

    pub(in crate::flat) fn restore(
        self,
        g: &mut Expanded,
        nodes: usize,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<u64>> {
        work.visit(g.direct.len())?;
        if g.direct.contains(&true) {
            return Ok(None);
        }
        let strands = strands(g, nodes, work)?;
        work.charge(2 * g.rank.len() + g.layers.len())?;
        let mut positions = filled(g.rank.len(), 0usize)?;
        let mut restored = reserved(g.layers.len())?;
        let mut prior = self.rows.into_iter().peekable();
        for (tier, row) in tiers(g).zip(&g.layers) {
            work.visit(row.len() + 1)?;
            if prior.peek().is_some_and(|(key, _, _)| *key < tier) {
                return Ok(None);
            }
            if let Some((_, start, count)) = prior.next_if(|(key, _, _)| *key == tier) {
                if count != row.len() {
                    return Ok(None);
                }
                let row_slots = &self.slots[start..start + count];
                let lookup_cost = row_slots.len().checked_ilog2().unwrap_or(0) as usize + 1;
                work.visit(
                    row.len()
                        .checked_mul(lookup_cost)
                        .ok_or(WorkError::ArithmeticOverflow)?,
                )?;
                let mut ordered = filled(count, u32::MAX)?;
                for &v in row {
                    let Ok(index) =
                        row_slots.binary_search_by_key(&strands[v as usize], |&(s, _)| s)
                    else {
                        return Ok(None);
                    };
                    let slot = row_slots[index].1;
                    if std::mem::replace(&mut ordered[slot], v) != u32::MAX {
                        return Ok(None);
                    }
                    positions[v as usize] = slot;
                }
                restored.push(ordered);
            } else {
                restored.push(Vec::new());
            }
        }
        if prior.next().is_some() {
            return Ok(None);
        }
        for (rank, row) in g.layers.iter().enumerate() {
            work.visit(1)?;
            if !restored[rank].is_empty() {
                continue;
            }
            work.visit(row.len())?;
            if rank == 0
                || restored[rank - 1].is_empty()
                || restored.get(rank + 1).is_none_or(Vec::is_empty)
                || row.iter().any(|&v| {
                    (v as usize) < nodes || g.pred.at(v).len() != 1 || g.succ.at(v).len() != 1
                })
            {
                return Ok(None);
            }
            // Follow the upstream port slots. Strands sharing one port already have no
            // crossing above the split, so put those in downstream port order.
            let mut ordered = reserved(row.len())?;
            ordered.extend_from_slice(row);
            work.charge_sort(row.len())?;
            ordered.sort_unstable_by(|&a, &b| {
                let [a_in, b_in] = [a, b].map(|v| g.pred.at(v)[0] as usize);
                positions[g.from[a_in] as usize]
                    .cmp(&positions[g.from[b_in] as usize])
                    .then(super::numeric_cmp(
                        g.source_offset[a_in],
                        g.source_offset[b_in],
                    ))
                    .then_with(|| {
                        let [a_out, b_out] = [a, b].map(|v| g.succ.at(v)[0] as usize);
                        positions[g.to[a_out] as usize]
                            .cmp(&positions[g.to[b_out] as usize])
                            .then(super::numeric_cmp(
                                g.target_offset[a_out],
                                g.target_offset[b_out],
                            ))
                    })
                    .then(a.cmp(&b))
            });
            restored[rank] = ordered;
        }
        std::mem::swap(&mut g.layers, &mut restored);
        let crossings = super::count_ordered(g, work)?;
        if crossings > self.crossings {
            std::mem::swap(&mut g.layers, &mut restored);
            return Ok(None);
        }
        Ok(Some(crossings))
    }
}

/// Hold the ranked graph of a single probed leaf until the width trials choose a placement.
/// Backed by a 0-or-1-element `Vec` so storing an entry is fallibly allocated without `Box::new`.
#[derive(Default)]
#[cfg_attr(not(feature = "compound"), allow(dead_code))]
pub(crate) struct LevelOrder(Vec<Entry>);

#[cfg_attr(not(feature = "compound"), allow(dead_code))]
struct Entry {
    key: Options,
    graph: Graph,
    expanded: Expanded,
    prepared: Option<Prepared>,
    order_work: u64,
}

pub(in crate::flat) struct Prepared {
    pub(in crate::flat) orientation: Orientation,
    pub(in crate::flat) rank_editor_choice: bool,
    pub(in crate::flat) order_editor_choice: bool,
    pub(in crate::flat) crossings: u64,
    pub(in crate::flat) positioned: Option<Positioned>,
}

pub(in crate::flat) struct Positioned {
    #[cfg_attr(not(feature = "compound"), allow(dead_code))]
    spacing: (f64, f64),
    pub(in crate::flat) x: Vec<f64>,
    pub(in crate::flat) offsets: [Vec<f64>; 2],
}

#[cfg_attr(not(feature = "compound"), allow(dead_code))]
fn reuse_key(options: &Options) -> Options {
    let mut key = *options;
    key.spacing.node = 0.0;
    key.spacing.rank = 0.0;
    key.caps.max_dummies = 0;
    key
}

#[cfg_attr(not(feature = "compound"), allow(dead_code))]
fn spacing(options: &Options) -> (f64, f64) {
    (options.spacing.node, options.spacing.rank)
}

#[cfg_attr(not(feature = "compound"), allow(dead_code))]
impl Entry {
    fn bytes(&self) -> usize {
        ENTRY_WEIGHT
            + capacity_bytes(&self.graph.nodes)
            + capacity_bytes(&self.graph.edges)
            + capacity_bytes(&self.graph.rank_constraints)
            + self.expanded.retained_bytes()
            // Keep the original two-u32 payload in the leaf admission calculation.
            + self.expanded.chains.iter().filter(|c| matches!(c, flat::EdgeChain::Pair(_))).count() * 8
            + self.prepared.as_ref().map_or(0, |order| {
                capacity_bytes(&order.orientation.topo)
                    + capacity_bytes(&order.orientation.reversed)
                    + order.positioned.as_ref().map_or(0, |positioned| {
                        capacity_bytes(&positioned.x)
                            + capacity_bytes(&positioned.offsets[0])
                            + capacity_bytes(&positioned.offsets[1])
                    })
            })
    }

    fn has_position(&self) -> bool {
        self.prepared
            .as_ref()
            .is_some_and(|p| p.positioned.is_some())
    }
}

#[cfg_attr(not(feature = "compound"), allow(dead_code))]
impl Expanded {
    fn with_leaf_temporaries<T>(
        &mut self,
        shared: &mut Self,
        run: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let exchange = |leaf: &mut Self, shared: &mut Self| {
            swap(&mut leaf.rank_order, &mut shared.rank_order);
            swap(&mut leaf.occupied, &mut shared.occupied);
            swap(&mut leaf.split_ranks, &mut shared.split_ranks);
            swap(&mut leaf.real_ranks, &mut shared.real_ranks);
            swap(&mut leaf.order_scratch, &mut shared.order_scratch);
            leaf.position_scratch
                .swap_temporaries(&mut shared.position_scratch);
            swap(&mut leaf.routing_scratch, &mut shared.routing_scratch);
            swap(&mut leaf.hub_scratch, &mut shared.hub_scratch);
        };
        exchange(self, shared);
        let result = run(self);
        exchange(self, shared);
        result
    }

    // A positioned leaf owns these buffers until routing consumes its final ports and
    // refined coordinates. The caller can grow its own buffers in the meantime.
    fn recycle_position_buffers(&mut self, donor: &mut Self) {
        fn keep_larger<T: Default>(to: &mut T, from: &mut T, bytes: impl Fn(&T) -> usize) {
            let buffer = take(from);
            if bytes(&buffer) > bytes(to) {
                *to = buffer;
            }
        }

        keep_larger(&mut self.keep, &mut donor.keep, capacity_bytes);
        keep_larger(&mut self.spine_ports, &mut donor.spine_ports, |ports| {
            ports.retained_bytes()
        });
        keep_larger(
            self.position_scratch.spine_buffer(),
            donor.position_scratch.spine_buffer(),
            |ports| ports.retained_bytes(),
        );
        keep_larger(
            &mut self.refine_scratch,
            &mut donor.refine_scratch,
            |scratch| scratch.retained_bytes(),
        );
    }
}

#[cfg_attr(not(feature = "compound"), allow(dead_code))]
impl LevelOrder {
    pub(crate) fn body_width(
        &mut self,
        graph: &Graph,
        options: &Options,
        scratch: &mut Expanded,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<f64>> {
        if options.inline_labels
            || options.reuse_unchanged_components
            || graph.direction.axis() != crate::Axis::Vertical
            || graph.nodes.len() > 64
            || graph.edges.len() > 128
        {
            return Ok(None);
        }
        let (components, has_editor_hints) =
            flat::validate::partition(graph, options, false, work)?;
        let [component] = components.as_slice() else {
            return Ok(None);
        };
        if has_editor_hints {
            return Ok(None);
        }
        work.finish()?;
        let started = work.completed();
        // A retained leaf keeps only arrays prepared for this graph. The shared
        // workspace can still hold capacity from a much larger sibling.
        let mut expanded = Expanded::default();
        let (orientation, crossings) = expanded.with_leaf_temporaries(scratch, |expanded| {
            flat::prepare_component(component, graph, options, work, expanded)
        })?;
        work.visit(expanded.direct.len())?;
        if expanded.direct.contains(&true) {
            return Ok(None);
        }
        work.finish()?;
        let order_work = work.completed() - started;
        let graph = crate::copy_graph(graph, work)?;
        let mut entry = Entry {
            key: reuse_key(options),
            graph,
            expanded,
            prepared: Some(Prepared {
                orientation,
                rank_editor_choice: false,
                order_editor_choice: false,
                crossings,
                positioned: None,
            }),
            order_work,
        };
        let result: LayoutResult<f64> = entry.expanded.with_leaf_temporaries(scratch, |g| {
            let prepared = entry.prepared.as_mut().unwrap();
            let offsets = [take(&mut g.source_offset), take(&mut g.target_offset)];
            let x = flat::position_component(
                g,
                component,
                &prepared.orientation,
                &entry.graph,
                options,
                work,
            )?;
            let mut left = f64::INFINITY;
            let mut right = f64::NEG_INFINITY;
            work.visit(component.nodes.len())?;
            for (&x, &width) in x.iter().zip(&g.width).take(component.nodes.len()) {
                let edge = x - width * 0.5;
                left = left.min(edge);
                right = right.max(edge + width);
            }
            prepared.positioned = Some(Positioned {
                spacing: spacing(options),
                x,
                offsets,
            });
            // Subsequent routing may move dummy vertices. Real rectangles keep these extents.
            Ok(right - left)
        });
        match result {
            Ok(width) if width.is_finite() && entry.bytes() <= MAX_BYTES => {
                let mut slot = reserved(1)?;
                slot.push(entry);
                self.0 = slot;
                Ok(Some(width))
            }
            result => {
                scratch.recycle_position_buffers(&mut entry.expanded);
                result.map(|_| None)
            }
        }
    }

    pub(crate) fn draw(
        &mut self,
        graph: &Graph,
        options: &Options,
        scratch: &mut Expanded,
        work: &mut Work<'_>,
    ) -> LayoutResult<(LayoutOutput, u64)> {
        if let Some(mut entry) = self.0.pop() {
            let fits = entry.key == reuse_key(options)
                && entry.expanded.rank.len() - entry.graph.nodes.len() <= options.caps.max_dummies;
            let matches = if fits {
                work.visit(graph.nodes.len() + graph.edges.len() + graph.rank_constraints.len())
                    .map(|()| {
                        entry.graph == *graph
                            && entry
                                .graph
                                .nodes
                                .iter()
                                .zip(&graph.nodes)
                                .all(|(cached, current)| cached.solver == current.solver)
                    })
            } else {
                Ok(false)
            };
            if matches == Ok(true) {
                if let Some(prepared) = &mut entry.prepared
                    && prepared
                        .positioned
                        .as_ref()
                        .is_some_and(|at| at.spacing != spacing(options))
                {
                    let [source, target] = prepared.positioned.take().unwrap().offsets;
                    entry.expanded.source_offset = source;
                    entry.expanded.target_offset = target;
                }
                if !entry.has_position() {
                    entry.expanded.recycle_position_buffers(scratch);
                }
                let result = entry.expanded.with_leaf_temporaries(scratch, |expanded| {
                    run_packed_with_order(
                        graph,
                        options,
                        expanded,
                        LayoutDetail::Geometry,
                        None,
                        flat::OrderSlot::Leaf(&mut entry.prepared),
                        work,
                    )
                });
                if result.is_err() || !entry.has_position() {
                    scratch.recycle_position_buffers(&mut entry.expanded);
                }
                let (drawing, _) = result?;
                let shared = entry.order_work;
                if entry.prepared.is_some() && entry.bytes() <= MAX_BYTES {
                    self.0.push(entry);
                }
                return Ok((drawing, shared));
            }
            scratch.recycle_position_buffers(&mut entry.expanded);
            matches?;
        }
        run_with_detail(graph, options, scratch, LayoutDetail::Geometry, work).map(|out| (out, 0))
    }
}

/// Stack-held topology and layer order cache for flat spacing-only retries (`wrapped -> tight`,
/// `compact -> normal`, `turned wrapped -> turned tight`). Supports both vertical and horizontal
/// directions and multi-component graphs with no arbitrary node/edge ceiling.
pub(crate) struct FlatOrder {
    direction: Direction,
    key: Options,
    graph_hash: [u64; 2],
    counts: (usize, usize, usize),
    pub(in crate::flat) components: Vec<ComponentOrder>,
}

pub(in crate::flat) struct SavedRanking {
    pub(in crate::flat) orientation: Orientation,
    owned_arcs: Option<Vec<Link>>,
    raw: Vec<u64>,
}

impl SavedRanking {
    pub(in crate::flat) fn from_ranking(ranking: Ranking<'_>) -> Self {
        Self {
            orientation: ranking.orientation,
            owned_arcs: match ranking.arcs {
                Cow::Owned(arcs) => Some(arcs),
                Cow::Borrowed(_) => None,
            },
            raw: ranking.raw,
        }
    }

    pub(in crate::flat) fn into_ranking<'a>(self, c: &'a flat::Component) -> Ranking<'a> {
        Ranking {
            orientation: self.orientation,
            arcs: match self.owned_arcs {
                Some(arcs) => Cow::Owned(arcs),
                None => Cow::Borrowed(c.links.as_slice()),
            },
            raw: self.raw,
        }
    }
}

pub(in crate::flat) struct ComponentOrder {
    pub(in crate::flat) ranking: Option<SavedRanking>,
    pub(in crate::flat) rank_editor_choice: bool,
    pub(in crate::flat) order_editor_choice: bool,
    pub(in crate::flat) crossings: u64,
    pub(in crate::flat) inline_spacing: Option<Spacing>,
    pub(in crate::flat) dummy_cap: usize,
    pub(in crate::flat) dummies: usize,
    pub(in crate::flat) has_direct: bool,
    pub(in crate::flat) expanded_generation: Option<u64>,
    pub(in crate::flat) ordered_vertices: Vec<u32>,
    pub(in crate::flat) layer_lens: Vec<usize>,
    pub(in crate::flat) exterior_lanes: Vec<(usize, bool)>,
    pub(in crate::flat) before_exterior: Option<CaptionOrder>,
}

pub(in crate::flat) struct CapturedLayers {
    pub(in crate::flat) ordered_vertices: Vec<u32>,
    pub(in crate::flat) layer_lens: Vec<usize>,
    pub(in crate::flat) exterior_lanes: Vec<(usize, bool)>,
}

impl ComponentOrder {
    pub(in crate::flat) fn capture_layers(
        g: &Expanded,
        work: &mut Work<'_>,
    ) -> LayoutResult<CapturedLayers> {
        work.charge(g.rank.len() + g.layers.len() + g.exterior_lanes.len())?;
        let mut ordered_vertices = reserved(g.rank.len())?;
        let mut layer_lens = reserved(g.layers.len())?;
        for row in &g.layers {
            work.visit(row.len() + 1)?;
            layer_lens.push(row.len());
            ordered_vertices.extend_from_slice(row);
        }
        let mut exterior_lanes = reserved(g.exterior_lanes.len())?;
        exterior_lanes.extend(g.exterior_lanes.iter().map(|lane| (lane.edge, lane.right)));
        Ok(CapturedLayers {
            ordered_vertices,
            layer_lens,
            exterior_lanes,
        })
    }

    pub(in crate::flat) fn restore_layers(
        &self,
        g: &mut Expanded,
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        if self.layer_lens.len() != g.layers.len() || self.ordered_vertices.len() != g.rank.len() {
            return Ok(false);
        }
        for (row, &len) in g.layers.iter().zip(&self.layer_lens) {
            if row.len() != len {
                return Ok(false);
            }
        }
        work.charge(self.ordered_vertices.len() + self.exterior_lanes.len())?;
        let mut rest = self.ordered_vertices.as_slice();
        for row in &mut g.layers {
            let (slice, tail) = rest.split_at(row.len());
            row.copy_from_slice(slice);
            rest = tail;
        }
        g.exterior_lanes.clear();
        g.exterior_lanes
            .try_reserve_exact(self.exterior_lanes.len())
            .map_err(|_| LayoutError::AllocationLimit)?;
        g.exterior_lanes.extend(
            self.exterior_lanes
                .iter()
                .map(|&(edge, right)| ExteriorLane { edge, right }),
        );
        Ok(true)
    }
}

fn flat_reuse_key(options: &Options) -> Options {
    let mut key = *options;
    key.spacing.node = 0.0;
    key.spacing.rank = 0.0;
    key.packing = PackingPolicy::Strip;
    key.packing_override = None;
    key.width_policy = WidthPolicy::Natural;
    key.capture_node_ranks = false;
    key.caps.max_dummies = 0;
    key
}

impl FlatOrder {
    pub(in crate::flat) fn new(
        graph: &Graph,
        options: &Options,
        graph_hash: [u64; 2],
        component_count: usize,
    ) -> LayoutResult<Self> {
        Ok(Self {
            direction: graph.direction,
            key: flat_reuse_key(options),
            graph_hash,
            counts: (
                graph.nodes.len(),
                graph.edges.len(),
                graph.rank_constraints.len(),
            ),
            components: reserved(component_count)?,
        })
    }

    pub(in crate::flat) fn matches(
        &self,
        graph: &Graph,
        options: &Options,
        graph_hash: [u64; 2],
        component_count: usize,
    ) -> bool {
        self.direction == graph.direction
            && self.key == flat_reuse_key(options)
            && self.counts
                == (
                    graph.nodes.len(),
                    graph.edges.len(),
                    graph.rank_constraints.len(),
                )
            && self.graph_hash == graph_hash
            && self.components.len() == component_count
    }
}

#[derive(Clone, Copy)]
struct Hasher([u64; 2]);

impl Hasher {
    fn new() -> Self {
        Self([0xcbf2_9ce4_8422_2325, 0x9e37_79b9_7f4a_7c15])
    }

    #[inline]
    fn u64(&mut self, value: u64) {
        self.0[0] = (self.0[0] ^ value).wrapping_mul(0x0000_0100_0000_01b3);
        let mixed = value
            .wrapping_add(0x9e37_79b9_7f4a_7c15)
            .rotate_left(27)
            .wrapping_mul(0xbf58_476d_1ce4_e5b9);
        self.0[1] = (self.0[1] ^ mixed).wrapping_mul(0x94d0_49bb_1331_11eb);
    }

    #[inline]
    fn f64(&mut self, value: f64) {
        let normalized = if value == 0.0 { 0.0 } else { value };
        self.u64(normalized.to_bits());
    }

    #[inline]
    fn opt_f64(&mut self, value: Option<f64>) {
        match value {
            Some(v) => {
                self.u64(1);
                self.f64(v);
            }
            None => self.u64(0),
        }
    }

    #[inline]
    fn opt_size(&mut self, value: Option<crate::Size>) {
        match value {
            Some(s) => {
                self.u64(1);
                self.f64(s.width);
                self.f64(s.height);
            }
            None => self.u64(0),
        }
    }

    #[inline]
    fn endpoint(&mut self, ep: Endpoint) {
        match ep {
            Endpoint::Node(id) => {
                self.u64(1);
                self.u64(u64::from(id.0));
            }
            Endpoint::Group(id) => {
                self.u64(2);
                self.u64(u64::from(id.0));
            }
        }
    }

    #[inline]
    fn port(&mut self, hint: PortSideHint) {
        match hint {
            PortSideHint::Auto => self.u64(0),
            PortSideHint::Side(s) => {
                self.u64(1);
                self.u64(s as u64);
            }
            PortSideHint::FixedOffset { side, offset } => {
                self.u64(2);
                self.u64(side as u64);
                self.f64(offset);
            }
        }
    }
}

pub(in crate::flat) fn graph_hash(graph: &Graph, work: &mut Work<'_>) -> LayoutResult<[u64; 2]> {
    let mut h = Hasher::new();
    h.u64(graph.direction as u64);
    h.u64(graph.nodes.len() as u64);
    h.u64(graph.edges.len() as u64);
    h.u64(graph.rank_constraints.len() as u64);
    for node in &graph.nodes {
        work.visit(1)?;
        h.f64(node.size.width);
        h.f64(node.size.height);
        h.u64(node.parent.map_or(u64::MAX, |g| u64::from(g.0)));
        match node.contour {
            ShapeContourHint::Rectangle => h.u64(0),
            ShapeContourHint::Rounded { rx, ry } => {
                h.u64(1);
                h.f64(rx);
                h.f64(ry);
            }
            ShapeContourHint::Stadium => h.u64(2),
            ShapeContourHint::Diamond => h.u64(3),
            ShapeContourHint::OffsetDiamond { x, y } => {
                h.u64(4);
                h.f64(x);
                h.f64(y);
            }
            ShapeContourHint::Ellipse => h.u64(5),
            ShapeContourHint::Hexagon { shoulder } => {
                h.u64(6);
                h.f64(shoulder);
            }
            ShapeContourHint::Slanted {
                top_left,
                top_right,
                bottom_left,
                bottom_right,
            } => {
                h.u64(7);
                h.f64(f64::from(top_left));
                h.f64(f64::from(top_right));
                h.f64(f64::from(bottom_left));
                h.f64(f64::from(bottom_right));
            }
        }
        h.opt_f64(node.port_span);
        h.opt_f64(node.perpendicular_port_span);
        h.opt_f64(node.anchor_y);
        h.u64(u64::from(node.split_incoming_ports));
        h.u64(node.flow_relative_axis.map_or(u64::MAX, |a| a as u64));
        h.u64(u64::from(node.seq));
        match node.order_hint {
            Some(hint) => {
                h.u64(1);
                h.u64(hint.rank as u64);
                h.f64(hint.cross_key);
            }
            None => h.u64(0),
        }
        h.u64(node.order_hint_direction.map_or(u64::MAX, |d| d as u64));
        match node.position_hint {
            Some(pos) => {
                h.u64(1);
                h.f64(pos.center.x);
                h.f64(pos.center.y);
                h.f64(pos.size.width);
                h.f64(pos.size.height);
                h.u64(pos.incident_signature.unwrap_or(0));
                h.u64(u64::from(pos.incident_signature.is_some()));
            }
            None => h.u64(0),
        }
        h.u64(node.solver.current_incident_signature.unwrap_or(0));
        h.u64(u64::from(node.solver.current_incident_signature.is_some()));
        h.opt_f64(node.solver.internal_cross_key);
        h.u64(u64::from(node.solver.cross_only_order_hint));
        h.u64(node.solver.boundary.map_or(u64::MAX, |b| b as u64));
        h.u64(node.solver.pin as u64);
        h.u64(u64::from(node.solver.group_proxy));
        h.u64(u64::from(node.solver.compound_contact));
    }
    for edge in &graph.edges {
        work.visit(1)?;
        h.endpoint(edge.source);
        h.endpoint(edge.target);
        h.u64(u64::from(edge.min_rank_span));
        h.f64(f64::from(edge.weight));
        h.opt_size(edge.label);
        h.opt_size(edge.start_label);
        h.opt_size(edge.end_label);
        h.f64(edge.start_marker.length);
        h.f64(edge.start_marker.width);
        h.f64(edge.end_marker.length);
        h.f64(edge.end_marker.width);
        h.f64(edge.shaft_width);
        h.port(edge.source_port);
        h.port(edge.target_port);
        let [r0, r1] = edge.raw_marker_runways();
        h.f64(r0);
        h.f64(r1);
    }
    for constraint in &graph.rank_constraints {
        work.visit(1)?;
        h.endpoint(constraint.source);
        h.endpoint(constraint.target);
        h.u64(u64::from(constraint.min_rank_span));
    }
    Ok(h.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EdgeSpec, NodeId, NodeSpec, NoopWorkControl, Size};

    fn scene() -> Graph {
        let nodes = (0..4)
            .map(|seq| {
                let mut node = NodeSpec::new(
                    Size {
                        width: 34.0,
                        height: 28.0,
                    },
                    seq,
                );
                node.solver.internal_cross_key = Some(f64::from(seq));
                node
            })
            .collect();
        let edges = [(0, 1), (0, 2), (1, 3), (2, 3)]
            .map(|(from, to)| EdgeSpec::new(NodeId(from).into(), NodeId(to).into()))
            .into();
        Graph {
            nodes,
            edges,
            ..Graph::default()
        }
    }

    #[test]
    fn a_width_probe_reuses_order_and_resumes_its_original_coordinates() {
        let graph = scene();
        let wide = Options {
            inline_labels: false,
            ..Options::default()
        };
        let mut tight = wide;
        tight.spacing.node *= 0.5;
        tight.spacing.rank *= 0.75;
        let mut scratch = Expanded::default();
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        for options in [wide, tight] {
            let mut cache = LevelOrder::default();
            let floor = cache
                .body_width(&graph, &wide, &mut scratch, &mut work)
                .unwrap()
                .unwrap();
            assert!(floor <= 2.0 * 34.0 + wide.spacing.node);
            assert!(cache.0.first().unwrap().bytes() <= MAX_BYTES);
            let (warm, shared) = cache
                .draw(&graph, &options, &mut scratch, &mut work)
                .unwrap();
            assert!(shared > 0);
            let cold = run_with_detail(
                &graph,
                &options,
                &mut Expanded::default(),
                LayoutDetail::Geometry,
                &mut work,
            )
            .unwrap();
            assert_eq!(warm, cold);
        }
    }

    #[test]
    fn a_width_probe_keeps_large_workspace_buffers_out_of_the_leaf_cache() {
        let options = Options {
            inline_labels: false,
            ..Options::default()
        };
        let mut scratch = Expanded::default();
        scratch.order_scratch.initial.reserve_exact(MAX_BYTES);
        scratch.keep.reserve_exact(2 * MAX_BYTES);
        scratch.width.reserve_exact(MAX_BYTES);
        let before = scratch.order_scratch.retained_bytes();
        let keep_capacity = scratch.keep.capacity();
        let width_capacity = scratch.width.capacity();
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let mut cache = LevelOrder::default();

        let width = cache
            .body_width(&scene(), &options, &mut scratch, &mut work)
            .unwrap();
        assert!(width.is_some());
        assert!(scratch.order_scratch.retained_bytes() >= before);
        assert!(scratch.keep.capacity() >= keep_capacity);
        assert!(scratch.width.capacity() >= width_capacity);
    }

    #[test]
    fn drawing_a_positioned_leaf_keeps_shared_position_buffers_out_of_the_cache() {
        let graph = scene();
        let options = Options {
            inline_labels: false,
            ..Options::default()
        };
        let mut scratch = Expanded::default();
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let mut cache = LevelOrder::default();
        assert!(
            cache
                .body_width(&graph, &options, &mut scratch, &mut work)
                .unwrap()
                .is_some()
        );

        // Other compound components can grow the shared buffers between the probe and draw.
        scratch.keep.reserve_exact(2 * MAX_BYTES);
        let capacity = scratch.keep.capacity();
        let (_, shared_work) = cache
            .draw(&graph, &options, &mut scratch, &mut work)
            .unwrap();
        assert!(shared_work > 0);
        assert!(scratch.keep.capacity() >= capacity);
        assert!(!cache.0.is_empty());
    }

    #[test]
    fn redoing_position_returns_the_borrowed_spine_buffer() {
        let graph = scene();
        let wide = Options {
            inline_labels: false,
            ..Options::default()
        };
        let mut tight = wide;
        tight.spacing.node *= 0.5;
        let mut scratch = Expanded::default();
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let mut cache = LevelOrder::default();
        assert!(
            cache
                .body_width(&graph, &wide, &mut scratch, &mut work)
                .unwrap()
                .is_some()
        );

        scratch.spine_ports.reserve_for_test(MAX_BYTES);
        let bytes = scratch.spine_ports.retained_bytes();
        assert!(bytes > MAX_BYTES);
        let (_, order_work) = cache.draw(&graph, &tight, &mut scratch, &mut work).unwrap();
        assert!(order_work > 0);
        assert!(!cache.0.is_empty());
        assert!(
            scratch
                .spine_ports
                .retained_bytes()
                .max(scratch.position_scratch.spine_buffer().retained_bytes())
                >= bytes
        );
    }

    #[test]
    fn an_interrupted_cached_draw_returns_its_borrowed_scratch() {
        struct Interrupt;
        impl crate::WorkControl for Interrupt {
            fn check(&mut self) -> Result<(), crate::WorkError> {
                Err(crate::WorkError::Interrupted)
            }

            fn charge(&mut self, _: u64) -> Result<(), crate::WorkError> {
                self.check()
            }
        }

        let graph = scene();
        let wide = Options {
            inline_labels: false,
            ..Options::default()
        };
        let mut tight = wide;
        tight.spacing.node *= 0.5;
        let mut scratch = Expanded::default();
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let mut cache = LevelOrder::default();
        assert!(
            cache
                .body_width(&graph, &wide, &mut scratch, &mut work)
                .unwrap()
                .is_some()
        );
        scratch.keep.reserve_exact(2 * MAX_BYTES);
        let capacity = scratch.keep.capacity();

        let refused = cache.draw(&graph, &tight, &mut scratch, &mut Work::new(&mut Interrupt));
        assert_eq!(refused.unwrap_err(), crate::WorkError::Interrupted.into());
        assert!(scratch.keep.capacity() >= capacity);
        let (retried, _) = cache.draw(&graph, &tight, &mut scratch, &mut work).unwrap();
        let fresh = run_with_detail(
            &graph,
            &tight,
            &mut Expanded::default(),
            LayoutDetail::Geometry,
            &mut work,
        )
        .unwrap();
        assert_eq!(retried, fresh);
    }

    #[test]
    fn changed_order_hints_and_dummy_caps_use_fresh_orders() {
        let graph = scene();
        let options = Options {
            inline_labels: false,
            ..Options::default()
        };
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let mut scratch = Expanded::default();
        let mut edited = graph.clone();
        edited.nodes[1].solver.internal_cross_key = Some(6.0);
        let mut capped = options;
        capped.caps.max_dummies = 0;
        for (input, trial) in [(&edited, options), (&graph, capped)] {
            let mut graph = graph.clone();
            graph
                .edges
                .push(EdgeSpec::new(NodeId(0).into(), NodeId(3).into()));
            let mut current = input.clone();
            current.edges = graph.edges.clone();
            let mut cache = LevelOrder::default();
            assert!(
                cache
                    .body_width(&graph, &options, &mut scratch, &mut work)
                    .unwrap()
                    .is_some()
            );
            let (actual, shared) = cache
                .draw(&current, &trial, &mut scratch, &mut work)
                .unwrap();
            assert_eq!(shared, 0);
            let expected = run_with_detail(
                &current,
                &trial,
                &mut Expanded::default(),
                LayoutDetail::Geometry,
                &mut work,
            )
            .unwrap();
            assert_eq!(actual, expected);
        }
    }
}
