//! Seat terminal contacts and group crowded faces onto outgoing trunks.

use super::super::lanes::Columns;
pub(super) use super::super::ports::ParallelFan;
use super::super::ports::{SidePort, attach_side_ports, balance_parallel_ports, face_port_span};
use super::super::{
    Component, Expanded, acyclic::Orientation, canonical_size, diamond_offset, refine,
    to_canonical_port,
};
use super::{advance, finite};
use crate::work::{LayoutResult, Work, filled, push, reserved};
use crate::{
    Axis, Direction, Graph, MarkerMetrics, Options, PortSideHint, Rect, ShapeContourHint, Side,
    Size, WorkError,
};

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct EndRoom {
    marker: f64,
    runway: f64,
    pub(super) fan_depth: f64,
    pub(super) marker_half_width: f64,
    labels: f64,
    pub(super) has_label: bool,
    pub(super) horizon: Option<usize>,
}

impl EndRoom {
    pub(super) fn include(
        &mut self,
        marker: MarkerMetrics,
        runway: f64,
        label: Option<Size>,
        dir: Direction,
        along: f64,
    ) -> LayoutResult<()> {
        self.marker = self.marker.max(marker.length);
        self.runway = self.runway.max(runway);
        self.marker_half_width = self.marker_half_width.max(marker.width * 0.5);
        if let Some(size) = label {
            self.has_label = true;
            self.labels = advance(
                self.labels,
                finite(along + canonical_size(dir, size).height)?,
            )?;
        }
        Ok(())
    }

    pub(super) fn reach(self) -> LayoutResult<f64> {
        finite(self.runway.max(self.fan_depth))
    }

    pub(super) fn guard(self, curved: bool) -> LayoutResult<f64> {
        let runway = if curved { self.reach()? } else { self.marker };
        finite(runway.max(self.fan_depth) + self.labels)
    }
}

pub(super) fn direct_port(
    rect: Rect,
    hint: PortSideHint,
    dir: Direction,
    side: Side,
    slot: f64,
) -> f64 {
    let offset = match to_canonical_port(dir, hint) {
        PortSideHint::FixedOffset {
            side: fixed,
            offset,
        } if fixed == side => offset,
        _ => slot,
    };
    (rect.center().x + offset).clamp(rect.x, rect.x + rect.width)
}

struct DirectContact {
    pair: [u32; 2],
    edge: usize,
    end: usize,
    fixed: Option<f64>,
    width: f64,
}

/// Bypassed chains have no segment offsets or established contact interval. Seat each
/// direct bundle independently, including when ordinary edges also share its faces.
#[allow(clippy::too_many_arguments)]
fn seat_direct_bundles(
    g: &Expanded,
    c: &Component,
    orientation: &Orientation,
    graph: &Graph,
    options: &Options,
    x: &[f64],
    side_ports: &[[Option<SidePort>; 2]],
    offsets: &mut Vec<Option<[f64; 2]>>,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    if !g.has_local_parallel_links {
        return Ok(());
    }
    work.visit(g.direct.len())?;
    if !g.direct.contains(&true) {
        return Ok(());
    }
    let mut contacts = Vec::new();
    for (edge, chain) in g.chains.iter().enumerate() {
        work.visit(1)?;
        // A bundle already seated by the parallel-port pass may also own expanded strands.
        if !g.direct[edge] || offsets.get(edge).is_some_and(Option::is_some) {
            continue;
        }
        let pair = [chain[0], *chain.last().unwrap()];
        let spec = &graph.edges[c.links[edge].edge as usize];
        let mut hints = [spec.source_port, spec.target_port];
        let mut widths = spec.port_widths();
        if orientation.reversed[edge] {
            hints.swap(0, 1);
            widths.swap(0, 1);
        }
        for (end, side) in [Side::Bottom, Side::Top].into_iter().enumerate() {
            let node = &c.nodes[pair[end] as usize];
            if !node.allows_local_routing()
                || node.anchor_y.is_some()
                || side_ports
                    .get(edge)
                    .is_some_and(|ports| ports[end].is_some())
            {
                continue;
            }
            let fixed = match to_canonical_port(graph.direction, hints[end]) {
                PortSideHint::Auto => None,
                PortSideHint::Side(hint) if hint == side => Some(0.0),
                PortSideHint::FixedOffset { side: hint, offset } if hint == side => Some(offset),
                _ => continue,
            };
            push(
                &mut contacts,
                DirectContact {
                    pair,
                    edge,
                    end,
                    fixed,
                    width: widths[end],
                },
            )?;
        }
    }
    work.charge_sort(contacts.len())?;
    contacts.sort_unstable_by_key(|contact| (contact.pair, contact.end, contact.edge));
    work.check()?;
    work.visit(contacts.len())?;
    let mut anchors = Vec::new();
    let mut movable = Vec::new();
    for bundle in contacts.chunk_by(|a, b| a.pair == b.pair && a.end == b.end) {
        if bundle.len() < 2 {
            continue;
        }
        let end = bundle[0].end;
        let vertex = bundle[0].pair[end] as usize;
        let node = c.nodes[vertex];
        let width = g.width[vertex];
        let outline = diamond_offset(node.contour, graph.direction)
            .map_or(width, |shift| width - 2.0 * shift.x.abs());
        let span = face_port_span(
            &node,
            Axis::Vertical,
            width,
            options.spacing.corner_clearance,
        )
        .min(outline);
        if span <= 0.0 {
            continue;
        }
        anchors.clear();
        movable.clear();
        let mut pitch = options.spacing.edge.max(options.spacing.port_pitch);
        for contact in bundle {
            work.visit(1)?;
            pitch = pitch.max(contact.width);
            if let Some(fixed) = contact.fixed {
                push(&mut anchors, fixed)?;
            } else {
                push(&mut movable, contact.edge)?;
            }
        }
        if movable.is_empty() {
            continue;
        }
        work.charge_sort(anchors.len())?;
        anchors.sort_unstable_by(f64::total_cmp);
        work.check()?;
        let coordinate = x[vertex].abs().max(width).max(1.0);
        let minimum_pitch = 4.0 * f64::EPSILON * coordinate;
        let half = span * 0.5;
        let slots = DirectSlots {
            anchors: &anchors,
            half,
            count: movable.len(),
        };
        let Some(pitch) = slots.fit(pitch.max(minimum_pitch), minimum_pitch, work)? else {
            continue;
        };
        if offsets.is_empty() {
            work.charge(g.chains.len())?;
            *offsets = filled(g.chains.len(), None)?;
        }
        let mut edges = movable.as_slice();
        for interval in 0..=anchors.len() {
            work.visit(1)?;
            let (lo, hi, capacity) = slots.interval(interval, pitch);
            let count = capacity.min(edges.len());
            if count == 0 {
                continue;
            }
            let span = (count - 1) as f64 * pitch;
            let start = (-span * 0.5).clamp(lo, (hi - span).max(lo));
            for (slot, &edge) in edges[..count].iter().enumerate() {
                work.visit(1)?;
                offsets[edge].get_or_insert([0.0; 2])[end] = (start + slot as f64 * pitch).min(hi);
            }
            edges = &edges[count..];
            if edges.is_empty() {
                break;
            }
        }
    }
    Ok(())
}

struct DirectSlots<'a> {
    anchors: &'a [f64],
    half: f64,
    count: usize,
}

impl DirectSlots<'_> {
    fn interval(&self, index: usize, pitch: f64) -> (f64, f64, usize) {
        let lo = if index == 0 {
            -self.half
        } else {
            (self.anchors[index - 1] + pitch).max(-self.half)
        };
        let hi = self
            .anchors
            .get(index)
            .map_or(self.half, |&anchor| (anchor - pitch).min(self.half));
        let slots = if lo <= hi {
            (((hi - lo) / pitch).floor() + 1.0).min(self.count as f64) as usize
        } else {
            0
        };
        (lo, hi, slots)
    }

    fn fits(&self, pitch: f64, work: &mut Work<'_>) -> LayoutResult<bool> {
        let mut remaining = self.count;
        for interval in 0..=self.anchors.len() {
            work.visit(1)?;
            remaining = remaining.saturating_sub(self.interval(interval, pitch).2);
            if remaining == 0 {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn fit(
        &self,
        mut wanted: f64,
        mut minimum: f64,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<f64>> {
        if self.anchors.is_empty() {
            return Ok(Some(wanted.min(2.0 * self.half / (self.count - 1) as f64))
                .filter(|&pitch| pitch >= minimum));
        }
        wanted = wanted.min((2.0 * self.half).max(minimum));
        if self.fits(wanted, work)? {
            return Ok(Some(wanted));
        }
        if !self.fits(minimum, work)? {
            return Ok(None);
        }
        for _ in 0..28 {
            let pitch = minimum.midpoint(wanted);
            if self.fits(pitch, work)? {
                minimum = pitch;
            } else {
                wanted = pitch;
            }
        }
        Ok(Some(minimum))
    }
}

#[derive(Clone, Copy, Default)]
struct FaceOcc {
    segment: usize,
    peer_node: usize,
    offset: f64,
    peer_x: f64,
    group_key: (bool, u64, u64),
    marker_width: f64,
    marker_depth: f64,
    eligible: bool,
    hub_movable: bool,
}

#[derive(Clone, Copy)]
struct TrunkGroup {
    key: (bool, u64, u64),
    start: usize,
    end: usize,
    mean_peer: f64,
    mean_off: f64,
}

fn norm_metric_bits(v: f64) -> u64 {
    if v == 0.0 {
        0.0_f64.to_bits()
    } else {
        v.to_bits()
    }
}

/// Coalesce overcapacity crowded hub faces onto separated directional trunks.
///
/// When a hub face has more crowded ports than its primary and shoulder faces can hold at
/// `min_port_pitch`, leaving distinct sub-pitch ports produces long near-overlapping departure
/// stems, whereas collapsing ports without flagging `coalesced` lets curved/greedy track
/// assignment collapse horizontal crossbars to `gap = 0`. Grouping by
/// `(reversed, marker.length, marker.width)` yields clean shared vertical trunks while keeping
/// distinct marker symbols (such as circle vs. arrow endpoints) on separated contacts and
/// flagging each coalesced end so horizontal tracks remain separated by `spacing.edge`.
#[allow(clippy::too_many_arguments)]
fn coalesce_overcapacity_crowded_faces(
    g: &mut Expanded,
    c: &Component,
    orientation: &Orientation,
    graph: &Graph,
    options: &Options,
    x: &[f64],
    side_ports: &[[Option<SidePort>; 2]],
    work: &mut Work<'_>,
) -> LayoutResult<Vec<[bool; 2]>> {
    let node_count = c.nodes.len();
    if c.pinned || c.links.len() < 3 || node_count == 0 {
        return Ok(Vec::new());
    }
    let face_count = node_count
        .checked_mul(2)
        .ok_or(WorkError::ArithmeticOverflow)?;
    work.charge(face_count)?;
    work.charge(g.chains.len())?;
    let mut degree = filled(face_count, 0usize)?;
    let mut has_candidate = false;
    let mut total_segments = 0usize;
    for (edge, chain) in g.chains.iter().enumerate() {
        work.visit(1)?;
        if g.direct[edge] {
            continue;
        }
        total_segments = total_segments
            .checked_add(chain.len() - 1)
            .ok_or(WorkError::ArithmeticOverflow)?;
        let [side_start, side_end] = side_ports.get(edge).copied().unwrap_or_default();
        let first = chain[0] as usize;
        let last = *chain.last().unwrap() as usize;
        for (v, face, side) in [(first, 0usize, side_start), (last, 1usize, side_end)] {
            if side.is_none() && v < node_count {
                let slot = v * 2 + face;
                degree[slot] += 1;
                has_candidate |= degree[slot] >= 3;
            }
        }
    }
    if !has_candidate {
        return Ok(Vec::new());
    }
    work.charge(node_count)?;
    let mut has_loop = filled(node_count, false)?;
    for loop_edge in &c.loops {
        work.visit(1)?;
        if let Some(flag) = has_loop.get_mut(loop_edge.node as usize) {
            *flag = true;
        }
    }
    work.charge(face_count + 1)?;
    let mut starts = filled(face_count + 1, 0usize)?;
    let mut total_entries = 0usize;
    for slot in 0..face_count {
        work.visit(1)?;
        starts[slot] = total_entries;
        if degree[slot] >= 3 {
            total_entries = total_entries
                .checked_add(degree[slot])
                .ok_or(WorkError::ArithmeticOverflow)?;
        }
    }
    starts[face_count] = total_entries;
    work.charge(
        face_count
            .checked_add(total_entries)
            .ok_or(WorkError::ArithmeticOverflow)?,
    )?;
    let mut cursor = reserved(face_count)?;
    cursor.extend_from_slice(&starts[..face_count]);
    let mut entries = filled(total_entries, FaceOcc::default())?;
    let mut segment = 0usize;
    for (edge, chain) in g.chains.iter().enumerate() {
        work.visit(1)?;
        if g.direct[edge] {
            continue;
        }
        let first_seg = segment;
        let last_seg = segment + chain.len() - 2;
        segment += chain.len() - 1;
        let first = chain[0] as usize;
        let last = *chain.last().unwrap() as usize;
        let [side_start, side_end] = side_ports.get(edge).copied().unwrap_or_default();
        let spec = &graph.edges[c.links[edge].edge as usize];
        let reversed = orientation.reversed[edge];
        let base_hub_movable = !reversed
            && side_start.is_none()
            && side_end.is_none()
            && spec.source_port == PortSideHint::Auto
            && spec.target_port == PortSideHint::Auto
            && first < node_count
            && last < node_count
            && c.nodes[first].anchor_y.is_none()
            && c.nodes[last].anchor_y.is_none()
            && spec.start_label.is_none()
            && spec.end_label.is_none();
        let ends = [
            (
                first,
                last,
                0usize,
                side_start,
                first_seg,
                g.source_offset[first_seg],
                x[chain[1] as usize] + g.target_offset[first_seg],
                if reversed {
                    (spec.target_port, spec.end_marker, spec.end_label)
                } else {
                    (spec.source_port, spec.start_marker, spec.start_label)
                },
            ),
            (
                last,
                first,
                1usize,
                side_end,
                last_seg,
                g.target_offset[last_seg],
                x[chain[chain.len() - 2] as usize] + g.source_offset[last_seg],
                if reversed {
                    (spec.source_port, spec.start_marker, spec.start_label)
                } else {
                    (spec.target_port, spec.end_marker, spec.end_label)
                },
            ),
        ];
        for (v, peer_node, face, side, seg, offset, peer_x, (hint, marker, term_label)) in ends {
            if side.is_some() || v >= node_count {
                continue;
            }
            let slot = v * 2 + face;
            if degree[slot] < 3 {
                continue;
            }
            let marked = marker.width > 0.0 && marker.length > 0.0;
            let group_key = (
                reversed,
                norm_metric_bits(marker.length),
                norm_metric_bits(marker.width),
            );
            let hub_movable = base_hub_movable
                && (spec.label.is_none() || c.nodes[v].contour == ShapeContourHint::Stadium);
            entries[cursor[slot]] = FaceOcc {
                segment: seg,
                peer_node,
                offset,
                peer_x,
                group_key,
                marker_width: if marked { marker.width } else { 0.0 },
                marker_depth: marker.length,
                eligible: hint == PortSideHint::Auto && term_label.is_none(),
                hub_movable,
            };
            cursor[slot] += 1;
        }
    }
    let mut coalesced = Vec::new();
    let mut groups = Vec::<TrunkGroup>::new();
    let spacing = options.spacing;
    for slot in 0..face_count {
        let range = starts[slot]..starts[slot + 1];
        let count = range.len();
        if count < 3 {
            continue;
        }
        work.visit(1)?;
        let v = slot / 2;
        let face = slot % 2;
        let node = &c.nodes[v];
        if !node.allows_local_routing() || node.anchor_y.is_some() || has_loop[v] {
            continue;
        }
        let occ = &mut entries[range];
        if !occ.iter().all(|o| o.eligible) {
            continue;
        }
        work.charge_sort(occ.len())?;
        occ.sort_unstable_by(|a, b| {
            a.offset
                .total_cmp(&b.offset)
                .then_with(|| a.peer_x.total_cmp(&b.peer_x))
                .then(a.segment.cmp(&b.segment))
        });
        work.check()?;
        let mut min_gap = f64::INFINITY;
        let mut max_marker_width = 0.0_f64;
        let mut max_marker_depth = 0.0_f64;
        let mut all_hub_movable = true;
        for (idx, item) in occ.iter().enumerate() {
            work.visit(1)?;
            if idx > 0 {
                min_gap = min_gap.min(item.offset - occ[idx - 1].offset);
            }
            max_marker_width = max_marker_width.max(item.marker_width);
            max_marker_depth = max_marker_depth.max(item.marker_depth);
            all_hub_movable &= item.hub_movable;
        }
        let required_pitch = spacing
            .min_port_pitch
            .min(spacing.edge)
            .max(max_marker_width);
        if !(required_pitch > 0.0 && required_pitch.is_finite()) || min_gap >= required_pitch {
            continue;
        }
        // Only coalesce genuine multi-peer fans (>= 3 distinct peers) where no two edges
        // in the same `(reversed, marker.length, marker.width)` trunk group share a far endpoint
        // (parallel bundles between the same pair of nodes keep their own separated port runs).
        work.charge_sort(occ.len())?;
        occ.sort_unstable_by(|a, b| {
            a.peer_node
                .cmp(&b.peer_node)
                .then(a.group_key.cmp(&b.group_key))
                .then(a.segment.cmp(&b.segment))
        });
        work.check()?;
        let mut distinct_peers = 0usize;
        let mut has_duplicate_peer_in_group = false;
        for (idx, item) in occ.iter().enumerate() {
            work.visit(1)?;
            if idx == 0 || item.peer_node != occ[idx - 1].peer_node {
                distinct_peers += 1;
            } else if item.group_key == occ[idx - 1].group_key {
                has_duplicate_peer_in_group = true;
                break;
            }
        }
        if distinct_peers < 3 || has_duplicate_peer_in_group {
            continue;
        }
        let main_span = face_port_span(node, Axis::Vertical, g.width[v], spacing.corner_clearance)
            .min((g.width[v] - max_marker_width).max(0.0));
        let side_span = face_port_span(
            node,
            Axis::Horizontal,
            g.height[v],
            spacing.corner_clearance,
        )
        .min((g.height[v] - max_marker_width).max(0.0));
        let footprint_pitch = spacing.min_port_pitch.max(max_marker_width);
        let hub_can_spread = all_hub_movable
            && !c.boundaries
            && !c.group_proxies
            && main_span > 0.0
            && side_span > 0.0
            && footprint_pitch > 0.0
            && footprint_pitch.is_finite()
            && (max_marker_depth + spacing.edge) > 0.0
            && {
                let main_cap = 1 + ((main_span / footprint_pitch).floor() as usize).min(count - 1);
                let side_cap = 1 + ((side_span / footprint_pitch).floor() as usize).min(count - 1);
                (count - main_cap).div_ceil(2) <= side_cap
            };
        if hub_can_spread {
            continue;
        }
        if coalesced.is_empty() {
            work.charge(total_segments)?;
            coalesced = filled(total_segments, [false; 2])?;
        }
        work.charge_sort(occ.len())?;
        occ.sort_unstable_by(|a, b| {
            a.group_key
                .cmp(&b.group_key)
                .then(a.segment.cmp(&b.segment))
        });
        work.check()?;
        groups.clear();
        let mut start = 0usize;
        while start < occ.len() {
            let key = occ[start].group_key;
            let mut end = start;
            let mut peer_sum = 0.0_f64;
            let mut off_sum = 0.0_f64;
            while end < occ.len() && occ[end].group_key == key {
                work.visit(1)?;
                peer_sum += occ[end].peer_x;
                off_sum += occ[end].offset;
                end += 1;
            }
            let cnt = (end - start) as f64;
            push(
                &mut groups,
                TrunkGroup {
                    key,
                    start,
                    end,
                    mean_peer: peer_sum / cnt,
                    mean_off: off_sum / cnt,
                },
            )?;
            start = end;
        }
        let group_count = groups.len();
        // Order multi-group trunks to match each group's peer-side bias (e.g. parallel
        // forward/reverse port pairs on leaves or distinct marker groups) so straight branches
        // do not cross at the hub.
        work.charge_sort(group_count)?;
        groups.sort_unstable_by(|a, b| {
            a.mean_peer
                .total_cmp(&b.mean_peer)
                .then_with(|| a.mean_off.total_cmp(&b.mean_off))
                .then(a.key.cmp(&b.key))
        });
        work.check()?;
        let step = if group_count > 1 && main_span > 0.0 {
            let desired = spacing
                .edge
                .max(spacing.min_port_pitch)
                .max(max_marker_width);
            desired.min(main_span / (group_count - 1) as f64)
        } else {
            0.0
        };
        let offsets = if face == 0 {
            &mut g.source_offset
        } else {
            &mut g.target_offset
        };
        for (slot_idx, group) in groups.iter().enumerate() {
            let trunk_offset = if group_count == 1 {
                0.0
            } else {
                (slot_idx as f64 - (group_count - 1) as f64 * 0.5) * step
            };
            for item in &occ[group.start..group.end] {
                work.visit(1)?;
                offsets[item.segment] = trunk_offset;
                coalesced[item.segment][face] = true;
            }
        }
    }
    Ok(coalesced)
}

pub(super) struct SeatedPorts {
    pub(super) side: Vec<[Option<SidePort>; 2]>,
    pub(super) direct: Vec<Option<[f64; 2]>>,
    pub(super) fans: Vec<[Option<ParallelFan>; 2]>,
    pub(super) coalesced: Vec<[bool; 2]>,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn seat_ports(
    g: &mut Expanded,
    c: &Component,
    orientation: &Orientation,
    graph: &Graph,
    options: &Options,
    x: &mut [f64],
    columns: Option<Columns<'_>>,
    work: &mut Work<'_>,
) -> LayoutResult<SeatedPorts> {
    let side_ports = attach_side_ports(g, c, orientation, graph, options, x, work)?;
    let can_move_ports = g.spine_ports.has_pending() || g.has_local_parallel_links;
    let mut offsets = Vec::new();
    if can_move_ports {
        work.charge(g.chains.len())?;
        offsets = reserved(g.chains.len())?;
        let mut segment = 0;
        for (edge, chain) in g.chains.iter().enumerate() {
            work.visit(1)?;
            let pair = if g.direct[edge] {
                [0.0; 2]
            } else {
                let first = segment;
                segment += chain.len() - 1;
                [g.source_offset[first], g.target_offset[segment - 1]]
            };
            offsets.push(pair);
        }
    }
    g.spine_ports.resolve(
        [&mut g.target_offset, &mut g.source_offset],
        &options.spacing,
        |edge, end| {
            side_ports
                .get(edge)
                .is_some_and(|ports| ports[end].is_some())
        },
        work,
    )?;
    let mut parallel = balance_parallel_ports(g, c, graph, options, x, &side_ports, work)?;
    seat_direct_bundles(
        g,
        c,
        orientation,
        graph,
        options,
        x,
        &side_ports,
        &mut parallel.direct,
        work,
    )?;
    if can_move_ports {
        refine::follow_final_ports(
            g,
            options,
            x,
            columns,
            &offsets,
            |edge| {
                side_ports
                    .get(edge)
                    .is_some_and(|ports| ports.iter().any(Option::is_some))
            },
            work,
        )?;
    }
    let coalesced_segments = coalesce_overcapacity_crowded_faces(
        g,
        c,
        orientation,
        graph,
        options,
        x,
        &side_ports,
        work,
    )?;
    Ok(SeatedPorts {
        side: side_ports,
        direct: parallel.direct,
        fans: parallel.fans,
        coalesced: coalesced_segments,
    })
}
