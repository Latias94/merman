//! Route between occupied bands in canonical Down coordinates.

mod compact;
pub(super) mod decision;

use super::ports::{ParallelFan, SidePort, attach_side_ports, balance_parallel_ports};
#[cfg(test)]
use super::route_scene::certify_final_clearance;
pub(super) use compact::compact_ranks;

use super::{
    Component, Drawing, Expanded, Kind, acyclic::Orientation, canonical_size, contour_inset,
};
use crate::scratch::{capacity_bytes, clear_reserve};
use crate::work::{LayoutResult, Work, filled, push, reserved};
use crate::{
    Axis, Direction, EdgeGeometry, Graph, KnotKind, LayoutError, MIN_CROSSBAR_ARM,
    MIN_MARKER_LEAD as LEAD, MarkerMetrics, Options, Point, PortSideHint, Rect, RoutePoint,
    RoutingStyle, ShapeContourHint, Side, Size, WorkError, steep_sweep_run_limit,
    sweep_handle_fraction,
};
use std::{cmp::Reverse, collections::BinaryHeap};

const LEVEL_CLEAR: f64 = 8.0;
const LEVEL_TOUCH: f64 = 4.0;
const SHELF_MARGIN: f64 = 28.0;
const SAMPLES: usize = 16;
const MAX_SWEEP_GAPS: usize = 12;
const MAX_SWEEP_PEERS: usize = 32;
const MAX_SWEEP_TRIALS: usize = 3;
const SWEEP_INVERSE_STEPS: usize = 12;
const PRECISION: LayoutError = LayoutError::Precision("route exceeds coordinate precision");

fn finite(value: f64) -> LayoutResult<f64> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err(WorkError::ArithmeticOverflow.into())
    }
}

fn advance(start: f64, distance: f64) -> LayoutResult<f64> {
    let end = finite(start + distance)?;
    if distance > 0.0 && end <= start {
        return Err(PRECISION);
    }
    if end - start < distance {
        finite(end.next_up())
    } else {
        Ok(end)
    }
}

fn advance_zero_spacing_track(start: f64, distance: f64) -> LayoutResult<f64> {
    match advance(start, distance) {
        Err(PRECISION) => finite(start.next_up()),
        result => result,
    }
}

#[derive(Debug, Default)]
struct Band {
    logical: u64,
    height: f64,
    top: f64,
    bottom: f64,
    has_node: bool,
    has_compound_seam: bool,
    leaves: bool,
    arrives: bool,
    label_directions: u8,
    label_count: usize,
    inserted_label_tier: bool,
    optical_shift: f64,
    face_separation: f64,
}

#[derive(Clone, Copy, Debug, Default)]
struct EndRoom {
    marker: f64,
    runway: f64,
    fan_depth: f64,
    marker_half_width: f64,
    labels: f64,
    has_label: bool,
    horizon: Option<usize>,
}

impl EndRoom {
    fn include(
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

    fn reach(self) -> LayoutResult<f64> {
        finite(self.runway.max(self.fan_depth))
    }

    fn guard(self, curved: bool) -> LayoutResult<f64> {
        let runway = if curved { self.reach()? } else { self.marker };
        finite(runway.max(self.fan_depth) + self.labels)
    }
}

#[derive(Clone, Copy, Debug)]
struct Span {
    from: f64,
    to: f64,
}

impl Span {
    fn lo(self) -> f64 {
        self.from.min(self.to)
    }
    fn hi(self) -> f64 {
        self.from.max(self.to)
    }
    fn width(self) -> f64 {
        self.hi() - self.lo()
    }
    fn contains(self, x: f64) -> bool {
        self.lo() <= x && x <= self.hi()
    }
    #[cfg(test)]
    fn mates(self, other: Self) -> bool {
        self.from == other.from || self.to == other.to
    }
    #[cfg(test)]
    fn clashes(self, other: Self) -> bool {
        !self.mates(other) && self.lo().max(other.lo()) < self.hi().min(other.hi())
    }
    fn crossings_above(self, other: Self) -> u8 {
        u8::from(other.contains(self.to)) + u8::from(self.contains(other.from))
    }
    fn hull(self, other: Self) -> Self {
        Self {
            from: self.lo().min(other.lo()),
            to: self.hi().max(other.hi()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Track {
    Row(usize),
    Shelf { offset: f64, previous: f64 },
    Sweep { after: f64, before: f64 },
}

struct Piece {
    span: Span,
    occupied: Span,
    leads: [f64; 2],
    marked: [bool; 2],
    coalesced: [bool; 2],
    reversed: bool,
    horizon: Option<usize>,
    keep_landing_runway: bool,
    lower: usize,
    parallel: Option<(u32, u32)>,
    track: Option<Track>,
}

impl Piece {
    fn shares_curved_fan_with(&self, other: &Self) -> bool {
        self.reversed == other.reversed
            && (self.span.from == other.span.from || self.span.to == other.span.to)
    }

    fn clashes_curved_with(&self, other: &Self, crossbar_run: f64) -> bool {
        if self.span.lo().max(other.span.lo()) >= self.span.hi().min(other.span.hi()) {
            return false;
        }
        if !self.shares_curved_fan_with(other) {
            return true;
        }
        // Same-direction fan mates sharing a marked or coalesced contact stay single-cubic
        // sweeps outside the painter's rounded-crossbar range (keeping large fans at ~1 cubic
        // per edge), but collide when both would be converted into centered crossbars at paint
        // time on the same horizontal level.
        !self.shares_track_with(other)
            && crossbar_run < steep_sweep_run_limit(self.span.width())
            && crossbar_run < steep_sweep_run_limit(other.span.width())
    }

    fn shares_track_with(&self, other: &Self) -> bool {
        if self.reversed != other.reversed {
            return false;
        }
        let shared_from = self.span.from == other.span.from
            && !self.marked[0]
            && !other.marked[0]
            && !self.coalesced[0]
            && !other.coalesced[0];
        let shared_to = self.span.to == other.span.to
            && !self.marked[1]
            && !other.marked[1]
            && !self.coalesced[1]
            && !other.coalesced[1];
        shared_from || shared_to
    }

    fn clashes_with(&self, other: &Self) -> bool {
        !self.shares_track_with(other)
            && self.span.lo().max(other.span.lo()) < self.span.hi().min(other.span.hi())
    }
}

#[derive(Default)]
struct Gap {
    pieces: Vec<Piece>,
    cursor: usize,
    upper_guard: f64,
    lower_guard: f64,
    marker_half_width: f64,
    has_end_labels: bool,
    allow_local_sweeps: bool,
    upper_free_band: bool,
    lower_free_band: bool,
    minimum: f64,
    height: f64,
    tracks: usize,
    zero_edge_pitch: Option<f64>,
}

fn track_metrics(style: RoutingStyle, edge_sep: f64) -> (f64, f64) {
    let margin = match style {
        RoutingStyle::Orthogonal => 18.0,
        _ => SHELF_MARGIN,
    };
    // Distinct shelves need a positive pitch even when the caller requests no edge clearance.
    let pitch = if edge_sep == 0.0 && style != RoutingStyle::Polyline {
        LEVEL_TOUCH
    } else {
        edge_sep
    };
    (margin, pitch)
}

#[derive(Debug, Default)]
pub(super) struct RoutingScratch {
    bands: Vec<Band>,
    index: Vec<usize>,
    ends: Vec<[EndRoom; 2]>,
    delta: Vec<i64>,
    rooms: Vec<Option<(f64, f64)>>,
    ids: Vec<usize>,
    pub(super) needs_label_clearance: bool,
}

impl RoutingScratch {
    pub(super) fn retained_bytes(&self) -> usize {
        capacity_bytes(&self.bands)
            + capacity_bytes(&self.index)
            + capacity_bytes(&self.ends)
            + capacity_bytes(&self.delta)
            + capacity_bytes(&self.rooms)
            + capacity_bytes(&self.ids)
    }
}

fn bands(
    g: &Expanded,
    c: &Component,
    bands: &mut Vec<Band>,
    index: &mut Vec<usize>,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    work.charge(g.layers.len())?;
    clear_reserve(bands, g.layers.len())?;
    clear_reserve(index, g.layers.len())?;
    index.resize(g.layers.len(), usize::MAX);
    let mut inserted = g.inserted_ranks.iter().copied().peekable();
    for (rank, layer) in g.layers.iter().enumerate() {
        let mut band = Band {
            logical: g.logical_rank[rank],
            ..Band::default()
        };
        let mut retained = false;
        let inserted_between_nodes = inserted.next_if_eq(&(rank as u32)).is_some();
        for &vertex in layer {
            work.visit(1)?;
            let vertex = vertex as usize;
            band.height = band.height.max(g.height[vertex]);
            let kind = g.kind[vertex];
            band.has_node |= kind == Kind::Node;
            band.has_compound_seam |= matches!(kind, Kind::StartPort | Kind::EndPort)
                || (kind == Kind::Node && c.nodes.get(vertex).is_some_and(|node| node.group_proxy));
            retained |= kind != Kind::Dummy || g.keep[vertex];
            band.inserted_label_tier |= inserted_between_nodes && kind == Kind::Label;
        }
        if retained {
            index[rank] = bands.len();
            bands.push(band);
        }
    }
    Ok(())
}

struct RankedComponent<'a> {
    component: &'a Component,
    expanded: &'a Expanded,
    orientation: &'a Orientation,
    side_ports: &'a [[Option<SidePort>; 2]],
    direct_offsets: &'a [[f64; 2]],
    parallel_fans: &'a [[Option<ParallelFan>; 2]],
    coalesced_segments: &'a [[bool; 2]],
}

fn collect_pieces(
    ranked: &RankedComponent<'_>,
    graph: &Graph,
    options: &Options,
    x: &[f64],
    scratch: &mut RoutingScratch,
    work: &mut Work<'_>,
) -> LayoutResult<Vec<Gap>> {
    let RoutingScratch {
        bands,
        index,
        ends,
        delta,
        ..
    } = scratch;
    let g = ranked.expanded;
    let node_count = ranked.component.nodes.len();
    let gap_count = bands.len().saturating_sub(1);
    work.charge(gap_count)?;
    work.charge(node_count)?;
    clear_reserve(ends, node_count)?;
    ends.resize(node_count, [EndRoom::default(); 2]);
    clear_reserve(delta, bands.len())?;
    delta.resize(bands.len(), 0);
    let row = |v: usize| index[g.rank[v] as usize];
    for (edge, chain) in g.chains.iter().enumerate() {
        work.visit(1)?;
        if !g.direct[edge] {
            delta[row(chain[0] as usize)] += 1;
            delta[row(chain[chain.len() - 1] as usize)] -= 1;
        }
    }
    let mut gaps = reserved(gap_count)?;
    let mut crossing = 0i64;
    // Flat gap intervals see neither the approach knots of a compound border stitch nor
    // routes that bypass the expansion. Apply the shared runway only to gaps adjacent to
    // compound boundaries or group proxies so interior cluster gaps keep clean local sweeps.
    let can_local_sweep = options.routing == RoutingStyle::Curved && !g.direct.contains(&true);
    for (pair, &change) in bands.windows(2).zip(delta.iter()) {
        crossing += change;
        let count = usize::try_from(crossing).map_err(|_| WorkError::ArithmeticOverflow)?;
        work.charge(count)?;
        let distance = pair[1].logical - pair[0].logical;
        // A short edge's inserted label tier shares the original gap with its two
        // neighbors. Gap::grade still reserves the space the actual routes require.
        let ranks = if distance == 1 && (pair[0].inserted_label_tier || pair[1].inserted_label_tier)
        {
            0.5
        } else {
            distance as f64
        };
        gaps.push(Gap {
            pieces: reserved(count)?,
            height: finite(ranks * options.spacing.rank)?,
            allow_local_sweeps: can_local_sweep
                && !pair[0].has_compound_seam
                && !pair[1].has_compound_seam,
            upper_free_band: can_local_sweep && !pair[0].has_compound_seam && !pair[0].has_node,
            lower_free_band: can_local_sweep && !pair[1].has_compound_seam && !pair[1].has_node,
            ..Gap::default()
        });
    }
    if ranked.component.boundaries && !gaps.is_empty() {
        let start = g.kind[g.layers[0][0] as usize] == Kind::StartPort;
        let end = g.kind[g.layers.last().unwrap()[0] as usize] == Kind::EndPort;
        for (gap, outer) in [(0, start), (gap_count - 1, end)] {
            if outer {
                let distance = bands[gap + 1].logical - bands[gap].logical;
                let ports = if gap_count == 1 && start && end {
                    distance.min(2)
                } else {
                    1
                };
                gaps[gap].height = finite(
                    (distance - ports) as f64 * options.spacing.rank
                        + ports as f64 * options.spacing.port_sep,
                )?;
            }
        }
    }
    let mut segment = 0;
    for (edge, link) in ranked.component.links.iter().enumerate() {
        work.visit(1)?;
        let chain = &g.chains[edge];
        let first = chain[0] as usize;
        let last = chain[chain.len() - 1] as usize;
        let [side_start, side_end] = ranked.side_ports.get(edge).copied().unwrap_or_default();
        bands[row(first)].leaves = true;
        bands[row(last)].arrives = true;
        let spec = &graph.edges[link.edge as usize];
        let reversed = ranked.orientation.reversed[edge];
        let [start_runway, end_runway] = spec.sweep_runways();
        let mut terminals = [
            (spec.start_marker, start_runway, spec.start_label),
            (spec.end_marker, end_runway, spec.end_label),
        ];
        if reversed {
            terminals.swap(0, 1);
        }
        let fans = ranked.parallel_fans.get(edge).copied().unwrap_or_default();
        for ((marker, runway, label), (vertex, face, side)) in terminals
            .into_iter()
            .zip([(first, 0, side_start), (last, 1, side_end)])
        {
            if side.is_none() {
                let room = &mut ends[vertex][face];
                if let Some(fan) = fans[face] {
                    room.fan_depth = room.fan_depth.max(fan.depth);
                }
                room.include(
                    marker,
                    runway,
                    label,
                    graph.direction,
                    options.spacing.end_label_along,
                )?;
                if face == 0 && !g.direct[edge] {
                    // Stop sibling departure sweeps at the first physical barrier (such as an
                    // inserted label band or kept waypoint), not only the destination node.
                    let stop = chain[1..]
                        .iter()
                        .copied()
                        .find(|&v| {
                            let v = v as usize;
                            row(v) != usize::MAX && (g.kind[v] != Kind::Dummy || g.keep[v])
                        })
                        .map_or(last, |v| v as usize);
                    let horizon = row(stop);
                    room.horizon = Some(room.horizon.map_or(horizon, |old| old.min(horizon)));
                }
            }
        }
        if let Some(label) = g.label_vertex[edge] {
            let band = &mut bands[row(label as usize)];
            band.label_directions |= if reversed { 2 } else { 1 };
            band.label_count += 1;
            let mut visible = terminals.map(|(marker, _, _)| marker.length);
            if !g.direct[edge] {
                let target = segment + chain.len() - 2;
                let nodes = &ranked.component.nodes;
                if side_start.is_none() {
                    visible[0] -= contour_inset(
                        nodes[first],
                        graph.direction,
                        Side::Bottom,
                        g.source_offset[segment],
                    );
                }
                if side_end.is_none() {
                    visible[1] -= contour_inset(
                        nodes[last],
                        graph.direction,
                        Side::Top,
                        g.target_offset[target],
                    );
                }
            }
            let bias = visible[0] * 0.5 - visible[1] * 0.5;
            band.optical_shift += (bias - band.optical_shift) / band.label_count as f64;
        }
        if !g.direct[edge] {
            segment += chain.len() - 1;
        }
    }
    // Match `Rect::center().x` (`(x - w/2) + w/2`) so downstream fixed-offset checks in
    // `extras::finish` see the exact same bit-for-bit contact coordinates without 1-ULP drift.
    let node_center = |v: usize| -> LayoutResult<f64> {
        if v < node_count {
            let half = g.width[v] * 0.5;
            let left = finite(x[v] - half)?;
            finite(left + half)
        } else {
            Ok(x[v])
        }
    };
    segment = 0;
    for (edge, chain) in g.chains.iter().enumerate() {
        work.visit(1)?;
        if g.direct[edge] {
            continue;
        }
        let bundle = g
            .has_parallel_links
            .then(|| (chain[0], *chain.last().unwrap()));
        let first = chain[0] as usize;
        let last = chain[chain.len() - 1] as usize;
        let [side_start, side_end] = ranked.side_ports.get(edge).copied().unwrap_or_default();
        let spec = &graph.edges[ranked.component.links[edge].edge as usize];
        let reversed = ranked.orientation.reversed[edge];
        let has_marker = |marker: MarkerMetrics| marker.width > 0.0 && marker.length > 0.0;
        let [upper_marked, lower_marked] = if reversed {
            [has_marker(spec.end_marker), has_marker(spec.start_marker)]
        } else {
            [has_marker(spec.start_marker), has_marker(spec.end_marker)]
        };
        let mut upper = row(first);
        let mut start_lead = if side_start.is_none() {
            ends[first][0].reach()?
        } else {
            0.0
        };
        let mut start_marked = side_start.is_none() && upper_marked;
        let mut start_coalesced = side_start.is_none()
            && ranked
                .coalesced_segments
                .get(segment)
                .is_some_and(|flags| flags[0]);
        let mut from = finite(
            side_start.map_or(node_center(first)? + g.source_offset[segment], |port| {
                port.rail
            }),
        )?;
        for &lower in &chain[1..] {
            work.visit(1)?;
            let lower = lower as usize;
            let next = row(lower);
            if next != usize::MAX {
                let to = if lower == last
                    && let Some(port) = side_end
                {
                    port.rail
                } else {
                    finite(node_center(lower)? + g.target_offset[segment])?
                };
                let span = Span { from, to };
                finite(span.width())?;
                let horizon = (upper == row(first) && side_start.is_none() && from != to)
                    .then_some(ends[first][0].horizon)
                    .flatten();
                let end_marked = lower == last && side_end.is_none() && lower_marked;
                let end_coalesced = lower == last
                    && side_end.is_none()
                    && ranked
                        .coalesced_segments
                        .get(segment)
                        .is_some_and(|flags| flags[1]);
                gaps[upper].pieces.push(Piece {
                    span,
                    occupied: span,
                    leads: [
                        start_lead,
                        if lower == last && side_end.is_none() {
                            ends[last][1].reach()?
                        } else {
                            0.0
                        },
                    ],
                    marked: [start_marked, end_marked],
                    coalesced: [start_coalesced, end_coalesced],
                    reversed,
                    horizon,
                    keep_landing_runway: horizon == Some(next) && lower != last,
                    lower,
                    parallel: bundle,
                    track: None,
                });
                start_lead = 0.0;
                start_marked = false;
                start_coalesced = false;
                upper = next;
                if lower != last {
                    from = finite(x[lower] + g.source_offset[segment + 1])?;
                }
            }
            segment += 1;
        }
    }
    let curved = options.routing == RoutingStyle::Curved;
    for (vertex, &[outgoing, incoming]) in ends.iter().enumerate() {
        work.visit(1)?;
        let row = row(vertex);
        if let Some(gap) = gaps.get_mut(row) {
            gap.upper_guard = gap.upper_guard.max(outgoing.guard(curved)?);
            gap.include_terminals(outgoing);
        }
        if row > 0 {
            let gap = &mut gaps[row - 1];
            gap.lower_guard = gap.lower_guard.max(incoming.guard(curved)?);
            gap.include_terminals(incoming);
        }
    }
    // Loops are absent from the expanded edge chains but may occupy the same rank gaps.
    for loop_ in &ranked.component.loops {
        work.visit(1)?;
        let row = row(loop_.node as usize);
        let guard = match loop_.side {
            Side::Bottom => gaps.get_mut(row).map(|gap| &mut gap.upper_guard),
            Side::Top => row.checked_sub(1).map(|row| &mut gaps[row].lower_guard),
            Side::Left | Side::Right => None,
        };
        if let Some(guard) = guard {
            *guard = guard.max(loop_.reach);
        }
    }
    if !ranked.component.loops.is_empty() {
        for (v, &top) in ranked.component.margin_top.iter().enumerate() {
            work.visit(1)?;
            if top > 0.0
                && let Some(gap) = row(v).checked_sub(1).and_then(|r| gaps.get_mut(r))
            {
                gap.lower_guard = gap.lower_guard.max(top);
            }
        }
        for (v, &bottom) in ranked.component.margin_bottom.iter().enumerate() {
            work.visit(1)?;
            if bottom > 0.0
                && let Some(gap) = gaps.get_mut(row(v))
            {
                gap.upper_guard = gap.upper_guard.max(bottom);
            }
        }
    }
    Ok(gaps)
}

/// In left-endpoint order, all successors through the current right endpoint meet the
/// current interval. There is at most one additional comparison per interval.
fn meetings(
    pieces: &[Piece],
    by_left: &[usize],
    work: &mut Work<'_>,
    mut pair: impl FnMut(usize, usize, &mut Work<'_>) -> LayoutResult<()>,
) -> LayoutResult<()> {
    for (left, &id) in by_left.iter().enumerate() {
        work.visit(1)?;
        let limit = pieces[id].span.hi();
        for (right, &other) in by_left.iter().enumerate().skip(left + 1) {
            if pieces[other].span.lo() > limit {
                break;
            }
            work.visit(1)?;
            pair(left, right, work)?;
        }
    }
    Ok(())
}

fn sweep_x(t: f64) -> f64 {
    t * t * (3.0 - 2.0 * t)
}

fn sweep_y(t: f64, ease: f64) -> f64 {
    let u = 1.0 - t;
    3.0 * ease * t * u * u + 3.0 * (1.0 - ease) * t * t * u + t * t * t
}

fn sample(span: Span, height: f64) -> [Point; SAMPLES + 1] {
    let ease = sweep_handle_fraction(span.width(), height);
    std::array::from_fn(|i| {
        let t = i as f64 / SAMPLES as f64;
        Point {
            x: span.from + (span.to - span.from) * sweep_x(t),
            y: height * sweep_y(t, ease),
        }
    })
}

fn reaches(
    points: &[Point; SAMPLES + 1],
    line: &[Point; SAMPLES + 1],
    limit: f64,
    work: &mut Work<'_>,
) -> LayoutResult<bool> {
    let direction = |samples: &[Point; SAMPLES + 1]| samples[0].x <= samples[SAMPLES].x;
    let forward = direction(line);
    let across = |point: Point| if forward { point.x } else { -point.x };
    let same_direction = direction(points) == forward;
    let mut first = 0;
    for &p in points {
        work.visit(1)?;
        while first + 1 < line.len()
            && (p.y - line[first + 1].y >= limit
                || (same_direction && across(p) - across(line[first + 1]) >= limit))
        {
            work.visit(1)?;
            first += 1;
        }
        for segment in line[first..].windows(2) {
            work.visit(1)?;
            let (a, b) = (segment[0], segment[1]);
            if a.y - p.y >= limit || across(a) - across(p) >= limit {
                break;
            }
            if a.x.min(b.x) - p.x >= limit || p.x - a.x.max(b.x) >= limit {
                continue;
            }
            let (dx, dy) = (b.x - a.x, b.y - a.y);
            let length = dx.hypot(dy);
            let (ux, uy) = if length > 0.0 {
                (dx / length, dy / length)
            } else {
                (0.0, 0.0)
            };
            let (px, py) = (p.x - a.x, p.y - a.y);
            let along = (px * ux + py * uy).clamp(0.0, length);
            if (px - along * ux).hypot(py - along * uy) < limit {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// Maximum horizontal-to-vertical aspect ratio allowed for an unpromoted single cubic S-curve
/// within realistic diagram spans (`<= MAX_PROMOTABLE_SPAN_RANKS * spacing.rank`).
/// Sweeps flatter than this threshold squash into "pancake" S-curves and are promoted to a clean
/// rounded-orthogonal horizontal track when spatially isolated in the gap (or clashing with peers).
const MAX_SWEEP_ASPECT: f64 = 6.0;
const MAX_PROMOTABLE_SPAN_RANKS: f64 = 16.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum CurveLevel {
    Free,
    Beside,
    Shelf,
}

fn curved_levels(
    pieces: &[Piece],
    ids: &[usize],
    (height, room, max_promotable_span): (f64, f64, f64),
    dense_curves: bool,
    levels: &mut [CurveLevel],
    work: &mut Work<'_>,
) -> LayoutResult<bool> {
    work.charge(ids.len())?;
    let mut curves = filled(ids.len(), None)?;
    // None is isolated, Some(false) only meets a shared contact or interval boundary.
    let mut peers = filled(ids.len(), None)?;
    let crossbar_run = room.max(2.0 * MIN_CROSSBAR_ARM);
    let shelf_run = room.max(2.0 * SHELF_MARGIN);
    meetings(pieces, ids, work, |left, right, work| {
        let (pa, pb) = (&pieces[ids[left]], &pieces[ids[right]]);
        let (a, b) = (pa.span, pb.span);
        let clashes = if dense_curves {
            pa.clashes_curved_with(pb, crossbar_run)
        } else {
            pa.clashes_with(pb)
        };
        if !clashes {
            peers[left].get_or_insert(false);
            peers[right].get_or_insert(false);
            return Ok(());
        }
        peers[left] = Some(true);
        peers[right] = Some(true);
        let wide_a = a.width() * 0.5 > height;
        let wide_b = b.width() * 0.5 > height;
        let opposing = (a.from < a.to) != (b.from < b.to);
        // The painter can turn either sweep into a centered shelf. Optical shifts can
        // open a short gap, while an already required shelf adds its own minimum run.
        let run = if wide_a || wide_b {
            shelf_run
        } else {
            crossbar_run
        };
        let shared_crossbar = (wide_a || run < steep_sweep_run_limit(a.width()))
            && (wide_b || run < steep_sweep_run_limit(b.width()));
        if wide_a || shared_crossbar {
            levels[left] = CurveLevel::Shelf;
        }
        if wide_b || shared_crossbar {
            levels[right] = CurveLevel::Shelf;
        }
        if levels[left] == CurveLevel::Shelf && levels[right] == CurveLevel::Shelf || opposing {
            return Ok(());
        }
        let crossing = a.from != b.from && a.to != b.to && (a.from < b.from) != (a.to < b.to);
        let limit = if wide_a || wide_b {
            LEVEL_CLEAR
        } else {
            LEVEL_TOUCH
        };
        let near = if crossing {
            true
        } else {
            for (slot, span) in [(left, a), (right, b)] {
                if curves[slot].is_none() {
                    work.visit(SAMPLES + 1)?;
                    curves[slot] = Some(sample(span, room));
                }
            }
            let a = curves[left].as_ref().unwrap();
            let b = curves[right].as_ref().unwrap();
            reaches(a, b, limit, work)? || reaches(b, a, limit, work)?
        };
        if near {
            levels[left] = CurveLevel::Shelf;
            levels[right] = CurveLevel::Shelf;
        }
        Ok(())
    })?;
    // A spatially isolated extreme sweep (disjoint in `[lo, hi]` from every peer in this gap)
    // can safely promote to a rounded-orthogonal track without crossing any unpromoted curve.
    if room > 0.0 {
        for (slot, &id) in ids.iter().enumerate() {
            if peers[slot].is_none() {
                let width = pieces[id].span.width();
                if width > room * MAX_SWEEP_ASPECT && width <= max_promotable_span {
                    levels[slot] = CurveLevel::Shelf;
                }
            }
        }
    }
    work.visit(ids.len())?;
    if levels.contains(&CurveLevel::Shelf) {
        // A promotion elsewhere in the gap can make a previously short sweep eligible.
        // Give every overlapping candidate a solver-owned track in the same grading pass.
        for (slot, &id) in ids.iter().enumerate() {
            work.visit(1)?;
            if peers[slot] == Some(true)
                && shelf_run < steep_sweep_run_limit(pieces[id].span.width())
            {
                levels[slot] = CurveLevel::Shelf;
            }
        }
    }
    // Overlapping lanes of a parallel bundle must use the same curve family. A
    // shelf on only one of them can intersect the other lane's ungraded sweep.
    let mut bundles = Vec::new();
    for (i, &id) in ids.iter().enumerate() {
        work.visit(1)?;
        if levels[i] == CurveLevel::Shelf
            && let Some(bundle) = pieces[id].parallel
        {
            push(&mut bundles, bundle)?;
        }
    }
    if !bundles.is_empty() {
        work.charge_sort(bundles.len())?;
        bundles.sort_unstable();
        work.check()?;
        for (i, &id) in ids.iter().enumerate() {
            work.visit(bundles.len().ilog2() as usize + 1)?;
            if pieces[id]
                .parallel
                .is_some_and(|bundle| bundles.binary_search(&bundle).is_ok())
            {
                levels[i] = CurveLevel::Shelf;
            }
        }
    }
    grade_shelf_neighbors(pieces, ids, levels, work)
}

// Moving the stem of a sweep beside a shelf changes which other sweeps can cross it.
// Propagate the track constraint through each connected set of precedence relations.
fn grade_shelf_neighbors(
    pieces: &[Piece],
    ids: &[usize],
    levels: &mut [CurveLevel],
    work: &mut Work<'_>,
) -> LayoutResult<bool> {
    work.visit(levels.len())?;
    let shelves = levels
        .iter()
        .filter(|&&level| level == CurveLevel::Shelf)
        .count();
    if shelves == 0 {
        return Ok(false);
    }
    let mut components = reserved(if shelves == levels.len() {
        0
    } else {
        levels.len()
    })?;
    if shelves != levels.len() {
        work.charge(levels.len())?;
        components.extend(
            levels
                .iter()
                .enumerate()
                .map(|(slot, &level)| (slot, 1, level == CurveLevel::Shelf)),
        );
    }
    fn root(
        components: &mut [(usize, usize, bool)],
        mut slot: usize,
        work: &mut Work<'_>,
    ) -> LayoutResult<usize> {
        while components[slot].0 != slot {
            work.visit(1)?;
            let parent = components[slot].0;
            components[slot].0 = components[parent].0;
            slot = components[slot].0;
        }
        Ok(slot)
    }
    let (mut crossed, mut alongside) = (0u64, 0u64);
    meetings(pieces, ids, work, |left, right, work| {
        let (pa, pb) = (&pieces[ids[left]], &pieces[ids[right]]);
        let (a, b) = (pa.span, pb.span);
        let left_shelf = levels[left] == CurveLevel::Shelf;
        let right_shelf = levels[right] == CurveLevel::Shelf;
        if left_shelf && right_shelf {
            if pa.clashes_with(pb) {
                if a.from != b.from && a.to != b.to && (a.from < b.from) != (a.to < b.to) {
                    crossed += 1;
                } else {
                    alongside += 1;
                }
            }
        } else if !pa.shares_track_with(pb) && a.crossings_above(b) != b.crossings_above(a) {
            let mut left = root(&mut components, left, work)?;
            let mut right = root(&mut components, right, work)?;
            if left != right {
                if components[left].1 < components[right].1 {
                    std::mem::swap(&mut left, &mut right);
                }
                components[right].0 = left;
                components[left].1 += components[right].1;
                components[left].2 |= components[right].2;
            }
        }
        Ok(())
    })?;
    if !components.is_empty() {
        work.charge(levels.len())?;
        for (slot, level) in levels.iter_mut().enumerate() {
            let component = root(&mut components, slot, work)?;
            if *level == CurveLevel::Free && components[component].2 {
                *level = CurveLevel::Beside;
            }
        }
    }
    Ok(crossed > alongside)
}

#[derive(Clone, Copy)]
struct Meeting {
    other: usize,
    above: bool,
    clash: bool,
}

fn weighed_tracks(
    pieces: &mut [Piece],
    ids: &[usize],
    levels: Option<&[CurveLevel]>,
    work: &mut Work<'_>,
) -> LayoutResult<usize> {
    let count = ids.len();
    if count == 0 {
        return Ok(0);
    }
    if let [only] = ids {
        pieces[*only].track = Some(Track::Row(0));
        return Ok(1);
    }
    work.charge(count.checked_mul(5).ok_or(WorkError::ArithmeticOverflow)?)?;
    let mut neighbors = filled(count, Vec::new())?;
    let mut waiting = filled(count, 0usize)?;
    meetings(pieces, ids, work, |left, right, work| {
        let (pa, pb) = (&pieces[ids[left]], &pieces[ids[right]]);
        let shared_beside_fan = levels.is_some_and(|lv| {
            lv[left] != CurveLevel::Shelf
                && lv[right] != CurveLevel::Shelf
                && pa.shares_curved_fan_with(pb)
        });
        if pa.shares_track_with(pb) || shared_beside_fan {
            return Ok(());
        }
        let (a, b) = (pa.span, pb.span);
        let (ab, ba, clash) = (
            a.crossings_above(b),
            b.crossings_above(a),
            pa.clashes_with(pb),
        );
        if clash || ab != ba {
            work.visit(2)?;
            push(
                &mut neighbors[left],
                Meeting {
                    other: right,
                    above: ab < ba,
                    clash,
                },
            )?;
            push(
                &mut neighbors[right],
                Meeting {
                    other: left,
                    above: ba < ab,
                    clash,
                },
            )?;
            waiting[left] += usize::from(ba < ab);
            waiting[right] += usize::from(ab < ba);
        }
        Ok(())
    })?;
    let mut priority = reserved(count)?;
    priority.extend(0..count);
    work.sort(&mut priority, |&a, &b| {
        pieces[ids[b]]
            .span
            .width()
            .total_cmp(&pieces[ids[a]].span.width())
            .then(a.cmp(&b))
    })?;
    let mut rank_of = filled(count, 0usize)?;
    for (pos, &id) in priority.iter().enumerate() {
        rank_of[id] = pos;
    }
    let mut ready = BinaryHeap::new();
    ready
        .try_reserve(count)
        .map_err(|_| LayoutError::AllocationLimit)?;
    for id in 0..count {
        ready.push(Reverse((waiting[id], rank_of[id], id)));
    }
    let mut floor = filled(count, 0usize)?;
    let mut taken = filled(count, usize::MAX)?;
    let mut rows = 0;
    for turn in 0..count {
        let current = loop {
            let Reverse((deg, _, id)) = ready.pop().expect("every piece is scheduled once");
            work.visit(1)?;
            if pieces[ids[id]].track.is_none() && deg == waiting[id] {
                break id;
            }
        };
        for contact in &neighbors[current] {
            work.visit(1)?;
            if contact.clash
                && let Some(Track::Row(track)) = pieces[ids[contact.other]].track
            {
                taken[track] = turn;
            }
        }
        let mut track = floor[current];
        while taken[track] == turn {
            work.visit(1)?;
            track += 1;
        }
        pieces[ids[current]].track = Some(Track::Row(track));
        rows = rows.max(track + 1);
        for &Meeting { other, above, .. } in &neighbors[current] {
            work.visit(1)?;
            if above && pieces[ids[other]].track.is_none() {
                floor[other] = floor[other].max(track + 1);
                waiting[other] -= 1;
                ready
                    .try_reserve(1)
                    .map_err(|_| LayoutError::AllocationLimit)?;
                ready.push(Reverse((waiting[other], rank_of[other], other)));
            }
        }
    }
    Ok(rows)
}

/// Schedule touching intervals together, then center each cluster's shelves and cubic runs.
fn curved_tracks(
    pieces: &mut [Piece],
    ids: &mut Vec<usize>,
    levels: &mut Vec<CurveLevel>,
    edge_sep: f64,
    dense_curves: bool,
    work: &mut Work<'_>,
) -> LayoutResult<(usize, f64)> {
    if !levels.contains(&CurveLevel::Shelf) {
        return Ok((0, 0.0));
    }
    work.charge(
        ids.len()
            .checked_mul(2)
            .ok_or(WorkError::ArithmeticOverflow)?,
    )?;
    let mut roles = levels.iter();
    ids.retain(|_| roles.next().is_some_and(|&level| level != CurveLevel::Free));
    levels.retain(|&role| role != CurveLevel::Free);
    let (margin, pitch) = track_metrics(RoutingStyle::Curved, edge_sep);
    let mut max_tracks = 0;
    let mut max_height = 0.0_f64;
    let mut first = 0;
    let mut rows = Vec::new();
    while first < ids.len() {
        let mut reach = pieces[ids[first]].span.hi();
        let mut last = first + 1;
        while last < ids.len() && pieces[ids[last]].span.lo() <= reach {
            work.visit(1)?;
            reach = reach.max(pieces[ids[last]].span.hi());
            last += 1;
        }
        let cluster = &ids[first..last];
        let levels = &levels[first..last];
        let tracks = weighed_tracks(pieces, cluster, dense_curves.then_some(levels), work)?;
        work.charge(tracks)?;
        clear_reserve(&mut rows, tracks)?;
        rows.resize(tracks, [0.0_f64; 2]);
        for (&id, &level) in cluster.iter().zip(levels) {
            work.visit(1)?;
            if level == CurveLevel::Beside
                && let Some(Track::Row(row)) = pieces[id].track
            {
                let crossbar_limit = steep_sweep_run_limit(pieces[id].span.width());
                let cubic_run = crossbar_limit.max(LEAD) + LEAD;
                rows[row][1] = rows[row][1].max(cubic_run);
            }
        }
        let tail = (margin - rows[tracks - 1][1] * 0.5).max(0.0);
        let mut next = (margin - rows[0][1] * 0.5).max(0.0);
        for (i, row) in rows.iter_mut().enumerate() {
            work.visit(1)?;
            *row = [next, advance(next, row[1])?];
            next = advance(row[1], if i + 1 == tracks { tail } else { pitch })?;
        }
        let center = next * 0.5;
        for (&id, &level) in cluster.iter().zip(levels) {
            work.visit(1)?;
            let Some(Track::Row(row)) = pieces[id].track else {
                unreachable!("weighted tracks assign every member a row");
            };
            let [top, bottom] = rows[row];
            pieces[id].track = Some(if level == CurveLevel::Shelf {
                Track::Shelf {
                    offset: top.midpoint(bottom) - center,
                    previous: row.checked_sub(1).map_or(f64::NEG_INFINITY, |i| {
                        rows[i][0].midpoint(rows[i][1]) - center
                    }),
                }
            } else {
                Track::Sweep {
                    after: if row == 0 {
                        f64::NEG_INFINITY
                    } else {
                        top - center
                    },
                    before: if row + 1 == tracks {
                        f64::INFINITY
                    } else {
                        bottom - center
                    },
                }
            });
        }
        max_tracks = max_tracks.max(tracks);
        max_height = max_height.max(next);
        first = last;
    }
    Ok((max_tracks, max_height))
}

fn greedy_tracks(pieces: &mut [Piece], ids: &[usize], work: &mut Work<'_>) -> LayoutResult<usize> {
    let count = ids.len();
    work.charge(count.checked_mul(7).ok_or(WorkError::ArithmeticOverflow)?)?;
    let mut permutation = reserved(count)?;
    permutation.extend(0..count);
    let mut owner = filled(count, usize::MAX)?;
    for end in [0usize, 1usize] {
        let source = end == 0;
        let shareable = |i: usize| {
            let piece = &pieces[ids[i]];
            !piece.marked[end] && !piece.coalesced[end]
        };
        let contact = |i: usize| {
            let span = pieces[ids[i]].span;
            if source { span.from } else { span.to }
        };
        if !source {
            permutation.retain(|&i| owner[i] == usize::MAX);
        }
        work.sort(&mut permutation, |&a, &b| {
            shareable(a)
                .cmp(&shareable(b))
                .then_with(|| pieces[ids[a]].reversed.cmp(&pieces[ids[b]].reversed))
                .then_with(|| contact(a).total_cmp(&contact(b)))
                .then(a.cmp(&b))
        })?;
        for bus in permutation.chunk_by(|&a, &b| {
            shareable(a)
                && shareable(b)
                && pieces[ids[a]].reversed == pieces[ids[b]].reversed
                && contact(a) == contact(b)
        }) {
            work.visit(bus.len())?;
            if (bus.len() > 1 && shareable(bus[0])) || !source {
                for &i in bus {
                    owner[i] = bus[0];
                }
            }
        }
    }
    let mut bounds = filled(count, (f64::INFINITY, f64::NEG_INFINITY))?;
    permutation.clear();
    for (i, &bus) in owner.iter().enumerate() {
        let span = pieces[ids[i]].span;
        bounds[bus] = (bounds[bus].0.min(span.lo()), bounds[bus].1.max(span.hi()));
        if i == bus {
            permutation.push(bus);
        }
    }
    work.sort(&mut permutation, |&a, &b| {
        bounds[a].0.total_cmp(&bounds[b].0).then(a.cmp(&b))
    })?;
    let mut ends = reserved(permutation.len())?;
    ends.extend_from_slice(&permutation);
    work.sort(&mut ends, |&a, &b| {
        bounds[a].1.total_cmp(&bounds[b].1).then(a.cmp(&b))
    })?;
    let mut free = BinaryHeap::new();
    free.try_reserve(ends.len())
        .map_err(|_| LayoutError::AllocationLimit)?;
    let mut track = filled(count, None)?;
    let mut released = 0;
    let mut rows = 0;
    let heap_cost = count.ilog2() as usize + 1;
    for bus in permutation {
        work.visit(heap_cost)?;
        while released < ends.len() && bounds[ends[released]].1 <= bounds[bus].0 {
            work.visit(heap_cost)?;
            free.push(Reverse(
                track[ends[released]].expect("a nonempty bus has already started"),
            ));
            released += 1;
        }
        track[bus] = Some(free.pop().map_or_else(
            || {
                rows += 1;
                rows - 1
            },
            |Reverse(row)| row,
        ));
    }
    for (i, &bus) in owner.iter().enumerate() {
        pieces[ids[i]].track = track[bus].map(Track::Row);
    }
    Ok(rows)
}

impl Gap {
    fn include_terminals(&mut self, room: EndRoom) {
        self.marker_half_width = self.marker_half_width.max(room.marker_half_width);
        self.has_end_labels |= room.has_label;
    }

    fn next_piece(&self) -> &Piece {
        &self.pieces[self.cursor]
    }

    fn clear_of_peers(&self, span: Span, sep: f64, work: &mut Work<'_>) -> LayoutResult<bool> {
        let margin = sep.max(self.marker_half_width);
        for (i, peer) in self.pieces.iter().enumerate() {
            work.visit(1)?;
            if i != self.cursor
                && span.lo() - peer.occupied.hi() < margin
                && peer.occupied.lo() - span.hi() < margin
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    #[cfg(test)]
    fn grade(&mut self, options: &Options, work: &mut Work<'_>) -> LayoutResult<()> {
        self.grade_with_scratch(options, &mut Vec::new(), work)
    }

    fn grade_with_scratch(
        &mut self,
        options: &Options,
        ids: &mut Vec<usize>,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        work.charge(self.pieces.len())?;
        clear_reserve(ids, self.pieces.len())?;
        ids.extend(
            self.pieces
                .iter()
                .enumerate()
                .filter_map(|(i, p)| (p.span.from != p.span.to).then_some(i)),
        );
        let curved = options.routing == RoutingStyle::Curved;
        let dense_curves = curved && ids.len() > MAX_SWEEP_PEERS;
        let isolated_curve = curved && self.pieces.len() == 1 && ids.len() == 1;
        if !ids.is_empty() && (!curved || !self.allow_local_sweeps && !isolated_curve) {
            let lead = LEAD.max(options.spacing.edge * 0.5);
            let dense_clearance = if dense_curves {
                options.spacing.edge * 0.25
            } else {
                0.0
            };
            if !curved || !self.upper_free_band {
                self.upper_guard = advance(self.upper_guard, lead)?;
            } else if dense_clearance > 0.0 {
                self.upper_guard = self.upper_guard.max(dense_clearance);
            }
            if !curved || !self.lower_free_band {
                self.lower_guard = advance(self.lower_guard, lead)?;
            } else if dense_clearance > 0.0 {
                self.lower_guard = self.lower_guard.max(dense_clearance);
            }
        } else if dense_curves {
            // On a shallow, wide fan the sweep otherwise reaches neighboring boxes
            // while its stroke is still inside a rank's outline. Start it beyond the rank.
            let clearance = options.spacing.edge * 0.25;
            self.upper_guard = self.upper_guard.max(clearance);
            self.lower_guard = self.lower_guard.max(clearance);
        }
        let guard = finite(self.upper_guard + self.lower_guard)?;
        self.minimum = finite(guard + if ids.is_empty() { 0.0 } else { 2.0 * LEAD })?;
        let max_promotable_span = options.spacing.rank * MAX_PROMOTABLE_SPAN_RANKS;
        let mut widest = 0.0_f64;
        let mut widest_promotable = 0.0_f64;
        let mut crossbar_run_limit = 0.0_f64;
        if curved && !ids.is_empty() {
            for &i in ids.iter() {
                let width = self.pieces[i].span.width();
                widest = widest.max(width);
                if width <= max_promotable_span {
                    widest_promotable = widest_promotable.max(width);
                }
                crossbar_run_limit = crossbar_run_limit.max(steep_sweep_run_limit(width));
            }
            // Guarantee enough net vertical room for wide curved sweeps when guards (such as
            // ER crow's-foot runways) or inserted-label slits squeeze a gap below healthy
            // curvature, without inflating ordinary flat rank gaps or extreme synthetic spans.
            let min_room = (widest * 0.35).min(options.spacing.rank * 0.75);
            let mut target = finite(guard + min_room)?.min(options.spacing.rank);
            let nominal_room = (self.height - guard).max(0.0);
            if widest_promotable > nominal_room * 4.0
                && (!self.allow_local_sweeps || widest_promotable > nominal_room * MAX_SWEEP_ASPECT)
            {
                let wide_room = (widest_promotable / 3.2).min(options.spacing.rank * 1.15);
                target = target.max(finite(guard + wide_room)?);
            }
            self.minimum = self.minimum.max(target);
        }
        self.height = self.height.max(self.minimum);
        if ids.is_empty()
            || (options.routing == RoutingStyle::Polyline
                && (ids.len() == 1 || options.spacing.edge == 0.0))
        {
            return Ok(());
        }
        let room = (self.height - guard).max(0.0);
        let has_extreme_sweep = curved && room > 0.0 && widest_promotable > room * MAX_SWEEP_ASPECT;
        if (isolated_curve || (curved && ids.len() == 1)) && !has_extreme_sweep {
            return Ok(());
        }
        if curved && ids.len() == 1 {
            // An isolated ultra-wide sweep promotes straight to a single horizontal track rather
            // than flattening into a pancake cubic.
            self.pieces[ids[0]].track = Some(Track::Shelf {
                offset: 0.0,
                previous: f64::NEG_INFINITY,
            });
            self.tracks = 1;
        } else if ids.len() > options.caps.max_weighed_gap_pieces {
            if curved {
                return Ok(());
            }
            self.tracks = greedy_tracks(&mut self.pieces, ids, work)?;
        } else {
            work.sort(ids, |&a, &b| {
                self.pieces[a]
                    .span
                    .lo()
                    .total_cmp(&self.pieces[b].span.lo())
                    .then(a.cmp(&b))
            })?;
            if curved {
                let mut levels = filled(ids.len(), CurveLevel::Free)?;
                if curved_levels(
                    &self.pieces,
                    ids,
                    (self.height, room, max_promotable_span),
                    dense_curves,
                    &mut levels,
                    work,
                )? {
                    let inflated_min = self
                        .minimum
                        .max((3.0 * options.spacing.rank).min(widest * 0.5));
                    let inflated_room = (self.height.max(inflated_min) - guard).max(0.0);
                    // A clear isolated span can be shortened by the painter, which has no
                    // view of adjacent spans. Keep solver-owned tracks when a sweep could
                    // otherwise acquire a crossbar at a peer's level.
                    if inflated_room >= crossbar_run_limit {
                        self.minimum = inflated_min.max(advance(guard, crossbar_run_limit)?);
                        self.height = self.height.max(self.minimum);
                        return Ok(());
                    }
                }
                let mut protected_run = 0.0_f64;
                for (&id, &level) in ids.iter().zip(&levels) {
                    work.visit(1)?;
                    if level == CurveLevel::Free {
                        let limit = steep_sweep_run_limit(self.pieces[id].span.width());
                        if limit <= room {
                            protected_run = protected_run.max(limit);
                        }
                    }
                }
                // Optical label shifts can borrow spare gap height. Retain the run on which
                // these untracked sweeps stay outside the painter's crossbar range.
                self.minimum = self.minimum.max(advance(guard, protected_run)?);
                let (tracks, height) = curved_tracks(
                    &mut self.pieces,
                    ids,
                    &mut levels,
                    options.spacing.edge,
                    dense_curves,
                    work,
                )?;
                self.tracks = tracks;
                self.minimum = self.minimum.max(advance(guard, height)?);
            } else {
                self.tracks = weighed_tracks(&mut self.pieces, ids, None, work)?;
            }
        }
        if options.routing == RoutingStyle::Polyline && self.tracks == 1 {
            // One shelf offers no separation. Leave independent runs on their original chords.
            work.visit(ids.len())?;
            for &id in ids.iter() {
                self.pieces[id].track = None;
            }
            self.tracks = 0;
        }
        if self.tracks > 0 {
            let (margin, pitch) = track_metrics(options.routing, options.spacing.edge);
            self.minimum = self.minimum.max(finite(
                guard + 2.0 * margin + (self.tracks - 1) as f64 * pitch,
            )?);
        }
        self.height = self.height.max(self.minimum);
        Ok(())
    }

    fn place_after(
        &mut self,
        bottom: f64,
        options: &Options,
        work: &mut Work<'_>,
    ) -> LayoutResult<f64> {
        if options.routing != RoutingStyle::Orthogonal
            || options.spacing.edge != 0.0
            || self.tracks < 2
        {
            return advance(bottom, self.height);
        }

        let mut top = advance_zero_spacing_track(bottom, self.height)?;
        let (margin, pitch) = track_metrics(options.routing, options.spacing.edge);
        let start = advance_zero_spacing_track(bottom, self.upper_guard)?;
        loop {
            work.visit(1)?;
            // Two representable steps cover rounding on both sides of a track interval.
            let pitch = pitch.max(2.0 * (top - top.next_down()));
            let margin = margin.max(pitch);
            let room = finite(2.0 * margin + (self.tracks - 1) as f64 * pitch)?;
            let after_tracks = advance_zero_spacing_track(start, room)?;
            let required = advance_zero_spacing_track(after_tracks, self.lower_guard)?;
            if required <= top {
                self.zero_edge_pitch = Some(pitch);
                return Ok(top);
            }
            // Check the new coordinate again if the larger gap crosses a power of two.
            top = required;
        }
    }
}

fn place_bands(
    bands: &mut [Band],
    gaps: &mut [Gap],
    options: &Options,
    ids: &mut Vec<usize>,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    for gap in gaps.iter_mut() {
        gap.grade_with_scratch(options, ids, work)?;
    }
    for row in 1..gaps.len() {
        work.visit(1)?;
        let band = &bands[row];
        if band.has_node || !matches!(band.label_directions, 1 | 2) {
            continue;
        }
        let (before, after) = gaps.split_at_mut(row);
        let above = &mut before[row - 1];
        let below = &mut after[0];
        let shift = band
            .optical_shift
            .clamp(above.minimum - above.height, below.height - below.minimum);
        above.height = finite(above.height + shift)?.max(above.minimum);
        below.height = finite(below.height - shift)?.max(below.minimum);
    }
    let mut top = 0.0;
    for (row, band) in bands.iter_mut().enumerate() {
        work.visit(1)?;
        band.top = top;
        band.bottom = advance(top, band.height)?;
        if let Some(gap) = gaps.get_mut(row) {
            top = gap.place_after(band.bottom, options, work)?;
        }
    }
    Ok(())
}

fn sweep_clearance(
    g: &Expanded,
    c: &Component,
    options: &Options,
    x: &[f64],
    index: &[usize],
    rooms: &mut Vec<Option<(f64, f64)>>,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    rooms.clear();
    let half_sep = options.spacing.edge * 0.5;
    for (layer, &physical) in g.layers.iter().zip(index) {
        work.visit(1)?;
        if physical == usize::MAX {
            continue;
        }
        for (slot, &vertex) in layer.iter().enumerate() {
            work.visit(1)?;
            let v = vertex as usize;
            if g.kind[v] != Kind::Dummy || g.keep[v] {
                continue;
            }
            if rooms.is_empty() {
                work.charge(x.len())?;
                clear_reserve(rooms, x.len())?;
                rooms.resize(x.len(), None);
            }
            let neighbor = |peer: u32, direction: f64| {
                let u = peer as usize;
                if g.kind[u] == Kind::Dummy {
                    let midpoint = x[u].midpoint(x[v]);
                    let pad = (x[u] - midpoint).abs().min(half_sep);
                    midpoint + direction * pad
                } else {
                    let (left, right) = super::position::extents(g, c, options, peer);
                    x[u] + direction * (if direction > 0.0 { right } else { left } + half_sep)
                }
            };
            let lo = slot
                .checked_sub(1)
                .map_or(f64::NEG_INFINITY, |left| neighbor(layer[left], 1.0));
            let hi = layer
                .get(slot + 1)
                .map_or(f64::INFINITY, |&right| neighbor(right, -1.0));
            rooms[v] = Some((lo, hi));
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct Sweep {
    span: Span,
    start: f64,
    end: f64,
    ease: f64,
}

impl Sweep {
    fn at(self, y: f64, work: &mut Work<'_>) -> LayoutResult<Span> {
        let py = ((y - self.start) / (self.end - self.start)).clamp(0.0, 1.0);
        let x = |unit| self.span.from + (self.span.to - self.span.from) * unit;
        if py == 0.0 || py == 1.0 {
            return Ok(Span {
                from: x(py),
                to: x(py),
            });
        }
        work.visit(SWEEP_INVERSE_STEPS)?;
        let (mut low, mut high) = (0.0_f64, 1.0_f64);
        for _ in 0..SWEEP_INVERSE_STEPS {
            let mid = low.midpoint(high);
            if sweep_y(mid, self.ease) < py {
                low = mid;
            } else {
                high = mid;
            }
        }
        let curved = Span {
            from: x(sweep_x(low)),
            to: x(sweep_x(high)),
        };
        Ok(curved.hull(Span {
            from: x(py),
            to: x(py),
        }))
    }
}

struct SuperGap {
    sweep: Sweep,
    occupied: [Span; MAX_SWEEP_GAPS],
    steps: usize,
}

fn prove_sweep(
    gaps: &[Gap],
    bands: &[Band],
    rooms: &[Option<(f64, f64)>],
    sep: f64,
    work: &mut Work<'_>,
) -> LayoutResult<Option<SuperGap>> {
    let first = &gaps[0];
    let last = &gaps[gaps.len() - 1];
    let span = Span {
        from: first.next_piece().span.from,
        to: last.next_piece().span.to,
    };
    if span.from == span.to || !span.width().is_finite() {
        return Ok(None);
    }
    let start = advance(bands[0].bottom, first.upper_guard)?;
    let end = -advance(-bands[gaps.len()].top, last.lower_guard)?;
    if end <= start {
        return Ok(None);
    }
    let sweep = Sweep {
        span,
        start,
        end,
        ease: sweep_handle_fraction(span.width(), end - start),
    };
    let mut occupied = [span; MAX_SWEEP_GAPS];
    let mut above = sweep.at(bands[0].bottom, work)?;
    for (step, (gap, lower)) in gaps.iter().zip(&bands[1..]).enumerate() {
        work.visit(1)?;
        let top = sweep.at(lower.top, work)?;
        let aisle = above.hull(top);
        if !gap.clear_of_peers(aisle, sep, work)? {
            return Ok(None);
        }
        occupied[step] = aisle;
        if step + 1 < gaps.len() {
            let (lo, hi) = rooms[gap.next_piece().lower].unwrap();
            let bottom = sweep.at(lower.bottom, work)?;
            let through = top.hull(bottom);
            if through.from < lo || through.to > hi {
                return Ok(None);
            }
            above = bottom;
        }
    }
    Ok(Some(SuperGap {
        sweep,
        occupied,
        steps: gaps.len(),
    }))
}

fn super_gap(
    gaps: &[Gap],
    bands: &[Band],
    rooms: &[Option<(f64, f64)>],
    sep: f64,
    work: &mut Work<'_>,
) -> LayoutResult<Option<SuperGap>> {
    let usable = |gap: &Gap| {
        gap.pieces.len() <= MAX_SWEEP_PEERS
            && !gap.has_end_labels
            && gap.next_piece().track.is_none()
    };
    if gaps.len() < 2 || rooms.is_empty() || !usable(&gaps[0]) {
        return Ok(None);
    }
    let mut current = gaps[0].next_piece();
    if rooms[current.lower].is_none() {
        return Ok(None);
    }
    let start_x = current.span.from;
    let mut steps = 1;
    for gap in gaps.iter().take(MAX_SWEEP_GAPS).skip(1) {
        work.visit(1)?;
        let next = gap.next_piece();
        let previous = current.span.to - start_x;
        let forward = next.span.to - next.span.from;
        if !usable(gap)
            || current.span.to != next.span.from
            || (previous < 0.0 && forward > 0.0)
            || (previous > 0.0 && forward < 0.0)
        {
            break;
        }
        steps += 1;
        current = next;
        if rooms[current.lower].is_none() {
            break;
        }
    }
    for count in (2..=steps).rev().take(MAX_SWEEP_TRIALS) {
        if let Some(merge) = prove_sweep(&gaps[..count], bands, rooms, sep, work)? {
            return Ok(Some(merge));
        }
    }
    Ok(None)
}

fn knot(points: &mut Vec<RoutePoint>, point: RoutePoint) {
    if let Some(previous) = points.last_mut()
        && previous.x == point.x
        && previous.y == point.y
    {
        if point.kind == KnotKind::GapBoundary {
            previous.kind = point.kind;
        }
    } else {
        points.push(point);
    }
}

fn draw_piece(
    points: &mut Vec<RoutePoint>,
    piece: &Piece,
    upper: &Band,
    lower: &Band,
    gap: &Gap,
    options: &Options,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    let Span { from, to } = piece.span;
    if from == to {
        return Ok(());
    }
    let mut guides = [gap.upper_guard, gap.lower_guard];
    // Keep the shared runway for tracks and nearby shafts. A separated curve may use
    // the free part of the gap while keeping the leads at its own physical terminals.
    if gap.allow_local_sweeps
        && piece.track.is_none()
        && !gap.has_end_labels
        && (2..=MAX_SWEEP_PEERS).contains(&gap.pieces.len())
        && gap.clear_of_peers(piece.span, options.spacing.edge, work)?
    {
        guides[0] = guides[0].min(piece.leads[0]);
        if !piece.keep_landing_runway {
            guides[1] = guides[1].min(piece.leads[1]);
        }
    }
    let advance_guide = |start, distance| {
        if gap.zero_edge_pitch.is_some() {
            advance_zero_spacing_track(start, distance)
        } else {
            advance(start, distance)
        }
    };
    let mut start = advance_guide(upper.bottom, guides[0])?;
    let mut end = -advance_guide(-lower.top, guides[1])?;
    let midpoint = start.midpoint(end);
    let shelf = match piece.track {
        Some(Track::Row(track)) => {
            let (margin, pitch) = track_metrics(options.routing, options.spacing.edge);
            let steps = (gap.tracks - 1) as f64;
            let pitch = match gap.zero_edge_pitch {
                Some(pitch) => pitch,
                None if steps > 0.0 => pitch.min((end - start - 2.0 * margin) / steps),
                None => 0.0,
            };
            let level = |track: usize| midpoint + (track as f64 - steps * 0.5) * pitch;
            let shelf = finite(level(track))?;
            if track > 0 && level(track - 1) >= shelf {
                return Err(PRECISION);
            }
            Some(shelf)
        }
        Some(Track::Shelf { offset, previous }) => {
            let shelf = finite(midpoint + offset)?;
            if shelf <= midpoint + previous {
                return Err(PRECISION);
            }
            Some(shelf)
        }
        Some(Track::Sweep { after, before }) => {
            start = start.max(midpoint + after);
            end = end.min(midpoint + before);
            None
        }
        None => None,
    };
    if end <= start {
        return Err(PRECISION);
    }
    if let Some(shelf) = shelf {
        if shelf <= start || shelf >= end {
            return Err(PRECISION);
        }
        knot(
            points,
            RoutePoint::gap_boundary(from, start, Axis::Vertical),
        );
        knot(points, RoutePoint::new(from, shelf, Axis::Vertical));
        knot(points, RoutePoint::new(to, shelf, Axis::Horizontal));
        knot(points, RoutePoint::gap_boundary(to, end, Axis::Vertical));
    } else if piece.track.is_some() {
        knot(
            points,
            RoutePoint::gap_boundary(from, start, Axis::Vertical),
        );
        knot(points, RoutePoint::gap_boundary(to, end, Axis::Vertical));
    } else {
        knot(points, RoutePoint::new(from, start, Axis::Vertical));
        knot(points, RoutePoint::new(to, end, Axis::Vertical));
    }
    Ok(())
}

fn reverse_route(points: &mut [RoutePoint]) {
    points.reverse();
    for i in (1..points.len()).rev() {
        points[i].axis = points[i - 1].axis;
    }
    points[0].axis = points[1].axis;
}

fn expand_parallel_fan(
    points: &mut Vec<RoutePoint>,
    centers: [f64; 2],
    fans: [Option<ParallelFan>; 2],
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    let mut cuts = [0, points.len()];
    let mut terminals = [None, None];
    for (end, fan) in fans.into_iter().enumerate() {
        let Some(fan) = fan else { continue };
        let at = |i| if end == 0 { i } else { points.len() - 1 - i };
        let rail = points[at(0)];
        let x = finite(centers[end] + fan.contact)?;
        if x == rail.x {
            continue;
        }
        let y = if end == 0 {
            advance(rail.y, fan.depth)?
        } else {
            -advance(-rail.y, fan.depth)?
        };
        let mut keep = 1;
        while keep < points.len() - 1 {
            work.visit(1)?;
            let point = points[at(keep)];
            let in_fan = if end == 0 { point.y <= y } else { point.y >= y };
            if !in_fan {
                break;
            }
            if point.x != rail.x {
                return Err(LayoutError::Unroutable(
                    "parallel fan has no terminal clearance",
                ));
            }
            keep += 1;
        }
        let post = points[at(keep)];
        if (end == 0 && post.y < y) || (end == 1 && post.y > y) {
            return Err(LayoutError::Unroutable(
                "parallel fan has no terminal clearance",
            ));
        }
        let terminal = RoutePoint::new(x, rail.y, Axis::Vertical);
        let contact_knee = RoutePoint::gap_boundary(x, y, Axis::Vertical);
        let rail_knee = RoutePoint::gap_boundary(rail.x, y, Axis::Horizontal);
        if end == 0 {
            cuts[0] = keep;
            terminals[end] = Some([terminal, contact_knee, rail_knee]);
        } else {
            cuts[1] = points.len() - keep;
            terminals[end] = Some([
                RoutePoint::gap_boundary(rail.x, y, Axis::Vertical),
                RoutePoint::gap_boundary(x, y, Axis::Horizontal),
                terminal,
            ]);
        }
    }
    if terminals.iter().all(Option::is_none) {
        return Ok(());
    }
    let [start, finish] = terminals;
    let body = points
        .get(cuts[0]..cuts[1])
        .ok_or(LayoutError::Unroutable("parallel terminal fans overlap"))?;
    if let (Some(start), Some(finish)) = (start, finish)
        && start[2].y >= finish[0].y
    {
        return Err(LayoutError::Unroutable("parallel terminal fans overlap"));
    }
    let capacity = body
        .len()
        .checked_add(3 * (usize::from(start.is_some()) + usize::from(finish.is_some())))
        .ok_or(WorkError::ArithmeticOverflow)?;
    work.charge(capacity)?;
    let mut path = reserved(capacity)?;
    path.extend(start.into_iter().flatten());
    path.extend_from_slice(body);
    path.extend(finish.into_iter().flatten());
    *points = path;
    Ok(())
}

fn face_separation(
    ranked: &RankedComponent<'_>,
    graph: &Graph,
    nodes: &[Rect],
    bands: &mut [Band],
    index: &[usize],
    work: &mut Work<'_>,
) -> LayoutResult<bool> {
    let c = ranked.component;
    let g = ranked.expanded;
    if c.boundaries
        || c.group_proxies
        || !c.loops.is_empty()
        || !graph.groups.is_empty()
        || !graph.lane_order.is_empty()
        || nodes.len() != graph.nodes.len()
        || ranked.orientation.cyclic_sccs != 0
        || bands.len() < 2
    {
        return Ok(false);
    }
    for (layer, &row) in g.layers.iter().zip(index) {
        work.visit(1)?;
        let Some(band) = bands.get_mut(row) else {
            continue;
        };
        let mut separation = f64::INFINITY;
        let mut only_nodes = !layer.is_empty();
        let mut right = f64::NEG_INFINITY;
        for &v in layer {
            work.visit(1)?;
            let v = v as usize;
            let Some(node) = nodes.get(v).filter(|_| g.kind[v] == Kind::Node) else {
                only_nodes = false;
                continue;
            };
            if matches!(c.nodes[v].contour, ShapeContourHint::OffsetDiamond { x, y } if x != 0.0 || y != 0.0)
            {
                return Ok(false);
            }
            // The neighboring band bounds also have to enclose their real boxes.
            if node.y < band.top || node.y + node.height > band.bottom {
                return Ok(false);
            }
            separation = separation.min(node.x - right);
            right = node.x + node.width;
        }
        if only_nodes {
            band.face_separation = separation.max(0.0);
        }
    }
    Ok(true)
}

fn sweep_clearance_margin(
    points: &[RoutePoint],
    separation: f64,
    [upper_face, lower_face]: [f64; 2],
    [start_runway, end_runway]: [f64; 2],
) -> f64 {
    if separation == 0.0 {
        return 0.0;
    }
    let Some(i) = points.windows(2).position(|leg| leg[0].x != leg[1].x) else {
        return separation * 0.49;
    };
    if points[i + 1..].iter().any(|p| p.x != points[i + 1].x) {
        return 0.0;
    }
    let [from, to] = [points[i], points[i + 1]];
    // Painting can replace the first or last sweep knot with the end of a marker shaft.
    let start = from.y.max(points[0].y + start_runway);
    let end = to.y.min(points[points.len() - 1].y - end_runway);
    let along = end - start;
    let runway = (from.y - upper_face).min(lower_face - to.y);
    if along <= 0.0 || runway < 0.0 {
        return 0.0;
    }
    // The axial derivative of a sweep is at least 3/4 of its length. In the strip
    // within r of either rank the cross-axis motion is at most 3*across*(r/(.75*along))².
    // Use only half of the neighbor separation for that motion and half for the stroke.
    let across = (to.x - from.x).abs();
    let reach = 0.75 * along * (separation / across / 6.0).sqrt();
    (runway + (along * 0.25).min(reach)).min(separation * 0.5) * 0.99
}

fn direct_port(rect: Rect, hint: PortSideHint, dir: Direction, side: Side, slot: f64) -> f64 {
    let offset = match super::to_canonical_port(dir, hint) {
        PortSideHint::FixedOffset {
            side: fixed,
            offset,
        } if fixed == side => offset,
        _ => slot,
    };
    (rect.center().x + offset).clamp(rect.x, rect.x + rect.width)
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
        let main_span = super::ports::face_port_span(
            node,
            Axis::Vertical,
            g.width[v],
            spacing.corner_clearance,
        )
        .min((g.width[v] - max_marker_width).max(0.0));
        let side_span = super::ports::face_port_span(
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

#[cfg(test)]
pub(super) fn route(
    g: &Expanded,
    c: &Component,
    orientation: &Orientation,
    graph: &Graph,
    options: &Options,
    x: &[f64],
    work: &mut Work<'_>,
) -> LayoutResult<Drawing> {
    let ranked = RankedComponent {
        component: c,
        expanded: g,
        orientation,
        side_ports: &[],
        direct_offsets: &[],
        parallel_fans: &[],
        coalesced_segments: &[],
    };
    route_ranked(
        ranked,
        graph,
        options,
        x,
        &mut RoutingScratch::default(),
        work,
    )
    .map(|(drawing, _)| drawing)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn route_with_label_gaps(
    g: &mut Expanded,
    c: &Component,
    orientation: &Orientation,
    graph: &Graph,
    options: &Options,
    x: &mut [f64],
    columns: Option<super::lanes::Columns<'_>>,
    work: &mut Work<'_>,
) -> LayoutResult<(Drawing, Vec<[f64; 2]>)> {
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
    let parallel = balance_parallel_ports(g, c, graph, options, x, &side_ports, work)?;
    if can_move_ports {
        super::refine::follow_final_ports(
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
    let mut scratch = std::mem::take(&mut g.routing_scratch);
    let ranked = RankedComponent {
        component: c,
        expanded: g,
        orientation,
        side_ports: &side_ports,
        direct_offsets: &parallel.direct,
        parallel_fans: &parallel.fans,
        coalesced_segments: &coalesced_segments,
    };
    let result = route_ranked(ranked, graph, options, x, &mut scratch, work);
    g.routing_scratch = scratch;
    result
}

fn route_ranked(
    ranked: RankedComponent<'_>,
    graph: &Graph,
    options: &Options,
    x: &[f64],
    scratch: &mut RoutingScratch,
    work: &mut Work<'_>,
) -> LayoutResult<(Drawing, Vec<[f64; 2]>)> {
    work.check()?;
    let g = ranked.expanded;
    if g.keep.len() != g.rank.len() || x.len() != g.rank.len() {
        return Err(LayoutError::InvalidInput("incomplete refined vertices"));
    }
    bands(
        g,
        ranked.component,
        &mut scratch.bands,
        &mut scratch.index,
        work,
    )?;
    let mut gaps = collect_pieces(&ranked, graph, options, x, scratch, work)?;
    let bands = &mut scratch.bands;
    let index = &scratch.index;
    let (c, orientation, side_ports) = (ranked.component, ranked.orientation, ranked.side_ports);
    place_bands(bands, &mut gaps, options, &mut scratch.ids, work)?;
    let ranked_curves = options.routing == RoutingStyle::Curved && !g.direct.contains(&true);
    let clearance = if ranked_curves {
        sweep_clearance(g, c, options, x, index, &mut scratch.rooms, work)?;
        scratch.rooms.as_slice()
    } else {
        &[]
    };
    work.charge(c.nodes.len())?;
    let mut nodes = reserved(c.nodes.len())?;
    let row = |vertex: usize| index[g.rank[vertex] as usize];
    for (id, &center) in x[..c.nodes.len()].iter().enumerate() {
        work.visit(1)?;
        let band = &bands[row(id)];
        let height = g.height[id];
        let width = g.width[id];
        let y = match (band.leaves, band.arrives) {
            (true, false) => band.bottom - height,
            (false, true) => band.top,
            _ => band.top + (band.height - height) * 0.5,
        };
        let left = finite(center - width * 0.5)?;
        let middle = y + height * 0.5;
        if (width > 0.0 && !(left < center && center < finite(left + width)?))
            || (height > 0.0 && !(y < middle && middle < finite(y + height)?))
        {
            return Err(PRECISION);
        }
        nodes.push(Rect {
            x: left,
            y,
            width,
            height,
        });
    }
    // An editor cache can replay a component after other components have been added.
    let prove_gaps = options.routing == RoutingStyle::Curved
        && !options.reuse_unchanged_components
        && face_separation(&ranked, graph, &nodes, bands, index, work)?;
    let mut has_labels = false;
    let mut has_candidate = false;
    work.charge(c.links.len())?;
    let mut edges = reserved(c.links.len())?;
    if !g.inline_labels.is_empty() {
        work.charge(g.inline_labels.len())?;
    }
    let mut label_gaps = reserved(g.inline_labels.len())?;
    let mut inline = g.inline_labels.iter().map(|label| label.edge).peekable();
    for (edge, link) in c.links.iter().enumerate() {
        work.visit(1)?;
        let reversed = orientation.reversed[edge];
        let (first, last) = if reversed {
            (link.to, link.from)
        } else {
            (link.from, link.to)
        };
        let (first, last) = (first as usize, last as usize);
        let (a, b) = (row(first), row(last));
        if inline.next_if_eq(&edge).is_some() {
            label_gaps.push([bands[a].bottom, bands[b].top]);
        }
        let spec = &graph.edges[link.edge as usize];
        let has_edge_labels = prove_gaps
            && (spec.label.is_some() || spec.start_label.is_some() || spec.end_label.is_some());
        has_labels |= has_edge_labels;
        let direct = g.direct[edge];
        let [side_start, side_end] = side_ports.get(edge).copied().unwrap_or_default();
        let mut capacity =
            2 + 2 * usize::from(side_start.is_some()) + 2 * usize::from(side_end.is_some());
        if !direct {
            for gap in &gaps[a..b] {
                work.visit(1)?;
                let piece = &gap.pieces[gap.cursor];
                let bends = match piece.track {
                    Some(Track::Row(_) | Track::Shelf { .. }) => 4,
                    _ if piece.span.from != piece.span.to => 2,
                    _ => 0,
                };
                let guards = if piece.lower == last {
                    0
                } else if bands[row(piece.lower)].height == 0.0 {
                    1
                } else {
                    2 + usize::from(g.keep[piece.lower])
                };
                capacity = capacity
                    .checked_add(bends + guards)
                    .ok_or(WorkError::ArithmeticOverflow)?;
            }
        }
        work.charge(capacity)?;
        let mut points = reserved(capacity)?;
        let (source_x, target_x) = if direct {
            let (s, t) = if reversed {
                (spec.target_port, spec.source_port)
            } else {
                (spec.source_port, spec.target_port)
            };
            let [from_slot, to_slot] = ranked.direct_offsets.get(edge).copied().unwrap_or_default();
            (
                direct_port(nodes[first], s, graph.direction, Side::Bottom, from_slot),
                direct_port(nodes[last], t, graph.direction, Side::Top, to_slot),
            )
        } else {
            (
                gaps[a].pieces[gaps[a].cursor].span.from,
                gaps[b - 1].pieces[gaps[b - 1].cursor].span.to,
            )
        };
        if let Some(port) = side_start {
            let y = nodes[first].center().y;
            points.push(RoutePoint::new(
                port.contact(nodes[first]),
                y,
                Axis::Horizontal,
            ));
            points.push(RoutePoint::new(port.rail, y, Axis::Horizontal));
            knot(
                &mut points,
                RoutePoint::gap_boundary(port.rail, bands[a].bottom, Axis::Vertical),
            );
        } else {
            points.push(RoutePoint::new(
                source_x,
                nodes[first].y + nodes[first].height,
                Axis::Vertical,
            ));
        }
        if !direct {
            let mut level = a;
            while level < b {
                work.visit(1)?;
                let piece = gaps[level].next_piece();
                // An adjacent sibling sets the outer limit for a shared departure sweep.
                let horizon = piece.horizon.unwrap_or(b).min(b).max(level + 1);
                let merged = super_gap(
                    &gaps[level..horizon],
                    &bands[level..],
                    clearance,
                    options.spacing.edge,
                    work,
                )?;
                let next = if let Some(merge) = merged {
                    let sweep = merge.sweep;
                    knot(
                        &mut points,
                        RoutePoint::gap_boundary(sweep.span.from, sweep.start, Axis::Vertical),
                    );
                    knot(
                        &mut points,
                        RoutePoint::gap_boundary(sweep.span.to, sweep.end, Axis::Vertical),
                    );
                    work.visit(merge.steps)?;
                    for (gap, occupied) in gaps[level..level + merge.steps]
                        .iter_mut()
                        .zip(merge.occupied)
                    {
                        gap.pieces[gap.cursor].occupied = occupied;
                    }
                    level + merge.steps
                } else {
                    let gap = &gaps[level];
                    draw_piece(
                        &mut points,
                        gap.next_piece(),
                        &bands[level],
                        &bands[level + 1],
                        gap,
                        options,
                        work,
                    )?;
                    level + 1
                };
                if next < b {
                    let piece = gaps[next - 1].next_piece();
                    let lower = &bands[next];
                    knot(
                        &mut points,
                        RoutePoint::new(piece.span.to, lower.top, Axis::Vertical),
                    );
                    if g.keep[piece.lower] {
                        knot(
                            &mut points,
                            RoutePoint::new(
                                piece.span.to,
                                lower.top.midpoint(lower.bottom),
                                Axis::Vertical,
                            ),
                        );
                    }
                    knot(
                        &mut points,
                        RoutePoint::new(piece.span.to, lower.bottom, Axis::Vertical),
                    );
                }
                for gap in &mut gaps[level..next] {
                    gap.cursor += 1;
                }
                level = next;
            }
        }
        if let Some(port) = side_end {
            let y = nodes[last].center().y;
            knot(
                &mut points,
                RoutePoint::gap_boundary(port.rail, bands[b].top, Axis::Vertical),
            );
            knot(&mut points, RoutePoint::new(port.rail, y, Axis::Vertical));
            points.push(RoutePoint::new(
                port.contact(nodes[last]),
                y,
                Axis::Horizontal,
            ));
        } else {
            let target = RoutePoint::new(target_x, nodes[last].y, Axis::Vertical);
            if points.len() == 1 {
                points.push(target);
            } else {
                knot(&mut points, target);
            }
        }
        let label_center = g.label_vertex[edge].map(|label| {
            let band = &bands[row(label as usize)];
            Point {
                x: x[label as usize],
                y: band.top.midpoint(band.bottom),
            }
        });
        let ports = (
            side_start.map_or(Side::Bottom, |port| port.side),
            side_end.map_or(Side::Top, |port| port.side),
        );
        let fans = ranked.parallel_fans.get(edge).copied().unwrap_or_default();
        let has_fan = fans.iter().any(Option::is_some);
        if has_fan {
            expand_parallel_fan(
                &mut points,
                [nodes[first].center().x, nodes[last].center().x],
                fans,
                work,
            )?;
        }
        if reversed {
            reverse_route(&mut points);
        }
        let (source, source_side) = if reversed {
            (last, ports.1)
        } else {
            (first, ports.0)
        };
        let across = points[1].x - points[0].x;
        let offset = points[0].x - nodes[source].center().x;
        let contour = c.nodes[source].contour;
        let contour_center = super::diamond_offset(contour, graph.direction)
            .map(|offset| offset.x)
            .or((contour == ShapeContourHint::Ellipse).then_some(0.0));
        let contour_departure = options.routing == RoutingStyle::Curved
            && !direct
            && source_side.axis() == Axis::Vertical
            && spec.start_marker.length == 0.0
            && spec.start_marker.width == 0.0
            && across != 0.0
            && points[0].y != points[1].y
            && contour_center.is_some_and(|center| (offset - center) * across >= 0.0);
        if contour_departure {
            points[0].kind = KnotKind::ContourDeparture;
        }
        // A dummy-only tier may be omitted from the physical bands. Require adjacency in
        // both views and check the label boxes separately once they have been placed.
        let corridor_clearance = if prove_gaps
            && !has_fan
            && !direct
            && !has_edge_labels
            && !contour_departure
            && !reversed
            && side_start.is_none()
            && side_end.is_none()
            && b == a + 1
            && g.rank[last] == g.rank[first] + 1
            && gaps[a].pieces[gaps[a].cursor - 1].track.is_none()
            && (nodes[first].x..=nodes[first].x + nodes[first].width).contains(&source_x)
            && (nodes[last].x..=nodes[last].x + nodes[last].width).contains(&target_x)
        {
            let (upper, lower) = (&bands[a], &bands[b]);
            let separation = upper.face_separation.min(lower.face_separation);
            // Every other band's boxes are outside the outer faces of these two bands.
            let above = a
                .checked_sub(1)
                .map_or(f64::INFINITY, |row| upper.top - bands[row].bottom);
            let below = bands
                .get(b + 1)
                .map_or(f64::INFINITY, |band| band.top - lower.bottom);
            // Compaction checks foreign node moves against route envelopes with this spacing.
            let retained = if options.compact_ranks {
                options.spacing.edge
            } else {
                f64::INFINITY
            };
            sweep_clearance_margin(
                &points,
                separation,
                [upper.bottom, lower.top],
                spec.marker_runways(),
            )
            .min(0.99 * above.min(below).min(retained))
        } else {
            0.0
        };
        has_candidate |= corridor_clearance > 0.0;
        edges.push((
            link.edge,
            EdgeGeometry {
                points,
                ports: if reversed { (ports.1, ports.0) } else { ports },
                label_center,
                start_label_center: None,
                end_label_center: None,
                shared_bus: false,
                corridor_clearance,
                reversed_for_ranking: reversed,
            },
        ));
    }
    scratch.needs_label_clearance = has_labels && has_candidate;
    Ok((Drawing { nodes, edges }, label_gaps))
}

#[cfg(test)]
mod tests;
